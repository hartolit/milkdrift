//! A checked goal starts with a planner. Only its response or an exact
//! feedback continuation can turn that obligation into required workers.
//! Once delegated, ordinary settlement counts protect the check even
//! when its task row is outside the current selection.

use super::{
    BTreeMap, EditOrigin, RuntimeError, TaskChange, TaskDefinition, TaskId, TaskRecord,
    TaskRuntime, TaskState, WorkflowRecord, invalid,
};
use crate::tasks::{ModelAdmissionStatus, authoring};
use serde::{Deserialize, Serialize};
use serde_json::Value;

mod plan;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(in crate::tasks) enum GoalCheck {
    Planning(TaskId),
    NoPlan,
    Delegated,
    Correcting { original: TaskId, worker: TaskId },
}

pub(super) fn initial(
    tasks: &BTreeMap<TaskId, TaskRecord>,
    finish: bool,
) -> Result<Option<GoalCheck>, RuntimeError> {
    let Some(source) = tasks
        .values()
        .find(|task| task.definition.requires_final_project_check())
    else {
        return Ok(None);
    };
    if !finish || tasks.len() != 1 {
        return Err(invalid(
            "Start a checked goal with one project planner and automatic completion.",
        ));
    }
    check_initial_planner(&source.definition)?;
    Ok(Some(GoalCheck::Planning(source.id.clone())))
}

pub(in crate::tasks) fn check_initial_planner(
    definition: &TaskDefinition,
) -> Result<(), RuntimeError> {
    if !definition.requires_final_project_check() {
        return Ok(());
    }
    if !definition.required
        || !definition.inputs.is_empty()
        || !definition.dependencies.is_empty()
        || definition.corrective_of.is_some()
        || !definition.outputs.is_empty()
        || definition.execution.binding().is_none()
    {
        return Err(invalid(
            "Start a checked goal with one required project planner, no inputs or outputs, and automatic completion.",
        ));
    }
    Ok(())
}

impl WorkflowRecord {
    pub(in crate::tasks) fn check_pending(&self) -> bool {
        self.goal_check.is_some() && self.goal_check != Some(GoalCheck::Delegated)
    }

    pub(super) fn check_goal_feedback(&self) -> Result<(), RuntimeError> {
        if let Some(GoalCheck::Planning(id)) = &self.goal_check {
            let worker = self
                .tasks
                .get(id)
                .ok_or_else(|| invalid("Missing feedback task."))?;
            if !authoring::retries_plan(self, worker)? {
                return Err(invalid(
                    "Keep the original goal and rejected response when correcting the plan.",
                ));
            }
        }
        Ok(())
    }

    pub(in crate::tasks) fn refresh_goal_check(&mut self) {
        // A failed correction leaves its original task unmet. Permit a fresh
        // attempt only after the previous writer has definitively stopped.
        if let Some(GoalCheck::Correcting { worker, .. }) = &self.goal_check
            && self.tasks.get(worker).is_some_and(failed)
        {
            self.goal_check = Some(GoalCheck::Delegated);
        }
        // Save the point where a planner can no longer produce workers.
        // Later task pages need neither the planner nor its closed decision.
        if let Some(GoalCheck::Planning(id)) = &self.goal_check
            && (self.tasks.get(id).is_some_and(failed)
                || self
                    .admissions
                    .get(id)
                    .is_some_and(|entry| match entry.status {
                        ModelAdmissionStatus::Accepted => entry.aliases.is_empty(),
                        ModelAdmissionStatus::Dismissed => true,
                        ModelAdmissionStatus::Rejected => !entry.repair_allowed,
                        ModelAdmissionStatus::Pending | ModelAdmissionStatus::Repaired => false,
                    }))
        {
            self.goal_check = Some(GoalCheck::NoPlan);
        }
        if self.goal_check == Some(GoalCheck::NoPlan) && !self.held() {
            self.wait_question = Some("No workers remain to run the required project check. Start a new checked goal with the details needed to proceed.".into());
        }
    }
}

