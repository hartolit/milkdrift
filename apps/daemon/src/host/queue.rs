//! Serialize durable calls while leaving sockets and external effects on their own workers.
//!
//! Ordinary queue saturation returns overload. Once queued, a call can still execute after
//! its caller loses the reply or times out, which is why mutations need durable receipts.
//! A panicking request closes ordinary admission but leaves final persistence and shutdown
//! calls serviceable so workers can relinquish their owned work.

pub(crate) mod delivery;

use std::{
    sync::Arc,
    sync::Weak,
    sync::atomic::AtomicBool,
    sync::atomic::Ordering,
    sync::mpsc::{
        Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError, sync_channel,
    },
    thread,
    time::Duration,
    time::Instant,
};

use super::{OWNER_RESPONSE_TIMEOUT, health::SharedHealth, maintenance::WorkflowTurns};

// Requests retain the configured queue in full. A worker holding the runtime
// gate must be able to wake the owner without waiting for a slot or reply.
pub(super) struct OwnerSender {
    requests: SyncSender<OwnerRequest>,
    pulse: SyncSender<()>,
    workflow_changed: Arc<AtomicBool>,
}

pub(super) struct OwnerReceiver {
    requests: Receiver<OwnerRequest>,
    pulse: Receiver<()>,
    workflow_changed: Arc<AtomicBool>,
}

impl OwnerSender {
    pub(super) fn channel(capacity: usize) -> (Arc<Self>, OwnerReceiver) {
        let (send, requests) = sync_channel(capacity);
        let (notify, pulse) = sync_channel(1);
        let workflow_changed = Arc::new(AtomicBool::new(false));
        (
            Arc::new(Self {
                requests: send,
                pulse: notify,
                workflow_changed: workflow_changed.clone(),
            }),
            OwnerReceiver {
                requests,
                pulse,
                workflow_changed,
            },
        )
    }

    pub(super) fn try_send(&self, request: OwnerRequest) -> Result<(), TrySendError<OwnerRequest>> {
        self.requests.try_send(request)?;
        self.notify();
        Ok(())
    }

    pub(super) fn workflow_wake(sender: Weak<Self>) -> Arc<dyn Fn() + Send + Sync> {
        Arc::new(move || {
            if let Some(sender) = sender.upgrade()
                && !sender.workflow_changed.swap(true, Ordering::SeqCst)
            {
                sender.notify();
            }
        })
    }

    fn notify(&self) {
        // A full channel already guarantees a turn. Publication of the
        // request or dirty bit precedes this signal in either case.
        if let Err(TrySendError::Disconnected(())) = self.pulse.try_send(()) {
            tracing::debug!("runtime owner stopped before wake delivery");
        }
    }
}

#[derive(Clone)]
pub(super) struct OwnerQueue {
    sender: Weak<OwnerSender>,
    health: Arc<SharedHealth>,
    owner_thread: thread::ThreadId,
}

impl OwnerQueue {
    pub(super) fn new(
        sender: Weak<OwnerSender>,
        health: Arc<SharedHealth>,
        owner_thread: thread::ThreadId,
    ) -> Self {
        Self {
            sender,
            health,
            owner_thread,
        }
    }

    pub(super) fn call<T, E>(
        &self,
        operation: impl FnOnce() -> Result<T, E> + Send + 'static,
        map_failure: fn(OwnerCallFailure) -> E,
    ) -> Result<T, E>
    where
        T: Send + 'static,
        E: Send + 'static,
    {
        if thread::current().id() == self.owner_thread {
            return operation();
        }

        let (reply, receiver) = sync_channel(1);
        let owner_thread = self.owner_thread;
        let mut request = OwnerRequest {
            execute: Box::new(move |_| {
                assert_eq!(
                    thread::current().id(),
                    owner_thread,
                    "durable operation escaped the daemon owner thread"
                );
                if reply.send(operation()).is_err() {
                    tracing::debug!(
                        "durable operation completed after its caller stopped waiting; retained evidence governs retry"
                    );
                }
            }),
            stop_owner: false,
            queued: None,
        };
        request.mark_queued(&self.health);
        let Some(sender) = self.sender.upgrade() else {
            return Err(map_failure(OwnerCallFailure::Disconnected));
        };
        match sender.try_send(request) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                return Err(map_failure(OwnerCallFailure::QueueFull));
            }
            Err(TrySendError::Disconnected(_)) => {
                return Err(map_failure(OwnerCallFailure::Disconnected));
            }
        }
        match receiver.recv_timeout(OWNER_RESPONSE_TIMEOUT) {
            Ok(result) => result,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                Err(map_failure(OwnerCallFailure::ResponseTimeout))
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                Err(map_failure(OwnerCallFailure::Disconnected))
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum OwnerCallFailure {
    QueueFull,
    Disconnected,
    ResponseTimeout,
}

impl OwnerCallFailure {
    pub(super) const fn message(self) -> &'static str {
        match self {
            Self::QueueFull => "daemon runtime owner queue is full",
            Self::Disconnected => "daemon runtime owner is unavailable",
            Self::ResponseTimeout => "daemon runtime owner response deadline elapsed",
        }
    }
}

