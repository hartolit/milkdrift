//! Keep periodic host maintenance independent of the next workflow deadline.
use super::{Owner, WorkflowServices, health::SharedHealth, read_model::bounded};
use milkdrift_capability_host::EffectWorkerHost;
use milkdrift_persistence::{WorkflowStore, WorkflowWakeReason};
use std::{sync::Weak, time::Duration, time::Instant};
use tracing::warn;

impl Owner {
    pub(super) fn maintenance(&self, health: &SharedHealth) {
        if !self.recovery_controls
            && let Err(error) = self.refresh_capability_health()
        {
            warn!(
                outcome = "error",
                code = "capability_health",
                "{}",
                bounded(&error.message)
            );
            health.failure("bounded capability health refresh failed");
        }
        if self.recovery_controls {
            return;
        }
        if let Some(service) = self.peer_service.as_ref().and_then(Weak::upgrade) {
            match service.maintain_retention() {
                Ok(status) => health.peer_status(status),
                Err(error) => {
                    warn!(
                        outcome = "error",
                        code = "peer_execution_archive",
                        "{}",
                        bounded(&error.to_string())
                    );
                    health.peer_failure();
                }
            }
        }
        if let Some(workers) = &self.effect_workers {
            update_worker_health(workers, health);
        }
    }
}

fn update_worker_health(workers: &EffectWorkerHost, health: &SharedHealth) {
    if let Ok(worker_health) = workers.health() {
        let active = worker_health
            .active_executions
            .saturating_add(worker_health.active_cancellations);
        health.set_active_effects(u32::try_from(active).unwrap_or(u32::MAX));
    }
}

// Each reason gets one bounded page before yielding to the request queue.
// Check clocks and cancellations first so a full execution pool cannot delay
// a stop. Recovery is a startup obligation, never an ordinary worker turn.
const REASONS: [WorkflowWakeReason; 5] = [
    WorkflowWakeReason::Deadline,
    WorkflowWakeReason::Cancel,
    WorkflowWakeReason::Release,
    WorkflowWakeReason::Assess,
    WorkflowWakeReason::Schedule,
];
const SAFETY_INTERVAL: Duration = Duration::from_secs(30);
const RETRY_DELAY: Duration = Duration::from_millis(100);

pub(super) struct WorkflowTurns {
    next: Instant,
    retry: [Option<Instant>; REASONS.len()],
}

enum Wait {
    Change,
    Until(Instant),
    Retry,
}

impl WorkflowTurns {
    pub(super) fn new() -> Self {
        Self {
            next: Instant::now(),
            retry: [None; REASONS.len()],
        }
    }

    pub(super) fn check(
        &mut self,
        owner: &Owner,
        workflow: &WorkflowServices,
        workers: &EffectWorkerHost,
        changed: bool,
        health: &SharedHealth,
    ) -> Instant {
        let sampled = Instant::now();
        if !changed && sampled < self.next {
            return self.next;
        }
        tracing::debug!(target: "milkdrift::workflow_cost", kind = "turn");
        self.next = sampled + SAFETY_INTERVAL;
        let mut clock = None;
        for (reason, retry) in REASONS.into_iter().zip(&mut self.retry) {
            if let Some(at) = *retry
                && at > sampled
            {
                self.next = self.next.min(at);
                continue;
            }
            *retry = None;
            let result = workflow.check_due(owner, workers, reason, || {
                // A monotonic timer only estimates when to try the indexed
                // read again. Execution relies on the durable clock throughout.
                let observed = *clock.get_or_insert_with(|| owner.clock.now());
                observed
                    .map(|now| (sampled, now.get()))
                    .map_err(|error| error.to_string())
            });
            match result {
                Ok(Wait::Change) => {}
                Ok(Wait::Until(at)) => self.next = self.next.min(at),
                Ok(Wait::Retry) | Err(_) => {
                    if let Err(error) = result {
                        warn!(code = "workflow_turn", ?reason, "{}", bounded(&error));
                    }
                    let at = Instant::now() + RETRY_DELAY;
                    *retry = Some(at);
                    self.next = self.next.min(at);
                }
            }
        }
        update_worker_health(workers, health);
        self.next
    }
}

impl WorkflowServices {
    fn check_due(
        &self,
        owner: &Owner,
        workers: &EffectWorkerHost,
        reason: WorkflowWakeReason,
        clock: impl FnOnce() -> Result<(Instant, u64), String>,
    ) -> Result<Wait, String> {
        // A lost commit reply can consume the last eligible key and occupy
        // the last slot. Its exact delivery still belongs to this runtime.
        let pending = match reason {
            WorkflowWakeReason::Schedule => self.tasks.has_pending_dispatches(),
            WorkflowWakeReason::Release => self.tasks.has_failed_executions(),
            _ => Ok(false),
        }
        .map_err(|error| error.to_string())?;
        let released =
            reason == WorkflowWakeReason::Schedule && self.tasks.has_released_resources();
        if !pending && !released {
            let Some(due) = owner
                .store
                .next_workflow_wake(reason)
                .map_err(|error| error.to_string())?
            else {
                return Ok(Wait::Change);
            };
            let (sampled, now) = clock()?;
            if due.get() > now {
                let delay = Duration::from_millis(due.get().saturating_sub(now));
                return Ok(Wait::Until(sampled + delay.min(SAFETY_INTERVAL)));
            }
        }
        match reason {
            WorkflowWakeReason::Deadline => self
                .tasks
                .process_deadlines(self.claim_page)
                .map_err(|error| error.to_string())?,
            WorkflowWakeReason::Cancel => {
                let report = workers
                    .poll_cancellations()
                    .map_err(|error| error.to_string())?;
                // A preparing worker can still own the requested start. Its
                // dequeue alone must not trigger immediate repeated cancellation.
                return Ok(if report.is_some() {
                    Wait::Retry
                } else {
                    Wait::Change
                });
            }
            WorkflowWakeReason::Release => self
                .tasks
                .retry_releases(self.claim_page)
                .map_err(|error| error.to_string())?,
            WorkflowWakeReason::Assess => self
                .task_control
                .process_model_admissions(owner.store.as_ref())
                .map_err(|error| error.to_string())?,
            WorkflowWakeReason::Schedule => {
                if !pending
                    && !self
                        .tasks
                        .execution_slots_available()
                        .map_err(|error| error.to_string())?
                {
                    return Ok(Wait::Change);
                }
                // A turn can explain blocked tasks without dispatching any.
                // A successful commit should still reach the next due page.
                if workers
                    .poll_executions()
                    .map_err(|error| error.to_string())?
                    .is_none()
                {
                    return Ok(Wait::Change);
                }
            }
            WorkflowWakeReason::Recovery => return Ok(Wait::Change),
        }
        // A commit wakes the next page immediately. Otherwise allow time
        // for contention or generation races to clear before checking again.
        Ok(Wait::Until(Instant::now() + RETRY_DELAY))
    }
}
