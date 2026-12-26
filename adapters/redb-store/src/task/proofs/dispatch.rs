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
use redb::ReadableTable;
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
    configured_claim: Option<&str>,
    mode: &mut Read<'_>,
) -> Result<SchedulingRead<()>, PersistenceError> {
    let mismatch = |_| error::corruption("task dispatch differs from its invocation proof");
    let Some(dispatch) = Dispatch::from_task(workflow, task, document).map_err(mismatch)? else {
        if configured_claim.is_some() {
            return Err(claim_mismatch());
        }
        return Ok(Ready(()));
    };
    let table = read.open_table(TASK_PROOFS).map_err(error::redb)?;
    let Ready(proof) = select_proof(&table, workflow.as_str(), &dispatch.invocation, mode)? else {
        return Ok(Exhausted);
    };
    dispatch.require(proof.as_ref()).map_err(mismatch)?;
    if dispatch.entered && !dispatch.settled {
        return require_native_claim(read, document, configured_claim, mode);
    }
    if configured_claim.is_some() {
        return Err(claim_mismatch());
    }
    Ok(Ready(()))
}

// Check the hold in the task's own snapshot. Only the host can resolve
// the original aliases, and today's filesystem may no longer match them.
fn require_native_claim(
    read: &redb::ReadTransaction,
    document: &Value,
    configured_claim: Option<&str>,
    mode: &mut Read<'_>,
) -> Result<SchedulingRead<()>, PersistenceError> {
    let paths = declared(document)?;
    if paths.is_empty() && configured_claim.is_none() {
        return Ok(Ready(()));
    }
    let owner = attempt(document)?;
    let table = read.open_table(NATIVE_PATH_CLAIMS).map_err(error::redb)?;
    let Ready(claim) = mode.get(&table, owner, 0, |bytes| {
        let actual = verify_claim(document, owner, paths, bytes)?;
        if actual.as_deref() != configured_claim {
            return Err(claim_mismatch());
        }
        Ok(())
    })?
    else {
        return Ok(Exhausted);
    };
    claim.ok_or_else(claim_mismatch)?;
    Ok(Ready(()))
}

fn claim_mismatch() -> PersistenceError {
    error::corruption("open task lacks its exact native path claim")
}

fn declared(document: &Value) -> Result<&[Value], PersistenceError> {
    match document.pointer("/frozen/dispatch/native_path_claims") {
        None => Ok(&[]),
        Some(Value::Array(paths)) => Ok(paths),
        Some(_) => Err(claim_mismatch()),
    }
}

fn attempt(document: &Value) -> Result<&str, PersistenceError> {
    document
        .pointer("/frozen/dispatch/attempt")
        .and_then(Value::as_str)
        .ok_or_else(claim_mismatch)
}

// Only the original entry can capture a configured process claim. Later
// reads use this digest even if the task itself requested no file access.
pub(in crate::task) fn configured_claim(
    write: &redb::WriteTransaction,
    document: &Value,
) -> Result<Option<String>, PersistenceError> {
    let paths = declared(document)?;
    let owner = attempt(document)?;
    let table = write.open_table(NATIVE_PATH_CLAIMS).map_err(error::redb)?;
    let Some(bytes) = table.get(owner).map_err(error::redb)? else {
        return if paths.is_empty() {
            Ok(None)
        } else {
            Err(claim_mismatch())
        };
    };
    verify_claim(document, owner, paths, bytes.value())
}

fn process_count(document: &Value) -> usize {
    let Some(dispatch) = document.pointer("/frozen/dispatch") else {
        return 0;
    };
    if dispatch.get("project_binding").is_some()
        || dispatch
            .pointer("/resolution/peer")
            .is_some_and(Value::is_string)
    {
        return 0;
    }
    match dispatch
        .pointer("/resolution/category/type")
        .and_then(Value::as_str)
    {
        Some("process") => 1,
        Some("model") => dispatch
            .get("task_tools")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|tool| tool.get("type").and_then(Value::as_str) == Some("process"))
            .count(),
        _ => 0,
    }
}

fn verify_claim(
    document: &Value,
    owner: &str,
    paths: &[Value],
    bytes: &[u8],
) -> Result<Option<String>, PersistenceError> {
    let claim = native_paths::claim_for_task(owner, bytes, document)?;
    let (declared, configured) = claim
        .roots
        .split_at_checked(paths.len())
        .ok_or_else(claim_mismatch)?;
    for (request, root) in paths.iter().zip(declared) {
        let request = TaskPathAccess::deserialize(request).map_err(|_| claim_mismatch())?;
        if root.requested != Path::new(&request.path) || root.write != request.write {
            return Err(claim_mismatch());
        }
    }
    if let Some(binding) = document.pointer("/frozen/dispatch/project_binding") {
        let binding = milkdrift_blueprint::TaskProjectBinding::deserialize(binding)
            .map_err(|_| claim_mismatch())?;
        if binding.paths.len() != declared.len()
            || binding.paths.iter().zip(declared).any(|(path, root)| {
                root.requested != Path::new(&path.path) || root.write != path.write
            })
            || binding.scopes.len() != declared.len()
            || binding.scopes.iter().zip(declared).any(|(scope, root)| {
                root.physical != Path::new(&scope.physical)
                    || root.requested != Path::new(&scope.requested)
                    || root.identity != scope.identity
            })
        {
            return Err(claim_mismatch());
        }
    }
    if configured.is_empty() {
        return Ok(None);
    }
    let mut writers = declared
        .iter()
        .filter(|root| root.write)
        .map(|root| &root.requested)
        .collect::<std::collections::BTreeSet<_>>();
    if configured.len() > process_count(document)
        || configured
            .iter()
            .any(|root| !root.write || !writers.insert(&root.requested))
    {
        return Err(claim_mismatch());
    }
    Ok(Some(blake3::hash(bytes).to_string()))
}