use super::{DaemonHost, Owner, PublicFailure, health::QueuedRequestGuard};
use milkdrift_control_protocol::ErrorCode;
use tokio::sync::oneshot;

type OwnerTask = Box<dyn FnOnce(&mut Owner) + Send + 'static>;

pub(super) struct OwnerRequest {
    pub(super) execute: OwnerTask,
    pub(super) stop_owner: bool,
    pub(super) queued: Option<QueuedRequestGuard>,
}

impl OwnerRequest {
    pub(super) fn mark_queued(&mut self, health: &Arc<SharedHealth>) {
        self.queued = Some(health.track_queued_request());
    }

    pub(super) fn mark_dequeued(&mut self) {
        if let Some(queued) = self.queued.take() {
            queued.release();
        }
    }
}

impl DaemonHost {
    pub(super) async fn dispatch<T>(
        &self,
        shutdown: bool,
        operation: impl FnOnce(&mut Owner) -> Result<T, PublicFailure> + Send + 'static,
    ) -> Result<T, PublicFailure>
    where
        T: Send + 'static,
    {
        self.dispatch_inner(shutdown, !shutdown, shutdown, operation)
            .await
    }

    pub(super) async fn dispatch_draining<T>(
        &self,
        operation: impl FnOnce(&mut Owner) -> Result<T, PublicFailure> + Send + 'static,
    ) -> Result<T, PublicFailure>
    where
        T: Send + 'static,
    {
        self.dispatch_inner(false, false, true, operation).await
    }

    pub(super) async fn dispatch_inner<T>(
        &self,
        stop_owner: bool,
        require_ready: bool,
        use_shutdown_deadline: bool,
        operation: impl FnOnce(&mut Owner) -> Result<T, PublicFailure> + Send + 'static,
    ) -> Result<T, PublicFailure>
    where
        T: Send + 'static,
    {
        if require_ready && !self.health.accepting_controls() {
            return Err(PublicFailure::new(
                ErrorCode::Unavailable,
                "daemon is not ready",
                true,
            ));
        }
        let started = tokio::time::Instant::now();
        let (reply, receiver) = oneshot::channel();
        let request_health = self.health.clone();
        let observation = delivery::queued();
        let mut pending = OwnerRequest {
            execute: Box::new(move |owner| {
                if require_ready && !request_health.accepting_controls() {
                    if reply
                        .send(Err(PublicFailure::new(
                            ErrorCode::Unavailable,
                            "daemon is not ready",
                            true,
                        )))
                        .is_err()
                    {
                        tracing::debug!("control caller left before receiving readiness refusal");
                    }
                    return;
                }
                let result = delivery::serve(observation, || operation(owner));
                if reply.send(result).is_err() {
                    tracing::debug!(
                        "control operation completed after its caller stopped waiting; retained evidence governs retry"
                    );
                }
            }),
            stop_owner,
            queued: None,
        };
        loop {
            pending.mark_queued(&self.health);
            match self.sender.try_send(pending) {
                Ok(()) => break,
                Err(TrySendError::Full(mut returned)) if use_shutdown_deadline => {
                    returned.mark_dequeued();
                    if started.elapsed() >= self.shutdown_deadline {
                        return Err(PublicFailure::new(
                            ErrorCode::Timeout,
                            "runtime owner shutdown could not enter the bounded queue before its deadline",
                            true,
                        ));
                    }
                    pending = returned;
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                Err(TrySendError::Full(_)) => {
                    return Err(PublicFailure::new(
                        ErrorCode::Overload,
                        "runtime owner request queue is full",
                        true,
                    ));
                }
                Err(TrySendError::Disconnected(_)) => {
                    return Err(PublicFailure::new(
                        ErrorCode::Unavailable,
                        "runtime owner is unavailable",
                        true,
                    ));
                }
            }
        }
        let response_timeout = if use_shutdown_deadline {
            self.shutdown_deadline.saturating_sub(started.elapsed())
        } else {
            OWNER_RESPONSE_TIMEOUT
        };
        if response_timeout.is_zero() {
            return Err(PublicFailure::new(
                ErrorCode::Timeout,
                "runtime owner shutdown response deadline elapsed",
                true,
            ));
        }
        match tokio::time::timeout(response_timeout, receiver).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(PublicFailure::new(
                ErrorCode::Unavailable,
                "runtime owner response channel closed",
                true,
            )),
            Err(_) => Err(PublicFailure::new(
                ErrorCode::Timeout,
                "runtime owner response deadline elapsed",
                true,
            )),
        }
    }
}

