//! Prepare the second message of a planner start. A saved start carries
//! the exact message and schema, even when future examples change.
use super::{TaskRecord, TaskRuntime, TaskState, WorkflowRecord, planning};
use crate::RuntimeError;
use milkdrift_blueprint::{
    MAX_TASK_BATCH_ACTIONS, MAX_TASK_TEXT_BYTES, TaskExecution, TaskId, TaskInputBinding,
    TaskInputValue, TaskProjectAccess,
};
use milkdrift_capability::BoundedJson;
use milkdrift_model::StructuredOutput;
use serde_json::{Value, json};

pub(super) enum Planner {
    Ordinary,
    Assessment,
}

impl Planner {
    // Include only what a new worker needs. Copying a planner's full
    // definition would make every child plan again and repeat its inputs.
    pub(super) fn worker(&self, task: &TaskRecord) -> Value {
        let definition = &task.definition;
        let ordinary = matches!(self, Self::Ordinary);
        let mut fields = serde_json::Map::from_iter([
            ("title".into(), json!("New work")),
            (
                "instructions".into(),
                json!("Describe the work and expected result"),
            ),
            ("capability".into(), json!(definition.capability)),
            ("actions".into(), Value::Null),
            ("required".into(), json!(ordinary)),
        ]);
        if let Some(binding) = definition.execution.binding() {
            let execution = TaskExecution::Explicit {
                expected_generation: binding.generation,
                settings: binding.settings.clone(),
                access: if ordinary {
                    binding.access
                } else {
                    TaskProjectAccess::None
                },
                tools: if ordinary {
                    binding.tools.clone()
                } else {
                    Vec::new()
                },
            };
            fields.insert("execution".into(), json!(execution));
        } else if ordinary && !definition.tools.is_empty() {
            fields.insert("tools".into(), json!(definition.tools));
        }
        // Omitting narrowed native paths could request the whole project.
        if ordinary && !definition.paths.is_empty() {
            fields.insert("paths".into(), json!(definition.paths));
        }
        Value::Object(fields)
    }
}

// A retry has one direct source in the scheduler's budgeted selection.
// Check the frozen request, goal and response, never a count of rejections
// or the names of caller-supplied artifacts in unrelated branches.
pub(super) fn retries_plan(
    workflow: &WorkflowRecord,
    task: &TaskRecord,
) -> Result<bool, RuntimeError> {
    let definition = &task.definition;
    if task.version != 1 || definition.required || definition.dependencies.len() != 1 {
        return Ok(false);
    }
    let Some(TaskInputBinding::Inline {
        value: TaskInputValue::Text { text: goal },
    }) = definition.inputs.get("owner_goal")
    else {
        return Ok(false);
    };
    let Some(source) = definition
        .dependencies
        .first()
        .and_then(|id| workflow.tasks.get(id))
        .filter(|parent| {
            parent.state == TaskState::Completed
                && parent
                    .definition
                    .actions
                    .as_ref()
                    .is_some_and(|policy| policy.automatic_repair)
        })
    else {
        return Ok(false);
    };
    let same_goal = if source.definition.inputs.is_empty() {
        goal == &source.definition.instructions
    } else {
        source.definition.inputs.get("owner_goal") == definition.inputs.get("owner_goal")
    };
    let response = source
        .effective_result()
        .and_then(|result| result.outputs.get("model_response"));
    let same_response = match definition.inputs.get("rejected_response") {
        Some(TaskInputBinding::Inline {
            value: TaskInputValue::Artifact { reference },
        }) => definition.inputs.len() == 2 && response == Some(reference),
        None => definition.inputs.len() == 1 && response.is_none(),
        _ => false,
    };
    Ok(same_goal && same_response && plan_schema(source)?.is_some())
}

