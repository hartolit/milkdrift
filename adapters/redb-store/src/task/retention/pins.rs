//! A withdrawn correction no longer participates in dependency edits, but
//! its last origin must still resolve when checking the failure account.
//! Keep that reverse edge out of the scheduler's consumer index.

use super::{TaskId, WorkflowId, WorkflowSnapshot, index, invalid};
use crate::{
    error,
    schema::{NATIVE_PATH_CLAIMS, TASK_EXPIRED, TASK_OUTPUT_USAGE},
    task::{
        decisions, proofs,
        references::{self, Delta, links},
        settlements,
    },
};
use milkdrift_capability::{InvocationId, managed::MANAGED_BINDING_EXTENSION};
use milkdrift_persistence::{PersistenceError, WorkflowAdmissionSelection};
use redb::{ReadTransaction, ReadableTable, Table};
use serde_json::Value;

fn prefix(base: &str, parent: &TaskId) -> String {
    format!("{base}w{}:{parent}", parent.as_str().len())
}

fn origin(document: &Value) -> Result<Option<TaskId>, PersistenceError> {
    if document.get("removed") != Some(&Value::Bool(true)) {
        return Ok(None);
    }
    document
        .pointer("/definition/corrective_of")
        .filter(|value| !value.is_null())
        .map(|value| TaskId::new(value.as_str().ok_or_else(invalid)?).map_err(|_| invalid()))
        .transpose()
}

pub(super) fn record(
    table: &mut Table<'_, &'static str, &'static [u8]>,
    workflow: &WorkflowId,
    task: &TaskId,
    document: &Value,
    delta: &mut Delta,
) -> Result<(), PersistenceError> {
    let Some(parent) = origin(document)? else {
        return Ok(());
    };
    index::require_available(table, workflow, parent.as_str())?;
    let base = index::base(workflow);
    let key = format!("{}{task}", prefix(&base, &parent));
    match links::lookup(table, &base, &key)? {
        None => links::insert(table, &base, &key, "", delta),
        Some(identity) if identity.is_empty() => Ok(()),
        Some(_) => Err(invalid()),
    }
}

pub(super) fn check(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    workflow: &WorkflowId,
    task: &TaskId,
    document: &Value,
) -> Result<u64, PersistenceError> {
    let base = index::base(workflow);
    index::check_start(table, &base, document).map_err(|_| invalid())?;
    let Some(parent) = origin(document)? else {
        return Ok(0);
    };
    index::require_available(table, workflow, parent.as_str()).map_err(|_| invalid())?;
    let key = format!("{}{task}", prefix(&base, &parent));
    links::require(table, &base, &key, "")?;
    links::charge(&key, "")
}

pub(super) fn withdrawn(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    base: &str,
    task: &TaskId,
) -> Result<bool, PersistenceError> {
    Ok(!links::page(table, base, &prefix(base, task), None, 1)?.is_empty())
}

fn dispatch(
    read: &ReadTransaction,
    workflow: &WorkflowId,
    document: &Value,
) -> Result<bool, PersistenceError> {
    let Some(start) = document.get("frozen").filter(|value| !value.is_null()) else {
        return Ok(false);
    };
    let dispatch = start.get("dispatch").ok_or_else(invalid)?;
    if start.get("steps").is_some_and(|steps| !steps.is_null())
        || dispatch
            .pointer("/resolution/descriptor_extensions")
            .and_then(|extensions| extensions.get(MANAGED_BINDING_EXTENSION))
            .is_some()
    {
        return Ok(true);
    }
    let attempt = dispatch
        .get("attempt")
        .and_then(Value::as_str)
        .ok_or_else(invalid)?;
    if read
        .open_table(NATIVE_PATH_CLAIMS)
        .map_err(error::redb)?
        .get(attempt)
        .map_err(error::redb)?
        .is_some()
    {
        return Ok(true);
    }
    // Even a task with no reported outputs may have an in-flight write
    // or an earlier publication. A zero-byte record still owns its limit.
    let invocation = dispatch
        .pointer("/request/invocation")
        .and_then(Value::as_str)
        .ok_or_else(invalid)?;
    let invocation = InvocationId::new(invocation).map_err(|_| invalid())?;
    let key = proofs::key(workflow.as_str(), &invocation);
    Ok(read
        .open_table(TASK_OUTPUT_USAGE)
        .map_err(error::redb)?
        .get(key.as_str())
        .map_err(error::redb)?
        .is_some())
}

pub(super) fn protected(
    read: &ReadTransaction,
    old: &WorkflowSnapshot,
    task: &TaskId,
    document: &Value,
) -> Result<bool, PersistenceError> {
    let workflow = &old.workflow;
    let table = read.open_table(TASK_EXPIRED).map_err(error::redb)?;
    let base = index::base(workflow);
    links::require(&table, &base, &base, &format!("{:020}", old.generation))?;
    index::require_available(&table, workflow, task.as_str()).map_err(|_| invalid())?;
    if !matches!(
        document.get("state").and_then(Value::as_str),
        Some("completed" | "stopped" | "failed")
    ) || milkdrift_persistence::review::pins(&old.document)?.contains(task)
        || document.get("legacy_planner") == Some(&Value::Bool(true))
        || crate::task::method::pinned(read, workflow, task)?
        || [
            "/definition/corrective_of",
            "/adopted_correction",
            "/definition/actions",
            "/frozen/peer/resolution",
            "/frozen/peer/dispute",
        ]
        .iter()
        .any(|path| document.pointer(path).is_some_and(|v| !v.is_null()))
        || old
            .document
            .get("admissions")
            .and_then(|map| map.get(task.as_str()))
            .is_some()
        || withdrawn(&table, &base, task)?
        || references::protected(read, old, task, document)?
        || dispatch(read, workflow, document)?
    {
        return Ok(true);
    }
    let (pending, _) = settlements::Pending::read(read, workflow, old.generation)?;
    if pending.contains(task) {
        return Ok(true);
    }
    Ok(!decisions::read(
        read,
        workflow,
        old.generation,
        WorkflowAdmissionSelection::One(task),
    )?
    .is_empty())
}
