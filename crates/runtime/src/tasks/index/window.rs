//! A task page may contain none of the work that keeps the workflow open.
//! Read its waits from the same checked index the scheduler uses.
use super::{
    RuntimeError, Stage, TASK_OUTPUT_BYTES, TaskState, WorkIndex, WorkflowLoad, WorkflowRecord,
    WorkflowSnapshot, inconsistent, policy, slot_count,
};

/// Commitments and outstanding work across all pages of one task window.
/// A task can wait on several conditions, even during an explicit pause.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkflowCapacity {
    /// Runtime's active load. The store separately charges pending releases.
    pub active: WorkflowLoad,
    /// Tasks that have yet to settle, including unresolved effects.
    pub live_tasks: u32,
    /// Open decisions whose source no longer occupies a live task slot.
    pub open_proposals: u32,
    /// Executor releases observed at this generation. An acknowledgment can
    /// reduce this count without advancing the workflow generation.
    pub pending_releases: u32,
    /// Simultaneous starts allowed by both the policy and the approved grant.
    pub effective_concurrency: u32,
    /// Remaining runtime record growth reserved for accepted work.
    pub runtime_reserved_bytes: u64,
    /// Protected future control receipts.
    pub reserved_receipts: u32,
    /// Total output ceilings of unfinished tasks, including bytes already written.
    pub promised_output_bytes: u64,
    /// Stored task rows and their immutable records.
    pub task_bytes: u64,
    /// Tasks missing at least one required supplied value.
    pub missing_input: u32,
    /// Tasks awaiting a dependency, corrective source, named output or
    /// processing of a pending dependency update.
    pub dependencies: u32,
    /// Tasks awaiting another attempt to obtain a busy resource.
    pub busy: u32,
    /// Starts with unresolved outcomes.
    pub uncertain: u32,
    /// Tasks still unsettled after a stop request.
    pub stopping: u32,
    /// Settled required tasks lacking success or an adopted correction.
    pub unmet: u32,
    /// Outstanding corrective roots at their failure limit.
    pub exhausted_lineages: u32,
}

impl WorkIndex {
    pub(in crate::tasks) fn capacity(
        self,
        record: &WorkflowRecord,
        snapshot: &WorkflowSnapshot,
        pending_releases: u32,
    ) -> Result<WorkflowCapacity, RuntimeError> {
        let active = snapshot.load.ok_or_else(inconsistent)?;
        let live_tasks = slot_count(self.live.len(), 0).ok_or_else(inconsistent)?;
        let proposals = self.settled_sources(&record.admissions);
        let releases = usize::try_from(pending_releases).map_err(|_| inconsistent())?;
        if active != self.load(record)?
            || slot_count(proposals, live_tasks).is_none()
            || slot_count(releases, live_tasks).is_none()
        {
            return Err(inconsistent());
        }
        let promised_output_bytes = snapshot
            .open_outputs
            .values()
            .try_fold(snapshot.unentered_output_bytes, |total, bytes| {
                total.checked_add(*bytes).ok_or_else(inconsistent)
            })?;
        if active.reservations.checked_mul(TASK_OUTPUT_BYTES) != Some(promised_output_bytes) {
            return Err(inconsistent());
        }
        let mut capacity = WorkflowCapacity {
            active,
            live_tasks,
            open_proposals: u32::try_from(proposals).map_err(|_| inconsistent())?,
            pending_releases,
            effective_concurrency: record.concurrency(),
            runtime_reserved_bytes: snapshot.reserved_bytes,
            reserved_receipts: snapshot.reserved_receipts,
            promised_output_bytes,
            task_bytes: snapshot.task_bytes,
            missing_input: 0,
            dependencies: 0,
            busy: 0,
            uncertain: 0,
            stopping: 0,
            unmet: self.settled.unmet_count()?,
            exhausted_lineages: 0,
        };
        let mut starts = 0;
        for work in self.live.values() {
            if work.busy.is_some()
                && matches!(
                    work.stage,
                    Stage::Queued { .. }
                        | Stage::Frozen {
                            state: TaskState::Queued,
                            ..
                        }
                )
            {
                increment(&mut capacity.busy)?;
            }
            match &work.stage {
                Stage::Queued { readiness, .. } => {
                    if readiness.missing_input() {
                        increment(&mut capacity.missing_input)?;
                    }
                    if readiness.pending_dependency() {
                        increment(&mut capacity.dependencies)?;
                    }
                }
                Stage::Frozen {
                    state,
                    stop_requested,
                    ..
                } => {
                    if *stop_requested {
                        increment(&mut capacity.stopping)?;
                    }
                    match state {
                        TaskState::Queued => {}
                        TaskState::Running => increment(&mut starts)?,
                        TaskState::Uncertain => {
                            increment(&mut starts)?;
                            increment(&mut capacity.uncertain)?;
                        }
                        TaskState::Completed | TaskState::Failed | TaskState::Stopped => {
                            return Err(inconsistent());
                        }
                    }
                }
            }
        }
        if starts != snapshot.activity.active_starts {
            return Err(inconsistent());
        }
        capacity.exhausted_lineages = u32::try_from(
            self.settled
                .lineages
                .values()
                .filter(|entry| policy::exhausted(record, entry.failures))
                .count(),
        )
        .map_err(|_| inconsistent())?;
        Ok(capacity)
    }
}

fn increment(count: &mut u32) -> Result<(), RuntimeError> {
    *count = count.checked_add(1).ok_or_else(inconsistent)?;
    Ok(())
}
