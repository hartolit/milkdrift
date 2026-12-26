//! Adopting older evidence without a collection queue requires an operator
//! review. Hold the writer across selection and publication so a reader
//! cannot add a reference in the gap between the last check and removal.
pub(crate) mod approvals;
pub(super) mod preview;

use super::{RedbStore, current_snapshot, expiry_queue, retention};
use crate::{
    error, json,
    schema::{TASK_ADMISSIONS, TASK_OUTPUT_USAGE, TASK_RETENTION, TASK_WORKFLOWS},
};
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_persistence::{
    PersistenceError, TimestampMillis, WorkflowCommit, WorkflowExpiryCandidate,
    WorkflowExpiryProjection, WorkflowSnapshot,
};
use redb::{ReadTransaction, ReadableTable, ReadableTableMetadata, WriteTransaction};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const POLICY: &str = "policy";
const FAMILY: &str = "workflow retention policy";
const INITIAL_SECONDS: u32 = 30 * 24 * 60 * 60;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Period {
    AwaitingReview,
    InitialThirtyDays,
    Seconds(u32),
}

// Neither append-only table has a row for a task with no pins. Protect
// negative lookups against a lost link without copying the link inventory.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    period: Period,
    admissions: u64,
    outputs: u64,
    #[serde(default, skip_serializing_if = "approvals::Ledger::initial")]
    ledger: approvals::Ledger,
}

impl Policy {
    fn seconds(&self) -> Option<u32> {
        match self.period {
            Period::AwaitingReview => None,
            Period::InitialThirtyDays => Some(INITIAL_SECONDS),
            Period::Seconds(seconds) => Some(seconds),
        }
    }

    fn set_seconds(&mut self, period: Option<u32>) {
        self.period = period.map_or(Period::AwaitingReview, Period::Seconds);
    }
}

pub(crate) fn initialize(write: &WriteTransaction, fresh: bool) -> Result<(), PersistenceError> {
    let policy = Policy {
        ledger: approvals::Ledger::default(),
        period: if fresh {
            Period::InitialThirtyDays
        } else {
            Period::AwaitingReview
        },
        admissions: write
            .open_table(TASK_ADMISSIONS)
            .map_err(error::redb)?
            .len()
            .map_err(error::redb)?,
        outputs: write
            .open_table(TASK_OUTPUT_USAGE)
            .map_err(error::redb)?
            .len()
            .map_err(error::redb)?,
    };
    let bytes = json::encode(&policy, FAMILY)?;
    let mut table = write.open_table(TASK_RETENTION).map_err(error::redb)?;
    if table
        .insert(POLICY, bytes.as_slice())
        .map_err(error::redb)?
        .is_some()
    {
        return Err(error::corruption("retention policy already initialized"));
    }
    Ok(())
}

fn policy(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
) -> Result<Policy, PersistenceError> {
    let row = table
        .get(POLICY)
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("retention policy missing"))?;
    let saved: Policy = json::decode(row.value(), FAMILY)?;
    if matches!(saved.period, Period::Seconds(_)) && saved.ledger.initial() {
        return Err(error::corruption("invalid retention policy"));
    }
    saved.ledger.check(table, saved.seconds())?;
    Ok(saved)
}

pub(super) fn charge(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
) -> Result<(u64, u64), PersistenceError> {
    Ok(policy(table)?.ledger.charge())
}

fn require_room(
    write: &WriteTransaction,
    configured: milkdrift_persistence::WorkflowStorageLimits,
) -> Result<(), PersistenceError> {
    let account = super::management::for_write(write, configured)?;
    super::management::require_successor(write, account)
}

pub(super) enum Pins {
    Admissions,
    Outputs,
}

pub(super) fn record_growth(
    write: &WriteTransaction,
    pins: Pins,
    before: u64,
    after: u64,
) -> Result<(), PersistenceError> {
    if after == before {
        return Ok(());
    }
    let mut table = write.open_table(TASK_RETENTION).map_err(error::redb)?;
    let mut saved = policy(&table)?;
    let count = match pins {
        Pins::Admissions => &mut saved.admissions,
        Pins::Outputs => &mut saved.outputs,
    };
    if after < before || *count != before {
        return Err(error::corruption(
            "task retention links changed outside publication",
        ));
    }
    *count = after;
    table
        .insert(POLICY, json::encode(&saved, FAMILY)?.as_slice())
        .map_err(error::redb)?;
    Ok(())
}

