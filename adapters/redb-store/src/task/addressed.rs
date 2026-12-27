//! Split addressed task rows on the exclusive copy. Physical 25 needs runtime
//! to identify planners to hold and move the observed inputs out of metadata.
//! Physical 26 already records input history from cutover. Physical 27 also
//! separates immutable facts. Preserve those rows at their existing addresses.
//! The index pass holds planners through physical 43 after checking the stopped source.
#![deny(clippy::arithmetic_side_effects)]

use super::conversion::progress::{Phase, Progress};
use super::{
    Accounting, add, capacity, conversion, headers, import_inputs, management, replace, rows,
};
use crate::store::schema::ConversionSource;
use crate::{
    RedbStoreConfig, error,
    fault::FaultPoint,
    json,
    schema::{
        TASK_ACCOUNTING, TASK_HEADERS, TASK_PROOFS, TASK_RECEIPTS, TASK_ROWS, TASK_WORKFLOWS,
    },
};
use milkdrift_blueprint::TaskId;
use milkdrift_persistence::{PersistenceError, WorkflowImport, WorkflowLoad, WorkflowSnapshot};
use redb::{Database, ReadTransaction, ReadableTable, ReadableTableMetadata};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod tests;
mod with_inputs;

type Project<'a> = dyn FnMut(WorkflowSnapshot, BTreeMap<TaskId, Value>) -> Result<WorkflowImport, PersistenceError>
    + 'a;

enum Layout<'a> {
    EmbeddedInputs(&'a mut Project<'a>),
    InputHistory,
}

pub(crate) fn convert(
    db: &Database,
    source: ReadTransaction,
    config: &RedbStoreConfig,
    mut project: impl FnMut(
        WorkflowSnapshot,
        BTreeMap<TaskId, Value>,
    ) -> Result<WorkflowImport, PersistenceError>,
) -> Result<conversion::Projected, PersistenceError> {
    convert_rows(db, source, config, Layout::EmbeddedInputs(&mut project))
}

pub(crate) fn convert_with_inputs(
    db: &Database,
    source: ReadTransaction,
    config: &RedbStoreConfig,
) -> Result<conversion::Projected, PersistenceError> {
    convert_rows(db, source, config, Layout::InputHistory)
}

pub(crate) fn with_facts(
    source: ReadTransaction,
    format: ConversionSource,
) -> Result<conversion::Projected, PersistenceError> {
    let totals = check_accounts(&source, format, false)?;
    let mut steered = false;
    let records = source.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
    for row in records.iter().map_err(error::redb)? {
        let (key, value) = row.map_err(error::redb)?;
        let mut snapshot: WorkflowSnapshot = json::decode(value.value(), "task workflow")?;
        steered |= snapshot.document.get("steering").is_some();
        if format >= ConversionSource::WithOpenProofs {
            snapshot = super::proofs::expand(&source, &snapshot)?;
        }
        super::validate_snapshot(&source, key.value(), snapshot)?;
    }
    Ok(conversion::Projected {
        steered,
        source,
        workflows: records.len().map_err(error::redb)?,
        receipts: totals.receipt_entries,
        totals,
    })
}

