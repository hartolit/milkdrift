//! Offline only. Keep the original read transaction as a reference while
//! installing one workflow at a time on the exclusively held disposable copy.
//! Old format markers remain until every row and receipt has been checked.
mod planners;
pub(super) mod progress;
pub(crate) use planners::verify_preserved;
#[cfg(test)]
pub(super) mod tests;
use progress::{Phase, Progress};

pub(crate) fn has_progress(read: &redb::ReadTransaction) -> Result<bool, PersistenceError> {
    progress::has_progress(read)
}

use super::{
    Accounting, TaskRead, add, capacity, headers, legacy, management, proofs, replace, rows,
};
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
use milkdrift_blueprint::{WorkflowAccount, WorkflowLimits};
use milkdrift_persistence::{
    LegacyWorkflowSnapshot, PersistenceError, WorkflowImport, WorkflowLoad, WorkflowReader,
    WorkflowSnapshot,
};
use milkdrift_workspace::{ArtifactOwner, RunId};
use redb::{Database, ReadableTable, ReadableTableMetadata};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeSet;

const ACCOUNT_DOCUMENT: u64 = 7;

pub(super) fn require_unenrolled(
    document: &Value,
    work_index: Option<&Value>,
) -> Result<(), PersistenceError> {
    if document.get("assessment").is_some()
        || document.get("feedback_basis").is_some()
        || work_index.is_some_and(|index| index.pointer("/0/assessment_due").is_some())
    {
        return Err(error::corruption("unexpected historical assessment"));
    }
    Ok(())
}

// A paused workflow may have no assessment wake even while its index
// still contains eligible replies. Reopening the copy must not restore
// that eligibility when a later command releases the pause.
pub(super) fn require_parked(snapshot: &WorkflowSnapshot) -> Result<(), PersistenceError> {
    if snapshot.activity.assess
        || snapshot
            .work_index
            .as_ref()
            .and_then(|index| index.pointer("/0/pending"))
            .is_some_and(|pending| pending.as_array().is_none_or(|ids| !ids.is_empty()))
    {
        return Err(error::corruption(
            "historical proposal still eligible for automatic review",
        ));
    }
    Ok(())
}

// Through physical 41 receipts prove edits but the workflow didn't record
// steering or maintain a list of recent direct acceptances.
pub(super) fn require_manual(document: &Value) -> Result<(), PersistenceError> {
    require_unenrolled(document, None)?;
    if document.get("steering").is_some() || document.get("recent_acceptances").is_some() {
        return Err(error::corruption(
            "unexpected steering or recent acceptances in a historical workflow",
        ));
    }
    Ok(())
}

// Only the saved limits establish the initial tranche. Defaulting a missing
// field here could grant work the stopped owner had never accepted.
fn initial_account(document: &Value) -> Result<Value, PersistenceError> {
    let invalid = || error::corruption("missing or invalid workflow limits at conversion");
    let value = document
        .get("limits")
        .filter(|value| value.is_object())
        .ok_or_else(invalid)?;
    let limits = WorkflowLimits::deserialize(value).map_err(|_| invalid())?;
    let account = WorkflowAccount::initial(&limits).map_err(|_| invalid())?;
    Ok(serde_json::to_value(account)?)
}

pub(super) fn adopt_account(document: &mut Value, version: u64) -> Result<(), PersistenceError> {
    require_manual(document)?;
    if document.get("schema_version").and_then(Value::as_u64) != Some(version)
        || document.get("account").is_some()
        || document.get("authority_generation").is_some()
    {
        return Err(error::corruption(
            "unexpected historical workflow version or account",
        ));
    }
    let account = initial_account(document)?;
    let fields = document
        .as_object_mut()
        .ok_or_else(|| error::corruption("missing workflow metadata"))?;
    fields.insert("account".into(), account);
    fields.insert("schema_version".into(), ACCOUNT_DOCUMENT.into());
    Ok(())
}

