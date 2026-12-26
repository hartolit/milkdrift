//! An uncertain local terminal is a record of what was known at the time.
//! Compare the peer's original sequence without inserting it into that log.
use super::{
    MAX_PEER_PROOF_BYTES, MAX_PEER_PROOF_EVENTS, PeerObservationProof, PeerRecovery,
    PeerResolution, RESERVE, TaskRecord, TaskResult, TaskState, TimestampMillis, invalid,
};
use crate::{
    FrozenTaskStart, RuntimeError,
    tasks::{capacity, effects},
};
use milkdrift_capability::{InvocationEvent, TerminalStatus};
use std::collections::BTreeMap;

enum Finding {
    Pending,
    Conflict(String),
    Resolved(Box<PeerResolution>),
}

impl PeerRecovery {
    pub(in crate::tasks) fn check(
        &self,
        task: &TaskRecord,
        start: &FrozenTaskStart,
    ) -> Result<(), RuntimeError> {
        self.binding.check(&start.dispatch)?;
        if !start.entered
            || self.attempts > 3
            || self.retry_at.is_some()
                && (self.attempts == 3 || self.dispute.is_some() || self.resolution.is_some())
            || self.dispute.as_deref().is_some_and(|d| !digest(d))
            || u64::try_from(serde_json::to_vec(self)?.len()).map_err(invalid)? > RESERVE
        {
            return Err(invalid("invalid peer recovery record"));
        }
        if let Some(resolution) = &self.resolution {
            let time = resolution.recorded_at;
            if !digest(&resolution.proof_digest)
                || resolution.execution.is_empty()
                || resolution.execution.len() > 128
                || resolution.sequence == 0
                || resolution.status == TerminalStatus::Uncertain
                || task.ended_at != Some(time)
                || start
                    .execution_duration
                    .as_ref()
                    .is_none_or(|clock| clock.accounted_at != time)
                || task
                    .result
                    .as_ref()
                    .is_some_and(|prior| prior.terminal.status() != TerminalStatus::Uncertain)
                || resolution.result.as_ref().is_some_and(|r| {
                    r.recorded_at != time || r.terminal.status() != resolution.status
                })
                || resolution.outcome(start).0 != task.state
            {
                return Err(invalid(
                    "peer resolution contradicts the original operation",
                ));
            }
        }
        Ok(())
    }

    fn evaluate(
        &self,
        start: &FrozenTaskStart,
        proof: PeerObservationProof,
        now: TimestampMillis,
    ) -> Result<Finding, RuntimeError> {
        let (binding, execution, events, archived, missing) = match proof {
            PeerObservationProof::Pending => return Ok(Finding::Pending),
            PeerObservationProof::Conflict { observed_digest } => {
                if !digest(&observed_digest) {
                    return Err(invalid("invalid competing digest"));
                }
                return Ok(Finding::Conflict(observed_digest));
            }
            PeerObservationProof::Terminal {
                binding,
                execution,
                events,
                archived,
                missing,
            } => (binding, execution, events, archived, missing),
        };
        if events.len() > MAX_PEER_PROOF_EVENTS
            || serde_json::to_vec(&events)?.len() > MAX_PEER_PROOF_BYTES
            || execution.is_empty()
            || execution.len() > 128
        {
            return Err(invalid("peer proof exceeds the task evidence window"));
        }
        let Some((last, observations)) = events.split_last() else {
            return Ok(Finding::Pending);
        };
        let Some(terminal) = last.kind().terminal() else {
            return Ok(Finding::Pending);
        };
        if terminal.status() == TerminalStatus::Uncertain {
            return Ok(Finding::Pending);
        }
        let evidence = events
            .iter()
            .filter(|e| e.kind().output().is_some() || e.kind().terminal().is_some())
            .collect::<Vec<_>>();
        let proof_digest =
            blake3::hash(&serde_json::to_vec(&(&binding, &execution, evidence))?).to_string();
        let conflict = || Ok(Finding::Conflict(proof_digest.clone()));
        if binding != self.binding || !matches_sequence(&events, start, archived) {
            return conflict();
        }
        // A peer may allow a larger terminal or more outputs than a task
        // can retain. Consume a lookup attempt without accepting partial proof.
        if capacity::validate_retained_reports(&events).is_err() {
            return Ok(Finding::Pending);
        }
        let mut outputs = BTreeMap::new();
        for event in observations {
            if let Some((name, reference)) = event.kind().output() {
                if outputs.insert(name.to_owned(), reference.clone()).is_some() {
                    return conflict();
                }
            } else if archived || event.kind().terminal().is_some() {
                return conflict();
            }
        }
        if terminal
            .outputs()
            .iter()
            .any(|r| !outputs.values().any(|output| output == r))
        {
            return conflict();
        }
        if let Some(accepted) = &self.resolution {
            return if accepted.proof_digest == proof_digest {
                Ok(Finding::Pending)
            } else {
                conflict()
            };
        }
        let resolution = PeerResolution {
            execution,
            sequence: last.sequence(),
            archived,
            proof_digest,
            status: terminal.status(),
            result: (!missing).then(|| TaskResult {
                terminal: terminal.clone(),
                outputs,
                recorded_at: now,
            }),
            recorded_at: now,
        };
        // Keep room for a later dispute even with a full output map.
        let candidate = Self {
            retry_at: None,
            dispute: Some("0".repeat(64)),
            resolution: Some(resolution.clone()),
            ..self.clone()
        };
        if u64::try_from(serde_json::to_vec(&candidate)?.len()).map_err(invalid)? > RESERVE {
            return Ok(Finding::Pending);
        }
        Ok(Finding::Resolved(Box::new(resolution)))
    }
}

fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn matches_sequence(events: &[InvocationEvent], start: &FrozenTaskStart, archived: bool) -> bool {
    let mut previous = 0u64;
    for event in events {
        if event.invocation() != start.dispatch.request().invocation()
            || event.sequence() <= previous
            || !archived && event.sequence() != previous.saturating_add(1)
        {
            return false;
        }
        previous = event.sequence();
    }
    start.reports.iter().all(|old| {
        old.kind()
            .terminal()
            .is_some_and(|t| t.status() == TerminalStatus::Uncertain)
            || old.sequence() < previous
                && (archived && old.kind().output().is_none() || events.contains(old))
    })
}

impl PeerResolution {
    fn outcome(&self, start: &FrozenTaskStart) -> (TaskState, Option<String>) {
        if let Some(result) = &self.result {
            return effects::terminal_outcome(&start.definition, result);
        }
        let state = if self.status == TerminalStatus::Cancelled {
            TaskState::Stopped
        } else {
            TaskState::Failed
        };
        (
            state,
            Some("The peer confirmed the outcome but its output content is unavailable.".into()),
        )
    }
}

pub(super) fn observe(
    task: &mut TaskRecord,
    proof: PeerObservationProof,
    now: TimestampMillis,
    automatic: bool,
) -> Result<bool, RuntimeError> {
    let start = task
        .frozen
        .as_mut()
        .ok_or_else(|| invalid("missing peer start"))?;
    let prior = start
        .peer
        .as_ref()
        .ok_or_else(|| invalid("missing peer request"))?;
    if prior.dispute.is_some() {
        return Err(invalid(
            "conflicting peer evidence requires independent investigation",
        ));
    }
    let finding = prior.evaluate(start, proof, now)?;
    let outcome = match &finding {
        Finding::Resolved(resolution) => Some(resolution.outcome(start)),
        _ => None,
    };
    let recovery = start
        .peer
        .as_mut()
        .ok_or_else(|| invalid("peer binding lost"))?;
    if automatic && recovery.resolution.is_none() {
        recovery.attempts = recovery.attempts.saturating_add(1).min(3);
        recovery.retry_at = match recovery.attempts {
            1 => Some(TimestampMillis::new(now.get().saturating_add(1_000))),
            2 => Some(TimestampMillis::new(now.get().saturating_add(5_000))),
            _ => None,
        };
    }
    match finding {
        Finding::Pending => (),
        Finding::Conflict(digest) => {
            recovery.dispute = Some(digest);
            recovery.retry_at = None;
        }
        Finding::Resolved(resolution) => {
            recovery.resolution = Some(*resolution);
            recovery.retry_at = None;
        }
    }
    if let Some((state, reason)) = outcome {
        task.state = state;
        task.reason = reason;
        task.ended_at = Some(now);
        return Ok(true);
    }
    Ok(false)
}
