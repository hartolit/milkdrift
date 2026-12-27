//! Keep enough room to publish a busy retry or a changed blocking reason
//! after unrelated writers have used all unreserved space. Charge only the
//! unoccupied portion. Otherwise replacing a short reason with a longer
//! one would require new capacity while the task is already committed.
#![deny(clippy::arithmetic_side_effects)]

use crate::RuntimeError;
use milkdrift_persistence::WorkflowActivity;
use serde_json::Value;

// A runtime diagnostic is truncated at 4 KiB. Escaped ASCII control
// characters need six JSON bytes per source byte.
pub(in crate::tasks) const REASON: u64 = 6 * 4096 + 2;
// Optional ready order, contention times, reason digest and length,
// invocation state, stop flag, definition charges and clock. All timestamps fit in 20 digits.
pub(in crate::tasks) const POSITION: u64 = 1024;
pub(in crate::tasks) const ENTRY: u64 = super::MAX_DISPATCH_BYTES as u64 + 8192;

fn invalid() -> RuntimeError {
    RuntimeError::InvalidHistory("invalid scheduling reservation".into())
}

pub(in crate::tasks) fn credit(
    index: &Value,
    activity: &WorkflowActivity,
) -> Result<u64, RuntimeError> {
    let live = index
        .pointer("/0/live")
        .and_then(Value::as_object)
        .ok_or_else(invalid)?;
    if live.is_empty() {
        return Ok(0);
    }
    // Activity is stored twice, in the header and in the workflow. A
    // runtime wait can also occupy a third copy in the workflow document.
    let used = u64::try_from(serde_json::to_vec(activity)?.len()).map_err(|_| invalid())?;
    let question =
        u64::try_from(serde_json::to_vec(&activity.wait_question)?.len()).map_err(|_| invalid())?;
    let header = (REASON + 1024)
        .checked_sub(used)
        .and_then(|remaining| remaining.checked_mul(2))
        .and_then(|remaining| remaining.checked_add(REASON.checked_sub(question)?))
        .ok_or_else(invalid)?;
    // A retry can turn into a durable owner question, with an immutable
    // decision and a new checkpoint. Further retries require explicit resume.
    let wait = if activity.wait_question.is_none() {
        8192
    } else {
        0
    };
    let header = header.checked_add(wait).ok_or_else(invalid)?;
    live.values().try_fold(header, |total, work| {
        let reason = work
            .get("reason_bytes")
            .map_or(Some(4), Value::as_u64)
            .ok_or_else(invalid)?;
        let bytes = u64::try_from(serde_json::to_vec(work)?.len()).map_err(|_| invalid())?;
        // Each live predicate can replace null with a terminal state.
        // Names and producer identities are immutable absent another edit.
        // An erased predicate releases its own storage.
        let predicates = work
            .pointer("/stage/queued/readiness")
            .and_then(Value::as_array);
        let width = predicates
            .into_iter()
            .flatten()
            .try_fold(0_u64, |sum, need| {
                let bytes =
                    u64::try_from(serde_json::to_vec(need)?.len()).map_err(|_| invalid())?;
                let room = if need
                    .pointer("/output/2")
                    .or_else(|| need.pointer("/success/1"))
                    .or_else(|| need.pointer("/settlement/1"))
                    .is_some_and(Value::is_null)
                {
                    7
                } else if need.pointer("/supplied/1") == Some(&Value::Bool(true)) {
                    1
                } else {
                    0
                };
                sum.checked_add(bytes)
                    .and_then(|n| n.checked_add(room))
                    .ok_or_else(invalid)
            })?;
        // Entry adds the final authorization, clock and durable proof even
        // after a prepared start has returned to the queue. Cover the
        // dispatch ceiling plus its proof, bounded invocation identity and
        // the compact operation comparison published at the same entry.
        let entry = if work.pointer("/stage/queued").is_some()
            || work
                .pointer("/stage/frozen/accounted_at")
                .is_some_and(Value::is_null)
        {
            ENTRY
        } else {
            0
        };
        POSITION
            .checked_add(width)
            .and_then(|n| n.checked_add(entry))
            .and_then(|n| n.checked_sub(bytes))
            .and_then(|n| n.checked_add(REASON.checked_sub(reason)?))
            .and_then(|n| n.checked_add(total))
            .ok_or_else(invalid)
    })
}