fn checked_policy(read: &ReadTransaction) -> Result<Policy, PersistenceError> {
    let saved = policy(&read.open_table(TASK_RETENTION).map_err(error::redb)?)?;
    if saved.admissions
        != read
            .open_table(TASK_ADMISSIONS)
            .map_err(error::redb)?
            .len()
            .map_err(error::redb)?
        || saved.outputs
            != read
                .open_table(TASK_OUTPUT_USAGE)
                .map_err(error::redb)?
                .len()
                .map_err(error::redb)?
    {
        return Err(error::corruption(
            "task retention links differ from their saved counts",
        ));
    }
    Ok(saved)
}

pub(crate) fn period_ms(read: &ReadTransaction) -> Result<Option<u64>, PersistenceError> {
    Ok(checked_policy(read)?.seconds().map(|s| u64::from(s) * 1000))
}

pub(super) fn check_adopted(read: &ReadTransaction) -> Result<(), PersistenceError> {
    let saved = checked_policy(read)?;
    if saved.seconds().is_some() || !saved.ledger.initial() {
        return Err(error::corruption("conversion cannot approve task expiry"));
    }
    Ok(())
}

pub(crate) fn validate(read: &ReadTransaction) -> Result<(), PersistenceError> {
    let saved = checked_policy(read)?;
    let metadata = crate::daemon::current_metadata(
        &read
            .open_table(crate::schema::DAEMON_METADATA)
            .map_err(error::redb)?,
    )?;
    saved
        .ledger
        .require_target(metadata.as_ref().map(|m| &m.installation))
}

// Physical 40 allowed guarded individual replacements only. Its initial
// period did not authorize a background sweep through existing detail.
pub(crate) fn adopt(
    write: &WriteTransaction,
    read: &ReadTransaction,
) -> Result<(), PersistenceError> {
    validate(read)?;
    let mut table = write.open_table(TASK_RETENTION).map_err(error::redb)?;
    let original = read.open_table(TASK_RETENTION).map_err(error::redb)?;
    if original
        .get(POLICY)
        .map_err(error::redb)?
        .as_ref()
        .map(|row| row.value())
        != table
            .get(POLICY)
            .map_err(error::redb)?
            .as_ref()
            .map(|row| row.value())
    {
        return Err(error::corruption(
            "retention policy changed during conversion",
        ));
    }
    let mut saved = policy(&table)?;
    if !saved.ledger.initial() {
        return Err(error::corruption(
            "unexpected retention approval before physical 41",
        ));
    }
    saved.period = Period::AwaitingReview;
    table
        .insert(POLICY, json::encode(&saved, FAMILY)?.as_slice())
        .map_err(error::redb)?;
    Ok(())
}

pub(super) fn next(read: &ReadTransaction) -> Result<Option<TimestampMillis>, PersistenceError> {
    let Some(period) = period_ms(read)? else {
        return Ok(None);
    };
    // A deadline beyond the last representable time cannot come due.
    Ok(expiry_queue::oldest(read)?
        .and_then(|at| at.get().checked_add(period))
        .map(TimestampMillis::new))
}

pub(super) enum Target<'a> {
    Named(&'a WorkflowId, u64, &'a TaskId),
    Due(&'a [(&'a WorkflowId, u64)]),
}

// A pending fan-out page can still need its inclusive endpoints after
// a task stops. Use the same stored coordinates to wake retired pins.
// Runtime always decides again whether a task can actually be released.
pub(super) fn released_pages(
    prior: &WorkflowSnapshot,
    next: &WorkflowSnapshot,
    rearm: &mut std::collections::BTreeSet<TaskId>,
) -> Result<(), PersistenceError> {
    fn pages(snapshot: &WorkflowSnapshot) -> Option<&serde_json::Map<String, Value>> {
        snapshot
            .work_index
            .as_ref()?
            .pointer("/0/fanout/pages")?
            .as_object()
    }
    let Some(previous) = pages(prior) else {
        return Ok(());
    };
    let current = pages(next);
    let invalid = || error::corruption("invalid task dependency page coordinate");
    for (source, page) in previous {
        let remaining = current.and_then(|map| map.get(source));
        if remaining.is_none() {
            rearm.insert(TaskId::new(source).map_err(|_| invalid())?);
        }
        for field in ["next", "through"] {
            if page.get(field) != remaining.and_then(|v| v.get(field)) {
                let id = page
                    .get(field)
                    .and_then(Value::as_str)
                    .ok_or_else(invalid)?;
                rearm.insert(TaskId::new(id).map_err(|_| invalid())?);
            }
        }
    }
    Ok(())
}

