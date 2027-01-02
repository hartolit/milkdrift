use super::{
    BTreeMap, RuntimeError, TaskChange, TaskDefinition, TaskId, TaskRecord, TaskRuntime, Value,
    WorkflowRecord, invalid, same_access,
};
use crate::{ExecutionDispatch, tasks::plan_selection};
use milkdrift_blueprint::{
    DependencyPredicate, MAX_TASK_BATCH_ACTIONS, ProjectEnvironment, TaskExecution,
    TaskInputBinding, TaskInputValue, TaskOutputDeclaration, TaskProjectAccess,
};
use milkdrift_capability::PROJECT_CHECK;
use std::collections::BTreeSet;

impl TaskRuntime {
    /// Find the project worker that runs after every other project worker
    /// in a closed, acyclic named plan. An answer can pass a dependency
    /// through, but never supplies verification itself. Accept either
    /// requested project defaults or their resolved writable bindings.
    #[must_use]
    pub fn final_project_worker(definitions: &BTreeMap<TaskId, TaskDefinition>) -> Option<&TaskId> {
        if definitions.len() > MAX_TASK_BATCH_ACTIONS {
            return None;
        }
        final_writer(&definitions.iter().collect())
    }

    pub(super) fn check_delegation(
        &self,
        record: &WorkflowRecord,
        source: &TaskRecord,
        changes: &[TaskChange],
        request: &Value,
    ) -> Result<(), RuntimeError> {
        let steps = request
            .as_object()
            .filter(|fields| fields.len() == 1)
            .and_then(|fields| fields.get("steps"))
            .and_then(Value::as_array)
            .filter(|steps| steps.len() == changes.len())
            .ok_or_else(malformed)?;
        plan_selection::check_plan_steps(source, steps)?;
        let workers = changes
            .iter()
            .map(|change| match change {
                TaskChange::Add { alias, definition } => Ok((alias, definition)),
                _ => Err(malformed()),
            })
            .collect::<Result<BTreeMap<_, _>, _>>()?;
        let last = final_writer(&workers).ok_or_else(|| {
            invalid(
                "The required project check needs one project worker after all other project work.",
            )
        })?;
        let default = self.planning_default(record, source).ok_or_else(|| {
            invalid("The selected project's worker settings are unavailable or have changed.")
        })?;
        for (change, step) in changes.iter().zip(steps) {
            let TaskChange::Add { alias, definition } = change else {
                return Err(malformed());
            };
            if step.get("name").and_then(Value::as_str) != Some(alias.as_str())
                || !matches_step(
                    definition,
                    step,
                    &source.definition,
                    &default,
                    alias == last,
                )
            {
                return Err(malformed());
            }
        }
        Ok(())
    }
}

fn malformed() -> RuntimeError {
    invalid(
        "Use named steps with the original goal, offered project settings and required worker results.",
    )
}

fn final_writer<'a>(workers: &BTreeMap<&'a TaskId, &TaskDefinition>) -> Option<&'a TaskId> {
    // Walk the prerequisites of all writers together. In a finite DAG a
    // single remaining writer is downstream of every other writer.
    let mut candidates = BTreeSet::new();
    let mut pending: Vec<&TaskId> = Vec::new();
    for (&id, worker) in workers {
        if worker.dependencies.iter().any(|id| {
            !workers.contains_key(id) || worker.predicate(id) != DependencyPredicate::Success
        }) {
            return None;
        }
        if matches!(worker.execution, TaskExecution::Project { .. })
            || worker
                .execution
                .binding()
                .is_some_and(|binding| binding.access == TaskProjectAccess::Write)
        {
            candidates.insert(id);
            pending.extend(&worker.dependencies);
        }
    }
    let mut seen = BTreeSet::new();
    while let Some(id) = pending.pop() {
        if seen.insert(id) {
            candidates.remove(id);
            pending.extend(&workers.get(id)?.dependencies);
        }
    }
    let last = candidates.pop_first()?;
    candidates.is_empty().then_some(last)
}

fn matches_step(
    worker: &TaskDefinition,
    step: &Value,
    source: &TaskDefinition,
    default: &TaskDefinition,
    last: bool,
) -> bool {
    let Some(after) = step.get("after").and_then(Value::as_array) else {
        return false;
    };
    if !worker.required
        || worker.actions.is_some()
        || worker.corrective_of.is_some()
        || worker.capability != source.capability
        || !handoff(worker, source)
        || after.len() != worker.dependencies.len()
        || after
            .iter()
            .filter_map(Value::as_str)
            .collect::<BTreeSet<_>>()
            != worker.dependencies.iter().map(TaskId::as_str).collect()
    {
        return false;
    }
    let mode = step.get("use").and_then(Value::as_str);
    let access = match mode {
        Some("project" | "check") => same_access(worker, default),
        Some("answer") => answer_only(worker, source),
        _ => false,
    };
    access && outputs_match(worker, last, mode == Some("check"))
}

fn answer_only(worker: &TaskDefinition, source: &TaskDefinition) -> bool {
    let Some((binding, planner)) = worker.execution.binding().zip(source.execution.binding())
    else {
        return false;
    };
    binding.project_id == planner.project_id
        && binding.generation == planner.generation
        && binding.folder == planner.folder
        && binding.access == TaskProjectAccess::None
        && matches!(binding.settings.environment, ProjectEnvironment::Host)
        && !binding.settings.allow_changes
        && worker.tools.is_empty()
        && worker.paths.is_empty()
}

fn handoff(worker: &TaskDefinition, source: &TaskDefinition) -> bool {
    let Some(goal) = worker.inputs.get("owner_goal") else {
        return false;
    };
    let same_goal = if source.inputs.is_empty() {
        matches!(goal, TaskInputBinding::Inline { value: TaskInputValue::Text { text } } if text == &source.instructions)
    } else {
        source.inputs.get("owner_goal") == Some(goal)
    };
    same_goal && worker.inputs.len() == worker.dependencies.len() + 1
        && worker.dependencies.iter().all(|id| {
            matches!(worker.inputs.get(id.as_str()), Some(TaskInputBinding::TaskOutput { task, output, optional: false })
                if task == id && output == "final_text")
        })
}

fn outputs_match(worker: &TaskDefinition, last: bool, command: bool) -> bool {
    let outputs = &worker.outputs;
    if !outputs.get("final_text").is_some_and(|result| {
        result.required
            && result.media_type.as_deref() == Some("text/plain")
            && result.max_bytes == 65_536
    }) {
        return false;
    }
    if last {
        outputs.len() == 2
            && outputs.get(PROJECT_CHECK) == Some(&TaskOutputDeclaration::project_check())
    } else if command {
        outputs.len() == 2
            && outputs
                .get(ExecutionDispatch::SUCCESSFUL_COMMAND)
                .is_some_and(|result| {
                    result.required
                        && result.media_type.as_deref() == Some("application/json")
                        && result.max_bytes == 128
                })
    } else {
        outputs.len() == 1
    }
}