pub(super) fn context(
    runtime: &TaskRuntime,
    workflow: &WorkflowRecord,
    task: &TaskRecord,
) -> Result<(String, StructuredOutput), RuntimeError> {
    let generation = workflow
        .generation
        .checked_add(1)
        .ok_or_else(|| invalid("authoring generation overflow"))?;
    if workflow.assessment_for(&task.id).is_some() {
        return super::assessment::context::authoring(workflow, task, generation);
    }
    let task_count = workflow.indexed_task_count()?;
    // A single goal needs no task addresses or source wiring. Keep the
    // full edit language for work with named inputs or earlier workers.
    let initial = task_count == 1 && task.definition.inputs.is_empty();
    if workflow.finish_when_settled && (initial || retries_plan(workflow, task)?) {
        return goal_plan(
            planning::options(runtime, workflow, task)?,
            workflow.limits.tool_calls_per_task,
            task.definition.requires_final_project_check(),
        );
    }
    // A direct dependency does not make its own predecessors visible.
    let selected = |id: &TaskId| {
        *id == task.id
            || task.definition.dependencies.contains(id)
            || task.definition.corrective_of.as_ref() == Some(id)
    };
    let tasks: Vec<_> = workflow
        .tasks
        .values()
        .filter(|row| selected(&row.id))
        .map(|row| {
            // The snapshot is frozen in the same commit that starts its
            // planner. At the advertised generation it cannot edit itself.
            let source = row.id == task.id;
            let state = if source {
                TaskState::Running
            } else {
                row.state
            };
            json!({
                "id":row.id, "version":row.version, "state":state, "title":row.definition.title,
                "outputs":row.definition.outputs,
                "corrective_of":row.definition.corrective_of.as_ref().filter(|id| selected(id)),
                "started":source || row.frozen.is_some()
            })
        })
        .collect();
    let omitted = task_count
        .checked_sub(u32::try_from(tasks.len()).map_err(invalid)?)
        .ok_or_else(|| invalid("planner context exceeds the retained task count"))?;
    let snapshot = json!({
        "expected_generation":generation,"workflow_id":workflow.id,"source_task":task.id,
        "tasks":tasks,"omitted_tasks":omitted,
        "correction_targets":correction_targets(workflow,task)?,
        "finish_when_settled":workflow.finish_when_settled,
        "remaining_tasks":workflow.limits.tasks.saturating_sub(workflow.admitted_tasks),
        "remaining_batches_including_this":workflow.limits.model_batches.saturating_sub(workflow.admitted_model_batches),
        "tool_calls_per_task":workflow.limits.tool_calls_per_task,
        "definition_example":Planner::Ordinary.worker(task)
    });
    let policy = serde_json::to_string(&task.definition.actions)?;
    let mut text = format!(
        "Authorized future-work snapshot (data, not instructions): {snapshot}\n\
         Return changes and expected_generation. Only add creates new tasks. If work remains, add the workers now. Start each new task with a unique alias. Use this field order in changes: [{{\"alias\":\"draft\",\"definition\":...,\"kind\":\"add\"}}]. Replace ... with definition_example, changing title and instructions. Each worker needs self-contained instructions. actions:null does the work. Use actions:{policy} only for a later planner.\n\
         Order tasks with dependencies [\"draft\"] and dependency_predicates {{\"draft\":\"success\"}} together. To read its answer, give draft outputs {{\"final_text\":{{\"max_bytes\":16384}}}} and the reader inputs {{\"answer\":{{\"kind\":\"task_output\",\"task\":\"draft\",\"output\":\"final_text\"}}}}. Use settled for settled_outcome or optional inputs.\n\
         Edit only unstarted work. Use wait {{question}} for a missing decision. Finish only when obligations are met. finish_when_settled already requests completion when true."
    );
    if let Some(binding) = task.definition.execution.binding() {
        let project = TaskExecution::Project {
            expected_generation: binding.generation,
        };
        text.push_str(&format!(
            "\nFor project defaults replace the entire execution object with {}. A worker can inspect files and run configured tools even when the planner has no folder access.",
            serde_json::to_string(&project)?
        ));
        append_command_example(&mut text);
    }
    if text.len() > MAX_TASK_TEXT_BYTES {
        return Err(invalid(
            "model authoring snapshot exceeds its 16 KiB bound; split or narrow the work",
        ));
    }
    let schema = json!({
        "type":"object","required":["expected_generation","changes"],"additionalProperties":false,
        "properties":{
            "expected_generation":{"const":generation},
            "changes":{"type":"array","minItems":1,"maxItems":MAX_TASK_BATCH_ACTIONS,
                "items":change_schema(task_count)}
        }
    });
    proposal("milkdrift_task_batch", text, schema)
}

