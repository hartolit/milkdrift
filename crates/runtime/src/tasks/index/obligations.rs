//! A settled task never runs again, but adopting a correction can satisfy its
//! obligation. Reparenting queued work can also move a stopped descendant to
//! another lineage. Keep reversible counts until the last obligation closes.
use super::{RuntimeError, Stage, TaskId, WorkflowRecord, inconsistent, policy};
use crate::tasks::{TaskRecord, TaskState, WorkflowState, admission};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Settled {
    // Retained terminal rows plus live rows bound ordinary task pages.
    pub(super) count: u32,
    pub(super) non_stopped: bool,
    // Omit empty totals to reproduce the stopped owner's original bytes
    // before extracting the individual proofs during offline conversion.
    #[serde(default, skip_serializing_if = "zero")]
    pub(super) closed_roots: u64,
    #[serde(default, skip_serializing_if = "zero")]
    pub(super) closed_failures: u64,
    // Compact roots remain in both closed totals, outside detail pages.
    #[serde(default, skip_serializing_if = "zero")]
    pub(super) expired: u64,
    pub(super) lineages: BTreeMap<TaskId, Lineage>,
}

fn zero(value: &u64) -> bool {
    *value == 0
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Lineage {
    pub(super) failures: u32,
    pub(super) unmet: u32,
}

// The edit selection includes complete corrective ancestry and any adopted
// replacements for these rows. Remove their old contributions once, before
// the first change. Each Continue and the final write then see the batch as
// it stands, without applying the same delta twice.
pub(in crate::tasks) fn prepare_edit(
    record: &mut WorkflowRecord,
    expanded: &BTreeSet<TaskId>,
) -> Result<(), RuntimeError> {
    let prior = record.tasks.baseline.as_deref().ok_or_else(inconsistent)?;
    let mut previous = Settled::default();
    for id in expanded {
        let task = record.tasks.get(id).ok_or_else(inconsistent)?;
        if !prior.covered.contains(id) {
            return Err(inconsistent());
        }
        if task.state.is_settled() {
            if let Some(correction) = &task.adopted_correction {
                admission::correction_result(record, task, correction)
                    .map_err(|_| inconsistent())?;
            }
            previous.include(record, task)?;
        } else {
            let work = prior.index.live.get(id).ok_or_else(inconsistent)?;
            if work.root.as_ref().unwrap_or(id) != &policy::lineage_root(record, id)? {
                return Err(inconsistent());
            }
        }
    }
    let prior = record
        .tasks
        .baseline
        .as_deref_mut()
        .ok_or_else(inconsistent)?;
    if previous.count != 0 {
        prior.index.settled.exclude(previous)?;
    }
    prior.covered.retain(|id| !expanded.contains(id));
    Ok(())
}

// An unrelated producer or planner context row can already be counted even
// though its adopted correction is outside this read. Recompute only expanded
// rows, new tasks and work that was live at selection time.
pub(super) fn contributions(record: &WorkflowRecord) -> impl Iterator<Item = &TaskRecord> {
    let baseline = record.tasks.baseline.as_deref();
    record.tasks.values().filter(move |task| {
        baseline.is_none_or(|prior| {
            !prior.covered.contains(&task.id) || prior.index.live.contains_key(&task.id)
        })
    })
}

pub(super) fn root(record: &WorkflowRecord, id: &TaskId) -> Result<TaskId, RuntimeError> {
    if let Some(prior) = record.tasks.baseline.as_deref() {
        if !prior.covered.contains(id) {
            // Continue can precede validation of the final proposed graph.
            return policy::lineage_root(record, id).map_err(|_| {
                RuntimeError::InvalidCommand(
                    "corrective lineage contains a cycle or names an absent task".into(),
                )
            });
        }
        if let Some(task) = prior.index.live.get(id) {
            return Ok(task.root.as_ref().unwrap_or(id).clone());
        }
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
        let mut settled = if let Some(prior) = record.tasks.baseline.as_ref() {
            prior.index.settled.clone()
        } else {
            let expired = &record.tasks.expired;
            Self {
                non_stopped: expired.non_stopped,
                closed_roots: expired.count,
                closed_failures: expired.failures,
                expired: expired.count,
                ..Self::default()
            }
        };
        for task in contributions(record).filter(|task| task.state.is_settled()) {
            settled.include(record, task)?;
        }
        Ok(settled)
    }

    fn include(&mut self, record: &WorkflowRecord, task: &TaskRecord) -> Result<(), RuntimeError> {
        self.count = self.count.checked_add(1).ok_or_else(inconsistent)?;
        self.non_stopped |= task.state != TaskState::Stopped;
        let failed = task.state == TaskState::Failed;
        let unmet = policy::unmet(record, task);
        if failed || unmet {
            let account = self.lineages.entry(root(record, &task.id)?).or_default();
            account.failures = account
                .failures
                .checked_add(u32::from(failed))
                .ok_or_else(inconsistent)?;
            account.unmet = account
                .unmet
                .checked_add(u32::from(unmet))
                .ok_or_else(inconsistent)?;
        }
        Ok(())
    }

    fn exclude(&mut self, previous: Self) -> Result<(), RuntimeError> {
        // A settled task cannot change its terminal state. We can retain
        // the non-stopped flag while recomputing a subset of the accounts.
        if previous.non_stopped && !self.non_stopped {
            return Err(inconsistent());
        }
        self.count = self
            .count
            .checked_sub(previous.count)
            .ok_or_else(inconsistent)?;
        for (root, old) in previous.lineages {
            let account = self.lineages.get_mut(&root).ok_or_else(inconsistent)?;
            account.failures = account
                .failures
                .checked_sub(old.failures)
                .ok_or_else(inconsistent)?;
            account.unmet = account
                .unmet
                .checked_sub(old.unmet)
                .ok_or_else(inconsistent)?;
            if account.failures == 0 && account.unmet == 0 {
                self.lineages.remove(&root);
            }
        }
        if self.count == 0 && self.expired == 0 {
            if self.non_stopped != previous.non_stopped {
                return Err(inconsistent());
            }
            self.non_stopped = false;
        }
        self.check_counts()
    }

    pub(super) fn check_counts(&self) -> Result<(), RuntimeError> {
        if self.count == 0 && self.expired == 0 && self.non_stopped
            || self.closed_roots < self.expired
            || self.closed_roots == 0 && self.closed_failures != 0
            || !self.non_stopped && self.closed_failures != 0
        {
            return Err(inconsistent());
        }
        // A closed root can account for more than one failed task. A
        // zero-failure root still represents at least one settled task.
        let mut remaining = u64::from(self.count)
            .checked_add(self.expired)
            .ok_or_else(inconsistent)?
            .checked_sub(self.closed_roots.max(self.closed_failures))
            .ok_or_else(inconsistent)?;
        // A required failure may count in both columns, but a task can
        // belong to only one root. Empty accounts should have been removed.
        for account in self.lineages.values() {
            let minimum = account.failures.max(account.unmet);
            if minimum == 0 || !self.non_stopped && account.failures != 0 {
                return Err(inconsistent());
            }
            remaining = remaining
                .checked_sub(u64::from(minimum))
                .ok_or_else(inconsistent)?;
        }
        Ok(())
    }

    pub(super) fn failed(&self) -> bool {
        self.closed_failures != 0 || self.lineages.values().any(|account| account.failures != 0)
    }

    pub(super) fn unmet(&self) -> bool {
        self.lineages.values().any(|account| account.unmet != 0)
    }

    pub(super) fn unmet_count(&self) -> Result<u32, RuntimeError> {
        self.lineages.values().try_fold(0_u32, |total, account| {
            total.checked_add(account.unmet).ok_or_else(inconsistent)
        })
    }
}

pub(in crate::tasks) fn outstanding_failures(
    record: &WorkflowRecord,
) -> Result<impl Iterator<Item = (TaskId, u32)>, RuntimeError> {
    // Continue may run before a later edit reopens a selected origin.
    // Count only failures attached to work that is outstanding right now.
    let mut settled = Settled::from_record(record)?;
    if settled.lineages.values().any(|entry| entry.unmet == 0) {
        let active = active_lineages(record)?;
        settled
            .lineages
            .retain(|id, entry| entry.unmet != 0 || active.contains(id));
    }
    Ok(settled
        .lineages
        .into_iter()
        .map(|(root, entry)| (root, entry.failures)))
}

pub(in crate::tasks) fn workflow_state(record: &WorkflowRecord) -> WorkflowState {
    let baseline = record.tasks.baseline.as_deref();
    let settled = baseline.map(|prior| &prior.index.settled);
    let mut non_stopped =
        record.tasks.expired.non_stopped || settled.is_some_and(|s| s.non_stopped);
    let mut failed = record.tasks.expired.failures != 0 || settled.is_some_and(Settled::failed);
    let mut unmet = record.check_pending() || settled.is_some_and(Settled::unmet);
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
    } else if !unsettled && record.steering.as_ref().is_some_and(|s| s.stopped) {
        WorkflowState::Stopped
    } else if uncertain || unmet && failed {
        WorkflowState::Blocked
    } else if record.admitted_tasks != 0 && !unsettled && !non_stopped {
        WorkflowState::Stopped
    } else {
        WorkflowState::Waiting
    }
}

