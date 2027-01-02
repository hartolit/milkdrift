use super::{
    BTreeMap, RuntimeError, TaskChange, TaskDefinition, TaskId, TaskRecord, TaskRuntime, Value,
    WorkflowRecord, invalid, same_access,
};
use crate::{
    ExecutionDispatch,
    tasks::{plan_selection, planning},
};
use milkdrift_blueprint::{
    DependencyPredicate, MAX_TASK_BATCH_ACTIONS, ProjectEnvironment, TaskExecution,
    TaskInputBinding, TaskInputValue, TaskOutputDeclaration, TaskProjectAccess,
};
use milkdrift_capability::PROJECT_CHECK;
use std::collections::BTreeSet;

// Named steps can change models only via inspect. Check both the request
// and its expansion to catch substitutions and silent fallback. A typed
// batch supplies its own requirements and follows normal admission.
pub(super) fn delegates_model(
    source: &TaskDefinition,
    changes: &[TaskChange],
    request: &Value,
) -> bool {
    let Some(steps) = request.get("steps").and_then(Value::as_array) else {
        return false;
    };
    steps.iter().any(|step| step.get("use").and_then(Value::as_str) == Some("inspect"))
        || changes.iter().any(|change| {
            matches!(change, TaskChange::Add { definition, .. } | TaskChange::Revise { definition, .. }
                if definition.capability != source.capability)
        })
}

impl TaskRuntime {
    /// Find the project worker that runs after every inspection and other project worker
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
        let last = if source.definition.requires_final_project_check() {
            Some(final_writer(&workers).ok_or_else(|| {
                invalid("The required project check needs one project worker after all other project work.")
            })?)
        } else {
            None
        };
        let default = self.planning_default(record, source).ok_or_else(|| {
            invalid("The selected project's worker settings are unavailable or have changed.")
        })?;
        let inspection = planning::inspection(&source.definition, &default);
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
                    inspection.as_ref(),
                    Some(alias) == last,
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
    let mut readers = BTreeSet::new();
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
        } else if matches!(
            worker.execution,
            TaskExecution::Explicit {
                access: TaskProjectAccess::Read,
                ..
            }
        ) || worker
            .execution
            .binding()
            .is_some_and(|binding| binding.access == TaskProjectAccess::Read)
        {
            readers.insert(id);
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
    (candidates.is_empty() && readers.is_subset(&seen)).then_some(last)
}

