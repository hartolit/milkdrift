//! The older envelope listed every entry and managed selection. Conversion
//! checks those lists before discarding their closed members. A retry can
//! reconstruct the original order from the same per-invocation evidence.
use super::{WorkflowSnapshot, decode, dispatch::Dispatch};
use crate::{
    error,
    schema::TASK_PROOFS,
    task::{references, rows, workspace},
};
use milkdrift_blueprint::MAX_LIVE_WORKFLOW_TASKS;
use milkdrift_capability::{InvocationId, managed::MANAGED_BINDING_EXTENSION};
use milkdrift_persistence::{MAX_WORKFLOW_DOCUMENT_BYTES, PersistenceError};
use redb::ReadTransaction;
use std::collections::BTreeSet;

fn invalid() -> PersistenceError {
    error::corruption("task invocation inventory differs from its guarded evidence")
}

fn ordered(snapshot: &WorkflowSnapshot, limit: u32) -> bool {
    let entered = &snapshot.entered_invocations;
    let managed = &snapshot.managed_executions;
    if u32::try_from(entered.len().max(managed.len())).map_or(true, |count| count > limit)
        || !entered.is_sorted_by(|left, right| left < right)
        || !managed.is_sorted_by(|left, right| left.task < right.task)
        || snapshot
            .open_outputs
            .iter()
            .any(|(id, limit)| *limit == 0 || entered.binary_search(id).is_err())
    {
        return false;
    }
    let mut invocations = BTreeSet::new();
    managed.iter().all(|fact| {
        invocations.insert(&fact.invocation)
            && fact.accepted_generation != 0
            && fact.accepted_generation <= snapshot.generation
            && fact.entered == entered.binary_search(&fact.invocation).is_ok()
            && snapshot.open_outputs.contains_key(&fact.invocation)
                == (fact.entered && !fact.settled)
            && fact
                .selection
                .descriptor_extensions()
                .keys()
                .any(|key| key.as_str() == MANAGED_BINDING_EXTENSION)
    })
}

pub(in crate::task) fn active(snapshot: &WorkflowSnapshot) -> Result<(), PersistenceError> {
    // Admission can precede the first start or upload, so the live bound
    // applies even when there is no artifact workspace to check yet.
    workspace::checked_unentered_count(snapshot)?;
    if !ordered(snapshot, MAX_LIVE_WORKFLOW_TASKS)
        || snapshot
            .entered_invocations
            .iter()
            .ne(snapshot.open_outputs.keys())
        || snapshot.managed_executions.iter().any(|fact| fact.settled)
    {
        return Err(PersistenceError::InvalidDocument(
            "workflow must list exactly its outstanding task entries and managed selections".into(),
        ));
    }
    Ok(())
}

pub(in crate::task) fn compact(snapshot: &mut WorkflowSnapshot) -> Result<(), PersistenceError> {
    if !ordered(snapshot, rows::MAX_RETAINED_TASK_ROWS) {
        return Err(invalid());
    }
    snapshot
        .entered_invocations
        .retain(|id| snapshot.open_outputs.contains_key(id));
    snapshot.managed_executions.retain(|fact| !fact.settled);
    active(snapshot).map_err(|_| invalid())
}

pub(in crate::task) fn expand(
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<WorkflowSnapshot, PersistenceError> {
    active(snapshot).map_err(|_| invalid())?;
    let mut expected = BTreeSet::new();
    // Task restoration checks each proof's contents. Check the reverse
    // direction too, so another row for this workflow cannot be hidden
    // by increasing its byte account.
    references::visit(read, snapshot, |task, document| {
        if let Some(dispatch) =
            Dispatch::from_task(&snapshot.workflow, task, document).map_err(|_| invalid())?
            && (dispatch.accepted_generation > snapshot.generation
                || dispatch.needs_proof() && !expected.insert(dispatch.invocation))
        {
            return Err(invalid());
        }
        Ok(())
    })?;
    let prefix = rows::prefix(&snapshot.workflow);
    let table = read.open_table(TASK_PROOFS).map_err(error::redb)?;
    let mut full = snapshot.clone();
    full.entered_invocations.clear();
    full.managed_executions.clear();
    let mut remaining = MAX_WORKFLOW_DOCUMENT_BYTES;
    for row in table.range(prefix.as_str()..).map_err(error::redb)? {
        let (key, bytes) = row.map_err(error::redb)?;
        let Some(id) = key.value().strip_prefix(&prefix) else {
            break;
        };
        remaining = remaining
            .checked_sub(bytes.value().len())
            .ok_or_else(invalid)?;
        let invocation = InvocationId::new(id).map_err(|_| invalid())?;
        let proof = decode(bytes.value(), key.value(), &invocation)?;
        if !expected.remove(&invocation)
            || proof.output_limit != snapshot.open_outputs.get(&invocation).copied()
        {
            return Err(invalid());
        }
        if proof.entered {
            full.entered_invocations.push(invocation);
        }
        if let Some(fact) = proof.managed {
            full.managed_executions.push(fact);
        }
    }
    full.managed_executions
        .sort_by(|left, right| left.task.cmp(&right.task));
    if !expected.is_empty()
        || !ordered(&full, rows::MAX_RETAINED_TASK_ROWS)
        || full
            .managed_executions
            .iter()
            .filter(|fact| !fact.settled)
            .ne(&snapshot.managed_executions)
    {
        return Err(invalid());
    }
    Ok(full)
}
