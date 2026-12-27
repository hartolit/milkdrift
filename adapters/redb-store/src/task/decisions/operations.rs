//! Runtime compares effective inputs. Storage protects the supplied result
//! against lost entries, stale reservations and incomplete transitions.
use super::{Controls, PersistenceError, TaskId, Value, WorkflowSnapshot, digest, invalid, rows};
use milkdrift_persistence::review::{Evidence, Operation, Operations, Reservation};
use redb::ReadableTable;
use std::collections::BTreeMap;

pub(super) const KEY: &str = "operations";

fn read(document: &Value) -> Result<Operations, PersistenceError> {
    let Some(value) = document.get(KEY) else {
        return Ok(Operations::default());
    };
    if !document.get("steering").is_some_and(Value::is_object) {
        return Err(invalid());
    }
    Operations::try_from(value).map_err(|_| invalid())
}

fn live_version(document: &Value) -> Option<u64> {
    (document.get("removed") != Some(&Value::Bool(true))
        && document.pointer("/frozen/entered") != Some(&Value::Bool(true))
        && matches!(
            document.get("state").and_then(Value::as_str),
            Some("running" | "uncertain" | "queued")
        ))
    .then(|| document.get("version")?.as_u64())
    .flatten()
}

fn live_claim(row: &Value, claim: &Reservation) -> bool {
    live_version(row) == Some(claim.version)
        && !(row.get("frozen").is_some_and(Value::is_object)
            && matches!(claim.operation.evidence, Evidence::Pending { .. }))
}

// Runtime selects and hashes the actual inputs. The first freeze can
// narrow a pending claim only to a kind of evidence it allowed.
fn freezes_claim(before: &Operation, after: &Operation, row: &Value, generation: u64) -> bool {
    let Evidence::Pending {
        required,
        may_include_settlement,
        ..
    } = &before.evidence
    else {
        return false;
    };
    before.configuration == after.configuration
        && row
            .pointer("/frozen/accepted_generation")
            .and_then(Value::as_u64)
            == Some(generation)
        && match after.evidence {
            Evidence::Empty => !required,
            Evidence::Selected(_) => true,
            Evidence::Settlement(_) => *may_include_settlement,
            Evidence::Pending { .. } => false,
        }
}

pub(in crate::task) fn transition(
    prior: Option<&WorkflowSnapshot>,
    next: &WorkflowSnapshot,
    changes: &BTreeMap<TaskId, Value>,
) -> Result<(), PersistenceError> {
    let before = prior
        .map(|s| read(&s.document))
        .transpose()?
        .unwrap_or_default();
    let after = read(&next.document)?;
    if before.truncated && !after.truncated {
        return Err(invalid());
    }
    // A replacement or release must include the same task's new evidence
    // under this writer. An unrelated edit cannot spend the reservation.
    let appended = after
        .entered
        .strip_prefix(before.entered.as_slice())
        .ok_or_else(invalid)?;
    // Enrollment remembers attempts already in flight. Once enrolled, only
    // fresh entries can justify new comparisons. The proof writer verifies
    // this same bounded inventory against dispatches in the transaction.
    // Repeated manual attempts may share one comparison.
    let enrolled = prior.filter(|snapshot| snapshot.document.get("steering").is_some());
    if !appended.is_empty()
        && appended.len()
            > next
                .open_outputs
                .keys()
                .filter(|id| {
                    enrolled.is_none_or(|snapshot| !snapshot.open_outputs.contains_key(*id))
                })
                .count()
    {
        return Err(invalid());
    }
    for (task, claim) in &before.reserved {
        if after
            .reserved
            .get(task)
            .is_some_and(|next| next.version == claim.version)
        {
            continue;
        }
        let row = changes.get(task).ok_or_else(invalid)?;
        if live_version(row) == Some(claim.version) {
            return Err(invalid());
        }
        // A stopped or superseded plan can release its place. An entry
        // must spend that place on the comparison fixed at freeze.
        if row.get("version").and_then(Value::as_u64) == Some(claim.version)
            && row.pointer("/frozen/entered") == Some(&Value::Bool(true))
            && !appended.contains(&claim.operation)
        {
            return Err(invalid());
        }
    }
    for (task, claim) in &after.reserved {
        if let Some(row) = changes.get(task) {
            if !live_claim(row, claim) {
                return Err(invalid());
            }
            if let Some(prior) = before.reserved.get(task)
                && prior.version == claim.version
                && prior.operation != claim.operation
                && !freezes_claim(&prior.operation, &claim.operation, row, next.generation)
            {
                return Err(invalid());
            }
        } else if before.reserved.get(task) != Some(claim) {
            return Err(invalid());
        }
    }
    Ok(())
}

pub(super) fn check(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    snapshot: &WorkflowSnapshot,
) -> Result<(), PersistenceError> {
    let memory = read(&snapshot.document)?;
    let base = rows::prefix(&snapshot.workflow);
    for (task, claim) in memory.reserved {
        let bytes = table
            .get(format!("{base}{task}").as_str())
            .map_err(crate::error::redb)?
            .ok_or_else(invalid)?;
        let document = rows::checked_document(bytes.value(), snapshot, &task)?;
        if !live_claim(&document, &claim) {
            return Err(invalid());
        }
    }
    Ok(())
}

// Only an expanded inventory includes settled and expired entries. Even
// a truncated comparison history cannot exceed the number of attempts.
pub(in crate::task) fn check_entry_count(full: &WorkflowSnapshot) -> Result<(), PersistenceError> {
    if full
        .document
        .get(KEY)
        .and_then(|value| value.get("entered"))
        .and_then(Value::as_array)
        .is_some_and(|entries| entries.len() > full.entered_invocations.len())
    {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn project(document: &Value, controls: &mut Controls) -> Result<(), PersistenceError> {
    if let Some(memory) = document.get(KEY) {
        controls.insert(KEY.to_owned(), digest(&serde_json::to_vec(memory)?).into());
    }
    Ok(())
}