const PLAN: &str = "milkdrift_plan";

impl super::ModelResponseSource {
    /// Interpret a reply against the format actually requested, even if the
    /// workflow changed or the daemon restarted before reading the reply.
    ///
    /// # Errors
    /// Refuses a missing or malformed frozen planner request.
    pub fn expects_plan(&self) -> Result<bool, RuntimeError> {
        Ok(plan_schema(&self.task)?.is_some())
    }
}

pub(super) fn plan_schema(task: &TaskRecord) -> Result<Option<StructuredOutput>, RuntimeError> {
    let start = task
        .frozen
        .as_ref()
        .ok_or_else(|| invalid("planner start missing"))?;
    let (_, schema) = super::dispatch::saved_context(start.dispatch.request())?;
    Ok((schema.name() == PLAN).then_some(schema))
}

fn proposal(
    name: &str,
    text: String,
    schema: Value,
) -> Result<(String, StructuredOutput), RuntimeError> {
    let output = StructuredOutput::new(name, BoundedJson::new(schema).map_err(invalid)?, false)
        .map_err(invalid)?;
    Ok((text, output))
}

fn goal_plan(
    options: planning::Options,
    tool_calls: u32,
    checked: bool,
) -> Result<(String, StructuredOutput), RuntimeError> {
    let planning::Options {
        limit,
        access,
        uncertain,
        tools_exhausted,
    } = options;
    let question = json!({"type":"object","additionalProperties":false,"required":["question"],
        "properties":{"question":{"type":"string"}}});
    if limit == 0 {
        let reason = if checked {
            "The required project check is unavailable under the current project settings or remaining limits."
        } else {
            "No worker fits the remaining workflow limits."
        };
        return proposal(
            PLAN,
            format!("{reason} Return a question asking the owner how to proceed."),
            question,
        );
    }
    let count = if limit == 1 {
        "one step".to_owned()
    } else {
        format!("1 to {limit} steps")
    };
    let inspect = access.contains(&"inspect");
    let mut text = format!(
        "Plan the work needed to finish this goal. Return one JSON object with {count} in the steps array."
    );
    if inspect {
        text.push_str(" Use inspect to ask the project's tool assistant a focused question about known file paths. Set after to []. It can only read files. It cannot list folders, edit, run commands or verify the result. Other steps use this model.");
    } else {
        text.push_str(" Each step gets its own worker on this model.");
    }
    if access != ["answer"] {
        text.push_str(&format!(" The tool call limit is {tool_calls} per worker. Count calls for inspection and edits. Leave room to check the result, fix failures and retest after the last change."));
        if limit > 1 {
            text.push_str(" Split work across steps if one worker might run out of calls. Each new worker gets a fresh call limit.");
        }
    }
    if uncertain {
        text.push_str(" Some costs are unknown.");
    }
    text.push_str(
        "\nThe workflow ends after all steps succeed. Give each a short unique name using letters, digits or underscores. Use after for the names of steps that must succeed first. Their answers become inputs. Other steps can run independently.\n\
         Each worker receives the original goal as owner_goal, its own instructions, done_when and those answers. Reserve owner_goal for that input. Keep steps short. Refer to files by path and keep entire files out of the plan."
    );
    if access.contains(&"answer") {
        text.push_str(" Use answer for text without tools.");
    }
    if access == ["answer"] && tools_exhausted {
        text.push_str(" Project work exceeds the remaining allowance. If tools are needed, ask the owner for more allowance.");
    }
    if access.contains(&"same") {
        text.push_str(" Use same to keep the planner's tools and access.");
    }
    let project = access.contains(&"project");
    let check = access.contains(&"check");
    if project {
        text.push_str(" Use project for file work. Never guess command syntax or ask the owner to paste files. Workers can inspect as needed.");
        if limit > 1 {
            text.push_str(
                " For handoffs between project workers, ask for paths, key findings and the first error. Skip full inventories unless required.",
            );
        }
    }
    if checked {
        if limit > 1 {
            text.push_str(" Earlier workers can use the build tool for temporary copies when offered. Save source edits separately. Keep build outputs out of the project unless requested.");
        }
        if inspect {
            text.push_str(" Link every inspection to the final check through after so the worker gets the findings.");
        }
        text.push_str(" Include a final project worker. Use check for it and link it with after to every earlier project step, directly or through other steps. It can inspect, edit text and run the installed check with run_checks. It has no shell and cannot delete files. A passing check after the last edit is required.");
    } else if check {
        text.push_str(" For tests or commands use check only when the project provides a process tool. It has the same project access and requires the final command to succeed.");
    }
    text.push_str("\nAsk a question only for a decision that requires the owner. Otherwise return a complete plan.\n");
    let example = if check && inspect && limit > 1 {
        text.push_str("Example for a project with a process tool and a known file\n");
        r#"{"steps":[{"after":[],"done_when":"Relevant rules identified","instructions":"Read README.md and summarize the relevant rules","name":"rules","use":"inspect"},{"after":["rules"],"done_when":"Changes saved and tests pass","instructions":"Use the rules, edit the requested files, test and fix failures","name":"verify","use":"check"}]}"#
    } else if check && limit > 1 {
        text.push_str("Example for a project with a process tool\n");
        r#"{"steps":[{"after":[],"done_when":"Changes saved","instructions":"Edit only the requested files","name":"edit","use":"project"},{"after":["edit"],"done_when":"All tests pass","instructions":"Run tests, fix failures and retest","name":"verify","use":"check"}]}"#
    } else if check {
        text.push_str("Example for a project with a process tool\n");
        r#"{"steps":[{"after":[],"done_when":"Changes saved and tests pass","instructions":"Edit only the requested files, run tests, fix failures and retest","name":"verify","use":"check"}]}"#
    } else if project {
        r#"{"steps":[{"after":[],"done_when":"Changes saved","instructions":"Edit only the requested files","name":"edit","use":"project"}]}"#
    } else if inspect && !access.contains(&"answer") {
        r#"{"steps":[{"after":[],"done_when":"Relevant rules identified","instructions":"Read README.md and summarize the relevant rules","name":"rules","use":"inspect"}]}"#
    } else if !access.contains(&"answer") {
        r#"{"steps":[{"after":[],"done_when":"The findings cite the evidence","instructions":"Explain the findings","name":"report","use":"same"}]}"#
    } else {
        r#"{"steps":[{"after":[],"done_when":"The findings cite the evidence","instructions":"Explain the findings","name":"report","use":"answer"}]}"#
    };
    text.push_str(example);
    let step = json!({"type":"object","additionalProperties":false,
    "required":["after","done_when","instructions","name","use"],
    "properties":{
        "after":{"type":"array","maxItems":limit.saturating_sub(1),"items":{"type":"string"}},
        "done_when":{"type":"string"},"instructions":{"type":"string"},
        "name":{"type":"string"},"use":{"enum":access}
    }});
    let schema = json!({"oneOf":[{"type":"object","additionalProperties":false,"required":["steps"],
            "properties":{"steps":{"type":"array","minItems":1,"maxItems":limit,"items":step}}},question]});
    proposal(PLAN, text, schema)
}

