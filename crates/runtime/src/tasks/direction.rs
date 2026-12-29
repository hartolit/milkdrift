//! Direction changes share admission's generation guard and receipt. The
//! scheduler checks the accepted version without reopening settled ancestors.
mod checks;
mod review;

use super::{TaskId, TaskRecord, TaskRuntime, TaskState, WorkflowId, WorkflowRecord};
use crate::RuntimeError;
use milkdrift_blueprint::{
    MAX_LIVE_WORKFLOW_TASKS, ProtectedCheck, TaskChange, TaskDefinition, TaskInputBinding,
    TaskTool, WorkflowDecision, WorkflowOperation,
};
use milkdrift_persistence::TimestampMillis;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub(super) use milkdrift_persistence::review::MAX_REVIEW_SOURCES;
use milkdrift_persistence::review::RECENT_CHANGES;

/// A task can participate through its accepted definition or an explicit
/// decision to keep that version. A redirect replaces only the latter.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Steering {
    /// Generation of enrollment or the most recent change of objective.
    pub version: u64,
    /// Current purpose.
    pub objective: String,
    /// Why the owner chose the current direction.
    pub reason: String,
    /// Earlier observation challenging the preceding direction.
    pub dissent: Option<TaskId>,
    /// Exact permitted selections and their effect limits.
    pub operations: Vec<WorkflowOperation>,
    /// Contracts protected against direct and indirect edits.
    pub checks: Vec<ProtectedCheck>,
    /// Decisions on the current contracts, keyed by check name.
    pub approvals: BTreeMap<String, CheckApproval>,
    /// A stop fences all further work, including planning.
    pub stopped: bool,
    /// Recent explanations in acceptance order. Older control deltas remain in storage.
    pub changes: VecDeque<ReviewedChange>,
    // Only the stopped source reader uses the old ID list. The activated
    // copy binds each membership to the version the owner actually had.
    #[serde(rename = "allowed", default, skip_serializing_if = "Option::is_none")]
    previous_permissions: Option<BTreeSet<TaskId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inherited: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    survivors: Option<BTreeMap<TaskId, u64>>,
    protected: BTreeSet<TaskId>,
    bindings: BTreeSet<String>,
    carried: BTreeSet<TaskId>,
}

/// One manual decision and the outcome it superseded.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewedChange {
    /// Workflow generation accepting the decision.
    pub generation: u64,
    /// Authenticated decision maker.
    pub actor: String,
    /// Decision kind for display.
    pub action: String,
    /// Reason given by this actor.
    pub reason: String,
    /// Earlier dispositions retained when the criteria or direction changed.
    pub superseded: BTreeMap<String, CheckApproval>,
}

/// Exact evidence closed by a direct, authorized decision.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckApproval {
    /// Grant approved by Control. Required for every persisted disposition.
    pub authority: Option<crate::CommandAuthorityClaim>,
    /// Actor who reviewed the observation.
    pub actor: String,
    /// Acceptance generation.
    pub generation: u64,
    /// Identity of the check, direction, frozen inputs and verifier result.
    pub evidence: String,
    /// Explanation supplied alongside the attestation.
    pub reason: String,
}

/// The effect of one proposed decision on a specific accepted task.
pub struct DirectionImpact {
    /// Stable identity.
    pub task: TaskId,
    /// Accepted definition version.
    pub version: u64,
    /// Short human-readable label.
    pub title: String,
    /// Execution outcome before this change.
    pub state: TaskState,
    /// A recorded start can no longer be revised.
    pub frozen: bool,
    /// Entry may have effects even after permission is lost.
    pub entered: bool,
    /// Would this task have permission in the reviewed direction?
    pub permitted: bool,
    /// Acceptance will request a stop, even if the task still belongs to the direction.
    pub requests_stop: bool,
    /// Permission before the proposed decision.
    pub currently_permitted: bool,
    /// Existing path claims selected by this definition.
    pub paths: Vec<milkdrift_blueprint::TaskPathAccess>,
}

