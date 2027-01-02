//! Expand the planner's choices into ordinary changes. Only the frozen
//! source can supply versions, capability constraints and tool selections.

use super::invalid;
use crate::ControlError;
use milkdrift_blueprint::{
    DependencyPredicate, MAX_TASK_BATCH_ACTIONS, ProjectEnvironment, ProjectSettings, TaskBatch,
    TaskChange, TaskDefinition, TaskExecution, TaskId, TaskInputBinding, TaskInputValue,
    TaskOutputDeclaration, TaskProjectAccess, WorkflowLimits, validate_task_set,
};
use milkdrift_runtime::{ExecutionDispatch, ModelResponseSource, TaskRuntime};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const PLAN_TOO_LARGE: &str = "Expanded plan is too large. Use fewer steps.";

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Plan {
    Steps(Vec<Step>),
    Question(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    name: TaskId,
    after: Vec<TaskId>,
    instructions: String,
    done_when: String,
    #[serde(rename = "use")]
    access: String,
}

impl Step {
    // A project worker can reopen a file by path. If even one reader might
    // lack that access, it may need the full report. A leaf answers the owner.
    fn project_handoff(&self, steps: &[Self]) -> bool {
        let project = |step: &Self| matches!(step.access.as_str(), "project" | "check");
        let mut readers = steps
            .iter()
            .filter(|step| step.after.contains(&self.name))
            .peekable();
        project(self) && readers.peek().is_some() && readers.all(project)
    }
}

pub(super) fn expand(
    record: &ModelResponseSource,
    value: Value,
) -> Result<TaskBatch, ControlError> {
    Ok(TaskBatch {
        expected_generation: record.admission.expected_generation,
        changes: changes(&record.task.definition, value)?,
    })
}

fn changes(source: &TaskDefinition, value: Value) -> Result<Vec<TaskChange>, ControlError> {
    let steps = match serde_json::from_value(value)? {
        Plan::Question(question) => {
            if question.trim().is_empty() || question.len() > 4096 {
                return Err(invalid("Supply a short question for the owner."));
            }
            return Ok(vec![TaskChange::Wait { question }]);
        }
        Plan::Steps(steps) => steps,
    };
    if steps.is_empty() || steps.len() > MAX_TASK_BATCH_ACTIONS {
        return Err(invalid(format!(
            "Supply 1 to {MAX_TASK_BATCH_ACTIONS} steps."
        )));
    }

    let mut order = Vec::new();
    let mut definitions = BTreeMap::new();
    let mut remaining = milkdrift_persistence::MAX_WORKFLOW_REQUEST_BYTES;
    for step in &steps {
        let alias = step.name.clone();
        let definition = worker(source, step, step.project_handoff(&steps))?;
        // A short plan can repeat a large selection of tools and paths.
        remaining = remaining
            .checked_sub(serde_json::to_vec(&definition)?.len())
            .ok_or_else(|| invalid(PLAN_TOO_LARGE))?;
        if definitions.insert(alias.clone(), definition).is_some() {
            return Err(invalid("Use a different name for each step."));
        }
        order.push(alias);
    }
    // Validate as a closed graph so a name cannot select an existing
    // task. Admission still enforces the workflow's actual remaining limits.
    validate_task_set(&definitions, &WorkflowLimits::default(), |_, _| None)
        .map_err(|error| invalid(error.to_string()))?;
    if source.requires_final_project_check() {
        // The last writer is a property of the dependencies. Step order,
        // names and claims in the model's completion criteria are immaterial.
        let last = TaskRuntime::final_project_worker(&definitions)
            .cloned()
            .ok_or_else(|| invalid(super::CHECK_HINT))?;
        let worker = definitions
            .get_mut(&last)
            .ok_or_else(|| invalid(super::CHECK_HINT))?;
        let allowance = remaining + serde_json::to_vec(&worker.outputs)?.len();
        worker.outputs.remove(ExecutionDispatch::SUCCESSFUL_COMMAND);
        worker.outputs.insert(
            milkdrift_capability::PROJECT_CHECK.into(),
            TaskOutputDeclaration::project_check(),
        );
        if serde_json::to_vec(&worker.outputs)?.len() > allowance {
            return Err(invalid(PLAN_TOO_LARGE));
        }
        worker
            .validate()
            .map_err(|error| invalid(error.to_string()))?;
    }
    order
        .into_iter()
        .map(|alias| {
            let definition = definitions
                .remove(&alias)
                .ok_or_else(|| invalid("Missing plan step."))?;
            Ok(TaskChange::Add { alias, definition })
        })
        .collect()
}

// Compact plans start without caller bindings. After format feedback the
// original instructions travel as data, separate from the repair prompt.
// Older saved retries had only response artifacts and no recoverable goal.
pub(super) fn goal(source: &TaskDefinition) -> Option<TaskInputBinding> {
    if source.inputs.is_empty() {
        return Some(TaskInputBinding::Inline {
            value: TaskInputValue::Text {
                text: source.instructions.clone(),
            },
        });
    }
    source.inputs.get("owner_goal").cloned()
}

fn worker(
    source: &TaskDefinition,
    step: &Step,
    project_handoff: bool,
) -> Result<TaskDefinition, ControlError> {
    let name = step.name.as_str();
    if name.contains(':')
        || matches!(
            name,
            "instructions" | "owner_goal" | milkdrift_model::MODEL_TASK_INPUT_NAME
        )
    {
        return Err(invalid("Choose a step name that can also label an input."));
    }
    if step.instructions.trim().is_empty() || step.done_when.trim().is_empty() {
        return Err(invalid(
            "Each step needs instructions and a completion criterion.",
        ));
    }
    let count = step.after.len();
    let dependencies = step.after.iter().cloned().collect::<BTreeSet<_>>();
    if dependencies.len() != count {
        return Err(invalid("List each dependency only once."));
    }
    let goal = goal(source);
    let (report, scope) = if step.access == "inspect" {
        if !dependencies.is_empty()
            || !matches!(
                &goal,
                Some(TaskInputBinding::Inline {
                    value: TaskInputValue::Text { .. }
                })
            )
        {
            return Err(invalid(
                "Inspection needs the original goal and an empty after list.",
            ));
        }
        (
            "Use read_file with absolute paths in the project folder. Briefly report paths, findings and any errors.",
            " Do only this step. Follow owner_goal.",
        )
    } else if project_handoff && goal.is_some() {
        (
            "Briefly give paths, results and any error. Keep required detail.",
            " Do only this step. Follow owner_goal.",
        )
    } else {
        (
            "Report the observed result.",
            " Do only this step. Follow the requirements and restrictions in owner_goal.",
        )
    };
    let mut instructions = format!(
        "{}\n\nDone when {}\n{report}",
        step.instructions, step.done_when
    );
    let mut outputs = BTreeMap::from([(
        "final_text".into(),
        TaskOutputDeclaration {
            required: true,
            media_type: Some("text/plain".into()),
            max_bytes: 65_536,
        },
    )]);
    if step.access == "check" {
        instructions.push_str(if source.requires_final_project_check() {
            " Run the actual check last. Fix failures and retest."
        } else {
            " Run the actual check as your last process call. Fix failures and retest. Do not run unrelated commands afterwards."
        });
        outputs.insert(
            ExecutionDispatch::SUCCESSFUL_COMMAND.into(),
            TaskOutputDeclaration {
                required: true,
                media_type: Some("application/json".into()),
                max_bytes: 128,
            },
        );
    }
    let mut definition = TaskDefinition {
        title: name.replace(['-', '_'], " "),
        instructions,
        description: String::new(),
        capability: source.capability.clone(),
        actions: None,
        required: true,
        corrective_of: None,
        inputs: dependencies
            .iter()
            .map(|task| {
                (
                    task.to_string(),
                    TaskInputBinding::TaskOutput {
                        task: task.clone(),
                        output: "final_text".into(),
                        optional: false,
                    },
                )
            })
            .collect(),
        dependency_predicates: dependencies
            .iter()
            .map(|task| (task.clone(), DependencyPredicate::Success))
            .collect(),
        dependencies,
        outputs,
        execution: TaskExecution::Standalone,
        paths: Vec::new(),
        tools: Vec::new(),
    };
    if let Some(goal) = goal {
        definition.inputs.insert("owner_goal".into(), goal);
        definition.instructions.push_str(scope);
        // Check before admission so an oversized handoff gets a format
        // hint while the planner can still shorten its step.
        definition
            .validate_supplied_inputs(&BTreeMap::new())
            .map_err(|_| invalid(super::SIZE_HINT))?;
    }
    let binding = source.execution.binding();
    match step.access.as_str() {
        "project" | "check" | "inspect" => {
            let project =
                binding.ok_or_else(|| invalid("This planner has no selected project."))?;
            if project
                .paths
                .iter()
                .any(|path| path.path != project.folder.requested)
            {
                return Err(invalid(
                    "Keep the planner's narrower folder access with same.",
                ));
            }
            if step.access == "inspect" {
                let assistant = project
                    .settings
                    .tool_assistant
                    .as_ref()
                    .ok_or_else(|| invalid("This project has no tool assistant."))?;
                definition.capability = assistant
                    .requirement()
                    .map_err(|error| invalid(error.to_string()))?;
                definition.execution = assistant.inspection(project.generation);
            } else {
                definition.execution = TaskExecution::Project {
                    expected_generation: project.generation,
                };
            }
        }
        "same" => {
            definition.paths.clone_from(&source.paths);
            if let Some(project) = binding {
                definition.execution = TaskExecution::Explicit {
                    expected_generation: project.generation,
                    settings: project.settings.clone(),
                    access: project.access,
                    tools: project.tools.clone(),
                };
            } else {
                definition.tools.clone_from(&source.tools);
            }
        }
        "answer" => {
            if let Some(project) = binding {
                definition.execution = TaskExecution::Explicit {
                    expected_generation: project.generation,
                    settings: ProjectSettings {
                        environment: ProjectEnvironment::Host,
                        allow_changes: false,
                        tool_assistant: None,
                    },
                    access: TaskProjectAccess::None,
                    tools: Vec::new(),
                };
            }
        }
        _ => {
            return Err(invalid("Choose an offered use for each step."));
        }
    }
    Ok(definition)
}

#[cfg(test)]
mod tests {
    use super::*;
    use milkdrift_blueprint::{
        ProjectToolAssistant, TaskPathAccess, TaskProjectBinding, TaskProjectFolder, TaskTool,
    };
    use milkdrift_capability::{CapabilityRequirement, OperationId};
    use serde_json::json;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn planner() -> TestResult<TaskDefinition> {
        Ok(serde_json::from_value(json!({
            "title":"Plan", "instructions":"Write a report",
            "capability":CapabilityRequirement::new(OperationId::new("model.generate")?),
            "actions":{"automatic_repair":true}
        }))?)
    }

    fn step(name: &str, access: &str, after: &[&str]) -> Value {
        json!({"name":name, "after":after, "use":access,
            "instructions":"Describe the result", "done_when":"the totals match"})
    }

    #[test]
    fn oversized_goal_and_step_fail_together_without_shortening_the_goal() -> TestResult {
        let mut source = planner()?;
        source.instructions = "é".repeat(milkdrift_blueprint::MAX_TASK_TEXT_BYTES / 2);
        let mut long = step("draft", "answer", &[]);
        *long.get_mut("instructions").ok_or("missing instructions")? = json!("x".repeat(8192));
        let error = changes(&source, json!({"steps":[long]}))
            .err()
            .ok_or("oversized step accepted")?;
        assert!(error.to_string().contains(super::super::SIZE_HINT));
        let plan = changes(&source, json!({"steps":[step("draft","answer",&[])]}))?;
        let [TaskChange::Add { definition, .. }] = plan.as_slice() else {
            return Err("missing worker".into());
        };
        assert_eq!(
            definition.inputs.get("owner_goal"),
            super::goal(&source).as_ref()
        );
        Ok(())
    }

    #[test]
    fn malformed_or_open_plans_cannot_produce_a_partial_batch() -> TestResult {
        let source = planner()?;
        let a = step("a", "answer", &[]);
        let mut extra = a.clone();
        extra
            .as_object_mut()
            .ok_or("missing step")?
            .insert("tools".into(), json!([]));
        let mut blank = a.clone();
        *blank.get_mut("done_when").ok_or("missing criterion")? = json!(" ");
        let mut too_long = a.clone();
        *too_long
            .get_mut("instructions")
            .ok_or("missing instructions")? =
            json!("x".repeat(milkdrift_blueprint::MAX_TASK_TEXT_BYTES));
        for bad in [
            json!({"steps":[]}),
            json!({"steps":[a,a]}),
            json!({"steps":[a,extra]}),
            json!({"steps":[blank]}),
            json!({"steps":[too_long]}),
            json!({"steps":[a],"question":"Continue?"}),
            json!({"question":" "}),
            json!({"steps":[a],"expected_generation":2}),
            json!({"steps":[step("a","answer",&["b"]),step("b","answer",&["a"])]}),
            json!({"steps":[a,step("b","answer",&["a","a"])]}),
            json!({"steps":[a,step("b","answer",&["outside"])]}),
            json!({"steps":[step("a","answer",&["a"])]}),
            json!({"steps":[step("a","project",&[])]}),
            json!({"steps":[step("a","check",&[])]}),
            json!({"steps":[step("a","unknown",&[])]}),
            json!({"steps":[step("instructions","answer",&[])]}),
            json!({"steps":[step("owner_goal","answer",&[])]}),
            json!({"steps":(0..=MAX_TASK_BATCH_ACTIONS).map(|i|step(&i.to_string(),"answer",&[])).collect::<Vec<_>>()}),
        ] {
            assert!(changes(&source, bad.clone()).is_err(), "{bad}");
        }
        assert_eq!(
            changes(&source, json!({"question":"Which folder?"}))?,
            vec![TaskChange::Wait {
                question: "Which folder?".into()
            }]
        );
        Ok(())
    }

    #[test]
    fn only_workers_read_exclusively_by_other_project_workers_get_brief_handoffs() -> TestResult {
        let steps: Vec<Step> = serde_json::from_value(json!([
            step(
                "verify",
                "check",
                &["edit", "mixed", "text", "same", "narrow"]
            ),
            step("edit", "project", &["inspect"]),
            step("inspect", "check", &[]),
            step("mixed", "project", &[]),
            step("text", "answer", &[]),
            step("same", "same", &[]),
            step("narrow", "project", &[]),
            step("report", "answer", &["mixed"]),
            step("limited", "same", &["narrow"])
        ]))?;
        for step in &steps {
            assert_eq!(
                step.project_handoff(&steps),
                matches!(step.name.as_str(), "edit" | "inspect"),
                "{}",
                step.name
            );
        }
        Ok(())
    }

    fn project_planner(narrow: bool) -> TestResult<TaskDefinition> {
        let mut source = planner()?;
        let folder = |path: std::path::PathBuf| TaskProjectFolder {
            requested: path.display().to_string(),
            physical: path.display().to_string(),
            identity: "folder".into(),
        };
        let root = std::env::current_dir()?;
        let scope = folder(if narrow {
            root.join("notes")
        } else {
            root.clone()
        });
        source.paths.push(TaskPathAccess {
            path: scope.requested.clone(),
            write: false,
        });
        source.tools.push(TaskTool::ReadFile);
        source.execution = TaskExecution::Bound {
            binding: TaskProjectBinding {
                paths: source.paths.clone(),
                scopes: vec![scope],
                project_id: "work".into(),
                generation: 7,
                folder: folder(root),
                settings: ProjectSettings {
                    environment: ProjectEnvironment::Host,
                    allow_changes: false,
                    tool_assistant: None,
                },
                access: TaskProjectAccess::Read,
                tools: source.tools.clone(),
            },
        };
        source.validate()?;
        Ok(source)
    }

    #[test]
    fn inspection_accepts_only_the_reviewed_choice_and_the_original_goal() -> TestResult {
        let mut source = project_planner(false)?;
        let inspect = step("read", "inspect", &[]);
        let plan = json!({"steps":[inspect]});
        assert!(changes(&source, plan.clone()).is_err());
        let assistant = ProjectToolAssistant {
            capability: "inspection-model".into(),
            generation: 3,
        };
        let TaskExecution::Bound { binding } = &mut source.execution else {
            return Err("missing project".into());
        };
        binding.settings.tool_assistant = Some(assistant.clone());
        for field in ["capability", "generation", "tools", "paths"] {
            let mut forged = inspect.clone();
            forged
                .as_object_mut()
                .ok_or("missing step")?
                .insert(field.into(), json!("other"));
            assert!(changes(&source, json!({"steps":[forged]})).is_err());
        }
        assert!(
            changes(
                &source,
                json!({"steps":[
                    step("report","answer",&[]),step("read","inspect",&["report"])
                ]})
            )
            .is_err()
        );
        source
            .inputs
            .insert("owner_goal".into(), goal(&source).ok_or("missing goal")?);
        source.instructions = "Correct the plan".into();
        let batch = changes(&source, plan.clone())?;
        let [TaskChange::Add { definition, .. }] = batch.as_slice() else {
            return Err("missing inspection".into());
        };
        assert_eq!(definition.capability, assistant.requirement()?);
        assert_eq!(definition.execution, assistant.inspection(7));
        assert!(definition.actions.is_none() && definition.dependencies.is_empty());
        assert_eq!(definition.inputs, source.inputs);
        assert_eq!(definition.outputs.len(), 1);
        assert!(definition.outputs.contains_key("final_text"));
        source
            .actions
            .as_mut()
            .ok_or("missing policy")?
            .require_project_check = true;
        assert!(changes(&source, plan.clone()).is_err());
        source
            .actions
            .as_mut()
            .ok_or("missing policy")?
            .require_project_check = false;
        source.inputs.remove("owner_goal");
        source
            .inputs
            .insert("other".into(), goal(&source).ok_or("missing text")?);
        assert!(changes(&source, plan).is_err());
        Ok(())
    }

    #[test]
    fn brief_handoffs_still_fit_at_the_instruction_limit() -> TestResult {
        let source = project_planner(false)?;
        let mut edit: Step = serde_json::from_value(step("edit", "project", &[]))?;
        let limit = milkdrift_blueprint::MAX_TASK_TEXT_BYTES;
        let remaining = limit
            .checked_sub(worker(&source, &edit, false)?.instructions.len())
            .ok_or("example already too long")?;
        edit.instructions.push_str(&"x".repeat(remaining));
        let terminal = worker(&source, &edit, false)?;
        assert_eq!(terminal.instructions.len(), limit);
        terminal.validate()?;
        let handoff = worker(&source, &edit, true)?;
        handoff.validate()?;
        assert!(handoff.instructions.starts_with(&edit.instructions));
        assert_eq!(handoff.inputs, terminal.inputs);
        assert_eq!(handoff.outputs, terminal.outputs);
        Ok(())
    }

    #[test]
    fn same_preserves_narrower_paths_while_project_cannot_widen_them() -> TestResult {
        let source = project_planner(true)?;
        for access in ["project", "check", "inspect"] {
            assert!(changes(&source, json!({"steps":[step("a",access,&[])]})).is_err());
        }
        let plan = changes(
            &source,
            json!({"steps":[step("reader","same",&[]),step("writer","answer",&["reader"])]}),
        )?;
        let [
            TaskChange::Add {
                definition: reader, ..
            },
            TaskChange::Add {
                definition: writer, ..
            },
        ] = plan.as_slice()
        else {
            return Err("missing workers".into());
        };
        assert_eq!(reader.paths, source.paths);
        assert!(matches!(&reader.execution, TaskExecution::Explicit {
            expected_generation:7, access:TaskProjectAccess::Read, tools, ..
        } if *tools == source.tools));
        assert!(writer.paths.is_empty() && writer.tools.is_empty());
        assert!(matches!(&writer.execution, TaskExecution::Explicit {
            expected_generation:7, access:TaskProjectAccess::None, tools, ..
        } if tools.is_empty()));
        Ok(())
    }
}
