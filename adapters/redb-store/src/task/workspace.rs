//! A workflow has one immutable artifact workspace. A new task cannot
//! change its size by changing a policy limit or racing an earlier upload.
use super::{WorkflowSnapshot, add, bounds, capacity};
use crate::{
    artifact, error, json,
    schema::{TASK_OUTPUT_USAGE, TASK_WORKFLOWS},
};
use milkdrift_blueprint::{MAX_LIVE_WORKFLOW_TASKS, MAX_TASK_OUTPUT_BYTES, TaskId, WorkflowId};
use milkdrift_persistence::PersistenceError;
use milkdrift_workspace::{ArtifactOwner, RunId, WorkspaceBudget, WorkspaceUsage};
use redb::ReadableTable;
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

#[cfg(test)]
mod tests;

fn owner(workflow: &WorkflowId) -> Result<ArtifactOwner, PersistenceError> {
    Ok(ArtifactOwner::Workflow {
        run: RunId::new(workflow.as_str())
            .map_err(|_| error::corruption("invalid workflow artifact owner"))?,
    })
}

pub(super) fn budget(
    read: &redb::ReadTransaction,
    workflow: &WorkflowId,
) -> Result<Option<WorkspaceBudget>, PersistenceError> {
    Ok(
        artifact::domain::workspace_domain_in_read(read, &owner(workflow)?)?
            .map(|(budget, _)| budget),
    )
}

// The converter reads every row. Before the first upload, older generations
// can have a frozen budget without an initialized workspace. Check agreement
// independently of which open attempt might publish first.
pub(super) fn observe(
    budget: &mut Option<WorkspaceBudget>,
    document: &Value,
) -> Result<(), PersistenceError> {
    if matches!(
        document.get("state").and_then(Value::as_str),
        Some("completed" | "stopped" | "failed")
    ) {
        return Ok(());
    }
    let Some(value) = document
        .pointer("/frozen/dispatch/task_artifact_budget")
        .filter(|v| !v.is_null())
    else {
        return Ok(());
    };
    let frozen = WorkspaceBudget::deserialize(value)
        .map_err(|_| error::corruption("invalid frozen artifact budget"))?;
    if budget.as_ref().is_some_and(|prior| prior != &frozen) {
        return Err(error::corruption(
            "open task disagrees with the artifact workspace budget",
        ));
    }
    *budget = Some(frozen);
    Ok(())
}

pub(super) fn reserve(
    write: &redb::WriteTransaction,
    snapshot: &WorkflowSnapshot,
    changes: &BTreeMap<TaskId, Value>,
) -> Result<(), PersistenceError> {
    let mut budget = None;
    for document in changes.values() {
        if document
            .pointer("/frozen/accepted_generation")
            .and_then(Value::as_u64)
            == Some(snapshot.generation)
        {
            observe(&mut budget, document)?;
        }
    }
    let Some(budget) = budget else { return Ok(()) };
    let owner = owner(&snapshot.workflow)?;
    let usage = artifact::domain::validate_or_initialize_workspace_domain(write, &owner, &budget)?;
    let pending = artifact::pending_usage(write, &owner, usage)?;
    room(write, snapshot, &budget, pending)
}

pub(super) fn admit(
    write: &redb::WriteTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<(), PersistenceError> {
    let owner = owner(&snapshot.workflow)?;
    if let Some((budget, usage)) = artifact::domain::workspace_domain_in_transaction(write, &owner)?
    {
        room(
            write,
            snapshot,
            &budget,
            artifact::pending_usage(write, &owner, usage)?,
        )?;
    }
    Ok(())
}

// The output counter already includes this publication when called here.
// Use the projected owner usage to include pending bytes exactly once.
pub(crate) fn publish(
    write: &redb::WriteTransaction,
    owner: &ArtifactOwner,
    budget: &WorkspaceBudget,
    resulting: WorkspaceUsage,
) -> Result<(), PersistenceError> {
    let Some(run) = owner.run() else {
        return Ok(());
    };
    let workflows = write.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
    if let Some(bytes) = workflows.get(run.as_str()).map_err(error::redb)? {
        let snapshot: WorkflowSnapshot = json::decode(bytes.value(), "task workflow")?;
        if snapshot.workflow.as_str() != run.as_str() {
            return Err(error::corruption("publication names another workflow"));
        }
        room(write, &snapshot, budget, resulting)?;
    }
    Ok(())
}

// Each unentered task reserves its full allowance. Round a partial
// reservation up as it still needs output slots. After entry, even a
// producer that used its entire allowance stays live until settlement.
pub(super) fn checked_unentered_count(
    snapshot: &WorkflowSnapshot,
) -> Result<u64, PersistenceError> {
    let unentered = snapshot
        .unentered_output_bytes
        .div_ceil(MAX_TASK_OUTPUT_BYTES);
    let entered = u64::try_from(snapshot.open_outputs.len())
        .map_err(|_| bounds("open task output count overflow"))?;
    if add(unentered, entered)? > u64::from(MAX_LIVE_WORKFLOW_TASKS) {
        return Err(bounds(&format!(
            "outstanding outputs exceed the limit of {MAX_LIVE_WORKFLOW_TASKS} live tasks"
        )));
    }
    Ok(unentered)
}

fn room(
    write: &redb::WriteTransaction,
    snapshot: &WorkflowSnapshot,
    budget: &WorkspaceBudget,
    used: WorkspaceUsage,
) -> Result<(), PersistenceError> {
    let future = checked_unentered_count(snapshot)?
        .checked_mul(64)
        .ok_or_else(|| bounds("pending artifact count overflow"))?;
    let usage = write.open_table(TASK_OUTPUT_USAGE).map_err(error::redb)?;
    let (bytes, open) = capacity::remaining_in(&usage, snapshot)?;
    if add(used.artifact_bytes(), bytes)? > budget.max_total_artifact_bytes()
        || add(used.artifacts(), add(open, future)?)? > budget.max_artifacts()
    {
        return Err(bounds(
            "workflow artifact workspace lacks room for outstanding task outputs",
        ));
    }
    Ok(())
}
