//! Physical 25 already stored task rows and invocation proofs. On the exclusive
//! copy, move the current inputs and hold the planners identified by runtime.
#![deny(clippy::arithmetic_side_effects)]

use super::{Accounting, add, capacity, conversion, headers, import_inputs, replace, rows};
use crate::{
    RedbStoreConfig, error,
    fault::FaultPoint,
    json,
    schema::{
        TASK_ACCOUNTING, TASK_HEADERS, TASK_PROOFS, TASK_RECEIPTS, TASK_ROWS, TASK_WORKFLOWS,
    },
};
use milkdrift_blueprint::TaskId;
use milkdrift_persistence::{
    MAX_WORKFLOW_DOCUMENT_BYTES, PersistenceError, WorkflowImport, WorkflowSnapshot,
};
use redb::{Database, ReadTransaction, ReadableTable, ReadableTableMetadata};
use serde_json::Value;
use std::collections::BTreeMap;

#[cfg(test)]
mod tests;

pub(crate) fn convert(
    db: &Database,
    config: &RedbStoreConfig,
    mut project: impl FnMut(
        WorkflowSnapshot,
        BTreeMap<TaskId, Value>,
    ) -> Result<WorkflowImport, PersistenceError>,
) -> Result<(u64, u64), PersistenceError> {
    let source = db.begin_read().map_err(error::redb)?;
    let mut totals = check_accounts(&source)?;
    let records = source.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
    let mut outputs = 0;
    for row in records.iter().map_err(error::redb)? {
        let (key, original) = row.map_err(error::redb)?;
        let old: WorkflowSnapshot = json::decode(original.value(), "task workflow")?;
        if old.workflow.as_str() != key.value()
            || !old.input_heads.is_empty()
            || old.generation == 0
        {
            return Err(error::corruption(
                "unexpected addressed workflow identity or input history",
            ));
        }
        let tasks = read_tasks(&source, &old)?;
        let projected = project(old.clone(), tasks)?;
        check_projection(&source, &old, &projected)?;
        let WorkflowImport {
            snapshot: mut next,
            task_rows,
            inputs,
        } = projected;
        let expected = conversion::task_digest(&task_rows)?;
        let write = db.begin_write().map_err(error::redb)?;
        outputs = add(outputs, capacity::remaining_output(&write, &old)?)?;
        rows::apply(&write, Some(&old), &mut next, task_rows)?;
        totals.history_bytes = replace(totals.history_bytes, old.task_bytes, next.task_bytes)?;
        let input_bytes = import_inputs(&write, &mut next, &inputs)?;
        totals.input_count = add(totals.input_count, inputs.len() as u64)?;
        let bytes = json::encode(&next, "task workflow")?;
        totals.history_bytes = replace(
            totals.history_bytes,
            original.value().len() as u64,
            add(bytes.len() as u64, input_bytes)?,
        )?;
        totals.history_bytes = headers::replace(&write, Some(&old), &next, totals.history_bytes)?;
        super::require_capacity(&write, &totals, config.workflow_limits)?;
        write
            .open_table(TASK_WORKFLOWS)
            .map_err(error::redb)?
            .insert(key.value(), bytes.as_slice())
            .map_err(error::redb)?;
        config
            .faults
            .check(FaultPoint::BeforeTaskProjectionCommit)?;
        write.commit().map_err(error::redb)?;
        config.faults.check(FaultPoint::AfterTaskProjectionCommit)?;

        conversion::verify(db, &next, &bytes, expected, &inputs)?;
    }
    if outputs != totals.artifact_reserved_bytes {
        return Err(error::corruption(
            "addressed output reservation differs from retained usage",
        ));
    }
    conversion::finish(
        db,
        config,
        &source,
        &totals,
        records.len().map_err(error::redb)?,
        totals.receipt_entries,
    )
}

fn read_tasks(
    source: &ReadTransaction,
    old: &WorkflowSnapshot,
) -> Result<BTreeMap<TaskId, Value>, PersistenceError> {
    // Check the physical 25 writer's bounds and actual encoded row sizes before
    // retaining a whole workflow for the runtime reader.
    let bytes = add(
        old.task_bytes,
        serde_json::to_vec(&old.document)?.len() as u64,
    )?;
    if old.activity.task_count > 4096
        || add(bytes, old.reserved_bytes)? > MAX_WORKFLOW_DOCUMENT_BYTES as u64
    {
        return Err(error::corruption(
            "addressed workflow exceeds source limits",
        ));
    }
    rows::check(source, old)?;
    let mut tasks = BTreeMap::new();
    visit_tasks(source, old, |id, document| {
        tasks.insert(id, document);
        Ok(())
    })?;
    Ok(tasks)
}

