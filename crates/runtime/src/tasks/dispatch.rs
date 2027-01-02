//! Check a frozen dispatch from its own task and the workflow metadata. Workers
//! cannot reconstruct the input map or the planner's graph as they were at start.

use std::collections::BTreeMap;

use milkdrift_authority::{AuthorityOperation, BoundaryTimeMillis};
use milkdrift_blueprint::{TaskInputBinding, TaskInputValue, WorkflowLimits};
use milkdrift_capability::{InvocationRequest, InvocationValueReference};
use milkdrift_model::{
    ContentPart, Message, MessageRole, ModelTaskRequestDocument, StructuredOutput,
};

use super::{FrozenTaskStart, TaskRecord, WorkflowRecord, admission, scheduling};
use crate::{ExecutionDispatch, ResolvedCapability, RuntimeError};

pub(super) fn check_basis(record: &WorkflowRecord) -> Result<(), RuntimeError> {
    let basis = &record.execution_authority;
    if basis.actor().as_str() != record.owner_actor
        || basis.workflow() != &record.id
        || basis.root_run().as_str() != record.id.as_str()
        || record.authority_generation.is_some_and(|generation| {
            record.account.revision < 2 || !(2..=record.decision_generation).contains(&generation)
        })
    {
        return Err(history(
            "execution authority belongs to a different workflow or owner",
        ));
    }
    Ok(())
}

// Earlier dispatches and initialized workspaces can retain a smaller
// immutable ceiling. Validate their exact shape without using current policy.
pub(super) fn check_budget(
    budget: &milkdrift_workspace::WorkspaceBudget,
) -> Result<(), RuntimeError> {
    let count = budget.max_artifacts();
    let total = budget.max_total_artifact_bytes();
    if !(64..=262_144).contains(&count)
        || !count.is_multiple_of(64)
        || !total.is_multiple_of(super::TASK_OUTPUT_BYTES)
        || count.checked_div(64) != total.checked_div(super::TASK_OUTPUT_BYTES)
        || budget
            != &milkdrift_workspace::WorkspaceBudget::new(count, super::TASK_OUTPUT_BYTES, total)
                .map_err(history)?
    {
        return Err(history("inconsistent task artifact budget"));
    }
    Ok(())
}

pub(super) fn check(
    record: &WorkflowRecord,
    task: &TaskRecord,
    start: &FrozenTaskStart,
) -> Result<(), RuntimeError> {
    check_basis(record)?;
    if start.definition != task.definition
        || !(2..=record.decision_generation).contains(&start.accepted_generation)
        || start.accepted_generation > record.generation
    {
        return Err(history(
            "frozen start differs from the accepted task definition or generation",
        ));
    }
    task.definition.validate().map_err(history)?;
    check_inputs(task, start)?;
    let dispatch = &start.dispatch;
    let selection = dispatch.resolution();
    super::plan_selection::check_assistant(&task.definition, selection).map_err(history)?;
    let requirement = &task.definition.capability;
    check_budget(
        dispatch
            .task_artifact_budget()
            .ok_or_else(|| history("missing task artifact budget"))?,
    )?;
    WorkflowLimits {
        tool_calls_per_task: dispatch.maximum_tool_calls(),
        ..WorkflowLimits::default()
    }
    .validate()
    .map_err(history)?;
    if !dispatch.is_task()
        || dispatch.run().as_str() != record.id.as_str()
        || dispatch.node().as_str() != task.id.as_str()
        || dispatch.native_path_claims() != task.definition.paths
        || dispatch.project_binding() != task.definition.execution.binding()
        || dispatch.task_tools() != task.definition.tools
        || dispatch.project_check() != ExecutionDispatch::requires_project_check(&task.definition)
        || dispatch.command_results().is_some_and(|output| {
            task.definition
                .outputs
                .get(ExecutionDispatch::COMMAND_RESULTS)
                != Some(output)
        })
        || dispatch.successful_command().is_some_and(|output| {
            task.definition
                .outputs
                .get(ExecutionDispatch::SUCCESSFUL_COMMAND)
                != Some(output)
        })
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

// Request encoding can erase distinctions such as explicit JSON null and an
// absent optional value. Check the original bindings before rendering them.
fn check_inputs(task: &TaskRecord, start: &FrozenTaskStart) -> Result<(), RuntimeError> {
    let mismatch = || history("frozen inputs differ from the accepted task bindings");
    if start.inputs.len() != task.definition.inputs.len() {
        return Err(mismatch());
    }
    let mut supplied = BTreeMap::new();
    for (slot, binding) in &task.definition.inputs {
        let captured = start.inputs.get(slot).ok_or_else(mismatch)?;
        let valid = match binding {
            TaskInputBinding::Inline { value } => captured == value,
            TaskInputBinding::Supplied { name, optional } => {
                (*optional || captured != &TaskInputValue::Absent)
                    && supplied
                        .insert(name, captured)
                        .is_none_or(|other| other == captured)
            }
            TaskInputBinding::TaskOutput { optional, .. } => {
                matches!(captured, TaskInputValue::Artifact { .. })
                    || (*optional && captured == &TaskInputValue::Absent)
            }
            TaskInputBinding::SettledOutcome { .. } => {
                matches!(captured, TaskInputValue::Json { .. })
            }
        };
        if !valid {
            return Err(mismatch());
        }
    }
    scheduling::validate_resolved(task, &start.inputs).map_err(history)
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
    // The immutable start can predate an independent binding. Its grant,
    // decision and limits stay attached to that start through redispatch.
    let frozen = dispatch.execution_authority();
    let current = &record.execution_authority;
    let earlier = record
        .authority_generation
        .is_some_and(|generation| start.accepted_generation < generation);
    if frozen.actor() != current.actor()
        || frozen.workflow() != current.workflow()
        || frozen.root_run() != current.root_run()
        || frozen.lineage_revision() != current.lineage_revision()
        || earlier == (frozen == current)
    {
        return Err(history(
            "frozen execution basis contradicts the workflow binding",
        ));
    }
    let mut expected = frozen.request(
        request.decision.clone(),
        AuthorityOperation::InvokeCapability,
        request.resources.clone(),
        request.budget,
        BoundaryTimeMillis::new(started.get()),
        request.provenance.clone(),
    )?;
    if request != &expected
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
            .ends_with(&scheduling::filesystem(&task.definition).map_err(history)?)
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
pub(super) fn saved_context(
    request: &InvocationRequest,
) -> Result<(Message, StructuredOutput), RuntimeError> {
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