// The accepted account can differ from today's policy after a reduction or
// a renewal. The decision chain binds it to the original approved changes.
pub(super) fn check_account(document: &Value) -> Result<(), PersistenceError> {
    let invalid = || error::corruption("missing or invalid accepted workflow account");
    if !matches!(
        document.get("schema_version").and_then(Value::as_u64),
        Some(ACCOUNT_DOCUMENT | 8)
    ) {
        return Err(invalid());
    }
    let limits = WorkflowLimits::deserialize(document.get("limits").ok_or_else(invalid)?)
        .map_err(|_| invalid())?;
    let account = WorkflowAccount::deserialize(document.get("account").ok_or_else(invalid)?)
        .map_err(|_| invalid())?;
    account.check(&limits).map_err(|_| invalid())
}

pub(super) fn check_initial_account(document: &Value) -> Result<(), PersistenceError> {
    require_manual(document)?;
    if document.get("schema_version").and_then(Value::as_u64) != Some(ACCOUNT_DOCUMENT)
        || document.get("account") != Some(&initial_account(document)?)
    {
        return Err(error::corruption(
            "converted account differs from the accepted limits",
        ));
    }
    Ok(())
}

// Keep the original receipt inventory pinned while indexing the converted task rows.
pub(crate) struct Projected {
    pub(super) source: redb::ReadTransaction,
    pub(super) steered: bool,
    pub(super) totals: Accounting,
    pub(super) workflows: u64,
    pub(super) receipts: u64,
}

pub(crate) fn convert(
    db: &Database,
    source: redb::ReadTransaction,
    config: &RedbStoreConfig,
    mut project: impl FnMut(LegacyWorkflowSnapshot) -> Result<WorkflowImport, PersistenceError>,
) -> Result<Projected, PersistenceError> {
    let mut progress = Progress::load(db, Phase::Projection)?;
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
        if progress.restore(db, key.value(), &mut totals, &mut original_output)? {
            continue;
        }
        check_committed(db, key.value(), value.value())?;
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
        totals.history_bytes = proofs::import(&write, &snapshot, totals.history_bytes)?;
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
        progress.record(
            &write,
            key.value(),
            &bytes,
            &totals,
            original_output,
            progress::Source::Projection((expected, &inputs)),
        )?;
        config
            .faults
            .check(FaultPoint::BeforeTaskProjectionCommit)?;
        write.commit().map_err(error::redb)?;
        config.faults.check(FaultPoint::AfterTaskProjectionCommit)?;
        verify(db, &snapshot, &bytes, expected, &inputs)?;
    }
    progress.finish()?;
    if expected_output != original_output {
        return Err(error::corruption(
            "historical output reservations disagree with retained usage",
        ));
    }
    Ok(Projected {
        steered: false,
        source,
        totals,
        workflows,
        receipts,
    })
}

fn checked_projection(
    mut old: LegacyWorkflowSnapshot,
    project: impl FnOnce(LegacyWorkflowSnapshot) -> Result<WorkflowImport, PersistenceError>,
) -> Result<WorkflowImport, PersistenceError> {
    // Keep the accepted envelope for comparison without cloning the embedded
    // task history. Runtime owns the document upgrade and recalculates capacity.
    let document = old.document.take();
    require_manual(&document)?;
    if document.get("account").is_some() {
        return Err(error::corruption("unexpected historical workflow account"));
    }
    let limits = document.get("limits").cloned();
    let observed_inputs = document
        .get("inputs")
        .cloned()
        .ok_or_else(|| error::corruption("missing legacy input map"))?;
    let tasks = document
        .get("tasks")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| error::corruption("missing legacy task map"))?;
    for task in tasks.values() {
        rows::require_historical_start(task)?;
    }
    let task_ids: BTreeSet<_> = tasks.keys().cloned().collect();
    let projected = project(LegacyWorkflowSnapshot {
        document,
        ..old.clone()
    })?;
    let next = &projected.snapshot;
    require_unenrolled(&next.document, next.work_index.as_ref())?;
    if next.workflow != old.workflow
        || next.document.get("limits") != limits.as_ref()
        || next.generation != old.generation
        || next.title != old.title
        || next.description != old.description
        || next.owner_actor != old.owner_actor
        || next.updated_at != old.updated_at
        || next.entered_invocations != old.entered_invocations
        || next.managed_executions != old.managed_executions
        || next.reserved_receipts != old.reserved_receipts
        || next.activity.assess
        || next.activity.expired_tasks != 0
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
    check_initial_account(&next.document)?;
    Ok(projected)
}

