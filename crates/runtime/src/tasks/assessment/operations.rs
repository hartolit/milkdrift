//! An automatic edit reserves its exact future definition. Only an external
//! entry leaves a lasting comparison. Keep both in the workflow so a decision
//! on one check can see attempts outside its task selection and after expiry.
use super::{TaskId, TaskRecord, TaskState, WorkflowRecord, invalid};
mod identity;
use crate::{RuntimeError, tasks::inputs::Readiness};
use milkdrift_persistence::{
    WorkflowReader,
    review::{MAX_WORKFLOW_OPERATIONS, Operation, Operations, Reservation, valid_digest},
};
use serde::{Deserialize, Serialize};

const FULL: &str =
    "Review operation memory is full. Inspect the entered work and submit further tasks manually.";
const INCOMPLETE: &str = "Earlier review history lacks comparable evidence. Inspect those decisions and submit any further work manually.";

// A pre-comparison digest cannot establish what was selected. Preserve it in
// its original per-check window, never as a new claim or evidence of entry.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(super) enum HistoricalOperation {
    Earlier(String),
    Compared(Operation),
}

impl HistoricalOperation {
    pub(super) fn valid(&self) -> bool {
        match self {
            Self::Earlier(key) => valid_digest(key),
            Self::Compared(op) => op.valid(),
        }
    }
}

fn remember(operations: &mut Operations, operation: Operation) {
    if !operations.entered.contains(&operation) {
        if operations.occupied() == MAX_WORKFLOW_OPERATIONS {
            operations.truncated = true;
        } else {
            operations.entered.push(operation);
        }
    }
}

fn reserve_uncertain(operations: &mut Operations, task: &TaskRecord, operation: Operation) {
    if operations.occupied() == MAX_WORKFLOW_OPERATIONS {
        operations.truncated = true;
    } else {
        operations.reserved.insert(
            task.id.clone(),
            Reservation {
                version: task.version,
                operation,
            },
        );
    }
}

impl WorkflowRecord {
    pub(super) fn reserves_unstarted(&self, task: &TaskRecord) -> bool {
        task.state == TaskState::Queued
            && task.frozen.is_none()
            && self
                .operations
                .reserved
                .get(&task.id)
                .is_some_and(|claim| claim.version == task.version)
    }

    fn check_operation(&self, operation: &Operation) -> Result<(), RuntimeError> {
        for prior in self
            .operations
            .entered
            .iter()
            .chain(self.operations.reserved.values().map(|r| &r.operation))
        {
            if operation.configuration == prior.configuration {
                identity::distinguish(&operation.evidence, &prior.evidence)?;
            }
        }
        Ok(())
    }

    pub(in crate::tasks) fn remember_at_enrollment(&mut self) -> Result<(), RuntimeError> {
        let mut operations = Operations::default();
        for task in self.tasks.values().filter(|task| !task.state.is_settled()) {
            self.remember_attempt(&mut operations, task)?;
        }
        // Carrying an uncertain preparation leaves its task unchanged. Select
        // the row for this commit so the store can verify the new reservation.
        for id in operations.reserved.keys() {
            self.tasks
                .get_mut(id)
                .ok_or_else(|| invalid("missing uncertain preparation at enrollment"))?;
        }
        self.operations = operations;
        Ok(())
    }

    fn remember_attempt(
        &self,
        operations: &mut Operations,
        task: &TaskRecord,
    ) -> Result<(), RuntimeError> {
        let Some(start) = &task.frozen else {
            return Ok(());
        };
        if task.definition.actions.is_none() {
            if start.entered {
                remember(operations, self.operation_identity(task)?);
            } else if task.state == TaskState::Uncertain
                && !operations.reserved.contains_key(&task.id)
            {
                reserve_uncertain(operations, task, self.operation_identity(task)?);
            }
        }
        Ok(())
    }