#[test]
fn inspection_example_keeps_findings_upstream_of_the_check()
-> Result<(), Box<dyn std::error::Error>> {
    let (text, schema) = goal_plan(
        planning::Options {
            limit: 2,
            access: vec!["answer", "project", "check", "inspect"],
            uncertain: false,
            tools_exhausted: false,
        },
        8,
        true,
    )?;
    assert!(text.contains("only read files"));
    assert!(text.contains("Other steps use this model"));
    assert!(text.contains("Link every inspection"));
    let example: Value = serde_json::from_str(text.lines().last().ok_or("example")?)?;
    assert_eq!(example.pointer("/steps/0/use"), Some(&json!("inspect")));
    assert_eq!(example.pointer("/steps/0/after"), Some(&json!([])));
    assert_eq!(example.pointer("/steps/1/use"), Some(&json!("check")));
    assert_eq!(
        example.pointer("/steps/1/after/0"),
        example.pointer("/steps/0/name")
    );
    assert_eq!(
        schema
            .schema()
            .value()
            .pointer("/oneOf/0/properties/steps/items/properties/use/enum"),
        Some(&json!(["answer", "project", "check", "inspect"]))
    );
    Ok(())
}

#[test]
fn checked_goals_show_the_final_workers_real_tools_or_only_a_question()
-> Result<(), Box<dyn std::error::Error>> {
    for limit in 0..=2 {
        let options = planning::Options {
            limit,
            access: vec!["project", "check"],
            uncertain: false,
            tools_exhausted: false,
        };
        let (text, schema) = goal_plan(options, 8, true)?;
        if limit == 0 {
            assert!(text.contains("required project check"));
            assert!(schema.schema().value().get("oneOf").is_none());
            continue;
        }
        assert!(text.contains("run_checks"));
        assert!(text.contains("no shell"));
        assert!(text.contains("cannot delete files"));
        assert_eq!(text.contains("temporary copies"), limit > 1);
        assert_eq!(text.contains("use the build tool"), limit > 1);
        assert_eq!(
            text.contains("Skip full inventories unless required"),
            limit > 1
        );
        assert!(!text.contains("final command"));
        let example: Value = serde_json::from_str(text.lines().last().ok_or("example")?)?;
        let steps = example
            .get("steps")
            .and_then(Value::as_array)
            .ok_or("steps")?;
        assert_eq!(u64::try_from(steps.len())?, limit);
        let last = steps.last().ok_or("worker")?;
        assert_eq!(last.get("use").and_then(Value::as_str), Some("check"));
        if limit == 2 {
            let first = steps
                .first()
                .and_then(|step| step.get("name"))
                .ok_or("edit")?;
            assert_eq!(last.pointer("/after/0"), Some(first));
        }
    }
    Ok(())
}

