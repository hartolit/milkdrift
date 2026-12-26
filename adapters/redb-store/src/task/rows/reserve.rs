//! Protect the index space an unsettled task can still consume. A captured
//! input needs at most one artifact pair per slot. Named reports and the
//! terminal's own outputs are independent. Release their credits as evidence
//! arrives, even when two slots end up pointing at the same artifact.
use super::Row;
use crate::{
    error,
    task::{WorkflowSnapshot, add, references, replace},
};
use milkdrift_blueprint::MAX_TASK_INPUTS;
use milkdrift_capability::InvocationRequest;
use milkdrift_persistence::PersistenceError;
use serde_json::Value;

// Two length-prefixed keys, two digests and one full artifact identity
// fit in 2 KiB. The time slot also fits the expiry key. With 128-byte
// IDs, each of the three keys needs under 300 bytes plus its 32-byte digest.
const PAIR: u64 = 2048;
const NAMED_OUTPUTS: usize = 64;

fn invalid() -> PersistenceError {
    error::corruption("task reference reservation differs from its frozen reports")
}

#[derive(Default)]
pub(in crate::task) struct Change {
    before: u64,
    after: u64,
}

impl Change {
    pub(super) fn observe(
        &mut self,
        previous: Option<&Value>,
        next: &Value,
    ) -> Result<(), PersistenceError> {
        if let Some(old) = previous {
            self.before = add(self.before, remaining(old, next)?)?;
        }
        self.after = add(self.after, remaining(next, next)?)?;
        Ok(())
    }

    pub(super) fn observe_counters(
        &mut self,
        previous: Option<&Row>,
        next: &Row,
    ) -> Result<(), PersistenceError> {
        if let Some(old) = previous {
            self.before = add(self.before, task_counters(old)?)?;
        }
        self.after = add(self.after, task_counters(next)?)?;
        Ok(())
    }

    pub(in crate::task) fn apply(self, total: u64) -> Result<u64, PersistenceError> {
        replace(total, self.before, self.after)
    }
}

fn remaining(document: &Value, full: &Value) -> Result<u64, PersistenceError> {
    if !matches!(
        document.get("state").and_then(Value::as_str),
        Some("queued" | "running" | "uncertain")
    ) {
        return Ok(0);
    }
    let frozen = document.get("frozen").filter(|value| !value.is_null());
    let captured = if frozen.is_none() { MAX_TASK_INPUTS } else { 0 };
    // The compact prior row contains only a count. The immutable prefix in
    // the incoming document is checked in this same transaction by history.
    let mut published = 0;
    let mut terminal = InvocationRequest::MAX_INPUTS;
    if let Some(saved) = frozen.and_then(|start| start.get("reports")) {
        let reports = full
            .pointer("/frozen/reports")
            .and_then(Value::as_array)
            .ok_or_else(invalid)?;
        let len = match saved.as_u64() {
            Some(count) => usize::try_from(count).map_err(|_| invalid())?,
            None => saved.as_array().ok_or_else(invalid)?.len(),
        };
        let prefix = reports.get(..len).ok_or_else(invalid)?;
        // An uncertain terminal may already have published all of its
        // outputs. Keep evidence for the hold without funding a second terminal.
        if prefix
            .last()
            .and_then(|report| report.pointer("/kind/type"))
            .and_then(Value::as_str)
            == Some("terminal")
        {
            terminal = 0;
            published = NAMED_OUTPUTS;
        } else {
            published = prefix
                .iter()
                .filter(|report| {
                    report.pointer("/kind/type").and_then(Value::as_str) == Some("output")
                })
                .count();
        }
    }
    // The original terminal can be uncertain and still name every output.
    // Protect the independent resolution and the initial wake at binding,
    // before staging. Existing entries have no such authority or debit.
    let peer = if document.pointer("/frozen/peer").is_some() {
        let wake = usize::from(document.get("state").and_then(Value::as_str) == Some("running"));
        MAX_TASK_INPUTS.checked_add(wake).ok_or_else(invalid)?
    } else {
        0
    };
    let slots = NAMED_OUTPUTS
        .checked_sub(published)
        .and_then(|n| n.checked_add(captured))
        .and_then(|n| n.checked_add(terminal))
        .and_then(|n| n.checked_add(peer))
        .and_then(|n| n.checked_add(1))
        .ok_or_else(invalid)?;
    u64::try_from(slots)
        .ok()
        .and_then(|n| n.checked_mul(PAIR))
        .ok_or_else(invalid)
}

