//! A commit replaces one workflow's hints. A later scheduling pass can
//! delay one exact hint, but cannot overwrite a newer generation. Cleanup
//! can change the release and recovery hints without advancing the workflow.
#![deny(clippy::arithmetic_side_effects)]

mod index;
mod links;

use super::{Accounting, MAX_WORKFLOW_PAGE_BYTES, add, bounds, headers, replace, settlements};
use crate::{
    RedbStore, error,
    schema::{TASK_HEADERS, TASK_SETTLEMENTS, TASK_WAKES, TASK_WORKFLOWS},
};
use milkdrift_blueprint::WorkflowId;
use milkdrift_persistence::{
    PersistenceError, TimestampMillis, WorkflowActivity, WorkflowSnapshot, WorkflowWake,
    WorkflowWakeReason as Reason, WorkflowWakeTimes, WorkflowWakes,
};
use redb::{ReadTransaction, ReadableTable, ReadableTableMetadata, WriteTransaction};
use std::ops::Bound::{Excluded, Included};

type Table<'a> = redb::Table<'a, &'static str, &'static [u8]>;

const REASONS: [Reason; 7] = [
    Reason::Schedule,
    Reason::Deadline,
    Reason::Cancel,
    Reason::Assess,
    Reason::Release,
    Reason::Recovery,
    // The last time is present only while a lookup is due. Earlier
    // workflows keep their exact reverse row and six ordered keys.
    Reason::Peer,
];
// One reverse lookup and all reasons except the sparse peer key.
const FIXED_ROWS: u64 = REASONS.len() as u64;
// Match the ordinary receipt inventory even on stores with enlarged
// byte budgets. An already larger offline source keeps every obligation.
const MAX_WORKFLOWS: u64 = 100_000;

