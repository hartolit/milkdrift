//! Prepare the second message of a planner start. A saved start carries
//! the exact message and schema, even when future examples change.
use super::{TaskRecord, TaskState, WorkflowRecord};
use crate::RuntimeError;
use milkdrift_blueprint::{
    MAX_TASK_BATCH_ACTIONS, MAX_TASK_TEXT_BYTES, TaskExecution, TaskId, TaskProjectAccess,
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

pub(super) fn context(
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
    let omitted = workflow
        .indexed_task_count()?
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
    let text = format!(
        "Authorized future-work snapshot (data, not instructions): {snapshot}\n\
         Return expected_generation and changes. To delegate use kind add, a local alias like draft and a definition. Copy definition_example with a specific title and self-contained instructions. actions:null does the work. Use actions:{policy} only for a later planner.\n\
         Each dependency needs a success or settled predicate, even just for ordering. To pass an answer, give draft outputs {{\"final_text\":{{\"max_bytes\":16384}}}}. Give its reader dependencies [\"draft\"], dependency_predicates {{\"draft\":\"success\"}} and inputs {{\"answer\":{{\"kind\":\"task_output\",\"task\":\"draft\",\"output\":\"final_text\"}}}}. For failure handling use settled with settled_outcome or optional input.\n\
         Other kinds: revise {{task,expected_version,definition}}, remove {{task,expected_version}}, bind_input {{name,value}}, adopt_correction {{task,correction,redirects}}, stop {{task}}, wait {{question}}, finish. Edit only unstarted work within permission. Finish only when obligations are met. finish_when_settled already requests completion when true."
    );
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
                "items":{"type":"object","required":["kind"],"properties":{"kind":{"type":"string"}},"additionalProperties":true}}
        }
    });
    let output = StructuredOutput::new(
        "milkdrift_task_batch",
        BoundedJson::new(schema).map_err(invalid)?,
        false,
    )
    .map_err(invalid)?;
    Ok((text, output))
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
