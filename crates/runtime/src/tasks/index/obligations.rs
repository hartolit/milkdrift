//! Settled tasks do not return to execution. Their effect on completion and
//! corrective limits changes only on a full edit, or when live work settles.
use super::{RuntimeError, Stage, TaskId, WorkflowRecord, inconsistent, policy};
use crate::tasks::{TaskRecord, TaskState, WorkflowState};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Settled {
    pub(super) count: u32,
    non_stopped: bool,
    failed: bool,
    unmet: bool,
    lineages: BTreeMap<TaskId, Lineage>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Lineage {
    failures: u32,
    unmet: bool,
}

// A producer or planner context row that was settled at selection time is
// already represented in every total. Its adopted correction can be outside
// this read, so even recomputing its obligation from this page would be wrong.
// An addition introduces only queued work. A task settling during a transition
// was live in the original index.
fn contributions(record: &WorkflowRecord) -> impl Iterator<Item = &TaskRecord> {
    record.tasks.values().filter(|task| {
        record
            .tasks
            .baseline
            .as_ref()
            .is_none_or(|prior| !task.state.is_settled() || prior.index.live.contains_key(&task.id))
    })
}

fn root(record: &WorkflowRecord, id: &TaskId) -> Result<TaskId, RuntimeError> {
    if let Some(prior) = record.tasks.baseline.as_deref()
        && let Some(task) = prior.index.live.get(id)
    {
        return Ok(task.root.as_ref().unwrap_or(id).clone());
    }
    policy::lineage_root(record, id)
}

fn active_lineages(record: &WorkflowRecord) -> Result<BTreeSet<TaskId>, RuntimeError> {
    let mut roots = BTreeSet::new();
    if let Some(prior) = record.tasks.baseline.as_deref() {
        for (id, work) in &prior.index.live {
            if !record.tasks.contains_key(id) {
                roots.insert(work.root.as_ref().unwrap_or(id).clone());
            }
        }
    }
    for task in record
        .tasks
        .values()
        .filter(|task| !task.state.is_settled())
    {
        roots.insert(root(record, &task.id)?);
    }
    Ok(roots)
}

impl Settled {
    pub(super) fn from_record(record: &WorkflowRecord) -> Result<Self, RuntimeError> {
        let mut settled = record
            .tasks
            .baseline
            .as_ref()
            .map(|prior| prior.index.settled.clone())
            .unwrap_or_default();
        for task in contributions(record).filter(|task| task.state.is_settled()) {
            settled.count = settled.count.checked_add(1).ok_or_else(inconsistent)?;
            settled.non_stopped |= task.state != TaskState::Stopped;
            let failed = task.state == TaskState::Failed;
            let unmet = policy::unmet(record, task);
            settled.failed |= failed;
            settled.unmet |= unmet;
            if failed || unmet {
                let account = settled.lineages.entry(root(record, &task.id)?).or_default();
                account.failures = account
                    .failures
                    .checked_add(u32::from(failed))
                    .ok_or_else(inconsistent)?;
                account.unmet |= unmet;
            }
        }
        // Only a live lineage can incur another failure before the next
        // full edit. Of the closed lineages, just the first one enforcing a
        // stop can affect policy. Edits rebuild the counts before applying
        // a new limit, adding a correction or changing an obligation.
        if !settled.lineages.is_empty() {
            let active = active_lineages(record)?;
            let mut retained_stop = false;
            settled.lineages.retain(|id, account| {
                if active.contains(id) {
                    return true;
                }
                if retained_stop || !account.unmet || !policy::exhausted(record, account.failures) {
                    return false;
                }
                retained_stop = true;
                true
            });
        }
        Ok(settled)
    }
}

pub(in crate::tasks) fn outstanding_failures(
    record: &WorkflowRecord,
) -> Result<impl Iterator<Item = (TaskId, u32)>, RuntimeError> {
    let settled = Settled::from_record(record)?;
    Ok(settled
        .lineages
        .into_iter()
        .map(|(root, account)| (root, account.failures)))
}

pub(in crate::tasks) fn workflow_state(record: &WorkflowRecord) -> WorkflowState {
    let baseline = record.tasks.baseline.as_deref();
    let settled = baseline.map(|prior| &prior.index.settled);
    let mut non_stopped = settled.is_some_and(|s| s.non_stopped);
    let mut failed = settled.is_some_and(|s| s.failed);
    let mut unmet = settled.is_some_and(|s| s.unmet);
    let mut unsettled = baseline.is_some_and(|prior| prior.omitted != 0);
    let mut uncertain = false;
    if let Some(prior) = baseline {
        unmet |= prior.index.live.iter().any(|(id, work)| {
            !record.tasks.contains_key(id)
                && matches!(work.stage, Stage::Queued { required: true, .. })
        });
    }
    for task in contributions(record) {
        if task.state == TaskState::Running {
            return WorkflowState::Running;
        }
        non_stopped |= task.state != TaskState::Stopped;
        failed |= task.state == TaskState::Failed;
        unmet |= policy::unmet(record, task);
        uncertain |= task.state == TaskState::Uncertain;
        unsettled |= !task.state.is_settled();
    }
    if !unsettled
        && !unmet
        && record.finish_when_settled
        && !record.held()
        && !record
            .admissions
            .values()
            .any(|entry| entry.status.blocks_completion())
    {
        WorkflowState::Completed
    } else if uncertain || unmet && failed {
        WorkflowState::Blocked
    } else if record.admitted_tasks != 0 && !unsettled && !non_stopped {
        WorkflowState::Stopped
    } else {
        WorkflowState::Waiting
    }
}
