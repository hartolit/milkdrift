//! A saved reply may be awaiting a decision even when its task is still running.
//! Check its original publication and any accepted decision without submitting it.
use super::WorkflowRecord;
use crate::tasks::{
    admission::command_result,
    model_actions::{REASON_BYTES, admission_key},
};
use crate::{ModelAdmission, ModelAdmissionStatus, RuntimeError, TaskState};
use milkdrift_blueprint::TaskId;
use milkdrift_persistence::WorkflowReader;
use std::collections::BTreeSet;

pub(super) fn check(
    record: &WorkflowRecord,
    store: &dyn WorkflowReader,
) -> Result<(), RuntimeError> {
    let mut accepted = 0_u32;
    let mut allocated = BTreeSet::new();
    for (id, task) in &record.tasks {
        let planner = task
            .frozen
            .as_ref()
            .filter(|start| start.definition.actions.is_some());
        let response = planner.and_then(|start| {
            start
                .reports
                .iter()
                .filter_map(|report| report.kind().output())
                .find_map(|(name, reference)| (name == "model_response").then_some(reference))
        });
        let published =
            planner.filter(|_| response.is_some() || task.state == TaskState::Completed);
        let decision = record.admissions.get(id);
        let (start, entry) = match (published, decision) {
            (None, None) => continue,
            (Some(start), Some(entry)) => (start, entry),
            _ => return Err(invalid()),
        };
        if entry.expected_generation != start.accepted_generation
            || entry.response.as_ref() != response
            || entry
                .reason
                .as_ref()
                .is_some_and(|reason| reason.len() > REASON_BYTES)
            || entry.status != ModelAdmissionStatus::Pending && !task.state.is_settled()
            || entry.repair_allowed && task.state != TaskState::Completed
        {
            return Err(invalid());
        }
        use ModelAdmissionStatus::{Accepted, Dismissed, Pending, Rejected, Repaired};
        let valid = match entry.status {
            Pending | Accepted => entry.reason.is_none() && !entry.repair_allowed,
            Rejected => entry.reason.is_some(),
            Repaired => entry.reason.is_some() && entry.repair_allowed,
            Dismissed => entry.reason.is_some() || task.legacy_planner && !entry.repair_allowed,
        };
        if !valid {
            return Err(invalid());
        }
        if matches!(entry.status, Accepted | Repaired) {
            if task.state != TaskState::Completed
                || entry.aliases.values().any(|target| {
                    target == id || !record.tasks.contains_key(target) || !allocated.insert(target)
                })
            {
                return Err(invalid());
            }
            check_receipt(record, store, id, entry)?;
            accepted = accepted.checked_add(1).ok_or_else(invalid)?;
        } else if entry.receipt_key.is_some() || !entry.aliases.is_empty() {
            return Err(invalid());
        }
    }
    if accepted != record.admitted_model_batches
        || record.model_admission_wait.as_ref().is_some_and(|id| {
            record.wait_question.is_none()
                || record
                    .admissions
                    .get(id)
                    .is_none_or(|entry| entry.status != ModelAdmissionStatus::Rejected)
        })
    {
        return Err(invalid());
    }
    Ok(())
}

fn check_receipt(
    record: &WorkflowRecord,
    store: &dyn WorkflowReader,
    source: &TaskId,
    entry: &ModelAdmission,
) -> Result<(), RuntimeError> {
    let key = admission_key(
        &record.id,
        source,
        entry.status == ModelAdmissionStatus::Repaired,
    );
    if entry.receipt_key.as_deref() != Some(&key) {
        return Err(invalid());
    }
    let receipt = store
        .workflow_receipt(&record.owner_actor, &key)?
        .ok_or_else(invalid)?;
    let acceptance = receipt.acceptance;
    if receipt.workflow != record.id
        || receipt.generation <= entry.expected_generation
        || receipt.generation > record.generation
        || acceptance.actor != record.owner_actor
        || acceptance.key != key
        || acceptance.reserved_action.is_some()
        || acceptance.result != command_result(&record.id, receipt.generation, &entry.aliases)
    {
        return Err(invalid());
    }
    Ok(())
}

fn invalid() -> RuntimeError {
    RuntimeError::InvalidHistory("model decision differs from its source or receipt".into())
}
