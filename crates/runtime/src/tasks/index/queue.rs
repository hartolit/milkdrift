//! A task's ready position survives unrelated changes. Contention sends
//! it to the back of the queue and keeps the first refusal across retries.
use super::{
    RuntimeError, Stage, TaskId, TaskInputValue, TaskState, Work, WorkIndex, WorkflowRecord,
    WorkflowSnapshot, inconsistent, reason_hash,
};
use crate::tasks::duration;
use milkdrift_persistence::{TimestampMillis, WorkflowWakeTimes};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const RETRY_MS: u64 = 1_000;
const MAX_WAIT_MS: u64 = 300_000;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Contention {
    first: TimestampMillis,
    last: TimestampMillis,
}

impl Contention {
    fn expires(self) -> TimestampMillis {
        TimestampMillis::new(self.first.get().saturating_add(MAX_WAIT_MS))
    }

    fn retry(self) -> TimestampMillis {
        TimestampMillis::new(self.last.get().saturating_add(RETRY_MS)).min(self.expires())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Candidate {
    Ready,
    Explain,
}

impl Work {
    fn ready(&self) -> bool {
        match &self.stage {
            Stage::Frozen {
                state: TaskState::Queued,
                stop_requested: false,
                ..
            } => true,
            Stage::Frozen { .. } => false,
            Stage::Queued { readiness, .. } => readiness.ready(),
        }
    }

    // The next preparation can still report contention. Keep the start of
    // that wait until entry or evidence that it is no longer being retried.
    fn preparing(&self) -> bool {
        matches!(
            self.stage,
            Stage::Frozen {
                state: TaskState::Running,
                stop_requested: false,
                accounted_at: None,
                ..
            }
        )
    }

    pub(super) fn inherit_position(&mut self, prior: Option<&Self>, generation: u64) {
        let prior = prior.filter(|old| {
            !matches!(
                (&old.stage, &self.stage),
                (Stage::Queued { version: before, .. }, Stage::Queued { version: after, .. })
                    if before != after
            )
        });
        let ready = self.ready();
        self.ready_since = if ready {
            prior
                .filter(|old| old.ready())
                .map_or(Some(generation), |old| old.ready_since)
        } else {
            None
        };
        self.busy = prior
            .filter(|_| ready || self.preparing())
            .and_then(|old| old.busy);
    }
}

impl WorkIndex {
    fn candidate(&self, record: &WorkflowRecord, id: &TaskId, work: &Work) -> Option<Candidate> {
        // Test the whole queue before assigning scarce slots. An old ready
        // task can otherwise keep winning ahead of its approved successor.
        if record
            .steering
            .as_ref()
            .is_some_and(|s| !s.permits_indexed(id, work.direction))
        {
            return None;
        }
        if work.ready() {
            return Some(Candidate::Ready);
        }
        let Stage::Queued {
            readiness,
            reason_digest,
            ..
        } = &work.stage
        else {
            return None;
        };
        // A settled source with an unread edge has already left the live
        // map. Its page owns the next visit, even for an explanation.
        if readiness.waiting_on().any(|id| !self.live.contains_key(id)) {
            return None;
        }
        let reason = readiness.reason(|id| {
            self.live.get(id).map(|work| match work.stage {
                Stage::Queued { .. } => TaskState::Queued,
                Stage::Frozen { state, .. } => state,
            })
        })?;
        (reason_digest.as_ref() != Some(&reason_hash(&reason))).then_some(Candidate::Explain)
    }

    pub(super) fn check_queue(&self, snapshot: &WorkflowSnapshot) -> Result<(), RuntimeError> {
        for work in self.live.values() {
            if work.ready_since.is_none() && work.busy.is_none() {
                continue;
            }
            let ready = work.ready();
            if snapshot.activity.wakes.is_none()
                || work.ready_since.is_some_and(|generation| {
                    !ready || !(1..=snapshot.generation).contains(&generation)
                })
                || work.busy.is_some_and(|busy| {
                    (!ready && !work.preparing())
                        || busy.first.get() < snapshot.activity.created_at
                        || busy.first > busy.last
                        || busy.last > snapshot.updated_at
                })
            {
                return Err(inconsistent());
            }
        }
        Ok(())
    }

    pub(super) fn rebind_inputs(
        &mut self,
        inputs: &BTreeMap<String, TaskInputValue>,
        generation: u64,
    ) {
        for work in self.live.values_mut() {
            if let Stage::Queued { readiness, .. } = &mut work.stage {
                let ready = readiness.ready();
                readiness.rebind(inputs);
                if !readiness.ready() {
                    work.ready_since = None;
                    work.busy = None;
                } else if !ready {
                    work.ready_since = Some(generation);
                }
            }
        }
    }

    pub(in crate::tasks) fn candidates(
        &self,
        record: &WorkflowRecord,
        through: TimestampMillis,
        maximum: usize,
        slots: usize,
    ) -> Vec<TaskId> {
        let mut candidates: Vec<_> = self
            .live
            .iter()
            .filter_map(|(id, work)| {
                if work.busy.is_some_and(|busy| busy.retry() > through) {
                    return None;
                }
                Some((self.candidate(record, id, work)?, work.ready_since, id))
            })
            .collect();
        candidates.sort_unstable();
        // Ready work precedes explanations. If every slot already has a
        // candidate, later joins cannot be visited in this dispatch.
        if slots
            .checked_sub(1)
            .and_then(|last| candidates.get(last))
            .is_some_and(|(kind, _, _)| *kind == Candidate::Ready)
        {
            candidates.truncate(slots);
        }
        candidates
            .into_iter()
            .take(maximum)
            .map(|(_, _, id)| id.clone())
            .collect()
    }

    pub(super) fn schedule(&self, record: &WorkflowRecord, active: u32) -> Option<TimestampMillis> {
        if record.held() || active >= record.concurrency() {
            return None;
        }
        if self.fanout.is_some() {
            return Some(record.updated_at);
        }
        self.live
            .iter()
            .filter_map(|(id, work)| {
                self.candidate(record, id, work)?;
                Some(work.busy.map_or(record.updated_at, Contention::retry))
            })
            .min()
    }

    pub(super) fn wakes(
        &self,
        record: &WorkflowRecord,
        active: u32,
    ) -> Result<WorkflowWakeTimes, RuntimeError> {
        Ok(WorkflowWakeTimes {
            schedule: self.schedule(record, active),
            deadline: duration::deadline(record)?,
            peer: self
                .live
                .values()
                .filter_map(|work| match work.stage {
                    Stage::Frozen { peer_due, .. } => peer_due,
                    Stage::Queued { .. } => None,
                })
                .min(),
        })
    }
}

impl WorkflowRecord {
    fn selected_work(&mut self, id: &TaskId) -> Result<&mut Work, RuntimeError> {
        self.tasks
            .baseline
            .as_mut()
            .and_then(|prior| prior.index.live.get_mut(id))
            .ok_or_else(inconsistent)
    }

    pub(in crate::tasks) fn note_contention(
        &mut self,
        id: &TaskId,
        now: TimestampMillis,
    ) -> Result<(), RuntimeError> {
        let next = self.generation.checked_add(1).ok_or_else(inconsistent)?;
        let work = self.selected_work(id)?;
        let first = work.busy.map_or(now, |busy| busy.first);
        if work.busy.is_some_and(|busy| now < busy.last) {
            return Err(inconsistent());
        }
        work.busy = Some(Contention { first, last: now });
        work.ready_since = Some(next);
        Ok(())
    }

    pub(in crate::tasks) fn hold_expired_retry(
        &mut self,
        id: &TaskId,
        now: TimestampMillis,
    ) -> Result<bool, RuntimeError> {
        let work = self.selected_work(id)?;
        if work.busy.is_none_or(|busy| now < busy.expires()) {
            return Ok(false);
        }
        // Continue can authorize a fresh interval. It must still pass the
        // ordinary dispatch and entry checks for the exact original selection.
        work.busy = None;
        self.wait_question = Some(format!(
            "Task {id} waited five minutes for a resource. Check availability and continue to retry."
        ));
        self.model_admission_wait = None;
        Ok(true)
    }
}