pub(crate) fn finish(
    db: &Database,
    config: &RedbStoreConfig,
    mut projected: Projected,
    index: impl FnMut(
        &dyn WorkflowReader,
        WorkflowSnapshot,
        u32,
    ) -> Result<milkdrift_persistence::WorkflowIndexUpgrade, PersistenceError>,
    bind: impl FnOnce(blake3::Hash) -> Result<(), PersistenceError>,
) -> Result<(u64, u64), PersistenceError> {
    let version = projected
        .source
        .open_table(METADATA)
        .map_err(error::redb)?
        .get(SCHEMA_VERSION_KEY)
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("missing conversion version"))?
        .value();
    // Through physical 43 planners need individual review. Later copies
    // need a projection only when a direction can carry earlier work.
    if version >= 44 && !projected.steered {
        publish(
            db,
            config,
            db.begin_write().map_err(error::redb)?,
            version,
            bind,
        )?;
        return Ok((projected.workflows, projected.receipts));
    }
    // Reconstruct the account from the stopped owner on every retry. A
    // changed configuration applies only until the first durable approval.
    let has_approvals = version >= 39;
    let mut account = if has_approvals {
        management::read(&projected.source, config.workflow_limits)?
    } else {
        management::Account::initial(config.workflow_limits)
    };
    if version >= 41 {
        account = account.with_retention(
            &projected
                .source
                .open_table(schema::TASK_RETENTION)
                .map_err(error::redb)?,
        )?;
    }
    index_workflows(db, config, &mut projected, version, account, index)?;
    let Projected {
        source,
        totals,
        workflows,
        receipts,
        ..
    } = projected;
    // On resume every workflow may already have a durable checkpoint.
    // Recheck the combined load under today's limits before publication.
    totals
        .active_load()?
        .require_room(WorkflowLoad::default(), config.active_limits)?;
    let write = db.begin_write().map_err(error::redb)?;
    // Empty stores also need the destination tables.
    if workflows == 0 && version < 41 {
        super::expiry_queue::initialize(&write)?;
    }
    for table in [
        TASK_ROWS,
        TASK_PROOFS,
        schema::TASK_FACTS,
        schema::TASK_DECISIONS,
        schema::TASK_ADMISSIONS,
        schema::TASK_REFERENCES,
        schema::TASK_INPUT_PINS,
        schema::TASK_WAKES,
        schema::TASK_CLOSED_LINEAGES,
        schema::TASK_EXPIRED,
    ] {
        drop(write.open_table(table).map_err(error::redb)?);
    }
    if write
        .open_table(schema::TASK_SETTLEMENTS)
        .map_err(error::redb)?
        .len()
        .map_err(error::redb)?
        != workflows
    {
        return Err(error::corruption("converted settlement inventory differs"));
    }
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
    if check_copied_rows(&source, &write, TASK_RECEIPTS)? != receipts {
        return Err(error::corruption("converted receipt count differs"));
    }
    if has_approvals {
        check_copied_rows(&source, &write, schema::TASK_STORAGE_APPROVALS)?;
    } else {
        management::initialize(&write)?;
    }
    if version >= 41 {
        check_copied_rows(&source, &write, schema::TASK_RETENTION)?;
        check_copied_rows(&source, &write, schema::TASK_EXPIRY_QUEUE)?;
    } else if version == 40 {
        super::collection::adopt(&write, &source)?;
    } else {
        // Earlier copies may have gained decisions during projection.
        // Their first policy must record the final admission count.
        super::collection::initialize(&write, false)?;
    }
    super::require_capacity(&write, &totals, account)?;
    let bytes = json::encode(&totals, "task accounting")?;
    if version >= 41 {
        check_copied_rows(&source, &write, TASK_ACCOUNTING)?;
        planners::check_balances(&source, &totals)?;
    } else {
        totals.write_load_check(&write)?;
    }
    write
        .open_table(TASK_ACCOUNTING)
        .map_err(error::redb)?
        .insert("global", bytes.as_slice())
        .map_err(error::redb)?;
    Progress::clear(&write)?;
    publish(db, config, write, version, bind)?;
    Ok((workflows, receipts))
}

