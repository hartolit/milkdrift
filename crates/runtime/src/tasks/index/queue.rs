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
    fn candidate(&self) -> Option<Candidate> {
        match &self.stage {
            Stage::Frozen {
                state: TaskState::Queued,
                stop_requested: false,
                ..
            } => Some(Candidate::Ready),
            Stage::Frozen { .. } => None,
            Stage::Queued {
                readiness,
                reason_digest,
                ..
            } => match readiness.reason() {
                None => Some(Candidate::Ready),
                Some(reason) => {
                    // Visit a blocked task once to publish the current explanation.
                    (reason_digest.as_ref() != Some(&reason_hash(&reason)))
                        .then_some(Candidate::Explain)
                }
            },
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
        let ready = self.candidate() == Some(Candidate::Ready);
        self.ready_since = if ready {
            prior
                .filter(|old| old.candidate() == Some(Candidate::Ready))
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
    pub(super) fn check_queue(&self, snapshot: &WorkflowSnapshot) -> Result<(), RuntimeError> {
        for work in self.live.values() {
            if work.ready_since.is_none() && work.busy.is_none() {
                continue;
            }
            let ready = work.candidate() == Some(Candidate::Ready);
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
                let ready = readiness.reason().is_none();
                readiness.rebind(inputs);
                if readiness.reason().is_some() {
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
        through: TimestampMillis,
        maximum: usize,
    ) -> Vec<TaskId> {
        let mut candidates: Vec<_> = self
            .live
            .iter()
            .filter_map(|(id, work)| {
                if work.busy.is_some_and(|busy| busy.retry() > through) {
                    return None;
                }
                Some((work.candidate()?, work.ready_since, id))
            })
            .collect();
        candidates.sort_unstable();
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
        self.live
            .values()
            .filter_map(|work| {
                work.candidate()?;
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
