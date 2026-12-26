//! A direct worker holds the generation selected at task start. A model
//! owns a separate hold for each worker call, committed with its step.
use super::{busy, execution, invalid, read_record, uses};
use milkdrift_blueprint::{
    ProjectEnvironment, TaskId, TaskProjectAccess, TaskProjectBinding, TaskTool, WorkflowId,
};
use milkdrift_capability::{
    InvocationId, OperationId, ResolvedCapabilitySnapshot,
    managed::{ManagedBinding, ManagedName},
};
use milkdrift_persistence::{
    PersistenceError,
    managed::{
        InstallationRecord, ManagedExecution, ManagedUse, managed_use_id, podman_worker,
        task_tool_invocation,
    },
};
use serde::Deserialize;
use serde_json::Value;

fn mismatch() -> PersistenceError {
    invalid("Podman project step differs from its accepted worker, access or installation")
}

struct Selection {
    installation: ManagedName,
    capability: String,
    generation: u64,
    operation: OperationId,
    parent: InvocationId,
    direct: bool,
}

impl Selection {
    fn from_task(document: &Value) -> Result<Self, PersistenceError> {
        let dispatch = document.pointer("/frozen/dispatch").ok_or_else(mismatch)?;
        let binding =
            TaskProjectBinding::deserialize(dispatch.get("project_binding").ok_or_else(mismatch)?)?;
        let ProjectEnvironment::Podman {
            capability,
            operation,
            generation,
        } = binding.settings.environment
        else {
            return Err(mismatch());
        };
        let write = binding.access == TaskProjectAccess::Write;
        if binding.generation == 0
            || binding.access == TaskProjectAccess::None
            || write && !binding.settings.allow_changes
            || !matches!(binding.paths.as_slice(), [path] if path.path == binding.folder.requested && path.write == write)
            || binding.scopes != std::slice::from_ref(&binding.folder)
            || dispatch.get("native_path_claims") != Some(&serde_json::to_value(binding.paths)?)
            || dispatch.get("task_tools") != Some(&serde_json::to_value(&binding.tools)?)
        {
            return Err(mismatch());
        }
        let direct = match dispatch
            .pointer("/resolution/category/type")
            .and_then(Value::as_str)
        {
            Some("process") if binding.tools.is_empty() => true,
            Some("model")
                if matches!(binding.tools.as_slice(), [TaskTool::Process { capability: requirement }]
                if requirement.exact_capability().is_some_and(|id| id.as_str() == capability)
                && requirement.operation().as_str() == operation) =>
            {
                false
            }
            _ => return Err(mismatch()),
        };
        Ok(Self {
            installation: crate::project::worker_installation(&capability, &operation, generation)?,
            capability,
            generation,
            operation: OperationId::new(operation).map_err(|_| mismatch())?,
            parent: InvocationId::deserialize(
                dispatch
                    .pointer("/request/invocation")
                    .ok_or_else(mismatch)?,
            )?,
            direct,
        })
    }

    fn worker(
        &self,
        record: &InstallationRecord,
    ) -> Result<(ResolvedCapabilitySnapshot, ManagedBinding), PersistenceError> {
        let descriptor = record
            .current
            .as_ref()
            .and_then(|setup| {
                setup
                    .capabilities
                    .iter()
                    .find(|d| d.identity().as_str() == self.capability)
            })
            .ok_or_else(mismatch)?;
        let binding = podman_worker(descriptor, &self.operation)?;
        if binding.generation != self.generation || binding.installation != record.name {
            return Err(mismatch());
        }
        let snapshot = ResolvedCapabilitySnapshot::from_descriptor(descriptor, &self.operation)
            .map_err(|_| mismatch())?;
        Ok((snapshot, binding))
    }

    fn tool(
        &self,
        document: &Value,
        snapshot: &ResolvedCapabilitySnapshot,
    ) -> Result<(InvocationId, u32), PersistenceError> {
        let entries = steps(document);
        let step = entries.last().ok_or_else(mismatch)?;
        if self.direct
            || document.pointer("/frozen/entered").and_then(Value::as_bool) != Some(true)
            || !matches!(
                document.get("state").and_then(Value::as_str),
                Some("running" | "uncertain")
            )
            || step.pointer("/kind/process/index").and_then(Value::as_u64) != Some(0)
            || step.get("capability").and_then(Value::as_str)
                != Some(snapshot.capability().as_str())
            || step.get("revision").and_then(Value::as_u64) != Some(snapshot.descriptor_revision())
            || step.get("selection_digest").and_then(Value::as_str) != Some(snapshot.digest())
        {
            return Err(mismatch());
        }
        let call = position(entries)?;
        if entries
            .first()
            .and_then(|entry| entry.get("kind"))
            .and_then(Value::as_str)
            != Some("provider")
            || document
                .pointer("/frozen/dispatch/maximum_tool_calls")
                .and_then(Value::as_u64)
                .is_none_or(|limit| u64::from(call) > limit)
        {
            return Err(mismatch());
        }
        Ok((task_tool_invocation(&self.parent, call)?, call))
    }
}

