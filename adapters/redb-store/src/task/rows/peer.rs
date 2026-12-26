//! A binding can accompany only the handoff of a newly entered invocation.
//! Runtime authenticates the observation. This writer keeps its coordinates
//! and the original uncertain history intact across later task updates.
use super::{PersistenceError, Row, WorkflowSnapshot, bounds, error};
use milkdrift_capability::{ArtifactReference, PeerId};
use milkdrift_contracts::is_canonical_blake3_digest;
use milkdrift_peer_protocol::{PeerExecutionId, ServingCaller};
use milkdrift_persistence::serving_invocation_identity;
use milkdrift_workspace::{ArtifactId, CausalReference, ContentDigest};
use redb::WriteTransaction;
use serde::Deserialize;
use serde_json::Value;

fn invalid() -> PersistenceError {
    bounds("peer evidence differs from its entered task")
}

fn recovery(row: &Row) -> Option<&Value> {
    row.document.pointer("/frozen/peer")
}

pub(super) fn require_unbound(row: &Row) -> Result<(), PersistenceError> {
    if row.awaiting_peer || recovery(row).is_some() {
        return Err(error::corruption("unexpected historical peer evidence"));
    }
    Ok(())
}

fn state(row: &Row) -> Option<&str> {
    row.document.get("state").and_then(Value::as_str)
}

pub(super) fn due(row: &Row) -> Option<u64> {
    if state(row) != Some("uncertain") {
        return None;
    }
    recovery(row)?.get("retry_at")?.as_u64()
}

// Partial writes leave other due tasks untouched. A new earlier time
// must come from the supplied rows and removing a time must touch its
// owner. A full inventory compares the exact earliest time.
#[derive(Default)]
pub(super) struct WakeChange {
    before: Option<u64>,
    after: Option<u64>,
}

fn wake(snapshot: &WorkflowSnapshot) -> Option<u64> {
    Some(snapshot.activity.wakes?.peer?.get())
}

impl WakeChange {
    pub(super) fn observe(&mut self, previous: Option<&Row>, next: &Row) {
        self.before = self.before.into_iter().chain(previous.and_then(due)).min();
        self.after = self.after.into_iter().chain(due(next)).min();
    }

    pub(super) fn matches(
        &self,
        previous: Option<&WorkflowSnapshot>,
        next: &WorkflowSnapshot,
        complete: bool,
    ) -> bool {
        let current = wake(next);
        if complete {
            return self.after == current;
        }
        let prior = previous.and_then(wake);
        match current {
            None => self.after.is_none() && self.before == prior,
            Some(new) if prior.is_none_or(|old| new < old) => self.after == current,
            Some(new) => {
                (current == prior || self.before == prior)
                    && self.after.is_none_or(|changed| new <= changed)
            }
        }
    }
}

fn entered(row: &Row) -> bool {
    row.document.pointer("/frozen/entered") == Some(&Value::Bool(true))
}

fn handoff(row: &Row) -> bool {
    state(row) == Some("running")
        && entered(row)
        && row.document.get("stop_requested") != Some(&Value::Bool(true))
        && row
            .document
            .pointer("/frozen/dispatch/resolution/peer")
            .is_some_and(Value::is_string)
        && row
            .document
            .pointer("/frozen/reports")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
        && row.document.get("result").is_some_and(Value::is_null)
}

fn attempts(peer: &Value) -> Result<u64, PersistenceError> {
    peer.get("attempts")
        .and_then(Value::as_u64)
        .filter(|n| *n <= 3)
        .ok_or_else(invalid)
}

fn fact<'a>(peer: &'a Value, name: &str) -> Option<&'a Value> {
    peer.get(name).filter(|v| !v.is_null())
}

fn digest(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|text| text.parse::<ContentDigest>().is_ok())
}