/// A generation-bound review. Control checks disclosure of the evidence
/// before returning this preview and again before committing its proof.
pub struct DirectionPreview {
    /// Approvals that must still have authority at completion.
    pub approvals: Vec<CheckApproval>,
    /// Configured selections required by this decision.
    pub operations: Vec<WorkflowOperation>,
    /// Exact binding of the proposal to the actor and affected records.
    pub proof: String,
    /// Generation reviewed by the actor.
    pub generation: u64,
    /// Live tasks and the selected evidence closure in task order.
    pub tasks: Vec<DirectionImpact>,
    /// Named publications the caller must be able to read.
    pub evidence: Vec<(TaskId, String, milkdrift_capability::ArtifactReference)>,
    /// Requirements that remain in force after this decision.
    pub checks: Vec<ProtectedCheck>,
}

impl TaskRecord {
    pub(super) fn advance_definition(
        &mut self,
        direction: Option<u64>,
    ) -> Result<(), RuntimeError> {
        self.version = self
            .version
            .checked_add(1)
            .ok_or_else(|| invalid("task version exhausted"))?;
        if let Some(version) = direction {
            self.directions.insert(self.version, version);
        }
        self.reason = None;
        Ok(())
    }
}

impl Steering {
    /// Whether the selected definition can participate in this direction.
    /// Use the task read at the same workflow generation as this review.
    #[must_use]
    pub fn permits(&self, task: &TaskRecord) -> bool {
        !task.removed && self.permits_indexed(&task.id, self.permission(task))
    }

    // A live index entry caches this same fact for off-page selection.
    // The selected row must agree before it can freeze or cross entry.
    pub(super) fn permission(&self, task: &TaskRecord) -> Option<u64> {
        if self.survivors.as_ref().and_then(|map| map.get(&task.id)) == Some(&task.version) {
            Some(self.version)
        } else {
            task.directions.get(&task.version).copied().or_else(|| {
                task.inherited_direction
                    .filter(|&(version, _)| version == task.version && self.inherited.is_some())
                    .map(|(_, direction)| direction)
            })
        }
    }

    pub(super) fn permits_indexed(&self, id: &TaskId, direction: Option<u64>) -> bool {
        !self.stopped
            && match direction {
                Some(version) => version == self.version,
                None => self
                    .previous_permissions
                    .as_ref()
                    .is_some_and(|ids| ids.contains(id)),
            }
    }

    /// Whether a current requirement depends on this exact task.
    #[must_use]
    pub fn protects(&self, id: &TaskId) -> bool {
        self.protected.contains(id)
    }

    /// Whether this task was explicitly retained across a redirect.
    #[must_use]
    pub fn carries(&self, id: &TaskId) -> bool {
        self.carried.contains(id)
    }

    fn pins(&self) -> impl Iterator<Item = &TaskId> {
        self.protected
            .iter()
            .chain(&self.carried)
            .chain(&self.dissent)
    }

    fn operation(&self, definition: &TaskDefinition) -> Result<&WorkflowOperation, RuntimeError> {
        let capability = &definition.capability;
        self.operations
            .iter()
            .find(|op| {
                capability
                    .exact_capability()
                    .is_some_and(|id| id.as_str() == op.capability)
                    && capability.operation().as_str() == op.operation
            })
            .ok_or_else(|| invalid("this executor is outside the reviewed workflow boundary"))
    }

    fn check_definition(&self, definition: &TaskDefinition) -> Result<(), RuntimeError> {
        let op = self.operation(definition)?;
        if definition.actions.is_some() {
            return Err(invalid(
                "manual steering requires individual review of proposals",
            ));
        }
        if (!definition.tools.is_empty() && !op.allow_tools)
            || (definition.paths.iter().any(|path| path.write) && !op.allow_writes)
        {
            return Err(invalid("task tools or writes exceed the reviewed effects"));
        }
        for tool in &definition.tools {
            if let TaskTool::Process { capability } = tool
                && !self.operations.iter().any(|allowed| {
                    capability
                        .exact_capability()
                        .is_some_and(|id| id.as_str() == allowed.capability)
                        && capability.operation().as_str() == allowed.operation
                        && allowed.allow_writes
                        && op.allow_writes
                })
            {
                return Err(invalid(
                    "a process tool requires an explicit writer allowance",
                ));
            }
        }
        Ok(())
    }