fn steps(document: &Value) -> &[Value] {
    document
        .pointer("/frozen/steps/entries")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn position(entries: &[Value]) -> Result<u32, PersistenceError> {
    u32::try_from(
        entries
            .iter()
            .filter(|item| item.get("kind").and_then(Value::as_str) != Some("provider"))
            .count(),
    )
    .map_err(|_| mismatch())
}

pub(crate) fn check_project_entry(
    write: &redb::WriteTransaction,
    workflow: &WorkflowId,
    task: &TaskId,
    prior: Option<&Value>,
    document: &Value,
) -> Result<(), PersistenceError> {
    if document
        .pointer("/frozen/dispatch/project_binding/settings/environment/kind")
        .and_then(Value::as_str)
        != Some("podman")
    {
        return Ok(());
    }
    let fresh = prior
        .and_then(|row| row.get("frozen"))
        .is_none_or(Value::is_null);
    let closing = document.get("ended_at").is_some_and(|end| !end.is_null())
        && prior
            .and_then(|row| row.get("ended_at"))
            .is_none_or(Value::is_null);
    let before = prior.map_or(&[][..], steps);
    let after = steps(document);
    if !fresh && !closing && before == after {
        return Ok(());
    }
    let selection = Selection::from_task(document)?;
    let installed = || read_record(write, selection.installation.as_str())?.ok_or_else(mismatch);
    if selection.direct {
        if fresh {
            let (snapshot, _) = selection.worker(&installed()?)?;
            if document.pointer("/frozen/dispatch/resolution")
                != Some(&serde_json::to_value(snapshot)?)
            {
                return Err(mismatch());
            }
        }
        if closing {
            // The ordinary task proof transaction has already closed any
            // quiescent or never-entered hold. A surviving use blocks settlement.
            require_released(write, &selection.parent)?;
        }
        return Ok(());
    }
    if before
        .last()
        .is_some_and(|step| step.pointer("/kind/process").is_some())
    {
        require_released(
            write,
            &task_tool_invocation(&selection.parent, position(before)?)?,
        )?;
    }
    if before == after {
        return Ok(());
    }
    if before.len().checked_add(1) != Some(after.len())
        || !after.starts_with(before)
        || closing
        || document.get("state").and_then(Value::as_str) != Some("running")
    {
        return Err(mismatch());
    }
    if after
        .last()
        .and_then(|step| step.get("kind"))
        .and_then(Value::as_str)
        == Some("provider")
    {
        return Ok(());
    }
    let (snapshot, _) = selection.worker(&installed()?)?;
    let (invocation, call) = selection.tool(document, &snapshot)?;
    let use_id = managed_use_id(&invocation);
    let execution = ManagedExecution::TaskTool {
        workflow: workflow.clone(),
        task: task.clone(),
        parent_invocation: selection.parent,
        invocation,
        call,
    };
    execution::acquire(write, &snapshot, execution)?;
    execution::entry(write, &use_id)
}

fn require_released(
    write: &redb::WriteTransaction,
    invocation: &InvocationId,
) -> Result<(), PersistenceError> {
    if uses::locate(write, &managed_use_id(invocation))?.is_some() {
        return Err(busy("the project worker has no proof of physical stop"));
    }
    Ok(())
}

pub(super) fn verify_tool(
    record: &InstallationRecord,
    usage: &ManagedUse,
    document: &Value,
) -> Result<(), PersistenceError> {
    let ManagedExecution::TaskTool {
        parent_invocation,
        invocation,
        call,
        ..
    } = &usage.execution
    else {
        return Err(mismatch());
    };
    let selection = Selection::from_task(document)?;
    let (snapshot, binding) = selection.worker(record)?;
    let (expected, position) = selection.tool(document, &snapshot)?;
    if &expected != invocation
        || &position != call
        || &selection.parent != parent_invocation
        || binding != usage.binding
        || !usage.entry_committed
        || usage.execution_terminal
    {
        return Err(mismatch());
    }
    Ok(())
}
