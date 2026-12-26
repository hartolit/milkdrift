//! Keep periodic host maintenance independent of the next workflow deadline.
use super::{Owner, WorkflowServices, health::SharedHealth, read_model::bounded};
use milkdrift_capability_host::EffectWorkerHost;
use milkdrift_persistence::{TimestampMillis, WorkflowStore, WorkflowWakeReason};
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

#[derive(Clone, Copy, Debug)]
enum Turn {
    Peer,
    Wake(WorkflowWakeReason),
    Expiry,
}

// Check clocks and cancellations first so a full execution pool cannot delay
// a stop. Give each wake one page and expiry one settlement, then yield to
// the request queue. Recovery runs at startup before these turns begin.
const TURNS: [Turn; 7] = [
    Turn::Wake(WorkflowWakeReason::Deadline),
    Turn::Wake(WorkflowWakeReason::Cancel),
    Turn::Peer,
    Turn::Wake(WorkflowWakeReason::Release),
    Turn::Wake(WorkflowWakeReason::Assess),
    Turn::Wake(WorkflowWakeReason::Schedule),
    Turn::Expiry,
];
const SAFETY_INTERVAL: Duration = Duration::from_secs(30);
const RETRY_DELAY: Duration = Duration::from_millis(100);

type Observation = std::thread::JoinHandle<(
    milkdrift_runtime::PeerLookup,
    milkdrift_runtime::PeerObservationProof,
)>;

pub(super) struct WorkflowTurns {
    observation: Option<Observation>,
    next: Instant,
    retry: [Option<Instant>; TURNS.len()],
}

enum Wait {
    Change,
    Until(Instant),
    Retry,
}

impl WorkflowTurns {
    pub(super) fn new() -> Self {
        Self {
            observation: None,
            next: Instant::now(),
            retry: [None; TURNS.len()],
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
        match workflow.methods.advance(owner, changed) {
            Ok(Some(at)) => self.next = self.next.min(at),
            Ok(None) => {}
            Err(error) => {
                warn!(code = "method_activation", "{}", bounded(&error.message));
                self.next = sampled + RETRY_DELAY;
            }
        }
        let mut clock = None;
        let mut wait = |due: Option<TimestampMillis>| -> Result<Option<Wait>, String> {
            let Some(due) = due else {
                return Ok(Some(Wait::Change));
            };
            // A monotonic timer only estimates when to try the indexed
            // read again. Execution relies on the durable clock throughout.
            let observed = *clock.get_or_insert_with(|| owner.clock.now());
            let now = observed.map_err(|error| error.to_string())?;
            Ok((due > now).then(|| {
                let delay = Duration::from_millis(due.get().saturating_sub(now.get()));
                Wait::Until(sampled + delay.min(SAFETY_INTERVAL))
            }))
        };
        for (reason, retry) in TURNS.into_iter().zip(&mut self.retry) {
            if let Some(at) = *retry
                && at > sampled
            {
                self.next = self.next.min(at);
                continue;
            }
            *retry = None;
            let result = match reason {
                Turn::Wake(wake) => workflow.check_due(owner, workers, wake, &mut wait),
                Turn::Peer => workflow.observe_peer(owner, &mut self.observation, &mut wait),
                Turn::Expiry => workflow.check_expiry(owner, &mut wait),
            };
            match result {
                Ok(Wait::Change) => {}
                Ok(Wait::Until(at)) => self.next = self.next.min(at),
                Ok(Wait::Retry) | Err(_) => {
                    let mut delay = RETRY_DELAY;
                    if let Err(error) = result {
                        warn!(code = "workflow_turn", ?reason, "{}", bounded(&error));
                        // Storage pressure can persist across unrelated commits.
                        // Leave the active work and stop retries independent.
                        if matches!(reason, Turn::Expiry) {
                            delay = SAFETY_INTERVAL;
                        }
                    }
                    let at = Instant::now() + delay;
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
    // At most one authenticated lookup runs. The owner remains available for
    // workflow controls and artifact reads while the peer is unreachable.
    fn observe_peer(
        &self,
        owner: &Owner,
        active: &mut Option<Observation>,
        wait: impl FnOnce(Option<TimestampMillis>) -> Result<Option<Wait>, String>,
    ) -> Result<Wait, String> {
        use milkdrift_runtime::PeerObservationProof;
        if active.as_ref().is_some_and(|job| !job.is_finished()) {
            return Ok(Wait::Retry);
        }
        if let Some(job) = active.take() {
            let (target, mut proof) = job
                .join()
                .map_err(|_| "peer observation worker failed".to_owned())?;
            if owner.observation_registry(&target).is_none() {
                proof = PeerObservationProof::Pending;
            }
            self.tasks
                .observe_peer(&target, proof)
                .map_err(|e| e.to_string())?;
        }
        let due = owner
            .store
            .next_workflow_wake(WorkflowWakeReason::Peer)
            .map_err(|e| e.to_string())?;
        if let Some(wait) = wait(due)? {
            return Ok(wait);
        }
        if let Some(target) = self.tasks.next_peer_lookup().map_err(|e| e.to_string())? {
            if let Some(registry) = owner.observation_registry(&target) {
                let Ok(lookup) = owner.begin_observation(target, registry) else {
                    return Ok(Wait::Retry);
                };
                *active = Some(
                    std::thread::Builder::new()
                        .name("peer-observation".into())
                        .spawn(move || lookup.observe())
                        .map_err(|e| e.to_string())?,
                );
            } else {
                self.tasks
                    .observe_peer(&target, PeerObservationProof::Pending)
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(Wait::Retry)
    }

    fn check_expiry(
        &self,
        owner: &Owner,
        wait: impl FnOnce(Option<TimestampMillis>) -> Result<Option<Wait>, String>,
    ) -> Result<Wait, String> {
        let due = owner
            .store
            .next_workflow_expiry()
            .map_err(|error| error.to_string())?;
        if let Some(wait) = wait(due)? {
            return Ok(wait);
        }
        // Parking a protected head and collecting detail both wake the
        // next turn. A guarded partial read can leave the same head due.
        if self
            .tasks
            .process_expiry()
            .map_err(|error| error.to_string())?
        {
            Ok(Wait::Change)
        } else {
            Ok(Wait::Retry)
        }
    }

    fn check_due(
        &self,
        owner: &Owner,
        workers: &EffectWorkerHost,
        reason: WorkflowWakeReason,
        wait: impl FnOnce(Option<TimestampMillis>) -> Result<Option<Wait>, String>,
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
            let due = owner
                .store
                .next_workflow_wake(reason)
                .map_err(|error| error.to_string())?;
            if let Some(wait) = wait(due)? {
                return Ok(wait);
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
            WorkflowWakeReason::Peer | WorkflowWakeReason::Recovery => return Ok(Wait::Change),
        }
        // A commit wakes the next page immediately. Otherwise allow time
        // for contention or generation races to clear before checking again.
        Ok(Wait::Until(Instant::now() + RETRY_DELAY))
    }
}