    fn check_task(&self, record: &WorkflowRecord, task: &TaskRecord) -> Result<(), RuntimeError> {
        self.check_definition(&task.definition)?;
        if !self.permits(task)
            || task.stop_requested
            || task
                .definition
                .dependencies
                .iter()
                .chain(&task.definition.corrective_of)
                .any(|id| {
                    !record
                        .tasks
                        .get(id)
                        .is_some_and(|source| self.permits(source))
                })
        {
            return Err(invalid(
                "review all prerequisites before using earlier work",
            ));
        }
        if let Some(start) = &task.frozen {
            self.check_executor(start.dispatch.resolution())
                .map_err(invalid)?;
        }
        Ok(())
    }

    /// Explain when a direction must permit writes for the operation itself.
    /// The daemon projects this same requirement before the owner decides.
    #[must_use]
    pub fn write_requirement(
        effect: milkdrift_capability::SideEffectClass,
    ) -> Option<&'static str> {
        use milkdrift_capability::SideEffectClass;
        match effect {
            SideEffectClass::None | SideEffectClass::ReadOnly => None,
            SideEffectClass::Unknown => Some(
                "this executor declares unknown effects and requires write permission even without tools. Review the operation or choose a read-only executor",
            ),
            SideEffectClass::IdempotentWrite | SideEffectClass::NonIdempotentWrite => Some(
                "this executor requires write permission. Review the operation or choose a read-only executor",
            ),
        }
    }

    pub(super) fn check_executor(
        &self,
        selected: &milkdrift_capability::ResolvedCapabilitySnapshot,
    ) -> Result<(), &'static str> {
        let reviewed = self
            .operations
            .iter()
            .find(|op| {
                op.capability == selected.capability().as_str()
                    && op.operation == selected.operation().as_str()
                    && op.generation == selected.descriptor_revision()
            })
            .ok_or(
                "the current direction excludes the selected executor operation or generation",
            )?;
        if !reviewed.allow_writes
            && let Some(reason) =
                Self::write_requirement(selected.operation_contract().side_effect())
        {
            return Err(reason);
        }
        Ok(())
    }
}

impl WorkflowRecord {
    // Run after comparing the historical index. An expired task cannot
    // execute again and needs no copy of its former permission.
    pub(super) fn bind_inherited_direction(&mut self) -> Result<bool, RuntimeError> {
        let Some(direction) = self.steering.as_mut() else {
            return Ok(false);
        };
        let Some(ids) = direction.previous_permissions.take() else {
            return Ok(false);
        };
        direction.inherited = Some(blake3::hash(&serde_json::to_vec(&ids)?).to_string());
        for id in ids {
            if let Some(task) = self.tasks.get_mut(&id) {
                if !task.directions.is_empty() || task.inherited_direction.is_some() {
                    return Err(RuntimeError::InvalidHistory(
                        "overlapping direction proofs for a historical task".into(),
                    ));
                }
                task.inherited_direction = Some((task.version, direction.version));
            }
        }
        Ok(true)
    }

    pub(super) fn permits_task(&self, id: &TaskId) -> bool {
        self.steering
            .as_ref()
            .is_none_or(|s| self.tasks.get(id).is_some_and(|task| s.permits(task)))
    }

