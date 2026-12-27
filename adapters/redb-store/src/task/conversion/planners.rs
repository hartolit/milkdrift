//! Check the two changes allowed on existing tasks at cutover. Older
//! planners need individual review. A direction's old list can prove
//! membership only for the definitions that exist on the stopped copy.
use super::{
    Accounting, TASK_ACCOUNTING, TASK_ROWS, TASK_WORKFLOWS, error, json, replace, rows, schema,
};
use crate::{
    store::schema::ConversionSource,
    task::{decisions, headers, wakes},
};
use milkdrift_blueprint::TaskId;
use milkdrift_persistence::{PersistenceError, WorkflowSnapshot};
use redb::{ReadTransaction, ReadableTable, ReadableTableMetadata};
use serde_json::Value;
use std::collections::BTreeSet;

fn invalid() -> PersistenceError {
    error::corruption("storage adoption changed the original workflow")
}

pub(super) fn adopt_review(
    snapshot: &mut WorkflowSnapshot,
    operations: Option<&Value>,
) -> Result<BTreeSet<TaskId>, PersistenceError> {
    let Some(steering) = snapshot.document.get_mut("steering") else {
        return if operations.is_some() {
            Err(invalid())
        } else {
            Ok(BTreeSet::new())
        };
    };
    let permissions = decisions::inherit(steering)?;
    if let Some(memory) = operations
        && snapshot
            .document
            .as_object_mut()
            .ok_or_else(invalid)?
            .insert("operations".into(), memory.clone())
            .is_some()
    {
        return Err(invalid());
    }
    Ok(permissions)
}

// From physical 38 the old work index is comparable. Check its entire
// content here. Runtime verifies the new checksum on the reopened copy.
pub(super) fn check_snapshot(
    prior: &WorkflowSnapshot,
    current: &WorkflowSnapshot,
    held: &BTreeSet<TaskId>,
) -> Result<(), PersistenceError> {
    let mut expected = prior.clone();
    let permissions = adopt_review(&mut expected, current.document.get("operations"))?;
    if held.is_empty() && expected.document == prior.document
        || !held.is_empty() && current.task_bytes <= prior.task_bytes
    {
        return Err(invalid());
    }
    expected.task_bytes = current.task_bytes;
    if !held.is_empty() {
        expected.activity.assess = false;
    }
    if !held.is_empty()
        && prior.activity.assess
        && prior
            .work_index
            .as_ref()
            .and_then(|index| index.pointer("/0/live"))
            .and_then(Value::as_object)
            .is_some_and(|live| !live.is_empty())
    {
        // The workflow and discovery header each grow by one byte when
        // true becomes false. Both draw on the live scheduling reserve.
        expected.reserved_bytes = expected.reserved_bytes.checked_sub(2).ok_or_else(invalid)?;
    }
    if !permissions.is_empty() {
        let version = prior
            .document
            .pointer("/steering/version")
            .ok_or_else(invalid)?;
        let live = expected
            .work_index
            .as_mut()
            .and_then(|v| v.pointer_mut("/0/live"))
            .and_then(Value::as_object_mut)
            .ok_or_else(invalid)?;
        // The live scheduling reserve pays for the bytes occupied by
        // each permission in the queue, as it does on a normal edit.
        let prior_bytes = serde_json::to_vec(live)?.len() as u64;
        for id in permissions {
            if let Some(work) = live.get_mut(id.as_str())
                && work
                    .as_object_mut()
                    .ok_or_else(invalid)?
                    .insert("direction".into(), version.clone())
                    .is_some()
            {
                return Err(invalid());
            }
        }
        let growth = (serde_json::to_vec(live)?.len() as u64)
            .checked_sub(prior_bytes)
            .ok_or_else(invalid)?;
        expected.reserved_bytes = expected
            .reserved_bytes
            .checked_sub(growth)
            .ok_or_else(invalid)?;
    }
    if !held.is_empty() && expected.work_index != current.work_index {
        let index = expected.work_index.as_mut().ok_or_else(invalid)?;
        let pending = index
            .pointer_mut("/0/pending")
            .and_then(Value::as_array_mut)
            .ok_or_else(invalid)?;
        if pending.iter().any(|id| {
            id.as_str()
                .and_then(|name| TaskId::new(name).ok())
                .is_none_or(|task| !held.contains(&task))
        }) {
            return Err(invalid());
        }
        pending.clear();
    }
    if expected.work_index != prior.work_index {
        let next = current.work_index.as_ref().ok_or_else(invalid)?;
        let index = expected.work_index.as_mut().ok_or_else(invalid)?;
        let digest = next
            .get(1)
            .and_then(Value::as_str)
            .filter(|value| blake3::Hash::from_hex(value).is_ok())
            .ok_or_else(invalid)?;
        let previous = index.get_mut(1).ok_or_else(invalid)?;
        if previous.as_str() == Some(digest) {
            return Err(invalid());
        }
        *previous = Value::String(digest.to_owned());
    }
    if expected != *current {
        return Err(invalid());
    }
    Ok(())
}