fn convert_rows(
    db: &Database,
    source: ReadTransaction,
    config: &RedbStoreConfig,
    mut layout: Layout<'_>,
) -> Result<conversion::Projected, PersistenceError> {
    let format = match layout {
        Layout::InputHistory => ConversionSource::WithInputs,
        Layout::EmbeddedInputs(_) => ConversionSource::AddressedTasks,
    };
    let mut totals = check_accounts(&source, format, false)?;
    let records = source.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
    let mut progress = Progress::load(db, Phase::Projection)?;
    for row in records.iter().map_err(error::redb)? {
        let (key, original) = row.map_err(error::redb)?;
        if progress.restore(db, key.value(), &mut totals, &mut 0)? {
            continue;
        }
        conversion::check_committed(db, key.value(), original.value())?;
        let old: WorkflowSnapshot = json::decode(original.value(), "task workflow")?;
        let tasks = read_tasks(&source, &old)?;
        let prior = source.open_table(TASK_ROWS).map_err(error::redb)?;
        let staged = db
            .begin_read()
            .map_err(error::redb)?
            .open_table(TASK_ROWS)
            .map_err(error::redb)?;
        let prefix = rows::prefix(&old.workflow);
        for id in tasks.keys() {
            let address = format!("{prefix}{id}");
            if staged
                .get(address.as_str())
                .map_err(error::redb)?
                .as_ref()
                .map(redb::AccessGuard::value)
                != prior
                    .get(address.as_str())
                    .map_err(error::redb)?
                    .as_ref()
                    .map(redb::AccessGuard::value)
            {
                return Err(error::corruption(
                    "untouched task evidence differs from the original generation",
                ));
            }
        }
        let (mut next, task_rows, inputs) = match &mut layout {
            Layout::EmbeddedInputs(project) => {
                let projected = project(old.clone(), tasks)?;
                check_projection(&source, &old, &projected)?;
                (projected.snapshot, projected.task_rows, projected.inputs)
            }
            Layout::InputHistory => {
                // Physical 26 has no work index to compare. Upgrade the
                // header here so the split checkpoint covers the new account.
                let mut next = old.clone();
                conversion::adopt_account(&mut next.document, 6)?;
                (next, tasks, super::read_inputs(&source, &old)?)
            }
        };
        let expected = conversion::task_digest(&task_rows)?;
        let write = db.begin_write().map_err(error::redb)?;
        rows::convert(&write, &old, &mut next, task_rows)?;
        totals.history_bytes = replace(totals.history_bytes, old.task_bytes, next.task_bytes)?;
        if matches!(layout, Layout::EmbeddedInputs(_)) {
            let input_bytes = import_inputs(&write, &mut next, &inputs)?;
            totals.input_count = add(totals.input_count, inputs.len() as u64)?;
            totals.history_bytes = add(totals.history_bytes, input_bytes)?;
        }
        totals.history_bytes = headers::replace(&write, Some(&old), &next, totals.history_bytes)?;
        let bytes = json::encode(&next, "task workflow")?;
        totals.history_bytes = replace(
            totals.history_bytes,
            original.value().len() as u64,
            bytes.len() as u64,
        )?;
        super::require_capacity(
            &write,
            &totals,
            management::Account::initial(config.workflow_limits),
        )?;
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
            0,
            conversion::progress::Source::Projection((expected, &inputs)),
        )?;
        config
            .faults
            .check(FaultPoint::BeforeTaskProjectionCommit)?;
        write.commit().map_err(error::redb)?;
        config.faults.check(FaultPoint::AfterTaskProjectionCommit)?;

        conversion::verify(db, &next, &bytes, expected, &inputs)?;
    }
    progress.finish()?;
    Ok(conversion::Projected {
        steered: false,
        source,
        workflows: records.len().map_err(error::redb)?,
        receipts: totals.receipt_entries,
        totals,
    })
}