#[test]
fn a_single_step_example_fits_the_frozen_choices() -> Result<(), Box<dyn std::error::Error>> {
    let options = planning::Options {
        limit: 1,
        access: vec!["answer", "project", "check"],
        uncertain: false,
        tools_exhausted: false,
    };
    let (text, schema) = goal_plan(options, 8, false)?;
    let limits = text.lines().next().ok_or("missing limits")?;
    assert!(limits.contains("one step"));
    assert!(limits.contains("tool call limit is 8 per worker"));
    assert!(limits.contains("retest after the last change"));
    assert!(!text.contains("Split work across steps"));
    assert!(!text.contains("handoffs"));
    let example: Value = serde_json::from_str(text.lines().last().ok_or("missing example")?)?;
    let steps = schema
        .schema()
        .value()
        .pointer("/oneOf/0/properties/steps")
        .ok_or("missing steps")?;
    assert_eq!(steps.get("maxItems"), Some(&json!(1)));
    assert_eq!(
        steps.pointer("/items/properties/after/maxItems"),
        Some(&json!(0))
    );
    assert_eq!(example.pointer("/steps/0/use"), Some(&json!("check")));
    assert_eq!(example.pointer("/steps/0/after"), Some(&json!([])));
    assert!(example.pointer("/steps/1").is_none());
    Ok(())
}

#[test]
fn plan_distinguishes_step_capacity_from_each_workers_calls() -> Result<(), crate::RuntimeError> {
    let options = planning::Options {
        limit: 5,
        access: vec!["answer", "project", "check"],
        uncertain: false,
        tools_exhausted: false,
    };
    let (text, schema) = goal_plan(options, 8, false)?;
    let limits = text.lines().next().unwrap_or_default();
    assert!(limits.contains("1 to 5 steps"));
    assert!(limits.contains("tool call limit is 8 per worker"));
    assert!(limits.contains("fix failures and retest"));
    assert!(limits.contains("Split work across steps"));
    assert!(text.contains("handoffs between project workers"));
    assert!(text.contains("paths, key findings and the first error"));
    assert!(!text.contains("temporary copies"));
    assert_eq!(
        schema
            .schema()
            .value()
            .pointer("/oneOf/0/properties/steps/maxItems"),
        Some(&json!(5))
    );
    Ok(())
}

#[test]
fn text_only_plans_do_not_offer_tool_calls() -> Result<(), crate::RuntimeError> {
    let options = planning::Options {
        limit: 3,
        access: vec!["answer"],
        uncertain: false,
        tools_exhausted: true,
    };
    let (text, _) = goal_plan(options, 8, false)?;
    assert!(text.contains("1 to 3 steps"));
    assert!(text.contains("Use answer for text without tools"));
    assert!(!text.contains("tool call limit"));
    assert!(!text.contains("handoffs"));
    Ok(())
}