fn visit_tasks(
    source: &ReadTransaction,
    old: &WorkflowSnapshot,
    mut visit: impl FnMut(TaskId, Value) -> Result<(), PersistenceError>,
) -> Result<(), PersistenceError> {
    let mut after = None;
    loop {
        let page = rows::page(source, &old.workflow, old.generation, after.as_ref(), 200)?;
        for (id, document) in page.items {
            visit(id, document)?;
        }
        after = page.next;
        if after.is_none() {
            return Ok(());
        }
    }
}

// Runtime selects the planners. Storage checks that no accepted fact changed
// while moving current inputs and preventing automatic admission.
fn check_projection(
    source: &ReadTransaction,
    old: &WorkflowSnapshot,
    projected: &WorkflowImport,
) -> Result<(), PersistenceError> {
    let mut restored = projected.snapshot.clone();
    restored.activity.assess = old.activity.assess;
    let version = old
        .document
        .get("schema_version")
        .ok_or_else(|| error::corruption("missing workflow version"))?;
    let fields = restored
        .document
        .as_object_mut()
        .ok_or_else(|| error::corruption("missing workflow metadata"))?;
    if projected.snapshot.activity.assess
        || fields
            .insert("inputs".into(), serde_json::to_value(&projected.inputs)?)
            .is_some()
        || fields
            .insert("schema_version".into(), version.clone())
            .is_none_or(|next_version| next_version == *version)
        || restored != *old
    {
        return Err(error::corruption(
            "conversion changed original workflow evidence",
        ));
    }
    // Reread the pinned source in pages instead of retaining a second task map.
    let invalid = || error::corruption("conversion changed original task evidence");
    if u32::try_from(projected.task_rows.len()).ok() != Some(old.activity.task_count) {
        return Err(invalid());
    }
    visit_tasks(source, old, |id, mut document| {
        let next = projected.task_rows.get(&id).ok_or_else(invalid)?;
        if document != *next {
            let fields = document.as_object_mut().ok_or_else(invalid)?;
            if fields
                .insert("legacy_planner".into(), true.into())
                .is_some()
                || document != *next
            {
                return Err(invalid());
            }
        }
        Ok(())
    })
}

fn check_accounts(read: &ReadTransaction) -> Result<Accounting, PersistenceError> {
    let accounts = read.open_table(TASK_ACCOUNTING).map_err(error::redb)?;
    let global = accounts
        .get("global")
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("missing task accounting"))?;
    let totals: Accounting = json::decode(global.value(), "task accounting")?;
    let workflows = read.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
    let mut history = 0;
    let mut reserved = 0;
    let mut stops = 0;
    let mut tasks = 0;
    for row in workflows.iter().map_err(error::redb)? {
        let (_, value) = row.map_err(error::redb)?;
        let saved: WorkflowSnapshot = json::decode(value.value(), "task workflow")?;
        history = add(history, add(value.value().len() as u64, saved.task_bytes)?)?;
        reserved = add(reserved, saved.reserved_bytes)?;
        stops = add(stops, u64::from(saved.reserved_receipts))?;
        tasks = add(tasks, u64::from(saved.activity.task_count))?;
    }
    for table in [TASK_HEADERS, TASK_PROOFS] {
        for row in read
            .open_table(table)
            .map_err(error::redb)?
            .iter()
            .map_err(error::redb)?
        {
            let (_, bytes) = row.map_err(error::redb)?;
            history = add(history, bytes.value().len() as u64)?;
        }
    }
    if totals.input_count != 0
        || totals.history_bytes != history
        || totals.reserved_bytes != reserved
        || totals.reserved_receipts != stops
        || read
            .open_table(TASK_ROWS)
            .map_err(error::redb)?
            .len()
            .map_err(error::redb)?
            != tasks
    {
        return Err(error::corruption(
            "addressed task inventory differs from accounting",
        ));
    }
    let receipts = read.open_table(TASK_RECEIPTS).map_err(error::redb)?;
    let header = read.open_table(TASK_HEADERS).map_err(error::redb)?;
    let mut receipt_bytes = 0;
    for row in receipts.iter().map_err(error::redb)? {
        let (key, bytes) = row.map_err(error::redb)?;
        let receipt = super::read_receipt(key.value(), bytes.value())?;
        let id = receipt.workflow.as_str();
        let saved = header
            .get(id)
            .map_err(error::redb)?
            .ok_or_else(|| error::corruption("receipt lost its workflow"))?;
        if receipt.generation > headers::decode(id, saved.value())?.generation {
            return Err(error::corruption("receipt from an unaccepted generation"));
        }
        receipt_bytes = add(receipt_bytes, bytes.value().len() as u64)?;
    }
    if totals.receipt_entries != receipts.len().map_err(error::redb)?
        || totals.receipt_bytes != receipt_bytes
    {
        return Err(error::corruption(
            "addressed receipt inventory differs from accounting",
        ));
    }
    Ok(totals)
}
