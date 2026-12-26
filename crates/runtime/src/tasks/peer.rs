//! The workflow can ask the original peer about an accepted operation.
//! Lookup never creates a new dispatch, even if the answer is a miss.

mod lookup;
mod proof;
pub use lookup::PeerLookup;

use super::{TaskRecord, TaskResult, TaskRuntime, TaskState, duration};
use crate::{ExecutionDispatch, RuntimeError};
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_capability::{InvocationEvent, TerminalStatus};
use milkdrift_persistence::TimestampMillis;
use serde::{Deserialize, Serialize};

/// Maximum observations checked during a single peer lookup.
pub const MAX_PEER_PROOF_EVENTS: usize = 256;
/// Maximum encoded event bytes before materializing any late outputs.
pub const MAX_PEER_PROOF_BYTES: usize = 262_144;
pub(super) const RESERVE: u64 = 262_144;

/// The peer adapter supplies these exact facts before staging the first input.
/// The digest covers the original authorization, content and deadline.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerBinding {
    /// Target peer identity from the accepted descriptor.
    pub peer: String,
    /// Configured originating peer identity.
    pub caller: String,
    /// Original peer idempotency key.
    pub request: String,
    /// Canonical digest sent with that key.
    pub request_digest: String,
    /// Workflow dispatch invocation identity.
    pub invocation: String,
    /// Execution deadline recorded by the request issuer.
    pub deadline_unix_ms: u64,
    /// Catalog selected when constructing the request.
    pub catalog_generation: u64,
    /// Local revision of the selected peer capability.
    pub registration_generation: u64,
}

/// Response to authenticated observation of a saved peer request.
/// Only the peer adapter can establish the underlying transport facts.
#[derive(Debug)]
pub enum PeerObservationProof {
    /// No terminal proof was obtained. A lookup miss can race submission.
    Pending,
    /// The peer supplied an incompatible identity or outcome.
    Conflict {
        /// Digest of the competing evidence for later investigation.
        observed_digest: String,
    },
    /// A correlated terminal record with original observation identities.
    Terminal {
        /// Exact request verified against the peer.
        binding: PeerBinding,
        /// Stable remote execution identity.
        execution: String,
        /// Full hot sequence or ordered archived outputs and final event.
        events: Vec<InvocationEvent>,
        /// The peer compacted earlier progress observations.
        archived: bool,
        /// Content necessary to use the result could not be materialized.
        missing: bool,
    },
}

/// A late observation supplements the original uncertain report.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerResolution {
    /// Remote execution that owns the terminal.
    pub execution: String,
    /// Remote sequence of the terminal.
    pub sequence: u64,
    /// Whether this observation used a compacted record.
    pub archived: bool,
    /// Same identity for hot and archived views of the outputs and terminal.
    pub proof_digest: String,
    /// Original operation outcome, even when output content expired.
    pub status: TerminalStatus,
    /// Present only when all referenced content is available.
    pub result: Option<TaskResult>,
    /// Time the workflow admitted the observation.
    pub recorded_at: TimestampMillis,
}

/// Bounded observation state attached to one immutable external entry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerRecovery {
    /// Durable request identity acknowledged before peer contact.
    pub binding: PeerBinding,
    /// Number of automatic observations consumed, including failed lookups.
    pub attempts: u8,
    /// Next observation time while uncertain. None parks automatic recovery.
    pub retry_at: Option<TimestampMillis>,
    /// First contradictory proof. It cannot replace an accepted resolution.
    pub dispute: Option<String>,
    /// First terminal proof for the operation.
    pub resolution: Option<PeerResolution>,
}

impl TaskRecord {
    /// Read the usable outcome without changing any report of earlier uncertainty.
    #[must_use]
    pub fn effective_result(&self) -> Option<&TaskResult> {
        if let Some(resolution) = self
            .frozen
            .as_ref()
            .and_then(|s| s.peer.as_ref())
            .and_then(|p| p.resolution.as_ref())
        {
            return resolution.result.as_ref();
        }
        self.result.as_ref()
    }

    pub(super) fn peer_due(&self) -> Option<TimestampMillis> {
        if self.state != TaskState::Uncertain {
            return None;
        }
        self.frozen.as_ref()?.peer.as_ref()?.retry_at
    }
}

impl PeerBinding {
    fn check(&self, dispatch: &ExecutionDispatch) -> Result<(), RuntimeError> {
        let selection = dispatch.resolution();
        if selection
            .peer()
            .is_none_or(|peer| peer.as_str() != self.peer)
            || selection.descriptor_revision() != self.registration_generation
            || dispatch.request().invocation().as_str() != self.invocation
            || self.request != format!("request:{}", self.invocation)
            || self.caller == self.peer
            || self.caller.is_empty()
            || self.caller.len() > 128
            || self.caller.chars().any(char::is_control)
            || self.deadline_unix_ms == 0
            || self.catalog_generation == 0
            || !milkdrift_contracts::is_canonical_blake3_digest(&self.request_digest)
        {
            return Err(invalid("peer request does not match the entered dispatch"));
        }
        Ok(())
    }
}

impl TaskRuntime {
    pub(super) fn bind_peer(
        &self,
        id: &WorkflowId,
        task_id: &TaskId,
        dispatch: &ExecutionDispatch,
        binding: PeerBinding,
    ) -> Result<(), RuntimeError> {
        binding.check(dispatch)?;
        let _guard = self
            .gate
            .lock()
            .map_err(|_| invalid("peer handoff lock unavailable"))?;
        let mut workflow = self.attempt_workflow(id, task_id)?;
        let now = self.clock.now()?;
        duration::accrue(&mut workflow, now)?;
        if now.get() >= binding.deadline_unix_ms || duration::remaining(&workflow) == 0 {
            return Err(invalid("peer handoff expired before staging"));
        }
        let task = workflow
            .tasks
            .get_mut(task_id)
            .filter(|t| t.state == TaskState::Running && !t.stop_requested)
            .ok_or_else(|| invalid("peer handoff requires a running task"))?;
        let start = task
            .frozen
            .as_mut()
            .filter(|s| {
                s.entered && &s.dispatch == dispatch && s.reports.is_empty() && s.peer.is_none()
            })
            .ok_or_else(|| invalid("missing or already bound peer dispatch"))?;
        start.peer = Some(PeerRecovery {
            binding,
            attempts: 0,
            retry_at: Some(TimestampMillis::new(0)),
            dispute: None,
            resolution: None,
        });
        let prior = self.advance(&mut workflow)?;
        self.save(&workflow, Some(prior), None)?;
        Ok(())
    }
}

fn invalid(message: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::InvalidTransition(message.to_string())
}