fn matches_step(
    worker: &TaskDefinition,
    step: &Value,
    source: &TaskDefinition,
    default: &TaskDefinition,
    inspection: Option<&TaskDefinition>,
    last: bool,
) -> bool {
    let Some(after) = step.get("after").and_then(Value::as_array) else {
        return false;
    };
    if !worker.required
        || worker.actions.is_some()
        || worker.corrective_of.is_some()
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
        Some("project" | "check") => {
            worker.capability == source.capability && same_access(worker, default)
        }
        Some("answer") => worker.capability == source.capability && answer_only(worker, source),
        Some("same") => same_access(worker, source),
        Some("inspect") => {
            !last
                && worker.dependencies.is_empty()
                && inspection.is_some_and(|reader| same_access(worker, reader))
        }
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
        && binding.settings.tool_assistant.is_none()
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

#[cfg(test)]
mod tests {
    use super::*;
    use milkdrift_blueprint::{ProjectToolAssistant, TaskTool};
    use milkdrift_capability::{
        CapabilityDescriptorDocument, CapabilityRequirement, OperationId,
        ResolvedCapabilitySnapshot,
    };
    use serde_json::json;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn project(assistant: &ProjectToolAssistant) -> TestResult<TaskDefinition> {
        let path = std::env::current_dir()?.display().to_string();
        let folder = json!({"requested":path,"physical":path,"identity":"root"});
        let paths = json!([{"path":path,"write":true}]);
        let tools = [TaskTool::WriteFile];
        Ok(serde_json::from_value(json!({
            "title":"Work", "instructions":"Follow the project rules",
            "capability":CapabilityRequirement::new(OperationId::new("model.generate")?),
            "paths":paths,"tools":tools,
            "execution":{"kind":"bound","binding":{
                "paths":paths,"scopes":[folder],"folder":folder,"tools":tools,
                "project_id":"work","generation":7,"access":"write",
                "settings":{"environment":{"kind":"host"},"allow_changes":true,"tool_assistant":assistant}
            }}
        }))?)
    }

    #[test]
    fn only_a_reviewed_inspection_can_use_the_assistant() -> TestResult {
        let descriptor = CapabilityDescriptorDocument::from_json(include_bytes!(
            "../../../../../capability/tests/fixtures/descriptor-v1.json"
        ))?;
        let selected = ResolvedCapabilitySnapshot::from_descriptor(
            descriptor.body(),
            &OperationId::new("model.generate")?,
        )?;
        let mut assistant = ProjectToolAssistant {
            capability: selected.capability().to_string(),
            generation: selected.descriptor_revision(),
        };
        let project = project(&assistant)?;
        let expected = planning::inspection(&project, &project).ok_or("missing reader")?;
        let mut worker = expected.clone();
        worker.outputs.insert(
            "final_text".into(),
            TaskOutputDeclaration {
                required: true,
                media_type: Some("text/plain".into()),
                max_bytes: 65_536,
            },
        );
        worker.validate()?;
        assert_eq!(worker.tools, [TaskTool::ReadFile]);
        assert!(worker.paths.iter().all(|path| !path.write));
        let matches = |worker: &TaskDefinition, mode, last| {
            matches_step(
                worker,
                &json!({"use":mode, "after":[]}),
                &project,
                &project,
                Some(&expected),
                last,
            )
        };
        assert!(matches(&worker, "inspect", false));
        assert!(!matches(&worker, "inspect", true));
        assert!(!matches(&worker, "project", false));
        plan_selection::check_assistant(&worker, &selected)?;
        let mut changed = worker.clone();
        changed.capability = project.capability.clone();
        assert!(!matches(&changed, "inspect", false));
        let mut changed = worker.clone();
        changed.tools.push(TaskTool::WriteFile);
        assert!(!matches(&changed, "inspect", false));
        let mut changed = worker.clone();
        changed.inputs.clear();
        assert!(!matches(&changed, "inspect", false));
        let TaskExecution::Bound { binding } = &mut worker.execution else {
            return Err("unbound reader".into());
        };
        assistant.generation += 1;
        binding.settings.tool_assistant = Some(assistant);
        assert!(!matches(&worker, "inspect", false));
        assert!(plan_selection::check_assistant(&worker, &selected).is_err());
        assert!(planning::inspection(&worker, &project).is_none());
        Ok(())
    }

    #[test]
    fn named_plans_check_model_changes_without_reinterpreting_typed_batches() -> TestResult {
        let assistant = ProjectToolAssistant {
            capability: "reader".into(),
            generation: 1,
        };
        let source = project(&assistant)?;
        let mut other = source.clone();
        other.capability = assistant.requirement()?;
        let alias = TaskId::new("reader")?;
        let add = |definition| TaskChange::Add {
            alias: alias.clone(),
            definition,
        };
        let changes = [add(other)];
        let typed = json!({"expected_generation":2,"changes":changes});
        assert!(!delegates_model(&source, &changes, &typed));
        let answer = json!({"steps":[{"name":"reader","use":"answer"}]});
        assert!(delegates_model(&source, &changes, &answer));
        let same = [add(source.clone())];
        assert!(!delegates_model(&source, &same, &answer));
        let inspection = json!({"steps":[{"name":"reader","use":"inspect"}]});
        assert!(delegates_model(&source, &same, &inspection));
        Ok(())
    }

    #[test]
    fn an_answer_can_carry_inspection_findings_to_the_final_worker() -> TestResult {
        let assistant = ProjectToolAssistant {
            capability: "reader".into(),
            generation: 1,
        };
        let mut writer = project(&assistant)?;
        let reader = planning::inspection(&writer, &writer).ok_or("missing reader")?;
        let inspect = TaskId::new("inspect")?;
        let answer = TaskId::new("answer")?;
        let check = TaskId::new("check")?;
        let report: TaskDefinition = serde_json::from_value(json!({
            "title":"Summarize","instructions":"Summarize the findings",
            "capability":writer.capability,"dependencies":[inspect]
        }))?;
        let last = |writer: &TaskDefinition| {
            final_writer(&BTreeMap::from([
                (&inspect, &reader),
                (&answer, &report),
                (&check, writer),
            ]))
        };
        assert!(last(&writer).is_none());
        writer.dependencies.insert(answer.clone());
        assert_eq!(last(&writer), Some(&check));
        Ok(())
    }
}