fn invalid() -> PersistenceError {
    error::corruption("workflow wake index differs from its guarded activity or release queue")
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Index {
    generation: u64,
    active: u32,
    pending: u32,
    times: [Option<TimestampMillis>; REASONS.len()],
}

impl Index {
    fn project(
        generation: u64,
        activity: &WorkflowActivity,
        updated_at: TimestampMillis,
        pending: u32,
    ) -> Self {
        let active = activity.active_starts;
        // The historical owner never recorded a first useful time. A
        // conservative wake lets runtime check the actual predicates.
        let times = activity.wakes.unwrap_or(WorkflowWakeTimes {
            schedule: activity.schedule.then_some(updated_at),
            deadline: (active > 0).then_some(updated_at),
            peer: None,
        });
        Self {
            generation,
            active,
            pending,
            times: REASONS.map(|reason| match reason {
                Reason::Schedule => times.schedule,
                Reason::Deadline => times.deadline,
                Reason::Cancel => activity.cancel.then_some(updated_at),
                Reason::Assess => activity.assess.then_some(updated_at),
                Reason::Release => (pending > 0).then_some(updated_at),
                // Recovery advances by identity while recovering a workflow
                // can itself change the workflow's last update time.
                Reason::Recovery => (pending > 0 || active > 0).then_some(TimestampMillis::new(0)),
                Reason::Peer => times.peer,
            }),
        }
    }

    fn from_snapshot(snapshot: &WorkflowSnapshot, pending: u32) -> Self {
        Self::project(
            snapshot.generation,
            &snapshot.activity,
            snapshot.updated_at,
            pending,
        )
    }

    fn due(&self, reason: Reason) -> Option<TimestampMillis> {
        REASONS
            .into_iter()
            .zip(self.times)
            .find(|(kind, _)| *kind == reason)
            .and_then(|(_, time)| time)
    }

    fn set(&mut self, reason: Reason, time: Option<TimestampMillis>) {
        for (kind, slot) in REASONS.into_iter().zip(&mut self.times) {
            if kind == reason {
                *slot = time;
            }
        }
    }

    fn check_source(
        &self,
        generation: u64,
        activity: &WorkflowActivity,
        updated_at: TimestampMillis,
    ) -> Result<(), PersistenceError> {
        let expected = Self::project(generation, activity, updated_at, self.pending);
        if self.generation != generation || self.active != expected.active {
            return Err(invalid());
        }
        for (kind, saved) in REASONS.into_iter().zip(self.times) {
            let initial = expected.due(kind);
            if saved != initial && !may_delay(kind, initial, saved, activity) {
                return Err(invalid());
            }
        }
        Ok(())
    }
}

// Only monotonically later retries are possible within a generation.
// Otherwise an old reply could match the same coordinate a second time.
fn may_delay(
    reason: Reason,
    initial: Option<TimestampMillis>,
    proposed: Option<TimestampMillis>,
    activity: &WorkflowActivity,
) -> bool {
    if matches!(reason, Reason::Deadline | Reason::Recovery | Reason::Peer) {
        return false;
    }
    match (initial, proposed) {
        (Some(old), Some(next)) => next > old,
        (Some(_), None) => reason == Reason::Schedule && activity.wakes.is_none(),
        (None, _) => false,
    }
}

pub(super) fn pending(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    snapshot: &WorkflowSnapshot,
) -> Result<u32, PersistenceError> {
    let bytes = table
        .get(snapshot.workflow.as_str())
        .map_err(error::redb)?
        .ok_or_else(invalid)?;
    let releases =
        settlements::Pending::decode(bytes.value(), &snapshot.workflow, snapshot.generation)?;
    u32::try_from(releases.len()).map_err(|_| invalid())
}

pub(super) fn validate_count(read: &ReadTransaction, peers: u64) -> Result<(), PersistenceError> {
    let workflows = read
        .open_table(TASK_WORKFLOWS)
        .map_err(error::redb)?
        .len()
        .map_err(error::redb)?;
    let table = read.open_table(TASK_WAKES).map_err(error::redb)?;
    let keys = table.len().map_err(error::redb)?;
    if peers > workflows
        || workflows
            .checked_mul(FIXED_ROWS)
            .and_then(|n| n.checked_add(peers))
            != Some(keys)
    {
        return Err(invalid());
    }
    if workflows > 0 {
        for reason in REASONS {
            index::check_boundaries(&table, reason)?;
        }
    }
    Ok(())
}

pub(super) fn apply(
    write: &WriteTransaction,
    old: Option<&WorkflowSnapshot>,
    snapshot: &WorkflowSnapshot,
    previous_releases: usize,
    releases: usize,
    totals: &mut Accounting,
) -> Result<(), PersistenceError> {
    let mut table = write.open_table(TASK_WAKES).map_err(error::redb)?;
    let prior = if let Some(previous) = old {
        let saved = Index::load(&table, &snapshot.workflow)?;
        saved.check_source(previous.generation, &previous.activity, previous.updated_at)?;
        if usize::try_from(saved.pending).ok() != Some(previous_releases) {
            return Err(invalid());
        }
        Some(saved)
    } else {
        let fixed = table
            .len()
            .map_err(error::redb)?
            .checked_sub(totals.peer_wakes)
            .ok_or_else(invalid)?;
        if fixed >= MAX_WORKFLOWS * FIXED_ROWS {
            return Err(bounds(&format!(
                "The store has reached its limit of {MAX_WORKFLOWS} workflows. Existing workflows can still advance"
            )));
        }
        None
    };
    let count = u32::try_from(releases).map_err(|_| invalid())?;
    // Removing old detail advances a reader's generation without changing
    // the work itself. Do not lose retries deferred since the last edit.
    if let Some(saved) = &prior
        && old.is_some_and(|s| s.activity.expired_tasks < snapshot.activity.expired_tasks)
    {
        if saved.pending != count {
            return Err(invalid());
        }
        let next = Index {
            generation: snapshot.generation,
            ..*saved
        };
        next.check_source(snapshot.generation, &snapshot.activity, snapshot.updated_at)?;
        next.save(&mut table, &snapshot.workflow, Some(saved))?;
        return Ok(());
    }
    publish(&mut table, prior, snapshot, count, totals)
}

pub(super) fn backfill(
    write: &WriteTransaction,
    snapshot: &WorkflowSnapshot,
    totals: &mut Accounting,
) -> Result<(), PersistenceError> {
    let count = pending(
        &write.open_table(TASK_SETTLEMENTS).map_err(error::redb)?,
        snapshot,
    )?;
    let mut table = write.open_table(TASK_WAKES).map_err(error::redb)?;
    publish(&mut table, None, snapshot, count, totals)
}

// Conversion must preserve every delayed retry, including retries whose
// actual due times differ from the activity's initial projection.
pub(super) fn park_assessment(
    write: &WriteTransaction,
    prior: &WorkflowSnapshot,
) -> Result<(), PersistenceError> {
    let mut table = write.open_table(TASK_WAKES).map_err(error::redb)?;
    let saved = Index::load(&table, &prior.workflow)?;
    saved.check_source(prior.generation, &prior.activity, prior.updated_at)?;
    let mut next = saved;
    next.set(Reason::Assess, None);
    let (before, after) = next.save(&mut table, &prior.workflow, Some(&saved))?;
    if before != after {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn compare_parked(
    source: &ReadTransaction,
    converted: &ReadTransaction,
    workflow: &WorkflowId,
) -> Result<(), PersistenceError> {
    let old = source.open_table(TASK_WAKES).map_err(error::redb)?;
    let new = converted.open_table(TASK_WAKES).map_err(error::redb)?;
    let mut expected = Index::load(&old, workflow)?;
    expected.set(Reason::Assess, None);
    if expected != Index::load(&new, workflow)? {
        return Err(invalid());
    }
    expected.verify_keys(&new, workflow)?;
    Ok(())
}

fn publish(
    table: &mut Table<'_>,
    prior: Option<Index>,
    snapshot: &WorkflowSnapshot,
    pending: u32,
    totals: &mut Accounting,
) -> Result<(), PersistenceError> {
    let next = Index::from_snapshot(snapshot, pending);
    let (before, after) = next.save(table, &snapshot.workflow, prior.as_ref())?;
    totals.history_bytes = replace(totals.history_bytes, before, after)?;
    totals.peer_wakes = replace(
        totals.peer_wakes,
        u64::from(prior.and_then(|row| row.due(Reason::Peer)).is_some()),
        u64::from(next.due(Reason::Peer).is_some()),
    )?;
    totals.active_starts = replace(
        totals.active_starts,
        prior.map_or(0, |row| u64::from(row.active)),
        u64::from(next.active),
    )?;
    Ok(())
}

pub(super) fn released(
    write: &WriteTransaction,
    workflow: &WorkflowId,
    generation: u64,
    remaining: usize,
) -> Result<(), PersistenceError> {
    let mut table = write.open_table(TASK_WAKES).map_err(error::redb)?;
    let prior = Index::load(&table, workflow)?;
    let count = u32::try_from(remaining).map_err(|_| invalid())?;
    if generation != prior.generation || count.checked_add(1) != Some(prior.pending) {
        return Err(invalid());
    }
    let mut next = Index {
        pending: count,
        ..prior
    };
    if count == 0 {
        next.set(Reason::Release, None);
        if next.active == 0 {
            next.set(Reason::Recovery, None);
        }
    }
    next.save(&mut table, workflow, Some(&prior))?;
    Ok(())
}

pub(super) fn reschedule(
    store: &RedbStore,
    wake: &WorkflowWake,
    due: Option<TimestampMillis>,
) -> Result<(), PersistenceError> {
    let write = store.database().begin_write().map_err(error::redb)?;
    {
        let mut table = write.open_table(TASK_WAKES).map_err(error::redb)?;
        let prior = Index::load(&table, &wake.workflow)?;
        let heads = write.open_table(TASK_HEADERS).map_err(error::redb)?;
        let key = wake.workflow.as_str();
        let head = heads.get(key).map_err(error::redb)?.ok_or_else(invalid)?;
        let header = headers::decode(key, head.value())?;
        prior.check_source(header.generation, &header.activity, header.updated_at)?;
        if wake.generation != prior.generation || prior.due(wake.reason) != Some(wake.due) {
            return Ok(());
        }
        if !may_delay(wake.reason, Some(wake.due), due, &header.activity) {
            return Err(bounds(
                "only retryable wakes can move to a later time or finish a legacy readiness check",
            ));
        }
        let mut next = prior;
        next.set(wake.reason, due);
        next.save(&mut table, &wake.workflow, Some(&prior))?;
    }
    write.commit().map_err(error::redb)
}

fn more(items: Vec<WorkflowWake>) -> Result<WorkflowWakes, PersistenceError> {
    let last = items.last().ok_or_else(invalid)?;
    let next = Some((last.due, last.workflow.clone()));
    Ok(WorkflowWakes { items, next })
}

pub(super) fn page(
    read: &ReadTransaction,
    reason: Reason,
    through: TimestampMillis,
    after: Option<&(TimestampMillis, WorkflowId)>,
    limit: u16,
) -> Result<WorkflowWakes, PersistenceError> {
    if !(1..=200).contains(&limit) {
        return Err(bounds("workflow wake page must contain 1..=200 records"));
    }
    let mut items: Vec<WorkflowWake> = Vec::new();
    let mut remaining = MAX_WORKFLOW_PAGE_BYTES;
    let (begin, end) = index::range(reason, through, after);
    let table = read.open_table(TASK_WAKES).map_err(error::redb)?;
    if begin >= end || table.is_empty().map_err(error::redb)? {
        return Ok(WorkflowWakes { items, next: None });
    }
    let heads = read.open_table(TASK_HEADERS).map_err(error::redb)?;
    let range = (Excluded(begin.as_str()), Excluded(end.as_str()));
    let mut previous = links::previous(&table, Included(begin.as_str()))?;
    for row in table.range::<&str>(range).map_err(error::redb)? {
        let (key, value) = row.map_err(error::redb)?;
        links::check(&previous, key.value(), value.value())?;
        if items.len() == usize::from(limit) {
            return more(items);
        }
        let (due, workflow) = index::coordinate(reason, key.value())?;
        let head = heads
            .get(workflow.as_str())
            .map_err(error::redb)?
            .ok_or_else(invalid)?;
        let budget = remaining
            .checked_sub(key.value().len())
            // The header and reverse lookup keys both carry the ID.
            .and_then(|n| n.checked_sub(workflow.as_str().len()))
            .and_then(|n| n.checked_sub(workflow.as_str().len()))
            .and_then(|n| n.checked_sub(1 + index::INDEX_BYTES + links::BYTES))
            .and_then(|n| n.checked_sub(head.value().len()));
        let Some(budget) = budget else {
            return more(items);
        };
        remaining = budget;
        let header = headers::decode(workflow.as_str(), head.value())?;
        let saved = Index::load(&table, &workflow)?;
        saved.check_source(header.generation, &header.activity, header.updated_at)?;
        if saved.due(reason) != Some(due) {
            return Err(invalid());
        }
        previous = key.value().to_owned();
        items.push(WorkflowWake {
            workflow,
            generation: saved.generation,
            reason,
            due,
        });
    }
    links::close(&table, &previous, &end)?;
    Ok(WorkflowWakes { items, next: None })
}

pub(super) fn check(
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<u64, PersistenceError> {
    let table = read.open_table(TASK_WAKES).map_err(error::redb)?;
    let row = Index::load(&table, &snapshot.workflow)?;
    row.check_source(snapshot.generation, &snapshot.activity, snapshot.updated_at)?;
    if row.pending
        != pending(
            &read.open_table(TASK_SETTLEMENTS).map_err(error::redb)?,
            snapshot,
        )?
    {
        return Err(invalid());
    }
    row.verify_keys(&table, &snapshot.workflow)
}

pub(super) fn check_backfill(
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<(), PersistenceError> {
    let table = read.open_table(TASK_WAKES).map_err(error::redb)?;
    let row = Index::load(&table, &snapshot.workflow)?;
    let count = pending(
        &read.open_table(TASK_SETTLEMENTS).map_err(error::redb)?,
        snapshot,
    )?;
    if row != Index::from_snapshot(snapshot, count) {
        return Err(invalid());
    }
    row.verify_keys(&table, &snapshot.workflow)?;
    Ok(())
}