#[cfg(test)]
mod tests {
    use super::{Lineage, RuntimeError, Settled, TaskId};
    use std::collections::BTreeMap;

    #[test]
    fn removing_one_contribution_preserves_siblings_and_checks_root_counts()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = TaskId::new("root")?;
        let failed = |count| Settled {
            count,
            non_stopped: true,
            lineages: BTreeMap::from([(
                root.clone(),
                Lineage {
                    failures: count,
                    unmet: count,
                },
            )]),
            ..Settled::default()
        };
        // Each required failure occupies one task, even though it appears in
        // both columns. A stopped sibling adds one unmet obligation only.
        let mut settled = failed(2);
        settled.count = 3;
        settled.lineages.get_mut(&root).ok_or("missing root")?.unmet = 3;
        settled.check_counts()?;
        settled.exclude(failed(1))?;
        settled.check_counts()?;
        let sibling = settled.lineages.get(&root).ok_or("lost sibling")?;
        assert_eq!((settled.count, sibling.failures, sibling.unmet), (2, 1, 2));
        assert!(matches!(
            settled.clone().exclude(failed(2)),
            Err(RuntimeError::InvalidHistory(_))
        ));
        settled.lineages.insert(
            TaskId::new("other")?,
            Lineage {
                failures: 1,
                unmet: 0,
            },
        );
        assert!(matches!(
            settled.check_counts(),
            Err(RuntimeError::InvalidHistory(_))
        ));
        Ok(())
    }
}
