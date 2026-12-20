//! Offline only. Keep the original read transaction as a reference while
//! installing one workflow at a time on the exclusively held disposable copy.
//! Old format markers remain until every row and receipt has been checked.
use super::{Accounting, add, capacity, headers, legacy, proofs, rows};
use crate::{
    RedbStoreConfig, error,
    fault::FaultPoint,
    json,
    schema::{
        self, INTERNAL_DOCUMENT_FORMAT_VERSION, INTERNAL_DOCUMENT_FORMAT_VERSION_KEY, METADATA,
        SCHEMA_VERSION_KEY, STORAGE_SCHEMA_VERSION, TASK_ACCOUNTING, TASK_HEADERS, TASK_INPUTS,
        TASK_PROOFS, TASK_RECEIPTS, TASK_ROWS, TASK_WORKFLOWS,
    },
};
use milkdrift_persistence::{
    LegacyWorkflowSnapshot, PersistenceError, WorkflowImport, WorkflowSnapshot,
};
use milkdrift_workspace::{ArtifactOwner, RunId};
use redb::{Database, ReadableTable, ReadableTableMetadata};
use std::collections::BTreeSet;

pub(crate) fn convert(
    db: &Database,
    config: &RedbStoreConfig,
    mut project: impl FnMut(LegacyWorkflowSnapshot) -> Result<WorkflowImport, PersistenceError>,
) -> Result<(u64, u64), PersistenceError> {
    let source = db.begin_read().map_err(error::redb)?;
    let (workflows, receipts) = legacy::inspect(&source)?;
    let original = source.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
    let accounts = source.open_table(TASK_ACCOUNTING).map_err(error::redb)?;
    let global = accounts
        .get("global")
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("missing legacy task accounting"))?;
    let mut totals: Accounting = json::decode(global.value(), "task accounting")?;
    let expected_output = totals.artifact_reserved_bytes;
    let mut original_output = 0;
    totals.history_bytes = 0;
    totals.reserved_bytes = 0;
    totals.artifact_reserved_bytes = 0;
    for row in original.iter().map_err(error::redb)? {
        let (key, value) = row.map_err(error::redb)?;
        let old: LegacyWorkflowSnapshot = json::decode(value.value(), "task workflow")?;
        let write = db.begin_write().map_err(error::redb)?;
        let owner = ArtifactOwner::from(
            &RunId::new(key.value())
                .map_err(|_| error::corruption("invalid legacy workflow owner"))?,
        );
        let committed = crate::artifact::domain::workspace_domain_in_transaction(&write, &owner)?
            .map_or(0, |(_, usage)| usage.artifact_bytes());
        let pending = crate::artifact::legacy_pending_bytes(&write, &owner)?;
        original_output = add(
            original_output,
            old.artifact_capacity
                .saturating_sub(add(committed, pending)?),
        )?;
        let WorkflowImport {
            mut snapshot,
            task_rows,
            inputs,
        } = checked_projection(old, &mut project)?;
        let expected = task_digest(&task_rows)?;
        rows::apply(&write, None, &mut snapshot, task_rows)?;
        totals.input_count = add(totals.input_count, inputs.len() as u64)?;
        totals.history_bytes = add(
            totals.history_bytes,
            super::import_inputs(&write, &mut snapshot, &inputs)?,
        )?;
        let bytes = json::encode(&snapshot, "task workflow")?;
        totals.history_bytes = add(
            totals.history_bytes,
            add(snapshot.task_bytes, bytes.len() as u64)?,
        )?;
        totals.history_bytes = headers::replace(&write, None, &snapshot, totals.history_bytes)?;
        totals.history_bytes = proofs::apply(&write, None, &snapshot, totals.history_bytes)?;
        totals.reserved_bytes = add(totals.reserved_bytes, snapshot.reserved_bytes)?;
        totals.artifact_reserved_bytes = add(
            totals.artifact_reserved_bytes,
            capacity::remaining_output(&write, &snapshot)?,
        )?;
        capacity::require_history_capacity(&write, &totals, config.workflow_limits.history_bytes)?;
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
        verify(db, &snapshot, &bytes, expected, &inputs)?;
    }
    if expected_output != original_output {
        return Err(error::corruption(
            "historical output reservations disagree with retained usage",
        ));
    }
    finish(db, config, &source, &totals, workflows, receipts)
}

fn checked_projection(
    mut old: LegacyWorkflowSnapshot,
    project: impl FnOnce(LegacyWorkflowSnapshot) -> Result<WorkflowImport, PersistenceError>,
) -> Result<WorkflowImport, PersistenceError> {
    // Keep the accepted envelope for comparison without cloning the embedded
    // task history. Runtime owns the document upgrade and recalculates capacity.
    let document = old.document.take();
    let observed_inputs = document
        .get("inputs")
        .cloned()
        .ok_or_else(|| error::corruption("missing legacy input map"))?;
    let task_ids: BTreeSet<_> = document
        .get("tasks")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| error::corruption("missing legacy task map"))?
        .keys()
        .cloned()
        .collect();
    let projected = project(LegacyWorkflowSnapshot {
        document,
        ..old.clone()
    })?;
    let next = &projected.snapshot;
    if next.workflow != old.workflow
        || next.generation != old.generation
        || next.title != old.title
        || next.description != old.description
        || next.owner_actor != old.owner_actor
        || next.updated_at != old.updated_at
        || next.entered_invocations != old.entered_invocations
        || next.managed_executions != old.managed_executions
        || next.reserved_receipts != old.reserved_receipts
        || next.activity.assess
    {
        return Err(error::corruption(
            "conversion changed original workflow evidence",
        ));
    }
    if next.document.get("inputs").is_some()
        || serde_json::to_value(&projected.inputs)? != observed_inputs
    {
        return Err(error::corruption(
            "conversion changed or duplicated observed inputs",
        ));
    }
    if next.document.get("tasks").is_some()
        || task_ids.len() != projected.task_rows.len()
        || projected
            .task_rows
            .keys()
            .any(|id| !task_ids.contains(id.as_str()))
    {
        return Err(error::corruption(
            "conversion changed or duplicated legacy task identities",
        ));
    }
    Ok(projected)
}