fn binding(row: &Row, value: &Value) -> Result<(), PersistenceError> {
    let dispatch = row
        .document
        .pointer("/frozen/dispatch")
        .ok_or_else(invalid)?;
    let invocation = value
        .get("invocation")
        .and_then(Value::as_str)
        .ok_or_else(invalid)?;
    let caller = value
        .get("caller")
        .and_then(Value::as_str)
        .ok_or_else(invalid)?;
    if value.as_object().is_none_or(|fields| fields.len() != 8)
        || !value
            .get("request_digest")
            .and_then(Value::as_str)
            .is_some_and(is_canonical_blake3_digest)
        || caller.is_empty()
        || caller.len() > 128
        || caller.chars().any(char::is_control)
        || value
            .get("peer")
            .and_then(Value::as_str)
            .is_none_or(|peer| peer.is_empty() || peer == caller)
        || value.get("request").and_then(Value::as_str) != Some(&format!("request:{invocation}"))
        || [
            "catalog_generation",
            "registration_generation",
            "deadline_unix_ms",
        ]
        .iter()
        .any(|name| {
            value
                .get(name)
                .and_then(Value::as_u64)
                .is_none_or(|n| n == 0)
        })
        || value.get("invocation") != dispatch.pointer("/request/invocation")
        || value.get("peer") != dispatch.pointer("/resolution/peer")
        || value.get("registration_generation")
            != dispatch.pointer("/resolution/descriptor_revision")
    {
        return Err(invalid());
    }
    Ok(())
}

fn resolution(row: &Row, value: &Value) -> Result<(), PersistenceError> {
    let status = value.get("status").and_then(Value::as_str);
    let result = value.get("result").ok_or_else(invalid)?;
    if value.as_object().is_none_or(|fields| fields.len() != 7)
        || !matches!(
            (status, state(row)),
            (Some("success"), Some("completed" | "failed"))
                | (Some("failure" | "rejected"), Some("failed"))
                | (Some("cancelled"), Some("stopped"))
        )
        || result.is_null() && state(row) == Some("completed")
        || !value.get("archived").is_some_and(Value::is_boolean)
        || value
            .get("execution")
            .and_then(Value::as_str)
            .is_none_or(|id| id.is_empty() || id.len() > 128)
        || value
            .get("sequence")
            .and_then(Value::as_u64)
            .is_none_or(|n| n == 0)
        || !value.get("proof_digest").is_some_and(digest)
        || !value.get("recorded_at").is_some_and(Value::is_u64)
        || value.get("recorded_at") != row.document.get("ended_at")
        || !result.is_null()
            && (result.pointer("/terminal/status") != value.get("status")
                || result.get("recorded_at") != value.get("recorded_at")
                || !result.get("outputs").is_some_and(Value::is_object))
        || row
            .document
            .get("result")
            .filter(|v| !v.is_null())
            .is_some_and(|earlier| {
                earlier.pointer("/terminal/status").and_then(Value::as_str) != Some("uncertain")
            })
    {
        return Err(invalid());
    }
    if !result.is_null() {
        let outputs = result
            .get("outputs")
            .and_then(Value::as_object)
            .ok_or_else(invalid)?;
        let terminal = result
            .pointer("/terminal/outputs")
            .and_then(Value::as_array)
            .ok_or_else(invalid)?;
        // A resolution owns a single set of link credits. The terminal
        // must identify only outputs included in that checked set.
        if outputs.len() > milkdrift_blueprint::MAX_TASK_INPUTS
            || terminal.len() > milkdrift_capability::InvocationRequest::MAX_INPUTS
            || terminal
                .iter()
                .any(|reference| !outputs.values().any(|named| named == reference))
        {
            return Err(invalid());
        }
    }
    Ok(())
}

pub(super) fn validate(row: &Row) -> Result<(), PersistenceError> {
    if row.awaiting_peer && (!handoff(row) || recovery(row).is_some()) {
        return Err(invalid());
    }
    let Some(peer) = recovery(row) else {
        return Ok(());
    };
    binding(row, peer.get("binding").ok_or_else(invalid)?)?;
    let count = attempts(peer)?;
    let dispute = peer.get("dispute").ok_or_else(invalid)?;
    let resolved = peer.get("resolution").ok_or_else(invalid)?;
    let due = peer.get("retry_at").ok_or_else(invalid)?;
    if !entered(row)
        || peer.as_object().is_none_or(|fields| fields.len() != 5)
        || !dispute.is_null() && !digest(dispute)
        || !due.is_null()
            && (!due.is_u64() || count == 3 || !resolved.is_null() || !dispute.is_null())
    {
        return Err(invalid());
    }
    if !resolved.is_null() {
        resolution(row, resolved)?;
    }
    Ok(())
}