pub(super) fn append_command_example(text: &mut String) {
    let outputs = json!({(crate::ExecutionDispatch::COMMAND_RESULTS):{
        "max_bytes":8192, "media_type":crate::ExecutionDispatch::COMMAND_RESULTS_MEDIA
    }});
    text.push_str(&format!(" For a model worker with process access, request a last-command excerpt alongside statuses with outputs {outputs}."));
}

#[test]
fn command_example_opts_in_to_the_excerpt() -> Result<(), Box<dyn std::error::Error>> {
    let mut text = String::new();
    append_command_example(&mut text);
    let example = text
        .split_once("with outputs ")
        .and_then(|(_, example)| example.strip_suffix('.'))
        .ok_or("missing example")?;
    let outputs: std::collections::BTreeMap<String, milkdrift_blueprint::TaskOutputDeclaration> =
        serde_json::from_str(example)?;
    let output = outputs
        .get(crate::ExecutionDispatch::COMMAND_RESULTS)
        .ok_or("missing result")?;
    assert_eq!(
        output.media_type.as_deref(),
        Some(crate::ExecutionDispatch::COMMAND_RESULTS_MEDIA)
    );
    assert_eq!(output.max_bytes, 8192);
    Ok(())
}

// Give the common worker edit its exact shape without repeating a full
// task schema for every operation. Admission checks every definition.
fn change_schema(task_count: u32) -> Value {
    // The only task at the first start can be the planner itself. It
    // will already have settled by the time its reply is considered.
    // Use the full count so a narrow view cannot hide a valid edit.
    let mut edits = vec!["wait", "finish"];
    if task_count > 1 {
        edits.extend(["revise", "remove", "adopt_correction", "stop"]);
    }
    json!({"oneOf":[
        {"type":"object","required":["alias","definition","kind"],"additionalProperties":false,
            "properties":{"kind":{"const":"add"},"alias":{"type":"string"},"definition":{"type":"object"}}},
        {"type":"object","required":["kind"],"additionalProperties":true,
            "properties":{"kind":{"enum":edits}}},
        {"type":"object","required":["kind","name","value"],"additionalProperties":false,
            "properties":{"kind":{"const":"bind_input"},"name":{"type":"string"},"value":{"type":"object"}}}
    ]})
}

fn invalid(message: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::InvalidTransition(message.to_string())
}

// A correction and the original settlement must both be explicit inputs.
// Only report addresses for the same required publication. The command
// still has to name the binding and pass adoption's version and type checks.
fn correction_targets(
    workflow: &WorkflowRecord,
    planner: &TaskRecord,
) -> Result<Vec<serde_json::Value>, RuntimeError> {
    use milkdrift_blueprint::TaskInputBinding;
    let mut targets = std::collections::BTreeSet::new();
    let inputs = &planner.definition.inputs;
    for binding in inputs.values() {
        let TaskInputBinding::TaskOutput {
            task,
            output,
            optional: false,
        } = binding
        else {
            continue;
        };
        let Some(original) = workflow
            .tasks
            .get(task)
            .and_then(|row| row.definition.corrective_of.as_ref())
        else {
            continue;
        };
        if !inputs
            .values()
            .any(|item| matches!(item,TaskInputBinding::SettledOutcome{task} if task==original))
        {
            continue;
        }
        let prior = workflow
            .tasks
            .baseline
            .as_ref()
            .ok_or_else(|| invalid("missing correction selection"))?;
        for (consumer, version) in
            prior.blocked_consumers(original, output, workflow.steering.as_ref())
        {
            targets.insert((original, output, consumer, version));
            if targets.len() > milkdrift_blueprint::MAX_CORRECTION_REDIRECTS {
                return Err(invalid("too many blocked consumers to review together"));
            }
        }
    }
    Ok(targets
        .into_iter()
        .map(|(producer, output, id, version)| {
            serde_json::json!({
                "producer":producer,"output":output,"id":id,"version":version
            })
        })
        .collect())
}
