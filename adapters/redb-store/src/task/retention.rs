//! A settled task can leave the ordinary task window once neither runtime
//! nor storage needs its detail. The writer holds the same generation from
//! candidate selection through projection and removal. Exact receipts,
//! closed corrective accounts and invocation proofs keep their own owners.
#![deny(clippy::arithmetic_side_effects)]

mod index;
mod pins;

use super::{add, bounds, references, replace, rows};
use crate::{error, schema::TASK_EXPIRED};
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_persistence::{
    PersistenceError, TimestampMillis, WorkflowExpiryCandidate, WorkflowSnapshot,
};
use redb::{ReadTransaction, WriteTransaction};
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) use index::{expired_invocation, fits, get, page, require_available};

fn invalid() -> PersistenceError {
    error::corruption("expired task evidence differs from its guarded workflow")
}

// Ordinary commands may add a new reference but cannot revive an earlier
// identity, increase the expiry count or forget a prior expiry.
pub(super) fn apply(
    write: &WriteTransaction,
    old: Option<&WorkflowSnapshot>,
    next: &WorkflowSnapshot,
    changes: &BTreeMap<TaskId, Value>,
) -> Result<references::Delta, PersistenceError> {
    if next.activity.expired_tasks != old.map_or(0, |snapshot| snapshot.activity.expired_tasks) {
        return Err(bounds(
            "an ordinary edit cannot change expired task history",
        ));
    }
    let mut table = write.open_table(TASK_EXPIRED).map_err(error::redb)?;
    let base = index::base(&next.workflow);
    let mut delta = references::links::begin(
        &mut table,
        &base,
        old.map(|s| s.generation),
        next.generation,
    )?;
    index::balance(&table, &base, next.activity.expired_tasks)?;
    for (task, document) in changes {
        if next.activity.expired_tasks != 0 {
            require_available(&table, &next.workflow, task.as_str())?;
            index::check_start(&table, &base, document)?;
        }
        pins::record(&mut table, &next.workflow, task, document, &mut delta)?;
    }
    Ok(delta)
}

pub(super) fn backfill(
    write: &WriteTransaction,
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<u64, PersistenceError> {
    if snapshot.activity.expired_tasks != 0 {
        return Err(invalid());
    }
    let mut table = write.open_table(TASK_EXPIRED).map_err(error::redb)?;
    let base = index::base(&snapshot.workflow);
    let mut delta = references::links::begin(&mut table, &base, None, snapshot.generation)?;
    references::visit(read, snapshot, |task, document| {
        pins::record(&mut table, &snapshot.workflow, task, document, &mut delta)
    })?;
    delta.charge(0)
}

pub(super) fn candidate(
    read: &ReadTransaction,
    old: &WorkflowSnapshot,
    task: &TaskId,
    cutoff: TimestampMillis,
    expired_at: TimestampMillis,
) -> Result<Option<WorkflowExpiryCandidate>, PersistenceError> {
    if expired_at < old.updated_at || cutoff > expired_at {
        return Ok(None);
    }
    let Some(document) = rows::get(read, &old.workflow, old.generation, task)? else {
        return Ok(None);
    };
    if document
        .get("ended_at")
        .and_then(Value::as_u64)
        .is_none_or(|end| end > cutoff.get())
        || pins::protected(read, old, task, &document)?
    {
        return Ok(None);
    }
    Ok(Some(WorkflowExpiryCandidate {
        snapshot: old.clone(),
        task: task.clone(),
        document,
        cutoff,
        expired_at,
    }))
}

// The runtime projection preserves the original work time. This is a new
// generation for readers and concurrent editors, not a new task event.
pub(super) fn expire(
    write: &WriteTransaction,
    old: &WorkflowSnapshot,
    next: &mut WorkflowSnapshot,
    task: &TaskId,
    compact: &Value,
) -> Result<references::Delta, PersistenceError> {
    if old.workflow != next.workflow
        || old.generation.checked_add(1) != Some(next.generation)
        || old.activity.task_count.checked_sub(1) != Some(next.activity.task_count)
        || old.activity.expired_tasks.checked_add(1) != Some(next.activity.expired_tasks)
        || old.updated_at != next.updated_at
    {
        return Err(invalid());
    }
    let mut table = write.open_table(TASK_EXPIRED).map_err(error::redb)?;
    let base = index::base(&old.workflow);
    let mut delta =
        references::links::begin(&mut table, &base, Some(old.generation), next.generation)?;
    if pins::withdrawn(&table, &base, task)? {
        return Err(invalid());
    }
    let (document, bytes) = rows::remove(write, old, task)?;
    super::method::release(write, &old.workflow, task)?;
    index::verify(task, &document, compact, next)?;
    references::lineages::require_closed(
        write,
        old,
        task,
        document.get("state").and_then(Value::as_str) == Some("failed"),
    )?;
    index::append(&mut table, old, task, compact, &mut delta)?;
    references::release(write, old, task, &document, &mut delta)?;
    next.task_bytes = replace(old.task_bytes, bytes, 0)?;
    rows::require_size(next)?;
    Ok(delta)
}

// Full inventory is reserved for offline adoption and administrative
// integrity checks. Verify every expected address, then compare the entire
// physical charge to catch extra rows outside the expected key ranges.
pub(super) fn check(
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<u64, PersistenceError> {
    let table = read.open_table(TASK_EXPIRED).map_err(error::redb)?;
    let mut expected = index::check(read, &table, snapshot)?;
    references::visit(read, snapshot, |task, document| {
        expected = add(
            expected,
            pins::check(&table, &snapshot.workflow, task, document)?,
        )?;
        Ok(())
    })?;
    let prefix = rows::prefix(&snapshot.workflow);
    let mut remaining = expected;
    for item in table.range(prefix.as_str()..).map_err(error::redb)? {
        let (key, bytes) = item.map_err(error::redb)?;
        if !key.value().starts_with(&prefix) {
            break;
        }
        remaining = remaining
            .checked_sub(key.value().len() as u64)
            .and_then(|n| n.checked_sub(bytes.value().len() as u64))
            .ok_or_else(invalid)?;
    }
    if remaining != 0 {
        return Err(invalid());
    }
    Ok(expected)
}