pub(super) fn finish(
    db: &Database,
    config: &RedbStoreConfig,
    source: &redb::ReadTransaction,
    totals: &Accounting,
    workflows: u64,
    receipts: u64,
) -> Result<(u64, u64), PersistenceError> {
    let write = db.begin_write().map_err(error::redb)?;
    // Empty stores also need the destination tables.
    drop(write.open_table(TASK_ROWS).map_err(error::redb)?);
    drop(write.open_table(schema::TASK_FACTS).map_err(error::redb)?);
    drop(write.open_table(TASK_PROOFS).map_err(error::redb)?);
    if write
        .open_table(TASK_INPUTS)
        .map_err(error::redb)?
        .len()
        .map_err(error::redb)?
        != totals.input_count
    {
        return Err(error::corruption("converted input inventory differs"));
    }
    if write
        .open_table(TASK_HEADERS)
        .map_err(error::redb)?
        .len()
        .map_err(error::redb)?
        != workflows
    {
        return Err(error::corruption("converted workflow inventory differs"));
    }
    let before = source.open_table(TASK_RECEIPTS).map_err(error::redb)?;
    let after = write.open_table(TASK_RECEIPTS).map_err(error::redb)?;
    if after.len().map_err(error::redb)? != receipts {
        return Err(error::corruption("converted receipt count differs"));
    }
    for row in before.iter().map_err(error::redb)? {
        let (key, value) = row.map_err(error::redb)?;
        if after
            .get(key.value())
            .map_err(error::redb)?
            .as_ref()
            .map(redb::AccessGuard::value)
            != Some(value.value())
        {
            return Err(error::corruption("converted receipt bytes differ"));
        }
    }
    drop(after);
    super::require_capacity(&write, totals, config.workflow_limits)?;
    let bytes = json::encode(totals, "task accounting")?;
    write
        .open_table(TASK_ACCOUNTING)
        .map_err(error::redb)?
        .insert("global", bytes.as_slice())
        .map_err(error::redb)?;
    {
        let mut metadata = write.open_table(METADATA).map_err(error::redb)?;
        metadata
            .insert(SCHEMA_VERSION_KEY, STORAGE_SCHEMA_VERSION)
            .map_err(error::redb)?;
        metadata
            .insert(
                INTERNAL_DOCUMENT_FORMAT_VERSION_KEY,
                INTERNAL_DOCUMENT_FORMAT_VERSION,
            )
            .map_err(error::redb)?;
    }
    config.faults.check(FaultPoint::BeforeTaskFormatCommit)?;
    write.commit().map_err(error::redb)?;
    config.faults.check(FaultPoint::AfterTaskFormatCommit)?;
    schema::validate_tables(&db.begin_read().map_err(error::redb)?)?;
    crate::store::schema::validate_schema(db)?;
    Ok((workflows, receipts))
}

fn digest_row(
    hasher: &mut blake3::Hasher,
    id: &milkdrift_blueprint::TaskId,
    value: &serde_json::Value,
) -> Result<(), PersistenceError> {
    let bytes = serde_json::to_vec(&(id, value))?;
    hasher.update(&(bytes.len() as u64).to_be_bytes());
    hasher.update(&bytes);
    Ok(())
}

pub(super) fn task_digest(
    tasks: &std::collections::BTreeMap<milkdrift_blueprint::TaskId, serde_json::Value>,
) -> Result<blake3::Hash, PersistenceError> {
    let mut hasher = blake3::Hasher::new();
    for (id, value) in tasks {
        digest_row(&mut hasher, id, value)?;
    }
    Ok(hasher.finalize())
}

pub(super) fn verify(
    db: &Database,
    snapshot: &WorkflowSnapshot,
    bytes: &[u8],
    expected: blake3::Hash,
    inputs: &std::collections::BTreeMap<String, milkdrift_blueprint::TaskInputValue>,
) -> Result<(), PersistenceError> {
    let read = db.begin_read().map_err(error::redb)?;
    let workflows = read.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
    let key = snapshot.workflow.as_str();
    let stored = workflows
        .get(key)
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("converted workflow missing"))?;
    if stored.value() != bytes {
        return Err(error::corruption("converted workflow changed after commit"));
    }
    super::validate_snapshot_row(&read, key, stored.value())?;
    if &super::read_inputs(&read, snapshot)? != inputs {
        return Err(error::corruption(
            "converted inputs differ from the observed values",
        ));
    }
    let mut hasher = blake3::Hasher::new();
    let mut after = None;
    loop {
        let page = rows::page(
            &read,
            &snapshot.workflow,
            snapshot.generation,
            after.as_ref(),
            100,
        )?;
        for (id, value) in page.items {
            digest_row(&mut hasher, &id, &value)?;
        }
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    if hasher.finalize() != expected {
        return Err(error::corruption(
            "converted task rows differ from the approved projection",
        ));
    }
    Ok(())
}