fn balance(read: &ReadTransaction) -> Result<Accounting, PersistenceError> {
    let table = read.open_table(TASK_ACCOUNTING).map_err(error::redb)?;
    let bytes = table
        .get("global")
        .map_err(error::redb)?
        .ok_or_else(invalid)?;
    json::decode(bytes.value(), "task accounting")
}

// Reopened inventory checks both byte sums against the individual records.
// In particular no planner can consume or release a receipt during adoption.
pub(super) fn check_balances(
    source: &ReadTransaction,
    totals: &Accounting,
) -> Result<(), PersistenceError> {
    let mut expected = balance(source)?;
    expected.history_bytes = totals.history_bytes;
    expected.reserved_bytes = totals.reserved_bytes;
    if &expected != totals {
        return Err(error::corruption(
            "conversion changed the original accounting",
        ));
    }
    Ok(())
}

// This also runs when resuming after the last commit and on activation.
// Only planner holds and version-bound permissions may change task rows.
pub(crate) fn verify_preserved(
    source: &ReadTransaction,
    converted: &ReadTransaction,
    format: ConversionSource,
) -> Result<schema::Preserved, PersistenceError> {
    let before = schema::preserved_digest(source, format)?;
    let after = schema::preserved_digest(converted, format)?;
    if before.fixed != after.fixed {
        return Err(error::corruption("conversion changed retained evidence"));
    }
    if before.planners == after.planners {
        return Ok(after);
    }
    let old = source.open_table(TASK_ROWS).map_err(error::redb)?;
    let new = converted.open_table(TASK_ROWS).map_err(error::redb)?;
    if old.len().map_err(error::redb)? != new.len().map_err(error::redb)? {
        return Err(invalid());
    }
    let original = source.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
    let projected = converted.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
    let heads = converted
        .open_table(schema::TASK_HEADERS)
        .map_err(error::redb)?;
    let mut changed = false;
    for pair in original.iter().map_err(error::redb)? {
        let (key, bytes) = pair.map_err(error::redb)?;
        let prior: WorkflowSnapshot = json::decode(bytes.value(), "task workflow")?;
        let prefix = rows::prefix(&prior.workflow);
        let mut charge = prior.task_bytes;
        let mut held = BTreeSet::new();
        let permissions = adopt_review(&mut prior.clone(), None)?;
        for item in old.range(prefix.as_str()..).map_err(error::redb)? {
            let (address, value) = item.map_err(error::redb)?;
            let Some(name) = address.value().strip_prefix(&prefix) else {
                break;
            };
            let current = new
                .get(address.value())
                .map_err(error::redb)?
                .ok_or_else(invalid)?;
            let id = TaskId::new(name).map_err(|_| invalid())?;
            let inherit = permissions.contains(&id);
            if inherit || value.value() != current.value() {
                if !inherit
                    || rows::adopted_row(&prior, &id, value.value(), false, true)?
                        != current.value()
                {
                    if format >= ConversionSource::WithAssessments
                        || rows::adopted_row(&prior, &id, value.value(), true, inherit)?
                            != current.value()
                    {
                        return Err(invalid());
                    }
                    held.insert(id);
                }
                if current.value().len() <= value.value().len() {
                    return Err(invalid());
                }
                charge = replace(
                    charge,
                    value.value().len() as u64,
                    current.value().len() as u64,
                )?;
            }
        }
        changed |= !held.is_empty();
        if (ConversionSource::WithWakes..ConversionSource::WithAssessments).contains(&format) {
            wakes::compare_parked(source, converted, &prior.workflow)?;
        }
        if format >= ConversionSource::WithExpiryQueue {
            let next = projected
                .get(key.value())
                .map_err(error::redb)?
                .ok_or_else(invalid)?;
            if bytes.value() == next.value() {
                if charge != prior.task_bytes
                    || prior.document.pointer("/steering/allowed").is_some()
                {
                    return Err(invalid());
                }
            } else {
                changed = true;
                let saved: WorkflowSnapshot = json::decode(next.value(), "task workflow")?;
                if charge != saved.task_bytes {
                    return Err(invalid());
                }
                check_snapshot(&prior, &saved, &held)?;
                headers::check(&heads, key.value(), Some(&saved))?;
            }
        }
    }
    if !changed {
        return Err(invalid());
    }
    if format >= ConversionSource::WithExpiryQueue {
        check_balances(source, &balance(converted)?)?;
    }
    Ok(after)
}