fn read_tasks(
    source: &ReadTransaction,
    old: &WorkflowSnapshot,
) -> Result<BTreeMap<TaskId, Value>, PersistenceError> {
    // Check the previous writer's bounds and encoded row sizes before
    // retaining the task map for one workflow.
    rows::require_size(old)?;
    rows::check_legacy(source, old)?;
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
        let page = rows::legacy_page(source, &old.workflow, old.generation, after.as_ref(), 200)?;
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
    let mut expected = old.clone();
    // The new index is checked against the converted task rows before format commit.
    expected
        .work_index
        .clone_from(&projected.snapshot.work_index);
    expected.activity.assess = false;
    conversion::adopt_account(&mut expected.document, 5)?;
    let observed = expected
        .document
        .as_object_mut()
        .and_then(|fields| fields.remove("inputs"));
    if observed != Some(serde_json::to_value(&projected.inputs)?) || expected != projected.snapshot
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

pub(crate) fn check_current(
    db: &Database,
    config: &RedbStoreConfig,
    format: ConversionSource,
) -> Result<(), PersistenceError> {
    let read = db.begin_read().map_err(error::redb)?;
    if format < ConversionSource::WithExpiryQueue {
        super::collection::check_adopted(&read)?;
    } else if format < ConversionSource::WithDefinitionDirections {
        super::expiry_queue::check_adoption(&read, format >= ConversionSource::WithSteering)?;
    }
    for table in crate::schema::offline_additions(format as u64) {
        if !read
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
    let totals = check_accounts(&read, format, true)?;
    if format < ConversionSource::WithWorkerAttachments {
        rows::require_unattached(&read)?;
    }
    totals
        .verified_load(
            &read
                .open_table(crate::schema::METADATA)
                .map_err(error::redb)?,
        )?
        .require_room(WorkflowLoad::default(), config.active_limits)?;
    if totals.pending_artifact_bytes != crate::artifact::pending_bytes(&read)? {
        return Err(error::corruption(
            "pending artifact bytes differ from writable publications",
        ));
    }
    let account = management::read(&read, config.workflow_limits)?.with_retention(
        &read
            .open_table(crate::schema::TASK_RETENTION)
            .map_err(error::redb)?,
    )?;
    if format < ConversionSource::WithStorageApprovals && account.generation != 1 {
        return Err(error::corruption(
            "conversion cannot issue a storage approval",
        ));
    }
    let write = db.begin_write().map_err(error::redb)?;
    super::require_capacity(&write, &totals, account)?;
    write.abort().map_err(error::redb)
}

fn check_accounts(
    read: &ReadTransaction,
    format: ConversionSource,
    converted: bool,
) -> Result<Accounting, PersistenceError> {
    let source = (!converted).then_some(format);
    let accounts = read.open_table(TASK_ACCOUNTING).map_err(error::redb)?;
    let global = accounts
        .get("global")
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("missing task accounting"))?;
    let totals: Accounting = json::decode(global.value(), "task accounting")?;
    let workflows = read.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
    let has_inputs = source != Some(ConversionSource::AddressedTasks);
    let compact = source.is_none_or(|format| format >= ConversionSource::WithOpenProofs);
    let references = compact || source == Some(ConversionSource::WithReferences);
    let decisions = references || source == Some(ConversionSource::WithDecisions);
    let releases = decisions || source == Some(ConversionSource::WithSettlements);
    let indexed = releases || source == Some(ConversionSource::WithWorkIndex);
    let active_load = source.is_none_or(|format| format >= ConversionSource::WithActiveLoad);
    let closed = source.is_none_or(|format| format >= ConversionSource::WithClosedLineages);
    let retention = source.is_none_or(|format| format >= ConversionSource::WithRetention);
    let queue = source.is_none_or(|format| format >= ConversionSource::WithExpiryQueue);
    if decisions {
        super::decisions::check_owners(read)?;
    }
    if references {
        for definition in [
            crate::schema::TASK_REFERENCES,
            crate::schema::TASK_INPUT_PINS,
        ]
        .into_iter()
        .chain(closed.then_some(crate::schema::TASK_CLOSED_LINEAGES))
        .chain(retention.then_some(crate::schema::TASK_EXPIRED))
        {
            for item in read
                .open_table(definition)
                .map_err(error::redb)?
                .iter()
                .map_err(error::redb)?
            {
                let (key, _) = item.map_err(error::redb)?;
                super::decisions::check_owner(read, key.value())?;
            }
        }
    }
    if queue {
        let queue = read
            .open_table(crate::schema::TASK_EXPIRY_QUEUE)
            .map_err(error::redb)?;
        for item in queue.iter().map_err(error::redb)? {
            let (key, _) = item.map_err(error::redb)?;
            super::expiry_queue::check_owner(read, key.value())?;
        }
    }
    let (input_count, mut history) = if has_inputs {
        with_inputs::inventory(read)?
    } else {
        (0, 0)
    };
    let mut reserved = 0;
    let mut stops = 0;
    let mut active_starts = 0;
    let mut peer_wakes = 0;
    let mut active = active_load.then(WorkflowLoad::default);
    let mut tasks = 0;
    let mut proofs = 0;
    let mut outputs = 0;
    let usage = read
        .open_table(crate::schema::TASK_OUTPUT_USAGE)
        .map_err(error::redb)?;
    let header = read.open_table(TASK_HEADERS).map_err(error::redb)?;
    for row in workflows.iter().map_err(error::redb)? {
        let (key, value) = row.map_err(error::redb)?;
        let saved: WorkflowSnapshot = json::decode(value.value(), "task workflow")?;
        if !converted
            && (saved.document.get("operations").is_some()
                || saved.document.get("detached_reviews").is_some()
                || saved.document.pointer("/steering/inherited").is_some())
        {
            return Err(error::corruption("unexpected historical review projection"));
        }
        if (ConversionSource::WithAssessments..ConversionSource::WithDefinitionDirections)
            .contains(&format)
        {
            super::decisions::check_earlier_operations(&saved)?;
        }
        if format < ConversionSource::WithAssessments {
            conversion::require_unenrolled(&saved.document, saved.work_index.as_ref())?;
            if converted {
                conversion::require_parked(&saved)?;
            }
        }
        if source.is_some_and(|format| format < ConversionSource::WithSteering) {
            conversion::require_manual(&saved.document)?;
        }
        if saved
            .activity
            .wakes
            .is_some_and(|times| times.peer.is_some())
        {
            if source.is_some_and(|format| format < ConversionSource::WithPeerRequests) {
                return Err(error::corruption("unexpected historical peer wake"));
            }
            peer_wakes = add(peer_wakes, 1)?;
        }
        headers::check(&header, key.value(), Some(&saved))?;
        if retention {
            history = add(history, super::retention::check(read, &saved)?)?;
        } else if saved.activity.expired_tasks != 0 {
            return Err(error::corruption("unexpected expiry at conversion"));
        }
        if queue {
            history = add(history, super::expiry_queue::check(read, &saved)?)?;
        }
        if !active_load && saved.load.is_some() {
            return Err(error::corruption(
                "unexpected historical active workflow load",
            ));
        }
        if source.is_none_or(|format| format >= ConversionSource::WithWakes) {
            history = add(history, super::wakes::check(read, &saved)?)?;
            active_starts = add(active_starts, u64::from(saved.activity.active_starts))?;
        }
        if source.is_none_or(|format| format >= ConversionSource::WithRenewals) {
            conversion::check_account(&saved.document)?;
        }
        if saved.workflow.as_str() != key.value()
            || saved.generation == 0
            || !has_inputs && !saved.input_heads.is_empty()
            || !indexed && saved.work_index.is_some()
        {
            return Err(error::corruption(
                "unexpected addressed workflow identity, input history or work index",
            ));
        }
        if indexed {
            super::require_work_index(&saved)?;
        }
        if releases {
            history = add(history, super::settlements::check(read, &saved)?)?;
        }
        if decisions {
            history = add(history, super::decisions::check(read, &saved)?)?;
        }
        if references {
            history = add(history, super::references::check(read, &saved)?)?;
            history = add(history, super::inputs::pins::check(read, &saved.workflow)?)?;
            reserved = add(reserved, rows::reserve::inventory(read, &saved)?)?;
        }
        if closed {
            history = add(history, super::references::lineages::check(read, &saved)?)?;
        }
        outputs = add(outputs, capacity::remaining_output_in(&usage, &saved)?)?;
        history = add(history, add(value.value().len() as u64, saved.task_bytes)?)?;
        if source.is_none_or(|format| format >= ConversionSource::WithFanout) {
            reserved = add(reserved, rows::reserve::counters(read, &saved)?)?;
        }
        if let Some(total) = &mut active {
            let charge = super::active::stored(read, &saved)?;
            *total = total
                .checked_add(charge)
                .ok_or_else(|| error::corruption("active workflow inventory overflow"))?;
        }
        reserved = add(reserved, saved.reserved_bytes)?;
        stops = add(stops, u64::from(saved.reserved_receipts))?;
        tasks = add(tasks, u64::from(saved.activity.task_count))?;
        // A managed invocation and its entry share one proof. Per-workflow
        // checks verify their contents but cannot see a proof with no owner.
        let inventory;
        let saved = if compact {
            inventory = super::proofs::expand(read, &saved)?;
            &inventory
        } else {
            &saved
        };
        let mut invocations: BTreeSet<_> = saved.entered_invocations.iter().collect();
        invocations.extend(saved.managed_executions.iter().map(|item| &item.invocation));
        proofs = add(proofs, invocations.len() as u64)?;
    }
    if outputs != totals.artifact_reserved_bytes {
        return Err(error::corruption(
            "addressed output reservation differs from retained usage",
        ));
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
    if totals.peer_wakes != peer_wakes
        || totals.active != active
        || totals.active_starts != active_starts
        || totals.input_count != input_count
        || totals.history_bytes != history
        || totals.reserved_bytes != reserved
        || totals.reserved_receipts != stops
        || read
            .open_table(TASK_PROOFS)
            .map_err(error::redb)?
            .len()
            .map_err(error::redb)?
            != proofs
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
    let mut receipt_bytes = 0;
    for row in receipts.iter().map_err(error::redb)? {
        let (key, bytes) = row.map_err(error::redb)?;
        let receipt = super::checked_receipt(&header, key.value(), bytes.value())?;
        let owner = super::actions::check_receipt(read, key.value(), &receipt)?;
        receipt_bytes = add(receipt_bytes, owner)?;
        receipt_bytes = add(receipt_bytes, bytes.value().len() as u64)?;
    }
    let owners = read
        .open_table(crate::schema::TASK_ACTION_OWNERS)
        .map_err(error::redb)?;
    for item in owners.iter().map_err(error::redb)? {
        let (key, value) = item.map_err(error::redb)?;
        super::actions::check_owner(read, key.value(), value.value())?;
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
