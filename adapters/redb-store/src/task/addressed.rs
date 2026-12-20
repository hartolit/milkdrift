//! Physical 25 already stored task rows and invocation proofs. On the exclusive
//! copy, replace only the embedded current inputs and the affected metadata.
#![deny(clippy::arithmetic_side_effects)]

use super::{Accounting, add, capacity, conversion, headers, import_inputs, read_inputs, replace};
use crate::{
    RedbStoreConfig, error,
    fault::FaultPoint,
    json,
    schema::{
        TASK_ACCOUNTING, TASK_HEADERS, TASK_PROOFS, TASK_RECEIPTS, TASK_ROWS, TASK_WORKFLOWS,
    },
};
use milkdrift_blueprint::TaskInputValue;
use milkdrift_persistence::{PersistenceError, WorkflowSnapshot};
use redb::{Database, ReadTransaction, ReadableTable, ReadableTableMetadata};
use std::collections::BTreeMap;

#[cfg(test)]
mod tests;

pub(crate) fn convert(
    db: &Database,
    config: &RedbStoreConfig,
    mut upgrade: impl FnMut(
        &mut WorkflowSnapshot,
    ) -> Result<BTreeMap<String, TaskInputValue>, PersistenceError>,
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
        let mut next = old.clone();
        let inputs = upgrade(&mut next)?;
        check_projection(&old, &next, &inputs)?;
        let write = db.begin_write().map_err(error::redb)?;
        outputs = add(outputs, capacity::remaining_output(&write, &old)?)?;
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

        let read = db.begin_read().map_err(error::redb)?;
        let table = read.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
        let saved = table
            .get(key.value())
            .map_err(error::redb)?
            .ok_or_else(|| error::corruption("upgraded workflow missing"))?;
        if saved.value() != bytes || read_inputs(&read, &next)? != inputs {
            return Err(error::corruption(
                "upgraded workflow or current input content differs",
            ));
        }
        super::validate_snapshot_row(&read, key.value(), saved.value())?;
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

// Only the runtime reader can select a new document version. Prove it moved
// exactly the original inputs and left every unrelated accepted field intact.
fn check_projection(
    old: &WorkflowSnapshot,
    next: &WorkflowSnapshot,
    inputs: &BTreeMap<String, TaskInputValue>,
) -> Result<(), PersistenceError> {
    let mut restored = next.clone();
    let version = old
        .document
        .get("schema_version")
        .ok_or_else(|| error::corruption("missing workflow version"))?;
    let fields = restored
        .document
        .as_object_mut()
        .ok_or_else(|| error::corruption("missing workflow metadata"))?;
    if fields
        .insert("inputs".into(), serde_json::to_value(inputs)?)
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
    Ok(())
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