    pub(super) fn check_direction(&self, stopped_copy: bool) -> Result<(), RuntimeError> {
        let Some(s) = &self.steering else {
            return Ok(());
        };
        let decision = WorkflowDecision::Enroll {
            objective: s.objective.clone(),
            reason: s.reason.clone(),
            operations: s.operations.clone(),
            checks: s.checks.clone(),
            carry: s.survivors.as_ref().map_or_else(
                || s.carried.iter().cloned().collect(),
                |ids| ids.keys().cloned().collect(),
            ),
        };
        if decision.validate().is_err()
            || s.previous_permissions.is_some() && !stopped_copy
            || s.inherited.is_some() && stopped_copy
            || !matches!(
                (&s.previous_permissions, &s.inherited, &s.survivors),
                (Some(_), None, None) | (None, Some(_), None) | (None, None, Some(_))
            )
            || s.inherited.as_ref().is_some_and(|digest| {
                blake3::Hash::from_hex(digest).is_err()
                    || digest.bytes().any(|b| b.is_ascii_uppercase())
            })
            || s.previous_permissions.as_ref().is_some_and(|ids| {
                u32::try_from(ids.len()).map_or(true, |n| n > MAX_LIVE_WORKFLOW_TASKS)
                    || !s.stopped && !s.carried.is_subset(ids)
            })
            || s.survivors.as_ref().is_some_and(|ids| {
                ids.values().any(|version| *version == 0)
                    || !s.carried.is_empty() && s.carried.iter().ne(ids.keys())
            })
            || !(2..=self.decision_generation).contains(&s.version)
            || s.changes.is_empty()
            || s.changes.len() > RECENT_CHANGES
            || s.changes
                .iter()
                .any(|event| event.generation > self.decision_generation)
            || s.checks.iter().any(|check| !s.protects(&check.verifier))
            || s.protected.len() > MAX_REVIEW_SOURCES
            || s.approvals.iter().any(|(name, approval)| {
                approval.authority.is_none()
                    || !s.checks.iter().any(|c| &c.name == name)
                    || approval.generation < s.version
                    || approval.generation > self.decision_generation
            })
            || self.finish_when_settled && (s.stopped || s.checks.len() != s.approvals.len())
        {
            return Err(RuntimeError::InvalidHistory(
                "invalid direction or evidence decisions".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn guard_binding(&self, name: &str) -> Result<(), RuntimeError> {
        if let Some(s) = &self.steering
            && (s.bindings.contains(name) || s.stopped || self.finish_when_settled)
        {
            return Err(invalid(
                "this binding is protected or the direction has closed",
            ));
        }
        Ok(())
    }

    pub(super) fn guard_changes(
        &self,
        changes: &[TaskChange],
        review_launch: bool,
    ) -> Result<(), RuntimeError> {
        let Some(s) = &self.steering else {
            return Ok(());
        };
        let fixed = |id: &TaskId| {
            s.protects(id) || s.carried.contains(id) || self.assessment_for(id).is_some()
        };
        for change in changes {
            if matches!(
                change,
                TaskChange::Guide { .. }
                    | TaskChange::Stop { .. }
                    | TaskChange::DismissAdmission { .. }
            ) {
                continue;
            }
            if s.stopped || self.finish_when_settled {
                return Err(invalid(
                    "this direction has closed; review a new direction first",
                ));
            }
            match change {
                TaskChange::Finish => {
                    return Err(invalid("review the protected evidence before finishing"));
                }
                TaskChange::Revise { task, .. } | TaskChange::Remove { task, .. }
                    if fixed(task) =>
                {
                    return Err(invalid(
                        "this task is part of a reviewed requirement or carried evidence",
                    ));
                }
                TaskChange::AdoptCorrection {
                    task,
                    correction,
                    redirects,
                } if fixed(task)
                    || fixed(correction)
                    || !self.permits_task(task)
                    || !self.permits_task(correction)
                    || redirects
                        .iter()
                        .any(|r| fixed(&r.consumer) || !self.permits_task(&r.consumer)) =>
                {
                    return Err(invalid(
                        "a correction cannot replace protected or superseded evidence",
                    ));
                }
                TaskChange::BindInput { name, .. } => self.guard_binding(name)?,
                TaskChange::Add { definition, .. } | TaskChange::Revise { definition, .. }
                    if !review_launch =>
                {
                    s.check_definition(definition)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub(super) fn check_new_work(&self, reviewed: &[TaskId]) -> Result<(), RuntimeError> {
        if let Some(s) = &self.steering {
            for id in reviewed {
                let task = self
                    .tasks
                    .get(id)
                    .ok_or_else(|| invalid("missing admitted task"))?;
                if !task.removed {
                    s.check_task(self, task)?;
                }
            }
        }
        Ok(())
    }
}

fn invalid(message: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::InvalidTransition(message.to_string())
}
