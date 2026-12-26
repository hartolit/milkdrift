//! Preview under one read transaction. Project at most 64 items and
//! stop before combining large workflows. A large first item stands alone.
use super::{RedbStore, checked_policy, current_snapshot, retention};
use crate::{
    clock, error,
    schema::{TASK_ROWS, TASK_WORKFLOWS},
    task::{add, rows},
};
use milkdrift_persistence::{
    PersistenceError, TimestampMillis, WorkflowExpiryCandidate, WorkflowExpiryProjection,
    WorkflowRetentionChange, WorkflowRetentionPreview,
};
use redb::ReadableTable;

const MAX_ROWS: u32 = 64;
const TARGET_BYTES: u64 = 8 * 1024 * 1024;

impl RedbStore {
    /// Read the effective retention period for an authorized operator.
    /// No period means task detail collection is disabled.
    ///
    /// # Errors
    /// Refuses inconsistent records or an unavailable store.
    pub fn workflow_retention_seconds(&self) -> Result<Option<u32>, PersistenceError> {
        let read = self.database().begin_read().map_err(error::redb)?;
        Ok(checked_policy(&read)?.seconds())
    }
}

pub(in crate::task) fn sample(
    store: &RedbStore,
    period: Option<u32>,
    project: fn(
        WorkflowExpiryCandidate,
    ) -> Result<Option<WorkflowExpiryProjection>, PersistenceError>,
) -> Result<WorkflowRetentionPreview, PersistenceError> {
    if period.is_some_and(|s| !(1..=WorkflowRetentionChange::MAX_PERIOD_SECONDS).contains(&s)) {
        return Err(PersistenceError::InvalidDocument(
            "choose a retention period of 1 to 315360000 seconds or disable collection".into(),
        ));
    }
    let (observed_at, accepted) = store.sample_clock()?;
    clock::require_accepted_clock(accepted)?;
    let cutoff = period
        .and_then(|s| observed_at.get().checked_sub(u64::from(s) * 1000))
        .map(TimestampMillis::new);
    let read = store.database().begin_read().map_err(error::redb)?;
    let policy = checked_policy(&read)?;
    let mut sample = WorkflowRetentionPreview {
        generation: policy.ledger.generation(),
        current_seconds: policy.seconds(),
        observed_at,
        cutoff,
        eligible_tasks: 0,
        eligible_bytes: 0,
        protected_tasks: 0,
        protected_bytes: 0,
        more: false,
    };
    let tasks = read.open_table(TASK_ROWS).map_err(error::redb)?;
    let workflows = read.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
    let mut used = 0;
    for row in tasks.iter().map_err(error::redb)? {
        let (key, bytes) = row.map_err(error::redb)?;
        if sample.eligible_tasks + sample.protected_tasks == MAX_ROWS || used >= TARGET_BYTES {
            sample.more = true;
            break;
        }
        let (workflow, task, charge) = rows::preview_charge(key.value(), bytes.value())?;
        let envelope = workflows
            .get(workflow.as_str())
            .map_err(error::redb)?
            .ok_or_else(|| error::corruption("task has no workflow during retention preview"))?;
        let proposed = add(used, add(envelope.value().len() as u64, charge)?)?;
        if used != 0 && proposed > TARGET_BYTES {
            sample.more = true;
            break;
        }
        used = proposed;
        let old = current_snapshot(envelope.value())?;
        if old.workflow != workflow {
            return Err(error::corruption(
                "task retention preview workflow mismatch",
            ));
        }
        let eligible = if let Some(cutoff) = cutoff
            && let Some(candidate) = retention::candidate(&read, &old, &task, cutoff, observed_at)?
        {
            match project(candidate)? {
                Some(change) => retention::fits(&read, &old, &task, &change.compact)?,
                None => false,
            }
        } else {
            false
        };
        if eligible {
            sample.eligible_tasks += 1;
            sample.eligible_bytes = add(sample.eligible_bytes, charge)?;
        } else {
            sample.protected_tasks += 1;
            sample.protected_bytes = add(sample.protected_bytes, charge)?;
        }
    }
    Ok(sample)
}