pub(super) fn collect(
    store: &RedbStore,
    target: Target<'_>,
    project: fn(
        WorkflowExpiryCandidate,
    ) -> Result<Option<WorkflowExpiryProjection>, PersistenceError>,
) -> Result<bool, PersistenceError> {
    let write = store.database().begin_write().map_err(error::redb)?;
    let observed = store.clock.now()?;
    crate::clock::require_clock_in_transaction(&write, observed)?;
    let read = store.database().begin_read().map_err(error::redb)?;
    let Some(cutoff) = period_ms(&read)?
        .and_then(|period| observed.get().checked_sub(period))
        .map(TimestampMillis::new)
    else {
        return Ok(false);
    };
    let selection;
    let (workflow, generation, task) = match target {
        Target::Named(id, generation, task) => {
            selection = None;
            (id, generation, task)
        }
        Target::Due(preserve) => {
            if expiry_queue::resume(&read, &write)? {
                drop(read);
                write.commit().map_err(error::redb)?;
                return Ok(true);
            }
            selection = expiry_queue::select(&read, cutoff, preserve)?;
            let Some(first) = &selection else {
                return Ok(false);
            };
            (&first.workflow, first.generation, &first.task)
        }
    };
    let prior = read
        .open_table(TASK_WORKFLOWS)
        .map_err(error::redb)?
        .get(workflow.as_str())
        .map_err(error::redb)?
        .map(|row| current_snapshot(row.value()))
        .transpose()?;
    let actual = prior.as_ref().map(|old| old.generation);
    let Some(prior) = prior.filter(|old| old.generation == generation && old.workflow == *workflow)
    else {
        return Err(PersistenceError::WorkflowGenerationConflict {
            workflow: workflow.clone(),
            expected: Some(generation),
            actual,
        });
    };
    let candidate = retention::candidate(&read, &prior, task, cutoff, observed)?;
    let mut result = candidate.map(project).transpose()?.flatten();
    if let Some(selected) = &selection {
        if let Some(change) = &result
            && !retention::fits(&read, &prior, task, &change.compact)?
        {
            result = None;
        }
        expiry_queue::advance(&write, selected, result.is_none())?;
    }
    drop(read);
    let Some(WorkflowExpiryProjection { snapshot, compact }) = result else {
        if selection.is_none() {
            return Ok(false);
        }
        write.commit().map_err(error::redb)?;
        return Ok(true);
    };
    validate_projection(prior, &snapshot, &compact, cutoff, observed)?;
    store.publish_workflow(
        write,
        WorkflowCommit {
            released_pins: Default::default(),
            project_id: None,
            project_guard: None,
            method_activation: None,
            snapshot,
            expected_generation: Some(generation),
            command: None,
            input_bindings: Vec::new(),
            task_rows: Default::default(),
            lineage_changes: Default::default(),
        },
        Some((task, &compact)),
    )?;
    Ok(true)
}

// Only the work index, its scheduling credits, physical count and
// generation may change. In particular a projection cannot replace any
// command, allowance, time, open proof or outcome in the workflow document.
fn validate_projection(
    mut old: WorkflowSnapshot,
    next: &WorkflowSnapshot,
    compact: &Value,
    cutoff: TimestampMillis,
    observed: TimestampMillis,
) -> Result<(), PersistenceError> {
    let invalid = || {
        PersistenceError::InvalidDocument(
            "task expiry changed unrelated workflow state or the selected cutoff".into(),
        )
    };
    old.generation = old.generation.checked_add(1).ok_or_else(invalid)?;
    *old.document.get_mut("generation").ok_or_else(invalid)? = Value::from(old.generation);
    old.activity.task_count = old.activity.task_count.checked_sub(1).ok_or_else(invalid)?;
    old.activity.expired_tasks = old
        .activity
        .expired_tasks
        .checked_add(1)
        .ok_or_else(invalid)?;
    old.work_index.clone_from(&next.work_index);
    old.reserved_bytes = next.reserved_bytes;
    if &old != next
        || compact.get("expired_at").and_then(Value::as_u64) != Some(observed.get())
        || compact.get("cutoff").and_then(Value::as_u64) != Some(cutoff.get())
    {
        return Err(invalid());
    }
    Ok(())
}
