//! A check keeps one outstanding review and one coalesced request for fresher
//! evidence. Both travel with the workflow through the same guarded writes.
mod admission;
pub(super) mod context;
mod policy;
mod response;

use super::{TaskId, TaskRecord, TaskRuntime, TaskState, WorkflowId, WorkflowRecord};
use crate::RuntimeError;
use milkdrift_authority::ExecutionAuthorityBasis;
use milkdrift_blueprint::{TaskBatch, WorkflowDecision, WorkflowGrant};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

const MAX_OBSERVED: usize = 32;
const MAX_OPERATIONS: usize = 32;
const MAX_CHECKS: usize = 8;
const HISTORY: usize = 8;
const MAX_REASON: usize = 1024;

/// What a reviewer recommends. Only investigation and repair can add work.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AssessmentDisposition {
    /// Preserve the plan and await more evidence.
    Keep,
    /// Test an explanation with authorized future work.
    Investigate,
    /// Correct a settled failed task.
    Repair,
    /// Ask for a decision on this check.
    Ask,
    /// Recommend stopping this line of investigation.
    Stop,
    /// Request a fresh owner review of completion.
    ProposeFinish,
}

/// Structured response to a single frozen request. Its text never grants access.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AssessmentProposal {
    /// Suggested next step.
    pub disposition: AssessmentDisposition,
    /// Why this follows from the named observations.
    pub reason: String,
    /// Existing evidence from the source manifest.
    pub evidence: Vec<TaskId>,
    /// Changes at the source's frozen generation. Empty for advice alone.
    pub batch: TaskBatch,
}

/// The daemon's disposition and the work it actually accepted.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssessmentDecision {
    /// Response source or failed review task.
    pub source: TaskId,
    /// Accepted recommendation, conflict or refusal.
    pub disposition: String,
    /// Explanation retained at acceptance.
    pub reason: String,
    /// Publication whose read scope controls disclosure of a reviewer explanation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_artifact: Option<String>,
    /// Workflow generation of the decision.
    pub generation: u64,
    /// Daemon identities of newly accepted tasks.
    pub tasks: Vec<TaskId>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    stamp: String,
    state: TaskState,
    version: u64,
    entered: bool,
}

/// Ongoing permission and evidence for one explicitly selected check.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assessment {
    /// Capability selected at authorization.
    pub reviewer: String,
    /// Evidence explicitly made available by the owner.
    pub sources: Vec<TaskId>,
    /// Total admitted rounds, including feedback.
    pub rounds: u16,
    /// Owner ceiling. Spending survives changing direction.
    pub round_limit: u16,
    /// Consecutive rounds without substantiated progress.
    pub streak: u8,
    /// Maximum consecutive rounds without progress.
    pub stall_limit: u8,
    /// What this check is doing or waiting for.
    pub reason: String,
    /// Missing requirement when this check was last evaluated.
    pub gap: String,
    /// At most one outstanding review, even across a redirect.
    pub source: Option<TaskId>,
    /// Direction the next review will use.
    pub version: u64,
    /// Bounded recent outcomes. Earlier decisions remain in storage.
    pub decisions: VecDeque<AssessmentDecision>,
    grant: WorkflowGrant,
    enabled: bool,
    waiting: bool,
    dirty: bool,
    repair: bool,
    epoch: u64,
    launched: u64,
    observed: BTreeMap<TaskId, Observation>,
    operations: Vec<response::Operation>,
    // Redirect must remain available when there are more entered operations
    // than can be remembered. Future automation then needs a manual decision.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    operations_truncated: bool,
    // A replacement name can preserve the same missing verifier result.
    // Carry its spending forward only when the owner grants a new review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retired_requirement: Option<String>,
}

/// Prepared ordinary task. Control checks the execution grant and source access
/// before runtime checks the exact request again at the generation boundary.
pub struct AssessmentRequest {
    /// Workflow owning the check.
    pub id: WorkflowId,
    /// Exact current owner grant.
    pub authority: ExecutionAuthorityBasis,
    /// The one assessment task to authorize.
    pub batch: TaskBatch,
    check: String,
    key: String,
}

impl Assessment {
    pub(super) fn current(&self) -> bool {
        self.enabled && self.launched == self.epoch
    }

