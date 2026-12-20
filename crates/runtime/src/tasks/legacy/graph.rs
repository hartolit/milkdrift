//! Check accepted task relationships without resolving a capability or opening a file.

use std::collections::BTreeMap;

use milkdrift_authority::{AuthorityOperation, BoundaryTimeMillis};
use milkdrift_blueprint::{TaskInputBinding, TaskInputValue, WorkflowLimits};
use milkdrift_capability::{InvocationRequest, InvocationValueReference};
use milkdrift_model::{
    ContentPart, Message, MessageRole, ModelTaskRequestDocument, StructuredOutput,
};

use crate::tasks::{
    FrozenTaskStart, TaskRecord, TaskState, WorkflowRecord, admission, inputs, policy, scheduling,
};
use crate::{ResolvedCapability, RuntimeError};

pub(super) fn check(record: &WorkflowRecord) -> Result<(), RuntimeError> {
    let basis = &record.execution_authority;
    if basis.actor().as_str() != record.owner_actor
        || basis.workflow() != &record.id
        || basis.root_run().as_str() != record.id.as_str()
    {
        return Err(history(
            "execution authority belongs to a different workflow or owner",
        ));
    }
    admission::validate_graph(record).map_err(history)?;
    for task in record.tasks.values() {
        // Earlier definitions and withdrawn tasks can name producers that have
        // since been removed. Only the current graph must still connect.
        for definition in &task.previous_definitions {
            definition.validate().map_err(history)?;
        }
        if task.removed {
            task.definition.validate().map_err(history)?;
            // Withdrawn corrections still participate in failure accounting.
            if task.definition.corrective_of.is_some() {
                policy::lineage_root(record, &task.id)?;
            }
        }
        if let Some(correction) = &task.adopted_correction {
            if !matches!(task.state, TaskState::Failed | TaskState::Stopped) {
                return Err(history(
                    "only failed or stopped work can adopt a correction",
                ));
            }
            admission::correction_result(record, task, correction).map_err(history)?;
        }
        if let Some(start) = &task.frozen {
            check_start(record, task, start)?;
        }
    }
    Ok(())
}

fn check_start(
    record: &WorkflowRecord,
    task: &TaskRecord,
    start: &FrozenTaskStart,
) -> Result<(), RuntimeError> {
    if start.definition != task.definition
        || start.accepted_generation > record.decision_generation
        || start.accepted_generation == 1
    {
        return Err(history(
            "frozen start differs from the accepted task definition or generation",
        ));
    }
    for id in task
        .definition
        .dependencies
        .iter()
        .chain(&task.definition.corrective_of)
    {
        let producer = record
            .tasks
            .get(id)
            .ok_or_else(|| history("frozen dependency missing"))?;
        if producer
            .ended_at
            .is_none_or(|ended| Some(ended) > task.started_at)
            || producer
                .frozen
                .as_ref()
                .is_some_and(|earlier| earlier.accepted_generation >= start.accepted_generation)
        {
            return Err(history("task started before its producer settled"));
        }
    }

    // A replacement may have changed the current value. Reuse the captured
    // bytes by supplied name so two slots reading one name must agree.
    let mut supplied = BTreeMap::new();
    for (slot, binding) in &task.definition.inputs {
        if let TaskInputBinding::Supplied { name, .. } = binding
            && let Some(value) = start.inputs.get(slot)
        {
            if value != &TaskInputValue::Absent && !record.inputs.contains_key(name) {
                return Err(history("previously supplied name missing at cutover"));
            }
            supplied.insert(name.clone(), value.clone());
        }
    }
    if inputs::resolve_inputs(&record.tasks, &supplied, task).map_err(history)? != start.inputs {
        return Err(history("frozen inputs differ from their accepted sources"));
    }
    scheduling::validate_resolved(task, &start.inputs).map_err(history)?;
    check_dispatch(record, task, start)
}