// Decimal counters expand even on a heartbeat. Reserve their unoccupied
// digits, including those on rows skipped by a partial update.
fn digits(value: u64) -> u64 {
    19_u64.saturating_sub(u64::from(value.checked_ilog10().unwrap_or_default()))
}

fn task_counters(row: &Row) -> Result<u64, PersistenceError> {
    let task = &row.document;
    if !matches!(
        task.get("state").and_then(Value::as_str),
        Some("queued" | "running" | "uncertain")
    ) || task.get("stop_requested").is_none()
    {
        return Ok(0);
    }
    let mut room = digits(row.generation);
    // Runtime pays for the growing request itself. The live work index
    // also stores this task's retry time, including non-earliest retries.
    if let Some(time) = super::peer::due(row) {
        room = add(room, digits(time))?;
    }
    if let Some(facts) = &row.facts {
        room = add(room, digits(facts.bytes))?;
    }
    // A prepared task can return to the queue and later enter. The
    // reserved start covers installing its first clock and authorization.
    for field in ["/state", "/frozen/execution_duration", "/frozen/reports"] {
        if let Some(value) = task.pointer(field) {
            let size = serde_json::to_vec(value)?.len() as u64;
            room = add(room, 128_u64.checked_sub(size).ok_or_else(invalid)?)?;
        }
    }
    Ok(room)
}

pub(in crate::task) fn workflow_counters(
    snapshot: &WorkflowSnapshot,
) -> Result<u64, PersistenceError> {
    // The same due time appears in the snapshot and the discovery header.
    let peer = snapshot
        .activity
        .wakes
        .and_then(|times| times.peer)
        .map_or(0, |time| digits(time.get()));
    let mut room = add(peer, peer)?;
    if snapshot
        .work_index
        .as_ref()
        .and_then(|value| value.pointer("/0/live"))
        .and_then(Value::as_object)
        .is_none_or(serde_json::Map::is_empty)
    {
        return Ok(room);
    }
    // Generation is present on the header, workflow, runtime document and
    // release index. The first three also record the last update time.
    for value in [
        snapshot.generation,
        snapshot.generation,
        snapshot.generation,
        snapshot.generation,
        snapshot.updated_at.get(),
        snapshot.updated_at.get(),
        snapshot.updated_at.get(),
        snapshot.task_bytes,
        snapshot.reserved_bytes,
        u64::from(snapshot.reserved_receipts),
        snapshot.unentered_output_bytes,
    ] {
        room = add(room, digits(value))?;
    }
    for field in [
        "state",
        "active_execution_ms",
        "decision_generation",
        "committed_allowance",
    ] {
        if let Some(value) = snapshot.document.get(field) {
            let size = serde_json::to_vec(value)?.len() as u64;
            room = add(room, 1024_u64.checked_sub(size).ok_or_else(invalid)?)?;
        }
    }
    Ok(room)
}

// Only conversion and full account verification need to walk the original
// physical rows. Normal commits charge just the rows that actually changed.
pub(in crate::task) fn counters(
    read: &redb::ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<u64, PersistenceError> {
    let mut bytes = workflow_counters(snapshot)?;
    let table = read
        .open_table(crate::schema::TASK_ROWS)
        .map_err(error::redb)?;
    let prefix = super::prefix(&snapshot.workflow);
    for entry in table.range(prefix.as_str()..).map_err(error::redb)? {
        let (key, value) = entry.map_err(error::redb)?;
        let Some(id) = key.value().strip_prefix(&prefix) else {
            break;
        };
        let row = super::row(value.value(), &snapshot.workflow, snapshot.generation, id)?;
        bytes = add(bytes, task_counters(&row)?)?;
    }
    Ok(bytes)
}

pub(in crate::task) fn inventory(
    read: &redb::ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<u64, PersistenceError> {
    let mut bytes = 0;
    references::visit(read, snapshot, |_, document| {
        bytes = add(bytes, remaining(document, document)?)?;
        Ok(())
    })?;
    Ok(bytes)
}
