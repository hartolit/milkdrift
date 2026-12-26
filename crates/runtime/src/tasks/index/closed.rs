//! A settled origin can lose its last live correction even when no task
//! settles, for example when a queued correction moves elsewhere. Only the
//! roots on the selected correction paths can reopen during an edit.
use super::{
    RuntimeError, TaskId, WorkIndex, WorkflowRecord, inconsistent,
    obligations::{Lineage, contributions, root},
};
use milkdrift_persistence::WorkflowReader;
use std::collections::{BTreeMap, BTreeSet};

impl WorkIndex {
    fn live_roots(&self) -> BTreeSet<&TaskId> {
        self.live
            .iter()
            .map(|(id, work)| work.root.as_ref().unwrap_or(id))
            .collect()
    }

    pub(super) fn check_outstanding(&self) -> Result<(), RuntimeError> {
        if self.settled.lineages.values().all(|entry| entry.unmet != 0) {
            return Ok(());
        }
        let live = self.live_roots();
        if self
            .settled
            .lineages
            .iter()
            .any(|(id, account)| account.unmet == 0 && !live.contains(id))
        {
            return Err(inconsistent());
        }
        Ok(())
    }

    pub(super) fn lineage_credit(&self) -> Result<u64, RuntimeError> {
        // One closed proof per distinct root. It needs two 128-byte
        // identities, a count, integrity evidence and room for the totals.
        // Adoption after the last live task is an ordinary guarded edit.
        u64::try_from(self.live_roots().len())
            .ok()
            .and_then(|roots| roots.checked_mul(512))
            .ok_or_else(inconsistent)
    }

    // On a complete read every settled origin supplies its own identity.
    // A worker settling a correction can instead use its indexed root, even
    // when the original task was not needed for this execution transition.
    pub(super) fn close_lineages(
        &mut self,
        record: &WorkflowRecord,
    ) -> Result<BTreeMap<TaskId, u32>, RuntimeError> {
        let prior = record.tasks.baseline.as_deref();
        let mut roots = BTreeSet::new();
        if let Some(prior) = prior {
            roots.extend(prior.settled_origins.keys().cloned());
        }
        for task in contributions(record).filter(|task| task.state.is_settled()) {
            if task.definition.corrective_of.is_none() {
                roots.insert(task.id.clone());
            } else if prior.is_some() {
                roots.insert(root(record, &task.id)?);
            }
        }
        if !roots.is_empty() {
            let live = self.live_roots();
            roots.retain(|id| !live.contains(id));
        }
        let mut closed = BTreeMap::new();
        let settled = &mut self.settled;
        for id in roots {
            if settled
                .lineages
                .get(&id)
                .is_some_and(|entry| entry.unmet != 0)
            {
                continue;
            }
            let failures = settled
                .lineages
                .remove(&id)
                .map_or(0, |entry| entry.failures);
            settled.closed_roots = settled
                .closed_roots
                .checked_add(1)
                .ok_or_else(inconsistent)?;
            settled.closed_failures = settled
                .closed_failures
                .checked_add(u64::from(failures))
                .ok_or_else(inconsistent)?;
            closed.insert(id, failures);
        }
        settled.check_counts()?;
        self.check_outstanding()?;
        Ok(closed)
    }
}

// Restore the selected counts before removing old contributions, so that
// Continue can observe the effect of changes on either side of it. A missing
// proof cannot establish a fresh allowance, even for an optional success.
pub(in crate::tasks) fn select_origins(
    record: &mut WorkflowRecord,
    store: &dyn WorkflowReader,
    roots: &BTreeSet<TaskId>,
) -> Result<(), RuntimeError> {
    if roots.is_empty() {
        return Ok(());
    }
    let prior = record
        .tasks
        .baseline
        .as_deref_mut()
        .ok_or_else(inconsistent)?;
    let live = prior.index.live_roots();
    for id in roots {
        let closed = !live.contains(id) && !prior.index.settled.lineages.contains_key(id);
        let previous = if closed {
            Some(store.workflow_closed_lineage(&record.id, prior.generation, id)?)
        } else {
            None
        };
        prior.settled_origins.insert(id.clone(), previous);
    }
    let settled = &mut prior.index.settled;
    for (id, previous) in &prior.settled_origins {
        let Some(failures) = *previous else {
            continue;
        };
        settled.closed_roots = settled
            .closed_roots
            .checked_sub(1)
            .ok_or_else(inconsistent)?;
        settled.closed_failures = settled
            .closed_failures
            .checked_sub(u64::from(failures))
            .ok_or_else(inconsistent)?;
        if failures != 0 {
            settled
                .lineages
                .insert(id.clone(), Lineage { failures, unmet: 0 });
        }
    }
    settled.check_counts()
}

pub(in crate::tasks) fn lineage_changes(
    record: &WorkflowRecord,
    mut closed: BTreeMap<TaskId, u32>,
) -> BTreeMap<TaskId, Option<u32>> {
    let mut changes = BTreeMap::new();
    if let Some(prior) = record.tasks.baseline.as_deref() {
        for (root, previous) in &prior.settled_origins {
            let next = closed.remove(root);
            if *previous != next {
                changes.insert(root.clone(), next);
            }
        }
    }
    // A tick can save several times using the same baseline. Repeating an
    // identical close leaves both the stored proof and its charge unchanged.
    changes.extend(closed.into_iter().map(|(id, count)| (id, Some(count))));
    changes
}