fn check_dispatch(
    record: &WorkflowRecord,
    task: &TaskRecord,
    start: &FrozenTaskStart,
) -> Result<(), RuntimeError> {
    let dispatch = &start.dispatch;
    let selection = dispatch.resolution();
    let requirement = &task.definition.capability;
    // Both ceilings were frozen at start. The owner can change limits later.
    // Check whether the saved pair could come from a legal task allowance.
    let budget = dispatch
        .task_artifact_budget()
        .ok_or_else(|| history("missing task artifact budget"))?;
    let tasks = budget
        .max_total_artifact_bytes()
        .checked_div(crate::tasks::TASK_OUTPUT_BYTES)
        .and_then(|limit| u32::try_from(limit).ok())
        .ok_or_else(|| history("invalid task artifact budget"))?;
    WorkflowLimits {
        tasks,
        concurrent_tasks: 1,
        tool_calls_per_task: dispatch.maximum_tool_calls(),
        ..WorkflowLimits::default()
    }
    .validate()
    .map_err(history)?;
    if !dispatch.is_task()
        || budget != &scheduling::artifact_budget(tasks).map_err(history)?
        || dispatch.native_path_claims() != task.definition.paths
        || dispatch.task_tools() != task.definition.tools
        || dispatch.revision()
            != &admission::revision_identity(&serde_json::to_vec(&task.definition)?)?
        || dispatch.execution().as_str() != format!("execution_{}", task.id)
        || selection.operation() != requirement.operation()
        || requirement
            .exact_capability()
            .is_some_and(|id| id != selection.capability())
        || requirement
            .provider_profile_ref()
            .is_some_and(|profile| Some(profile) != selection.provider_profile())
    {
        return Err(history(
            "dispatch differs from the accepted task or capability selection",
        ));
    }
    if let Some(placement) = requirement.placement() {
        selection.validate_placement(placement).map_err(history)?;
    }
    let request = dispatch.request();
    selection.validate_request(request).map_err(history)?;
    let expected = scheduling::invocation_request(
        task,
        &start.inputs,
        selection,
        request.invocation().clone(),
        || saved_context(request),
    )
    .map_err(history)?;
    if &expected != request {
        return Err(history(
            "dispatch request differs from the frozen instructions or inputs",
        ));
    }
    check_authority(record, task, start)
}

fn check_authority(
    record: &WorkflowRecord,
    task: &TaskRecord,
    start: &FrozenTaskStart,
) -> Result<(), RuntimeError> {
    let dispatch = &start.dispatch;
    let selection = dispatch.resolution();
    let resolution = dispatch.resolution_authorization();
    ResolvedCapability::check_authorization(selection, resolution).map_err(history)?;
    let request = resolution.request();
    let started = task
        .started_at
        .ok_or_else(|| history("dispatch lacks a start time"))?;
    let mut expected = record.execution_authority.request(
        request.decision.clone(),
        AuthorityOperation::InvokeCapability,
        request.resources.clone(),
        request.budget,
        BoundaryTimeMillis::new(started.get()),
        request.provenance.clone(),
    );
    if dispatch.execution_authority() != &record.execution_authority
        || request != &expected
        || request.provenance.revision.as_ref() != Some(dispatch.revision())
        || request.provenance.node.as_ref() != Some(dispatch.node())
        || request.provenance.execution.as_deref() != Some(dispatch.execution().as_str())
        || request.provenance.attempt.as_deref() != Some(dispatch.attempt().as_str())
        || request.provenance.idempotency != Some(selection.operation_contract().idempotency())
        || request.resources.category.as_ref() != Some(selection.category())
        || request.resources.execution_trust_class != Some(selection.execution_trust())
        || request.resources.side_effect != selection.operation_contract().side_effect()
        || !request
            .resources
            .filesystem
            .ends_with(&scheduling::filesystem(task).map_err(history)?)
    {
        return Err(history(
            "selection decision differs from the frozen authority or attempt",
        ));
    }
    let entry = dispatch.entry_authorization();
    if start.entered {
        let duration = start
            .execution_duration
            .as_ref()
            .ok_or_else(|| history("entry lacks a start time"))?;
        expected.decision = entry.request().decision.clone();
        expected.evaluated_at = BoundaryTimeMillis::new(duration.started_at.get());
    }
    if !entry.is_allowed() || entry.request() != &expected {
        return Err(history("entry decision differs from the selected attempt"));
    }
    Ok(())
}

// The planner's second message describes the graph at start. Later edits can
// make that graph impossible to recover from the current task rows.
fn saved_context(request: &InvocationRequest) -> Result<(Message, StructuredOutput), RuntimeError> {
    let missing = || history("missing or malformed planner context");
    let input = request
        .inputs()
        .iter()
        .find(|input| input.name() == milkdrift_model::MODEL_TASK_INPUT_NAME)
        .ok_or_else(missing)?;
    let InvocationValueReference::Inline { value } = input.value() else {
        return Err(missing());
    };
    let document = ModelTaskRequestDocument::from_json(&serde_json::to_vec(value.value())?)
        .map_err(history)?;
    let model = document.body();
    let [_, context] = model.messages() else {
        return Err(missing());
    };
    if context.role() != MessageRole::User
        || !matches!(context.parts(), [ContentPart::Text { text }] if !text.is_empty())
    {
        return Err(missing());
    }
    Ok((
        context.clone(),
        model.structured_output().ok_or_else(missing)?.clone(),
    ))
}

fn history(reason: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::InvalidHistory(reason.to_string())
}
