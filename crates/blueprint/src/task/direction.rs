//! Direct decisions over a single task workflow. Execution never constructs
//! these commands on behalf of the actor that authorized a task.
use super::{MAX_TASK_BATCH_ACTIONS, TaskDefinitionError, TaskId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// One reviewed selection and the maximum effects allowed through it.
/// An operation still requires the execution grant at each entry.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowOperation {
    /// Configured capability identity.
    pub capability: String,
    /// Exact operation of that capability.
    pub operation: String,
    /// Reviewed descriptor revision.
    pub generation: u64,
    /// Allow a task to use explicitly authorized tools within this boundary.
    pub allow_tools: bool,
    /// Permit declared writers. A task still needs its own path claims.
    pub allow_writes: bool,
}

/// A named obligation anchored in the exact task that will verify it.
/// Runtime protects its definition, incoming edges and transitive sources.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtectedCheck {
    /// Unique name for a decision within this direction.
    pub name: String,
    /// Accepted verifier task, including its selected sources.
    pub verifier: TaskId,
    /// Named verdict publication on a successful invocation.
    pub output: String,
    /// Exact positive UTF-8 bytes required of that publication.
    pub positive: String,
    /// Reserve closing this check to the original owner.
    pub owner_approval: bool,
}

/// A manual change bound to the reviewed workflow generation and preview.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkflowDecision {
    /// Authorize bounded, unattended review within the current workflow grant.
    Assess {
        /// Protected requirement, or objective for a workflow without checks.
        check: String,
        /// Reviewed model.generate capability.
        reviewer: String,
        /// Explicit sources of evidence. A selected pending review must settle first.
        sources: Vec<TaskId>,
        /// Cumulative assessment ceiling, including repairs.
        round_limit: u16,
        /// Consecutive rounds without evidence progress before asking the owner.
        stall_limit: u8,
        /// Why the owner authorized these reviews.
        reason: String,
    },
    /// End permission for future automated reviews of a check.
    DisableAssessment {
        /// Check whose assessment should end.
        check: String,
        /// Owner explanation for withdrawing permission.
        reason: String,
    },
    /// Adopt manual steering without inferring consent from the original task.
    Enroll {
        /// Outcome the owner now wants to pursue.
        objective: String,
        /// Why the work should continue.
        reason: String,
        /// Actual operations available for this investigation.
        operations: Vec<WorkflowOperation>,
        /// Evidence contracts to protect from ordinary edits.
        checks: Vec<ProtectedCheck>,
        /// Existing tasks explicitly included in the initial direction.
        carry: Vec<TaskId>,
    },
    /// Replace the objective and fence old work unless reviewed for reuse.
    Redirect {
        /// New outcome.
        objective: String,
        /// Why the earlier direction changed.
        reason: String,
        /// Retained challenge that motivated this change.
        dissent: Option<TaskId>,
        /// Reviewed independent tasks, including their prerequisites.
        carry: Vec<TaskId>,
    },
    /// Replace the protected set prospectively and reopen its decisions.
    Amend {
        /// Explain what the replacement gives up.
        reason: String,
        /// Complete replacement, including unchanged requirements.
        checks: Vec<ProtectedCheck>,
    },
    /// Close one protected check against its exact reviewed evidence.
    Attest {
        /// Name of the check.
        check: String,
        /// Why the evidence is sufficient.
        reason: String,
    },
    /// Withdraw unstarted work and request cancellation of remaining effects.
    Stop {
        /// Why further work is no longer authorized.
        reason: String,
    },
    /// Request completion after confirming all evidence decisions.
    Finish {
        /// Why the work is ready to close.
        reason: String,
    },
}

impl WorkflowDecision {
    /// The actor's explanation retained beside the decision.
    #[must_use]
    pub fn reason(&self) -> &str {
        match self {
            Self::Enroll { reason, .. }
            | Self::Assess { reason, .. }
            | Self::DisableAssessment { reason, .. }
            | Self::Redirect { reason, .. }
            | Self::Amend { reason, .. }
            | Self::Attest { reason, .. }
            | Self::Stop { reason }
            | Self::Finish { reason } => reason,
        }
    }

    /// Check bounds and unambiguous selection before reading affected tasks.
    ///
    /// # Errors
    /// Refuses missing reasons, duplicate selections and oversized contracts.
    pub fn validate(&self) -> Result<(), TaskDefinitionError> {
        let text = |s: &str, max| !s.trim().is_empty() && s.len() <= max;
        let invalid = |message: &str| TaskDefinitionError(message.to_owned());
        if !text(self.reason(), 1024) {
            return Err(invalid("give a reason of 1–1,024 bytes"));
        }
        if let Self::Enroll {
            objective, carry, ..
        }
        | Self::Redirect {
            objective, carry, ..
        } = self
            && (!text(objective, 4096)
                || carry.len() > MAX_TASK_BATCH_ACTIONS
                || carry.iter().collect::<BTreeSet<_>>().len() != carry.len())
        {
            return Err(invalid(
                "give an objective of 1–4,096 bytes and at most 32 distinct tasks to keep",
            ));
        }
        if let Self::Enroll { operations, .. } = self {
            let mut selected = BTreeSet::new();
            if operations.is_empty()
                || operations.len() > MAX_TASK_BATCH_ACTIONS
                || operations.iter().any(|op| {
                    !text(&op.capability, 256)
                        || !text(&op.operation, 256)
                        || op.generation == 0
                        || !selected.insert((&op.capability, &op.operation))
                })
            {
                return Err(invalid(
                    "review 1–32 distinct configured operations and their generations",
                ));
            }
        }
        if let Self::Enroll { checks, .. } | Self::Amend { checks, .. } = self {
            let mut names = BTreeSet::new();
            if checks.len() > MAX_TASK_BATCH_ACTIONS
                || checks.iter().any(|check| {
                    !text(&check.name, 128)
                        || !names.insert(&check.name)
                        || super::validate_name(&check.output).is_err()
                        || !text(&check.positive, 256)
                })
            {
                return Err(invalid(
                    "review up to 32 uniquely named checks with a named verdict and positive value",
                ));
            }
        }
        if let Self::Assess {
            reviewer,
            sources,
            round_limit,
            stall_limit,
            ..
        } = self
            && (!text(reviewer, 256)
                || sources.len() > 8
                || sources.iter().collect::<BTreeSet<_>>().len() != sources.len()
                || !(1..=32).contains(round_limit)
                || !(1..=8).contains(stall_limit)
                || u16::from(*stall_limit) > *round_limit)
        {
            return Err(invalid(
                "select a reviewer, up to 8 distinct sources, 1–32 total rounds and 1–8 consecutive rounds within that total",
            ));
        }
        if let Self::Attest { check, .. }
        | Self::Assess { check, .. }
        | Self::DisableAssessment { check, .. } = self
            && !text(check, 128)
        {
            return Err(invalid("identify the reviewed check"));
        }
        Ok(())
    }
}