    fn missing_proof(&self) -> Option<&'static str> {
        if self.ambiguous_grants() {
            return Some(
                "An earlier review grant cannot be matched to its requirement. Inspect the earlier decisions before directing work manually.",
            );
        }
        if self.operations.truncated
            || self.assessment.values().any(|policy| {
                policy.operations_truncated
                    || policy
                        .operations
                        .iter()
                        .any(|op| matches!(op, HistoricalOperation::Earlier(_)))
            })
        {
            return Some(INCOMPLETE);
        }
        None
    }

    pub(super) fn review_hold(&self) -> Option<&'static str> {
        (self.operations.occupied() == MAX_WORKFLOW_OPERATIONS)
            .then_some(FULL)
            .or_else(|| self.missing_proof())
    }

    // Only selected rows can establish a change. Revising a frozen version
    // is already forbidden by admission. A pause or an uncertain cleanup
    // leaves the same version and cannot release its reservation.
    pub(super) fn refresh_operations(&mut self) -> Result<(), RuntimeError> {
        self.operations.reserved.retain(|id, claim| {
            self.tasks
                .get(id)
                .is_none_or(|task| task.version == claim.version && !task.state.is_settled())
        });
        for claim in self.operations.reserved.values_mut() {
            identity::observe_start(&mut claim.operation, &self.tasks, &self.inputs)?;
        }
        Ok(())
    }

    pub(super) fn reserve_operations(&mut self, reviewed: &[TaskId]) -> Result<(), RuntimeError> {
        // Earlier versions in this same edit have been replaced. No release
        // or new claim is visible until the guarded edit and receipt commit.
        self.refresh_operations()?;
        for id in reviewed {
            if self.operations.occupied() == MAX_WORKFLOW_OPERATIONS {
                return Err(invalid(FULL));
            }
            let task = self
                .tasks
                .get(id)
                .ok_or_else(|| invalid("missing proposed operation"))?;
            // A new plan can wait for a live producer, but a settled one
            // cannot publish another output. Only inspect settled edges
            // here. Adoption must preserve plans accepted before settlement.
            let readiness =
                Readiness::indexed(&self.tasks, &self.inputs, task, |_| false).map_err(invalid)?;
            if let Some(reason) = readiness.reason(|_| None) {
                return Err(invalid(format!(
                    "{reason}. Choose available evidence for the proposed task"
                )));
            }
            let operation = self.operation_identity(task)?;
            self.check_operation(&operation)?;
            let claim = Reservation {
                version: task.version,
                operation,
            };
            self.operations.reserved.insert(id.clone(), claim);
        }
        Ok(())
    }

    pub(in crate::tasks) fn enter_operation(&mut self, id: &TaskId) -> Result<(), RuntimeError> {
        let task = self
            .tasks
            .get(id)
            .ok_or_else(|| invalid("missing operation at entry"))?;
        if self.assessment_for(id).is_some() {
            if let Some(reason) = self.review_hold() {
                return Err(invalid(reason));
            }
            return Ok(());
        }
        let automatic = self.operations.reserved.remove(id);
        if let Some(claim) = &automatic {
            if claim.version != task.version {
                return Err(invalid("the investigation changed before entry"));
            }
            // The final slot was already paid for. A manual entry may
            // nevertheless have overtaken the proposal or its frozen start.
            if let Some(reason) = self.missing_proof() {
                return Err(invalid(reason));
            }
        } else if self.steering.is_none() || task.definition.actions.is_some() {
            return Ok(());
        }
        let operation = self.operation_identity(task)?;
        if automatic.is_some() {
            self.check_operation(&operation)?;
        }
        remember(&mut self.operations, operation);
        Ok(())
    }

    pub(in crate::tasks) fn uncertain_operation(
        &mut self,
        id: &TaskId,
    ) -> Result<(), RuntimeError> {
        let task = self
            .tasks
            .get(id)
            .ok_or_else(|| invalid("missing uncertain operation"))?;
        if self.steering.is_some()
            && task.definition.actions.is_none()
            && task.frozen.as_ref().is_some_and(|start| !start.entered)
            && !self.operations.reserved.contains_key(id)
        {
            let operation = self.operation_identity(task)?;
            reserve_uncertain(&mut self.operations, task, operation);
        }
        Ok(())
    }
}

// An older check's comparisons do not say whether work entered. Only the
// accepted response names the versions it created or revised. Read just
// those coordinates from the saved request, without reinterpreting a
// historical definition under today's authoring rules.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Accepted {
    Add { alias: TaskId },
    Revise { task: TaskId, expected_version: u64 },
}

impl WorkflowRecord {
    pub(in crate::tasks) fn adopt_operations(
        &mut self,
        store: &dyn WorkflowReader,
    ) -> Result<(), RuntimeError> {
        if self.steering.is_none() {
            return Ok(());
        }
        let mut operations = Operations {
            truncated: self.tasks.expired.entered != 0,
            ..Operations::default()
        };
        // Recreate outstanding claims first. Even when the earlier manual
        // entries exceed the comparison budget, a queued reviewer task must
        // not become a direct owner command.
        for (source, admission) in &self.admissions {
            let Some(key) = &admission.receipt_key else {
                continue;
            };
            if !self
                .tasks
                .get(source)
                .and_then(|task| task.frozen.as_ref())
                .is_some_and(|s| s.assessment)
            {
                continue;
            }
            let missing =
                || RuntimeError::InvalidHistory("review lost its accepted task versions".into());
            let receipt = store
                .workflow_receipt(&self.owner_actor, key)?
                .ok_or_else(missing)?;
            let request: serde_json::Value =
                serde_json::from_slice(&receipt.acceptance.canonical_request)?;
            let changes = request
                .pointer("/batch/batch/changes")
                .and_then(serde_json::Value::as_array)
                .filter(|items| items.len() <= milkdrift_blueprint::MAX_TASK_BATCH_ACTIONS)
                .ok_or_else(missing)?;
            for change in changes {
                let (id, version) = match Accepted::deserialize(change)? {
                    Accepted::Add { alias } => (
                        admission.aliases.get(&alias).ok_or_else(missing)?.clone(),
                        1,
                    ),
                    Accepted::Revise {
                        task,
                        expected_version,
                    } => (task, expected_version.checked_add(1).ok_or_else(missing)?),
                };
                let Some(task) = self.tasks.get(&id) else {
                    if self.tasks.expired.count == 0 {
                        return Err(missing());
                    }
                    continue;
                };
                if task.version < version {
                    return Err(missing());
                }
                if task.version != version
                    || task.state.is_settled()
                    || task.frozen.as_ref().is_some_and(|s| s.entered)
                {
                    continue;
                }
                let operation = self.operation_identity(task)?;
                if operations.occupied() == MAX_WORKFLOW_OPERATIONS
                    || operations
                        .reserved
                        .insert(id, Reservation { version, operation })
                        .is_some()
                {
                    return Err(missing());
                }
            }
        }
        for task in self.tasks.values() {
            // Even a writer that recorded direction versions could have
            // adopted earlier tasks with only an ID. A later redirect can
            // remove that ID, so include all possible manual attempts.
            self.remember_attempt(&mut operations, task)?;
        }
        self.operations = operations;
        Ok(())
    }
}
