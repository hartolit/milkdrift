//! The immutable start ties an invocation to its task. A later report may
//! settle that invocation, but cannot move its entry or its managed selection.
use super::{Proof, select_proof};
use crate::{
    error, native_paths,
    schema::{NATIVE_PATH_CLAIMS, TASK_PROOFS},
    task::scheduling::Read,
};
use milkdrift_blueprint::{TaskId, TaskPathAccess, WorkflowId};
use milkdrift_capability::{InvocationId, managed::MANAGED_BINDING_EXTENSION};
use milkdrift_persistence::{
    AttemptId, PersistenceError,
    SchedulingRead::{self, Exhausted, Ready},
};
use serde::Deserialize;
use serde_json::Value;
use std::path::Path;

pub(super) fn invalid() -> PersistenceError {
    PersistenceError::InvalidDocument(
        "task invocation proof disagrees with its frozen dispatch".into(),
    )
}

pub(super) struct Dispatch<'a> {
    task: &'a TaskId,
    pub(super) invocation: InvocationId,
    pub(super) accepted_generation: u64,
    pub(super) entered: bool,
    pub(super) settled: bool,
    selection: Option<&'a Value>,
}

impl<'a> Dispatch<'a> {
    pub(super) fn from_task(
        workflow: &WorkflowId,
        task: &'a TaskId,
        document: &'a Value,
    ) -> Result<Option<Self>, PersistenceError> {
        let Some(start) = document.get("frozen").filter(|value| !value.is_null()) else {
            return Ok(None);
        };
        // An opaque row with no dispatch or claim of entry supplies no proof.
        if document.get("version").is_none()
            && start.get("entered").is_none()
            && start.get("dispatch").is_none()
        {
            return Ok(None);
        }
        let dispatch = start.get("dispatch").ok_or_else(invalid)?;
        let invocation = dispatch
            .pointer("/request/invocation")
            .and_then(Value::as_str)
            .ok_or_else(invalid)?;
        let entered = start
            .get("entered")
            .and_then(Value::as_bool)
            .ok_or_else(invalid)?;
        let state = document.get("state").and_then(Value::as_str);
        let settled = matches!(state, Some("completed" | "stopped" | "failed"));
        let end = document.get("ended_at").filter(|end| !end.is_null());
        if document.get("id").and_then(Value::as_str) != Some(task.as_str())
            || document.get("version").is_none()
            || settled != end.is_some()
            || end.is_some_and(|value| !value.is_u64())
        {
            return Err(invalid());
        }
        let selection = dispatch.get("resolution").filter(|selection| {
            selection
                .get("descriptor_extensions")
                .and_then(|extensions| extensions.get(MANAGED_BINDING_EXTENSION))
                .is_some()
        });
        if entered || selection.is_some() {
            let attempt = dispatch
                .get("attempt")
                .and_then(Value::as_str)
                .ok_or_else(invalid)?;
            AttemptId::new(attempt).map_err(|_| invalid())?;
            if dispatch.get("run").and_then(Value::as_str) != Some(workflow.as_str())
                || dispatch.get("node").and_then(Value::as_str) != Some(task.as_str())
                || !settled && !matches!(state, Some("running" | "uncertain" | "queued"))
                || entered && state == Some("queued")
                || !entered && state == Some("completed")
            {
                return Err(invalid());
            }
        }
        Ok(Some(Self {
            task,
            invocation: InvocationId::new(invocation).map_err(|_| invalid())?,
            accepted_generation: start
                .get("accepted_generation")
                .and_then(Value::as_u64)
                .filter(|value| *value != 0)
                .ok_or_else(invalid)?,
            entered,
            settled,
            selection,
        }))
    }

    pub(super) fn needs_proof(&self) -> bool {
        self.entered || self.selection.is_some()
    }

    pub(super) fn require(&self, proof: Option<&Proof>) -> Result<(), PersistenceError> {
        let Some(proof) = proof else {
            return if self.needs_proof() {
                Err(invalid())
            } else {
                Ok(())
            };
        };
        if proof.entered != self.entered
            || proof.output_limit.is_some() != (self.entered && !self.settled)
            || proof.managed.is_some() != self.selection.is_some()
        {
            return Err(invalid());
        }
        if let Some(managed) = &proof.managed
            && (managed.task != *self.task
                || managed.invocation != self.invocation
                || managed.entered != self.entered
                || managed.settled != self.settled
                || managed.accepted_generation != self.accepted_generation
                || self.selection != Some(&serde_json::to_value(&managed.selection)?))
        {
            return Err(invalid());
        }
        Ok(())
    }
}

pub(in crate::task) fn check_task(
    read: &redb::ReadTransaction,
    workflow: &WorkflowId,
    task: &TaskId,
    document: &Value,
    mode: &mut Read<'_>,
) -> Result<SchedulingRead<()>, PersistenceError> {
    let mismatch = |_| error::corruption("task dispatch differs from its invocation proof");
    let Some(dispatch) = Dispatch::from_task(workflow, task, document).map_err(mismatch)? else {
        return Ok(Ready(()));
    };
    let table = read.open_table(TASK_PROOFS).map_err(error::redb)?;
    let Ready(proof) = select_proof(&table, workflow.as_str(), &dispatch.invocation, mode)? else {
        return Ok(Exhausted);
    };
    dispatch.require(proof.as_ref()).map_err(mismatch)?;
    if dispatch.entered && !dispatch.settled {
        return require_native_claim(read, document, mode);
    }
    Ok(Ready(()))
}

// Check the hold in the task's own snapshot. Only the host can resolve
// the original aliases, and today's filesystem may no longer match them.
fn require_native_claim(
    read: &redb::ReadTransaction,
    document: &Value,
    mode: &mut Read<'_>,
) -> Result<SchedulingRead<()>, PersistenceError> {
    let Some(paths) = document.pointer("/frozen/dispatch/native_path_claims") else {
        return Ok(Ready(()));
    };
    let mismatch = || error::corruption("open task lacks its exact native path claim");
    let paths = paths.as_array().ok_or_else(mismatch)?;
    if paths.is_empty() {
        return Ok(Ready(()));
    }
    let owner = document
        .pointer("/frozen/dispatch/attempt")
        .and_then(Value::as_str)
        .ok_or_else(mismatch)?;
    let table = read.open_table(NATIVE_PATH_CLAIMS).map_err(error::redb)?;
    let Ready(claim) = mode.get(&table, owner, 0, |bytes| {
        native_paths::decode_claim(owner, bytes)
    })?
    else {
        return Ok(Exhausted);
    };
    let claim = claim.ok_or_else(mismatch)?;
    if paths.len() != claim.roots.len() {
        return Err(mismatch());
    }
    for (request, root) in paths.iter().zip(claim.roots) {
        let request = TaskPathAccess::deserialize(request).map_err(|_| mismatch())?;
        if root.requested != Path::new(&request.path) || root.write != request.write {
            return Err(mismatch());
        }
    }
    Ok(Ready(()))
}
