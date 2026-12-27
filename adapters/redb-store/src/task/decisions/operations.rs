//! Runtime compares effective inputs. Storage protects the supplied result
//! against lost entries, stale reservations and incomplete transitions.
use super::{Controls, PersistenceError, TaskId, Value, WorkflowSnapshot, digest, invalid, rows};
use milkdrift_persistence::review::MAX_WORKFLOW_OPERATIONS;
use redb::ReadableTable;
use std::collections::BTreeMap;

pub(super) const KEY: &str = "operations";

pub(super) fn valid_digest(key: &str) -> bool {
    blake3::Hash::from_hex(key).is_ok() && !key.bytes().any(|b| b.is_ascii_uppercase())
}

#[derive(Default)]
struct Memory<'a> {
    entered: &'a [Value],
    reserved: BTreeMap<TaskId, (u64, &'a Value)>,
    truncated: bool,
}

impl<'a> Memory<'a> {
    fn read(document: &'a Value) -> Result<Self, PersistenceError> {
        let Some(memory) = document.get(KEY) else {
            return Ok(Self::default());
        };
        let entered = memory
            .get("entered")
            .and_then(Value::as_array)
            .ok_or_else(invalid)?;
        let pending = memory
            .get("reserved")
            .and_then(Value::as_object)
            .ok_or_else(invalid)?;
        let truncated = memory
            .get("truncated")
            .and_then(Value::as_bool)
            .ok_or_else(invalid)?;
        if !document.get("steering").is_some_and(Value::is_object)
            || memory.as_object().is_none_or(|fields| fields.len() != 3)
            || entered
                .len()
                .checked_add(pending.len())
                .is_none_or(|n| n > MAX_WORKFLOW_OPERATIONS)
        {
            return Err(invalid());
        }
        let mut reserved = BTreeMap::new();
        for (name, value) in pending {
            let id = TaskId::new(name).map_err(|_| invalid())?;
            let version = value
                .get("version")
                .and_then(Value::as_u64)
                .filter(|v| *v > 0)
                .ok_or_else(invalid)?;
            let operation = value
                .get("operation")
                .filter(|v| v.is_object())
                .ok_or_else(invalid)?;
            if value.as_object().is_none_or(|fields| fields.len() != 2) {
                return Err(invalid());
            }
            reserved.insert(id, (version, operation));
        }
        Ok(Self {
            entered,
            reserved,
            truncated,
        })
    }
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

fn live_claim(row: &Value, version: u64, operation: &Value) -> bool {
    live_version(row) == Some(version)
        && !(row.get("frozen").is_some_and(Value::is_object)
            && operation.pointer("/evidence/pending").is_some())
}

// Runtime selects and hashes the actual inputs. The first freeze can
// narrow a pending claim only to a kind of evidence it allowed.
fn freezes_claim(
    task: &TaskId,
    version: u64,
    before: &Value,
    after: &Value,
    row: &Value,
    generation: u64,
) -> bool {
    let Some(pending) = before.pointer("/evidence/pending") else {
        return false;
    };
    let resolved = match after.get("evidence") {
        Some(Value::String(kind)) => {
            kind == "empty" && pending.get("required") == Some(&Value::Bool(false))
        }
        Some(Value::Object(fields)) if fields.len() == 1 => {
            let settlement = pending.get("may_include_settlement") == Some(&Value::Bool(true));
            fields.iter().any(|(kind, key)| {
                (kind == "selected" || (kind == "settlement" && settlement))
                    && key.as_str().is_some_and(valid_digest)
            })
        }
        _ => false,
    };
    resolved
        && row
            .pointer("/frozen/accepted_generation")
            .and_then(Value::as_u64)
            == Some(generation)
        && before
            .get("configuration")
            .and_then(Value::as_str)
            .is_some_and(valid_digest)
        && before.get("configuration") == after.get("configuration")
        && pending.get("task").and_then(Value::as_str) == Some(task.as_str())
        && pending.get("version").and_then(Value::as_u64) == Some(version)
}

pub(in crate::task) fn transition(
    prior: Option<&WorkflowSnapshot>,
    next: &WorkflowSnapshot,
    changes: &BTreeMap<TaskId, Value>,
) -> Result<(), PersistenceError> {
    let before = prior
        .map(|s| Memory::read(&s.document))
        .transpose()?
        .unwrap_or_default();
    let after = Memory::read(&next.document)?;
    if before.truncated && !after.truncated {
        return Err(invalid());
    }
    // A replacement or release must include the same task's new evidence
    // under this writer. An unrelated edit cannot spend the reservation.
    let appended = after
        .entered
        .strip_prefix(before.entered)
        .ok_or_else(invalid)?;
    for (task, (version, operation)) in &before.reserved {
        if after.reserved.get(task).map(|(v, _)| v) == Some(version) {
            continue;
        }
        let row = changes.get(task).ok_or_else(invalid)?;
        if live_version(row) == Some(*version) {
            return Err(invalid());
        }
        // A stopped or superseded plan can release its place. An entry
        // must spend that place on the comparison fixed at freeze.
        if row.get("version").and_then(Value::as_u64) == Some(*version)
            && row.pointer("/frozen/entered") == Some(&Value::Bool(true))
            && (operation.pointer("/evidence/pending").is_some() || !appended.contains(operation))
        {
            return Err(invalid());
        }
    }
    for (task, claim) in &after.reserved {
        if let Some(row) = changes.get(task) {
            if !live_claim(row, claim.0, claim.1) {
                return Err(invalid());
            }
            if let Some((version, operation)) = before.reserved.get(task)
                && *version == claim.0
                && *operation != claim.1
                && !freezes_claim(task, *version, operation, claim.1, row, next.generation)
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
    let memory = Memory::read(&snapshot.document)?;
    let base = rows::prefix(&snapshot.workflow);
    for (task, (version, operation)) in memory.reserved {
        let bytes = table
            .get(format!("{base}{task}").as_str())
            .map_err(crate::error::redb)?
            .ok_or_else(invalid)?;
        let document = rows::checked_document(bytes.value(), snapshot, &task)?;
        if !live_claim(&document, version, operation) {
            return Err(invalid());
        }
    }
    Ok(())
}

pub(super) fn project(document: &Value, controls: &mut Controls) -> Result<(), PersistenceError> {
    if let Some(memory) = document.get(KEY) {
        controls.insert(KEY.to_owned(), digest(&serde_json::to_vec(memory)?).into());
    }
    Ok(())
}