impl TaskRuntime {
    pub(super) fn guard_goal(
        &self,
        record: &WorkflowRecord,
        origin: EditOrigin<'_>,
        changes: &[TaskChange],
        aliases: &BTreeMap<TaskId, TaskId>,
        request: &Value,
    ) -> Result<Option<GoalCheck>, RuntimeError> {
        let Some(check) = &record.goal_check else {
            if changes.iter().any(|change| {
                matches!(change,
                TaskChange::Add { definition, .. } | TaskChange::Revise { definition, .. }
                if definition.requires_final_project_check())
            }) {
                return Err(protected());
            }
            if let EditOrigin::Model(id, false) = origin
                && let Some(source) = record.tasks.get(id)
                && plan::delegates_model(&source.definition, changes, request)
                && authoring::plan_schema(source)?.is_some()
            {
                self.check_delegation(record, source, changes, request)?;
            }
            return Ok(None);
        };
        match (check, origin) {
            (GoalCheck::Planning(planner), EditOrigin::Model(source, repair))
                if planner == source =>
            {
                let source = record
                    .tasks
                    .get(source)
                    .ok_or_else(|| invalid("Missing planner."))?;
                if repair {
                    return feedback(source, changes, aliases).map(Some);
                }
                if let [TaskChange::Wait { question }] = changes
                    && request.as_object().is_some_and(|fields| fields.len() == 1)
                    && request.get("question").and_then(Value::as_str) == Some(question)
                {
                    return Ok(Some(check.clone()));
                }
                self.check_delegation(record, source, changes, request)?;
                Ok(Some(GoalCheck::Delegated))
            }
            (_, EditOrigin::Direct | EditOrigin::Reviewed(_)) => {
                let mut next = check.clone();
                for change in changes {
                    match change {
                        TaskChange::Add { alias, definition }
                            if check == &GoalCheck::Delegated && next == GoalCheck::Delegated =>
                        {
                            next = correction(record, alias, definition, aliases)?;
                        }
                        TaskChange::AdoptCorrection {
                            task, correction, ..
                        } if matches!(&next, GoalCheck::Correcting { original, worker }
                                if original == task && worker == correction) =>
                        {
                            next = GoalCheck::Delegated;
                        }
                        TaskChange::SetLimits { .. }
                        | TaskChange::Renew { .. }
                        | TaskChange::Wait { .. }
                        | TaskChange::Resume { .. }
                        | TaskChange::Continue
                        | TaskChange::Finish
                        | TaskChange::Stop { .. }
                        | TaskChange::DismissAdmission { .. }
                        | TaskChange::BindInput { .. } => {}
                        _ => return Err(protected()),
                    }
                }
                Ok(Some(next))
            }
            _ => Err(protected()),
        }
    }
}

pub(in crate::tasks) fn protected() -> RuntimeError {
    invalid(
        "A checked plan starts with one goal and keeps its tasks and dependencies. Correct a failed worker with the same access and outputs, or start a new workflow.",
    )
}

fn feedback(
    source: &TaskRecord,
    changes: &[TaskChange],
    aliases: &BTreeMap<TaskId, TaskId>,
) -> Result<GoalCheck, RuntimeError> {
    let [TaskChange::Add { alias, definition }] = changes else {
        return Err(protected());
    };
    let previous = &source.definition;
    if !previous
        .actions
        .as_ref()
        .is_some_and(|policy| policy.automatic_repair)
        || definition.actions != previous.actions
        || definition.required
        || definition.dependencies.first() != Some(&source.id)
        || definition.corrective_of.is_some()
        || !definition.outputs.is_empty()
        || !same_access(definition, previous)
    {
        return Err(protected());
    }
    Ok(GoalCheck::Planning(
        aliases.get(alias).ok_or_else(protected)?.clone(),
    ))
}

fn same_access(worker: &TaskDefinition, original: &TaskDefinition) -> bool {
    worker.execution == original.execution
        && worker.paths == original.paths
        && worker.tools == original.tools
        && worker.capability == original.capability
}

fn failed(task: &TaskRecord) -> bool {
    matches!(task.state, TaskState::Failed | TaskState::Stopped)
}

fn correction(
    record: &WorkflowRecord,
    alias: &TaskId,
    definition: &TaskDefinition,
    aliases: &BTreeMap<TaskId, TaskId>,
) -> Result<GoalCheck, RuntimeError> {
    let original = definition
        .corrective_of
        .as_ref()
        .and_then(|id| record.tasks.get(id))
        .filter(|task| failed(task) && task.adopted_correction.is_none())
        .ok_or_else(protected)?;
    let prior = &original.definition;
    // A correction may explain the failure in new words. It cannot
    // start earlier than its producer, switch tools or drop evidence.
    if !prior.required
        || prior.actions.is_some()
        || definition.required
        || definition.actions.is_some()
        || !same_access(definition, prior)
        || definition.outputs != prior.outputs
        || definition.inputs != prior.inputs
        || definition.dependencies != prior.dependencies
        || definition.dependency_predicates != prior.dependency_predicates
    {
        return Err(protected());
    }
    // A stopped consumer can no longer receive a redirect on adoption.
    // Retrying its exact inputs would wait forever on a terminal failure.
    if prior
        .dependencies
        .iter()
        .any(|id| record.tasks.get(id).is_some_and(failed))
    {
        return Err(invalid(
            "This stopped step depends on a failed or stopped step. Its inputs are fixed. Start a new checked goal.",
        ));
    }
    Ok(GoalCheck::Correcting {
        original: original.id.clone(),
        worker: aliases.get(alias).ok_or_else(protected)?.clone(),
    })
}