    /// Current state of this permission, independent of global workflow pauses.
    #[must_use]
    pub fn status(&self) -> &'static str {
        if !self.enabled {
            "disabled"
        } else if self.source.is_some() {
            "reviewing"
        } else if self.waiting {
            "waiting"
        } else if self.dirty {
            "pending"
        } else {
            "watching"
        }
    }

    pub(super) fn may_enter(&self) -> bool {
        self.current() && !self.waiting
    }

    fn due(&self) -> bool {
        self.enabled && self.dirty && !self.waiting && self.source.is_none()
    }

    fn wait(&mut self, reason: &str) {
        self.waiting = true;
        self.reason = bounded(reason);
    }

    fn wake(&mut self, generation: u64, reason: &str) {
        self.dirty = true;
        self.epoch = generation;
        self.repair = false;
        self.waiting = false;
        self.reason = bounded(reason);
    }

    fn decide(
        &mut self,
        source: TaskId,
        generation: u64,
        disposition: &str,
        reason: &str,
        tasks: Vec<TaskId>,
        response_artifact: Option<String>,
    ) {
        if self.decisions.len() == HISTORY {
            self.decisions.pop_back();
        }
        self.source = None;
        self.decisions.push_front(AssessmentDecision {
            source,
            response_artifact,
            generation,
            disposition: disposition.into(),
            reason: bounded(reason),
            tasks,
        });
    }

    // A due review can instead park on a missing right. An outstanding
    // review can add one immutable decision and its copy in the recent window.
    pub(super) fn remaining_bytes(&self) -> u64 {
        let open = self
            .observed
            .values()
            .filter(|o| !o.state.is_settled())
            .count();
        let wake = if self.due() || open != 0 { 8192 } else { 0 };
        let decision = if self.source.is_some() { 56 * 1024 } else { 0 };
        decision + wake + open as u64 * 1024
    }

    fn exhausted(&self) -> Option<&'static str> {
        if self.rounds >= self.round_limit {
            Some(
                "The review round allowance is spent. Inspect the evidence before authorizing more rounds.",
            )
        } else if self.streak >= self.stall_limit {
            Some(
                "Reviews have not resolved the evidence gap. Supply new evidence or change direction.",
            )
        } else {
            None
        }
    }
}

fn bounded(reason: &str) -> String {
    milkdrift_contracts::truncate_utf8(reason, MAX_REASON).to_owned()
}

fn invalid(message: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::InvalidTransition(message.to_string())
}

fn digest(value: &impl Serialize) -> Result<String, RuntimeError> {
    Ok(blake3::hash(&serde_json::to_vec(value)?)
        .to_hex()
        .to_string())
}

fn valid_digest(key: &str) -> bool {
    blake3::Hash::from_hex(key).is_ok() && !key.bytes().any(|b| b.is_ascii_uppercase())
}

impl WorkflowRecord {
    pub(super) fn assessment_roots(&self) -> impl Iterator<Item = &TaskId> {
        self.assessment
            .values()
            .flat_map(|p| p.observed.keys().chain(p.source.iter()))
    }

    pub(super) fn assessment_for(&self, source: &TaskId) -> Option<&Assessment> {
        self.assessment
            .values()
            .find(|p| p.source.as_ref() == Some(source))
    }

    pub(super) fn assessment_due(&self) -> bool {
        !self.held() && self.assessment.values().any(Assessment::due)
    }

    pub(super) fn assessment_pins(&self) -> impl Iterator<Item = &TaskId> {
        self.assessment_roots()
            .chain(self.assessment.values().flat_map(|p| &p.sources))
    }

    pub(super) fn check_assessments(&self) -> Result<(), RuntimeError> {
        let mut outstanding = std::collections::BTreeSet::new();
        if self.assessment.len() > MAX_CHECKS
            || self.assessment.iter().any(|(check, p)| {
                self.steering
                    .as_ref()
                    .is_none_or(|s| p.version != s.version || s.stopped && p.enabled)
                    || check.trim().is_empty()
                    || check.len() > 128
                    || p.reviewer.is_empty()
                    || p.reviewer.len() > 256
                    || p.sources.len() > 8
                    || p.observed.len() > MAX_OBSERVED
                    || p.operations.len() > MAX_OPERATIONS
                    || p.operations_truncated && p.operations.len() != MAX_OPERATIONS
                    || p.operations.iter().any(|op| !op.valid())
                    || p.retired_requirement
                        .as_ref()
                        .is_some_and(|key| p.enabled || !valid_digest(key))
                    || p.rounds > p.round_limit
                    || !(1..=32).contains(&p.round_limit)
                    || !(1..=8).contains(&p.stall_limit)
                    || u16::from(p.stall_limit) > p.round_limit
                    || p.epoch > self.generation
                    || p.launched > p.epoch
                    || p.reason.len() > MAX_REASON
                    || p.gap.len() > MAX_REASON
                    || p.source
                        .as_ref()
                        .is_some_and(|id| !outstanding.insert(id) || p.rounds == 0)
                    || p.decisions.len() > HISTORY
                    || p.decisions.iter().any(|d| {
                        d.reason.len() > MAX_REASON
                            || d.generation > self.generation
                            || d.tasks.len() > 32
                    })
            })
        {
            return Err(RuntimeError::InvalidHistory(
                "invalid ongoing review or trigger".into(),
            ));
        }
        Ok(())
    }
}