impl Owner {
    pub(super) fn run(
        &mut self,
        receiver: OwnerReceiver,
        maintenance: Duration,
        health: &SharedHealth,
    ) {
        let mut next_maintenance = Instant::now() + maintenance;
        let mut turns = WorkflowTurns::new();
        loop {
            // Give one request and one bounded scheduling turn a chance on
            // every iteration, even if the other source remains continuously busy.
            let served = match receiver.requests.try_recv() {
                Ok(mut request) => {
                    request.mark_dequeued();
                    let stop_owner = request.stop_owner;
                    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        (request.execute)(self);
                    }))
                    .is_err()
                    {
                        self.request_panicked = true;
                        if let Some(workflow) = &self.workflow {
                            workflow.tasks.begin_shutdown();
                        }
                        health.failure("runtime owner request panicked");
                        health.set_lifecycle(super::health::Lifecycle::Failed);
                        // Keep servicing final worker persistence and shutdown requests.
                        continue;
                    }
                    if stop_owner {
                        return;
                    }
                    true
                }
                Err(TryRecvError::Empty) => false,
                Err(TryRecvError::Disconnected) => {
                    self.shutdown_without_caller(health);
                    return;
                }
            };
            if Instant::now() >= next_maintenance {
                if !self.request_panicked {
                    self.maintenance(health);
                }
                next_maintenance = Instant::now() + maintenance;
            }
            let mut next = next_maintenance;
            if !self.request_panicked
                && health.accepting_controls()
                && let (Some(workflow), Some(workers)) = (&self.workflow, &self.effect_workers)
            {
                let changed = receiver.workflow_changed.swap(false, Ordering::SeqCst);
                next = next.min(turns.check(self, workflow, workers, changed, health));
            }
            if !served {
                // A burst of requests can share a single pulse. Only sleep
                // after seeing an empty queue. On sender loss the next loop
                // drains accepted calls before shutdown.
                let wake = receiver
                    .pulse
                    .recv_timeout(next.saturating_duration_since(Instant::now()));
                let reason = match wake {
                    Ok(()) => "pulse",
                    Err(RecvTimeoutError::Timeout) => "timeout",
                    Err(RecvTimeoutError::Disconnected) => "disconnect",
                };
                tracing::debug!(target: "milkdrift::workflow_cost", kind = "wake", reason);
            }
        }
    }
}

#[test]
fn worker_notifications_coalesce_beside_a_full_queue_and_cannot_hold_the_owner_open() {
    let (sender, receiver) = OwnerSender::channel(1);
    let wake = OwnerSender::workflow_wake(Arc::downgrade(&sender));
    let request = || OwnerRequest {
        execute: Box::new(|_| {}),
        stop_owner: false,
        queued: None,
    };
    assert!(sender.try_send(request()).is_ok());
    // Both the request queue and its pulse are full before any worker commits.
    for _ in 0..256 {
        wake();
    }
    assert!(receiver.pulse.try_recv().is_ok());
    assert_eq!(receiver.pulse.try_recv(), Err(TryRecvError::Empty));
    assert!(receiver.workflow_changed.swap(false, Ordering::SeqCst));
    assert!(receiver.requests.try_recv().is_ok());
    wake();
    assert!(sender.try_send(request()).is_ok());
    assert!(receiver.pulse.try_recv().is_ok());
    assert!(receiver.workflow_changed.swap(false, Ordering::SeqCst));
    assert!(receiver.requests.try_recv().is_ok());
    drop(sender);
    wake();
    assert_eq!(receiver.pulse.try_recv(), Err(TryRecvError::Disconnected));
    assert!(!receiver.workflow_changed.load(Ordering::SeqCst));
}