// The final format commit also serves a copy whose task records already
// have their current layout. Seed a single sweep of older settlements
// without editing the order of work or the retention policy.
fn publish(
    db: &Database,
    config: &RedbStoreConfig,
    write: redb::WriteTransaction,
    version: u64,
    bind: impl FnOnce(blake3::Hash) -> Result<(), PersistenceError>,
) -> Result<(), PersistenceError> {
    for table in schema::offline_additions(version) {
        if !write
            .open_table(table)
            .map_err(error::redb)?
            .is_empty()
            .map_err(error::redb)?
        {
            return Err(error::corruption(
                "conversion cannot create project or method records",
            ));
        }
    }
    if (42..48).contains(&version) {
        super::expiry_queue::start_revisit(&write)?;
    }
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
    bind(digest_tables(|table, hash| {
        digest_table(&write.open_table(table).map_err(error::redb)?, hash)
    })?)?;
    config.faults.check(FaultPoint::BeforeTaskFormatCommit)?;
    write.commit().map_err(error::redb)?;
    config.faults.check(FaultPoint::AfterTaskFormatCommit)?;
    schema::validate_tables(&db.begin_read().map_err(error::redb)?)?;
    crate::store::schema::validate_schema(db)
}

// Check the exact receipt, approval and queue bytes before sealing a resumed
// copy. Reopening checks their links and charges independently.
fn check_copied_rows(
    source: &redb::ReadTransaction,
    write: &redb::WriteTransaction,
    definition: TaskTable,
) -> Result<u64, PersistenceError> {
    let before = source.open_table(definition).map_err(error::redb)?;
    let after = write.open_table(definition).map_err(error::redb)?;
    let count = before.len().map_err(error::redb)?;
    if after.len().map_err(error::redb)? != count {
        return Err(error::corruption("copied task table count differs"));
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
            return Err(error::corruption("copied task table bytes differ"));
        }
    }
    Ok(count)
}