// A late reference does not consume another publication allowance. The
// transfer must have already committed the claimed content and provenance.
fn transferred(write: &WriteTransaction, peer: &Value) -> Result<(), PersistenceError> {
    let Some(outputs) = peer
        .pointer("/resolution/result/outputs")
        .and_then(Value::as_object)
    else {
        return Ok(());
    };
    let target = PeerId::deserialize(peer.pointer("/binding/peer").ok_or_else(invalid)?)
        .map_err(|_| invalid())?;
    let caller = PeerId::deserialize(peer.pointer("/binding/caller").ok_or_else(invalid)?)
        .map_err(|_| invalid())?;
    let execution =
        PeerExecutionId::deserialize(peer.pointer("/resolution/execution").ok_or_else(invalid)?)
            .map_err(|_| invalid())?;
    let producer = CausalReference::PeerClaim {
        peer: target.clone(),
        reference: Box::new(CausalReference::HostInvocation {
            host: target.clone(),
            invocation: serving_invocation_identity(
                &target,
                &ServingCaller::peer(&target, &caller),
                &execution,
            )?,
        }),
    };
    for output in outputs.values() {
        let claimed = ArtifactReference::deserialize(output).map_err(|_| invalid())?;
        let id = ArtifactId::new(claimed.identity()).map_err(|_| invalid())?;
        let stored = crate::artifact::metadata_in_transaction(write, &id)?.ok_or_else(invalid)?;
        let reference = stored.reference();
        if claimed.digest() != reference.digest().to_hex()
            || claimed.media_type() != Some(reference.media_type().as_str())
            || claimed.size_bytes() != Some(reference.size_bytes())
            || stored.provenance().producer() != &producer
        {
            return Err(bounds("peer output differs from the committed transfer"));
        }
    }
    Ok(())
}

pub(super) fn transition(
    write: &WriteTransaction,
    previous: Option<&Row>,
    next: &mut Row,
) -> Result<(), PersistenceError> {
    next.awaiting_peer = recovery(next).is_none()
        && handoff(next)
        && previous.is_none_or(|old| !entered(old) || old.awaiting_peer);
    validate(next)?;
    let before = previous.and_then(recovery);
    let Some(after) = recovery(next) else {
        return if before.is_none() {
            Ok(())
        } else {
            Err(invalid())
        };
    };
    let previous = previous.ok_or_else(invalid)?;
    let count = attempts(after)?;
    let Some(before) = before else {
        if !previous.awaiting_peer
            || !handoff(next)
            || count != 0
            || after.get("retry_at").and_then(Value::as_u64) != Some(0)
            || fact(after, "resolution").is_some()
            || fact(after, "dispute").is_some()
        {
            return Err(bounds(
                "peer binding must follow entry and precede staging or reports",
            ));
        }
        return Ok(());
    };
    let prior_count = attempts(before)?;
    let resolved = fact(before, "resolution");
    let disputed = fact(before, "dispute");
    if before.get("binding") != after.get("binding")
        || resolved.is_some() && resolved != fact(after, "resolution")
        || disputed.is_some() && before != after
        || disputed.is_none()
            && fact(after, "dispute").is_some()
            && (resolved != fact(after, "resolution")
                || resolved.is_none() && state(previous) != Some("uncertain"))
        || count != prior_count
            && (resolved.is_some()
                || state(previous) != Some("uncertain")
                || Some(count) != prior_count.checked_add(1))
        || count == prior_count
            && before.get("retry_at") != after.get("retry_at")
            && fact(after, "resolution").is_none()
            && fact(after, "dispute").is_none()
    {
        return Err(bounds(
            "an accepted peer binding, retry or proof cannot change",
        ));
    }
    // The immutable history writer compares the earlier bytes. Require
    // exactly that prefix here, even if a crash left no terminal at all.
    if state(previous) == Some("uncertain") || resolved.is_some() {
        let reports = next
            .document
            .pointer("/frozen/reports")
            .and_then(Value::as_array)
            .ok_or_else(invalid)?;
        if previous
            .document
            .pointer("/frozen/reports")
            .and_then(Value::as_u64)
            != Some(reports.len() as u64)
            || previous.document.get("result").and_then(Value::as_bool)
                != Some(fact(&next.document, "result").is_some())
            || (state(next) == Some("uncertain")) != fact(after, "resolution").is_none()
            || resolved.is_some() && state(previous) != state(next)
        {
            return Err(invalid());
        }
        if resolved.is_none() && fact(after, "resolution").is_some() {
            transferred(write, after)?;
        }
    } else if resolved != fact(after, "resolution") {
        return Err(bounds("a late peer resolution requires an uncertain task"));
    }
    Ok(())
}