// Runtime may have supplied an index while projecting inline tasks or inputs.
// Check it independently against the rows a worker will actually read. For
// later historical layouts the same operation builds the missing index.
fn index_workflows(
    db: &Database,
    config: &RedbStoreConfig,
    projected: &mut Projected,
    version: u64,
    account: management::Account,
    mut index: impl FnMut(
        &dyn WorkflowReader,
        WorkflowSnapshot,
        u32,
    ) -> Result<milkdrift_persistence::WorkflowIndexUpgrade, PersistenceError>,
) -> Result<(), PersistenceError> {
    let mut progress = Progress::load(db, Phase::Index)?;
    let totals = &mut projected.totals;
    totals.active = Some(WorkflowLoad::default());
    let source_workflows = projected
        .source
        .open_table(TASK_WORKFLOWS)
        .map_err(error::redb)?;
    let physical =
        u32::try_from(version).map_err(|_| error::corruption("source format exceeds u32"))?;
    let reader = TaskRead::new(db)?;
    let records = reader.0.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
    if records.len().map_err(error::redb)? != projected.workflows {
        return Err(error::corruption(
            "work index workflow count differs from source",
        ));
    }
    for (position, row) in records.iter().map_err(error::redb)?.enumerate() {
        let (key, original) = row.map_err(error::redb)?;
        if progress.restore(db, key.value(), totals, &mut 0)? {
            continue;
        }
        let accepted = source_workflows
            .get(key.value())
            .map_err(error::redb)?
            .ok_or_else(|| error::corruption("workflow not present in the source generation"))?;
        if version >= 27 && original.value() != accepted.value() {
            return Err(error::corruption(
                "untouched workflow changed before indexing",
            ));
        }
        let prior: WorkflowSnapshot = json::decode(original.value(), "task workflow")?;
        if version < 44 {
            require_unenrolled(&prior.document, prior.work_index.as_ref())?;
        }
        if version >= 27 {
            progress::require_untouched_rows(&projected.source, &reader.0, key.value())?;
        }
        // Through physical 33 all admissions shared a single lifetime
        // limit. Reject an oversized source before expanding any proofs.
        if version < 35 && prior.activity.wakes.is_some() {
            return Err(error::corruption(
                "unexpected scheduling hints in historical workflow",
            ));
        }
        if version < 34 && prior.activity.task_count > 4096 {
            return Err(error::corruption("historical task count exceeds 4096"));
        }
        // Physical 40's runtime reader uses the open proof list. The
        // source inventory already verified the full list, including
        // entries whose detail is now a compact settlement.
        let mut snapshot = if (32..40).contains(&version) {
            proofs::expand(&reader.0, &prior)?
        } else {
            prior.clone()
        };
        // Physical 33 already indexed every closed corrective lineage.
        // Give runtime the current layout for this comparison. Earlier
        // indexes must match their own projection before we rebuild them.
        if version == 33 {
            adopt_account(&mut snapshot.document, 6)?;
        }
        let upgrade = index(&reader, snapshot.clone(), physical)?;
        if version >= 28 && snapshot.work_index.is_none() || upgrade.previous != snapshot.work_index
        {
            return Err(error::corruption(if version < 27 {
                "projected work index differs from staged rows"
            } else {
                "historical work index differs from staged rows"
            }));
        }
        if matches!(version, 27..=32) {
            adopt_account(&mut snapshot.document, 6)?;
        }
        snapshot.work_index = upgrade.work_index;
        snapshot.load = Some(upgrade.load);
        if version < 44 {
            require_unenrolled(&snapshot.document, snapshot.work_index.as_ref())?;
        }
        super::require_work_index(&snapshot)?;
        totals.reserved_bytes = replace(
            totals.reserved_bytes,
            snapshot.reserved_bytes,
            upgrade.reserved_bytes,
        )?;
        totals.reserved_receipts = replace(
            totals.reserved_receipts,
            u64::from(snapshot.reserved_receipts),
            u64::from(upgrade.reserved_receipts),
        )?;
        snapshot.reserved_bytes = upgrade.reserved_bytes;
        snapshot.reserved_receipts = upgrade.reserved_receipts;
        if version >= 37 && prior.load != Some(upgrade.load) {
            return Err(error::corruption(
                "historical active workflow load differs from staged tasks",
            ));
        }
        let write = db.begin_write().map_err(error::redb)?;
        if !upgrade.hold_planners.is_empty() {
            if !(26..44).contains(&version) {
                return Err(error::corruption("unexpected planner hold at adoption"));
            }
            snapshot.activity.assess = false;
        }
        if version < 44 {
            require_parked(&snapshot)?;
        }
        let permissions = planners::adopt_review(&mut snapshot, upgrade.operations.as_ref())?;
        rows::adopt(
            &reader.0,
            &write,
            &mut snapshot,
            &upgrade.hold_planners,
            &permissions,
        )?;
        totals.history_bytes =
            replace(totals.history_bytes, prior.task_bytes, snapshot.task_bytes)?;
        if prior.document != snapshot.document && version >= 42 {
            super::decisions::adopt(&write, &prior, &snapshot)?;
        }
        if version >= 38 {
            // These rows already contributed to the source balance. Check
            // their assignments without replacing them or charging them twice.
            super::references::lineages::compare(&reader.0, &snapshot, &upgrade.closed_lineages)?;
        } else {
            totals.history_bytes = super::references::lineages::apply(
                &write,
                None,
                &snapshot,
                upgrade
                    .closed_lineages
                    .into_iter()
                    .map(|(root, spent)| (root, Some(spent))),
            )?
            .charge(totals.history_bytes)?;
        }
        if (27..41).contains(&version) || prior.activity.assess != snapshot.activity.assess {
            totals.history_bytes =
                headers::replace(&write, Some(&prior), &snapshot, totals.history_bytes)?;
        }
        let decisions = if version < 30 {
            super::decisions::backfill(&write, &mut snapshot)?
        } else {
            0
        };
        if version < 40 {
            super::proofs::compact(&mut snapshot)?;
        }
        rows::require_size(&snapshot)?;
        let bytes = json::encode(&snapshot, "task workflow")?;
        if version >= 38 && bytes != original.value() {
            planners::check_snapshot(&prior, &snapshot, &upgrade.hold_planners)?;
        }
        totals.history_bytes = replace(
            totals.history_bytes,
            original.value().len() as u64,
            bytes.len() as u64,
        )?;
        totals.history_bytes = add(totals.history_bytes, decisions)?;
        if version < 31 {
            totals.history_bytes = add(
                totals.history_bytes,
                super::references::backfill(&write, &reader.0, &snapshot)?,
            )?;
            totals.history_bytes = add(
                totals.history_bytes,
                super::inputs::pins::backfill(&write, &reader.0, &snapshot.workflow)?,
            )?;
            totals.reserved_bytes = add(
                totals.reserved_bytes,
                rows::reserve::inventory(&reader.0, &snapshot)?,
            )?;
        }
        if version < 29 {
            // Earlier owners never acknowledged executor releases. A newer
            // source must keep its exact set, including prior acknowledgments.
            totals.history_bytes = add(
                totals.history_bytes,
                super::settlements::backfill(&write, &reader.0, &snapshot)?,
            )?;
        }
        // Physical 36 already charged task counters and the unused digits
        // in workflow metadata. Only the workflow projection changes here.
        totals.reserved_bytes = if version >= 36 {
            replace(
                totals.reserved_bytes,
                rows::reserve::workflow_counters(&prior)?,
                rows::reserve::workflow_counters(&snapshot)?,
            )?
        } else {
            add(
                totals.reserved_bytes,
                rows::reserve::counters(&reader.0, &snapshot)?,
            )?
        };
        let pending = super::wakes::pending(
            &write
                .open_table(schema::TASK_SETTLEMENTS)
                .map_err(error::redb)?,
            &snapshot,
        )?;
        totals.replace_load(
            WorkflowLoad::default(),
            super::active::contribution(&snapshot, u64::from(pending))?,
            config.active_limits,
        )?;
        if version < 35 {
            super::wakes::backfill(&write, &snapshot, totals)?;
        } else {
            // An acknowledged release or a delayed retry is part of the
            // source. Never replace its time with an immediate wake.
            super::wakes::check(&reader.0, &prior)?;
            if prior.activity.assess != snapshot.activity.assess {
                super::wakes::park_assessment(&write, &prior)?;
            }
        }
        if version < 40 {
            totals.history_bytes = add(
                totals.history_bytes,
                super::retention::backfill(&write, &reader.0, &snapshot)?,
            )?;
        }
        if version < 41 {
            // The first checkpoint and queue must appear together. Without
            // a checkpoint a retry requires exact source table membership.
            if position == 0 {
                super::expiry_queue::initialize(&write)?;
            }
            totals.history_bytes = add(
                totals.history_bytes,
                super::expiry_queue::backfill(&write, &reader.0, &snapshot)?,
            )?;
        }
        if version < 41 || bytes != original.value() {
            write
                .open_table(TASK_WORKFLOWS)
                .map_err(error::redb)?
                .insert(key.value(), bytes.as_slice())
                .map_err(error::redb)?;
        }
        super::require_capacity(&write, totals, account)?;
        progress.record(
            &write,
            key.value(),
            &bytes,
            totals,
            0,
            progress::Source::Index(original.value()),
        )?;
        config.faults.check(FaultPoint::BeforeWorkIndexCommit)?;
        write.commit().map_err(error::redb)?;
        config.faults.check(FaultPoint::AfterWorkIndexCommit)?;
        check_committed(db, key.value(), &bytes)?;
    }
    progress.finish()
}

pub(super) fn check_committed(
    db: &Database,
    key: &str,
    bytes: &[u8],
) -> Result<(), PersistenceError> {
    let read = db.begin_read().map_err(error::redb)?;
    let workflows = read.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
    let stored = workflows
        .get(key)
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("converted workflow missing"))?;
    if stored.value() != bytes {
        return Err(error::corruption("converted workflow changed after commit"));
    }
    Ok(())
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
    let key = snapshot.workflow.as_str();
    check_committed(db, key, bytes)?;
    let read = db.begin_read().map_err(error::redb)?;
    super::validate_snapshot(&read, key, json::decode(bytes, "task workflow")?)?;
    if &super::read_inputs(&read, snapshot)? != inputs {
        return Err(error::corruption(
            "converted inputs differ from the observed values",
        ));
    }
    if stored_task_digest(&read, snapshot)? != expected {
        return Err(error::corruption(
            "converted task rows differ from the approved projection",
        ));
    }
    Ok(())
}

fn stored_task_digest(
    read: &redb::ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<blake3::Hash, PersistenceError> {
    let mut hasher = blake3::Hasher::new();
    let mut after = None;
    loop {
        let page = rows::page(
            read,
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
    Ok(hasher.finalize())
}

// A retry after the last commit has no temporary checkpoint tables. Bind
// their replacement to the actual durable bytes before publishing the version.
// The source comparison covers every table not changed by projection.
type TaskTable = redb::TableDefinition<'static, &'static str, &'static [u8]>;
fn digest_tables(
    mut visit: impl FnMut(TaskTable, &mut blake3::Hasher) -> Result<(), PersistenceError>,
) -> Result<blake3::Hash, PersistenceError> {
    use redb::TableHandle as _;
    let mut hash = blake3::Hasher::new();
    for table in [
        TASK_WORKFLOWS,
        TASK_ACCOUNTING,
        TASK_ROWS,
        TASK_HEADERS,
        TASK_PROOFS,
        TASK_INPUTS,
        schema::TASK_FACTS,
        schema::TASK_SETTLEMENTS,
        schema::TASK_WAKES,
        schema::TASK_CLOSED_LINEAGES,
        schema::TASK_STORAGE_APPROVALS,
        schema::TASK_EXPIRED,
        schema::TASK_RETENTION,
        schema::TASK_EXPIRY_QUEUE,
        schema::TASK_ADMISSIONS,
        schema::TASK_DECISIONS,
        schema::TASK_REFERENCES,
        schema::TASK_INPUT_PINS,
    ]
    .into_iter()
    .chain(schema::PROJECT_TABLES)
    .chain(schema::METHOD_TABLES)
    {
        hash.update(b"table");
        schema::frame(&mut hash, table.name().as_bytes());
        visit(table, &mut hash)?;
    }
    Ok(hash.finalize())
}

fn digest_table(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    hash: &mut blake3::Hasher,
) -> Result<(), PersistenceError> {
    for row in table.iter().map_err(error::redb)? {
        let (key, value) = row.map_err(error::redb)?;
        hash.update(b"row");
        schema::frame(hash, key.value().as_bytes());
        schema::frame(hash, value.value());
    }
    Ok(())
}

pub(crate) fn read_digest(read: &redb::ReadTransaction) -> Result<blake3::Hash, PersistenceError> {
    digest_tables(|table, hash| digest_table(&read.open_table(table).map_err(error::redb)?, hash))
}
