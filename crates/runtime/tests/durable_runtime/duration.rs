//! Controlled external work exercises the production duration ledger, entry and recovery owner.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::JoinHandle,
    time::Duration,
};

use milkdrift_authority::{
    AuthorityBudget, AuthorityDecisionSnapshot, AuthorityError, AuthorityEvaluator,
    DecisionReasonCode, PolicyId,
};
use milkdrift_blueprint::{
    NewTask, TaskBatch, TaskChange, TaskDefinition, TaskId, WorkflowCreate, WorkflowId,
    WorkflowLimits,
};
use milkdrift_capability::{
    AdmissionBound, AdmissionMonetaryBound, AdmissionUnit, CancellationAcknowledgement,
    CancellationRequest, CapabilityDescriptorDocument, CapabilityRequirement,
    InvocationAdmissionEnvelope, InvocationEvent, InvocationEventKind, InvocationTerminal,
    OperationId, SideEffectClass, TerminalStatus,
};
use milkdrift_control::{ActorAuthorityContext, TaskControlService};
use milkdrift_persistence::{StorageFailureClass, WorkflowStore, WorkflowWakeReason};
use milkdrift_redb_store::{RedbStore, RedbStoreConfig, StoreClock};
use milkdrift_runtime::{
    BoundaryClock, DeterministicExecutor, ExecutionDispatch, ExecutorError, ManualClock,
    ObservationDisposition, PreparedExecution, ResolvedCapability, RuntimeError,
    SequentialIdGenerator, TaskExecutor, TaskRuntime, TaskState, WorkflowRecord,
};

use super::{TestResult, claim};

#[path = "cancellation.rs"]
mod cancellation;

#[path = "duration_policy.rs"]
mod policy;

const WAIT: Duration = Duration::from_secs(5);

struct PermitAuthority;
impl AuthorityEvaluator for PermitAuthority {
    fn evaluate(
        &self,
        request: &milkdrift_authority::AuthorityRequest,
    ) -> Result<AuthorityDecisionSnapshot, AuthorityError> {
        AuthorityDecisionSnapshot::from_evaluation(
            PolicyId::new("test.duration")?,
            1,
            request.clone(),
            vec![DecisionReasonCode::Allowed],
            AuthorityBudget {
                duration_ms: Some(u64::MAX),
                invocations: Some(256),
                cost_minor: Some(256),
                concurrency: Some(4),
                artifact_bytes: Some(u64::MAX),
                ..AuthorityBudget::default()
            },
            SideEffectClass::Unknown,
        )
    }
}

struct Clock(Arc<ManualClock>);
impl StoreClock for Clock {
    fn now(
        &self,
    ) -> Result<milkdrift_persistence::TimestampMillis, milkdrift_persistence::PersistenceError>
    {
        self.0
            .now()
            .map_err(|error| milkdrift_persistence::PersistenceError::Storage {
                class: StorageFailureClass::Unavailable,
                message: error.to_string(),
            })
    }
}

enum Step {
    Heartbeat(SyncSender<Result<ObservationDisposition, ExecutorError>>),
    Progress(SyncSender<Result<ObservationDisposition, ExecutorError>>),
    Terminal(TerminalStatus),
    LoseOutcome,
}

struct ControlledExecutor {
    resolver: DeterministicExecutor,
    maximum_ms: AtomicU64,
    uncertain_preparation: AtomicBool,
    entries: AtomicU64,
    cancellations: AtomicU64,
    delayed_cancel: std::sync::OnceLock<cancellation::DelayedCancel>,
    entered: SyncSender<SyncSender<Step>>,
}

impl TaskExecutor for ControlledExecutor {
    fn resolve(
        &self,
        requirement: &CapabilityRequirement,
        now: u64,
    ) -> Result<ResolvedCapability, ExecutorError> {
        self.resolver.resolve(requirement, now)
    }

    fn prepare_exact_entry<'a>(
        &'a self,
        dispatch: &ExecutionDispatch,
    ) -> Result<PreparedExecution<'a>, ExecutorError> {
        if self.uncertain_preparation.load(Ordering::SeqCst) {
            return Err(ExecutorError::Overloaded(
                "another worker may own this invocation".into(),
            ));
        }
        let maximum = self.maximum_ms.load(Ordering::SeqCst);
        let duration = if maximum == u64::MAX {
            AdmissionBound::Unknown
        } else {
            AdmissionBound::Bounded(maximum)
        };
        Ok(PreparedExecution::new(
            dispatch,
            InvocationAdmissionEnvelope::new(
                AdmissionUnit::Unknown,
                AdmissionBound::NotApplicable,
                AdmissionBound::NotApplicable,
                AdmissionBound::NotApplicable,
                AdmissionBound::Bounded(AdmissionMonetaryBound::new(10_000, "USD")?),
            )
            .with_execution_duration_ms(duration),
            move |dispatch, reporter| {
                self.entries.fetch_add(1, Ordering::SeqCst);
                let (steps, next) = mpsc::sync_channel(4);
                self.entered.send(steps).map_err(boundary)?;
                let mut sequence = 1_u64;
                loop {
                    match next.recv_timeout(WAIT).map_err(boundary)? {
                        Step::Heartbeat(reply) => {
                            reply.send(reporter.heartbeat()).map_err(boundary)?;
                        }
                        Step::Progress(reply) => {
                            let event = InvocationEvent::new(
                                dispatch.request().invocation().clone(),
                                sequence,
                                InvocationEventKind::Progress {
                                    message: "child entered".into(),
                                    completed_units: None,
                                    total_units: None,
                                },
                            )?;
                            reply.send(reporter.invocation(event)).map_err(boundary)?;
                            sequence = sequence
                                .checked_add(1)
                                .ok_or_else(|| boundary("sequence exhausted"))?;
                        }
                        Step::Terminal(status) => {
                            reporter.invocation(InvocationEvent::new(
                                dispatch.request().invocation().clone(),
                                sequence,
                                InvocationEventKind::Terminal {
                                    terminal: InvocationTerminal::new(
                                        status,
                                        Vec::new(),
                                        None,
                                        None,
                                        SideEffectClass::None,
                                    )?,
                                },
                            )?)?;
                            return Ok(());
                        }
                        Step::LoseOutcome => return Err(boundary("outcome unavailable")),
                    }
                }
            },
        ))
    }

    fn cancel(
        &self,
        request: &CancellationRequest,
    ) -> Result<CancellationAcknowledgement, ExecutorError> {
        self.cancellations.fetch_add(1, Ordering::SeqCst);
        if let Some(wait) = self.delayed_cancel.get() {
            let (send, reply) = mpsc::sync_channel(1);
            wait.try_send(send).map_err(boundary)?;
            return reply.recv_timeout(WAIT).map_err(boundary)?;
        }
        CancellationAcknowledgement::new(
            request.invocation().clone(),
            request.request_sequence(),
            true,
            false,
            None,
        )
        .map_err(ExecutorError::from)
    }
}

fn boundary(error: impl std::fmt::Display) -> ExecutorError {
    ExecutorError::BoundaryAfterEntry(error.to_string())
}

struct Fixture {
    runtime: Arc<TaskRuntime>,
    executor: Arc<ControlledExecutor>,
    entered: Receiver<SyncSender<Step>>,
    control: TaskControlService,
    store: Arc<RedbStore>,
    clock: Arc<ManualClock>,
}

impl Fixture {
    fn open(root: &std::path::Path, clock: Arc<ManualClock>, maximum: u64) -> TestResult<Self> {
        Self::open_with_storage_limits(
            root,
            clock,
            maximum,
            milkdrift_persistence::WorkflowStorageLimits::default(),
        )
    }

    fn open_with_storage_limits(
        root: &std::path::Path,
        clock: Arc<ManualClock>,
        maximum: u64,
        limits: milkdrift_persistence::WorkflowStorageLimits,
    ) -> TestResult<Self> {
        Self::open_with_ids(root, clock, maximum, limits, |ids| Arc::new(ids))
    }

    fn open_with_ids(
        root: &std::path::Path,
        clock: Arc<ManualClock>,
        maximum: u64,
        limits: milkdrift_persistence::WorkflowStorageLimits,
        ids: impl FnOnce(SequentialIdGenerator) -> Arc<dyn milkdrift_runtime::IdGenerator>,
    ) -> TestResult<Self> {
        let mut value: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../capability/tests/fixtures/descriptor-v1.json"
        ))?;
        value
            .get_mut("descriptor")
            .and_then(serde_json::Value::as_object_mut)
            .ok_or("fixture descriptor absent")?
            .insert("category".into(), serde_json::json!({"type":"process"}));
        let descriptor = CapabilityDescriptorDocument::from_json(&serde_json::to_vec(&value)?)?;
        let (entered, receiver) = mpsc::sync_channel(4);
        let executor = Arc::new(ControlledExecutor {
            resolver: DeterministicExecutor::new(descriptor.body().clone()),
            maximum_ms: AtomicU64::new(maximum),
            uncertain_preparation: AtomicBool::new(false),
            entries: AtomicU64::new(0),
            cancellations: AtomicU64::new(0),
            delayed_cancel: std::sync::OnceLock::new(),
            entered,
        });
        let store = Arc::new(RedbStore::open_with_config(
            RedbStoreConfig::new(root)
                .with_clock(Arc::new(Clock(clock.clone())))
                .with_workflow_limits(limits),
        )?);
        let authority = Arc::new(PermitAuthority);
        let runtime = Arc::new(TaskRuntime::new(
            store.clone(),
            executor.clone(),
            authority.clone(),
            clock.clone(),
            ids(SequentialIdGenerator::new(
                format!("duration-{}", clock.now()?.get()),
                1,
            )?),
        ));
        let control =
            TaskControlService::new(runtime.clone(), authority, clock.clone(), store.clone());
        Ok(Self {
            runtime,
            executor,
            entered: receiver,
            control,
            store,
            clock,
        })
    }

    fn create(&self, tasks: usize) -> TestResult<WorkflowId> {
        let request = WorkflowCreate {
            project_id: None,
            title: "Cumulative duration".into(),
            description: String::new(),
            tasks: (0..tasks)
                .map(|index| {
                    Ok(NewTask {
                        alias: TaskId::new(format!("task-{index}"))?,
                        definition: definition()?,
                    })
                })
                .collect::<TestResult<_>>()?,
            inputs: BTreeMap::new(),
            limits: WorkflowLimits {
                active_execution_ms: 10_000,
                ..WorkflowLimits::default()
            },
            finish_when_settled: true,
        };
        Ok(self
            .control
            .create(&context()?, "create", request)?
            .workflow)
    }

    fn record(&self, id: &WorkflowId) -> TestResult<WorkflowRecord> {
        self.runtime
            .workflow(id)?
            .ok_or_else(|| "workflow absent".into())
    }

    fn start(&self, dispatch: ExecutionDispatch) -> TestResult<Active> {
        let runtime = self.runtime.clone();
        let worker = std::thread::spawn(move || runtime.execute(dispatch));
        let steps = self.entered.recv_timeout(WAIT)?;
        Ok(Active { steps, worker })
    }

    fn add(&self, id: &WorkflowId, key: &str) -> TestResult {
        let record = self.record(id)?;
        self.control.edit(
            &context()?,
            key,
            id,
            TaskBatch {
                expected_generation: record.generation,
                changes: vec![TaskChange::Add {
                    alias: TaskId::new(key)?,
                    definition: definition()?,
                }],
            },
        )?;
        Ok(())
    }
}

struct Active {
    steps: SyncSender<Step>,
    worker: JoinHandle<Result<(), RuntimeError>>,
}
impl Active {
    fn heartbeat(&self) -> TestResult<bool> {
        match self.heartbeat_result()? {
            Ok(_) => Ok(true),
            Err(ExecutorError::StopRequested { .. }) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    fn heartbeat_result(&self) -> TestResult<Result<ObservationDisposition, ExecutorError>> {
        let (send, reply) = mpsc::sync_channel(1);
        self.steps.send(Step::Heartbeat(send))?;
        Ok(reply.recv_timeout(WAIT)?)
    }
    fn finish(self, status: TerminalStatus) -> TestResult {
        self.steps.send(Step::Terminal(status))?;
        self.worker
            .join()
            .map_err(|_| "duration worker panicked")??;
        Ok(())
    }
    fn lose_outcome(self) -> TestResult {
        self.steps.send(Step::LoseOutcome)?;
        self.worker
            .join()
            .map_err(|_| "duration worker panicked")??;
        Ok(())
    }
}

fn context() -> TestResult<ActorAuthorityContext> {
    Ok(ActorAuthorityContext::new(
        milkdrift_authority::ActorRef::new("human:duration")?,
        claim()?,
    ))
}

fn definition() -> TestResult<TaskDefinition> {
    Ok(TaskDefinition {
        execution: Default::default(),
        title: "Controlled duration".into(),
        description: String::new(),
        instructions: "Use only the admitted execution duration.".into(),
        capability: CapabilityRequirement::new(OperationId::new("model.generate")?),
        inputs: BTreeMap::new(),
        dependency_predicates: Default::default(),
        dependencies: BTreeSet::new(),
        outputs: BTreeMap::new(),
        required: true,
        corrective_of: None,
        paths: Vec::new(),
        tools: Vec::new(),
        actions: None,
    })
}

#[test]
fn expired_execution_keeps_its_elapsed_time_and_entry_maximum_across_restart() -> TestResult {
    use milkdrift_persistence::WorkflowReader;
    use serde_json::Value;
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let fixture = Fixture::open(root.path(), clock.clone(), 10_000)?;
    let id = fixture.create(1)?;
    let dispatch = fixture.runtime.tick(1)?.pop().ok_or("dispatch absent")?;
    let task = TaskId::new(dispatch.node().as_str())?;
    let invocation = dispatch.request().invocation().clone();
    let active = fixture.start(dispatch)?;
    clock.advance(9_000)?;
    active.finish(TerminalStatus::Success)?;
    let before = fixture.record(&id)?;
    clock.advance(30 * 24 * 60 * 60 * 1_000)?;
    assert!(
        fixture
            .runtime
            .collect_workflow_task(&id, before.generation, &task)?
    );
    let saved = fixture.store.workflow(&id)?.ok_or("missing workflow")?;
    let compact = fixture
        .store
        .workflow_expired_task(&id, saved.generation, &task)?
        .ok_or("missing compact start")?;
    let start = compact.get("start").ok_or("missing start")?;
    assert_eq!(
        start.get("invocation").and_then(Value::as_str),
        Some(invocation.as_str())
    );
    assert_eq!(start.get("entered").and_then(Value::as_bool), Some(true));
    assert_eq!(
        start.get("charged_ms").and_then(Value::as_u64),
        Some(10_000)
    );
    WorkflowRecord::verify_import(fixture.store.as_ref(), saved.clone())?;
    for path in ["/active_execution_ms", "/committed_allowance/duration_ms"] {
        let mut damaged = saved.clone();
        *damaged.document.pointer_mut(path).ok_or("missing charge")? = 0.into();
        assert!(WorkflowRecord::verify_import(fixture.store.as_ref(), damaged).is_err());
    }
    drop(fixture);
    let fixture = Fixture::open(root.path(), clock, 10_000)?;
    fixture.runtime.recover()?;
    let after = fixture.record(&id)?;
    assert!(after.tasks.is_empty());
    assert_eq!(after.committed_allowance, before.committed_allowance);
    assert_eq!(after.spending_currency, before.spending_currency);
    assert_eq!(after.active_execution_ms, 9_000);
    fixture.add(&id, "next")?;
    let next = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("second dispatch absent")?;
    fixture.runtime.execute(next)?;
    assert_eq!(fixture.executor.entries.load(Ordering::SeqCst), 0);
    let held = fixture.record(&id)?;
    assert!(
        held.wait_question
            .is_some_and(|text| text.contains("cannot reserve"))
    );
    assert_eq!(held.active_execution_ms, 9_000);
    assert_eq!(held.committed_allowance, before.committed_allowance);
    Ok(())
}

#[test]
fn serial_near_exhaustion_reserves_only_the_shared_remainder() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path(), Arc::new(ManualClock::new(1_000)), 10_000)?;
    let id = fixture.create(1)?;
    let active = fixture.start(
        fixture
            .runtime
            .tick(4)?
            .pop()
            .ok_or("first dispatch absent")?,
    )?;
    fixture.clock.advance(9_000)?;
    active.finish(TerminalStatus::Success)?;
    assert_eq!(fixture.record(&id)?.active_execution_ms, 9_000);
    fixture.add(&id, "next")?;
    let next = fixture
        .runtime
        .tick(4)?
        .pop()
        .ok_or("next dispatch absent")?;
    assert_eq!(next.lease_expires_at().get(), 11_000);
    fixture.runtime.execute(next)?;
    assert_eq!(fixture.executor.entries.load(Ordering::SeqCst), 1);
    let record = fixture.record(&id)?;
    assert_eq!(record.active_execution_ms, 9_000);
    assert_eq!(
        record.wait_question.as_deref(),
        Some(
            "deterministic scheduling failed: workflow cumulative execution allowance cannot reserve 10000 ms (1000 ms available, 0 ms reserved for live work)"
        )
    );
    assert!(
        record
            .tasks
            .values()
            .any(|task| task.state == TaskState::Failed
                && task.frozen.as_ref().is_some_and(|start| !start.entered))
    );
    Ok(())
}

#[test]
fn exact_serial_remainder_allows_only_its_final_millisecond() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path(), Arc::new(ManualClock::new(1_000)), 10_000)?;
    let id = fixture.create(1)?;
    let first = fixture.start(
        fixture
            .runtime
            .tick(4)?
            .pop()
            .ok_or("first dispatch absent")?,
    )?;
    fixture.clock.advance(9_000)?;
    first.finish(TerminalStatus::Success)?;
    fixture.executor.maximum_ms.store(1_000, Ordering::SeqCst);
    fixture.add(&id, "final-second")?;
    let second = fixture.start(
        fixture
            .runtime
            .tick(4)?
            .pop()
            .ok_or("second dispatch absent")?,
    )?;
    fixture.clock.advance(999)?;
    assert!(second.heartbeat()?);
    assert_eq!(fixture.record(&id)?.active_execution_ms, 9_999);
    fixture.clock.advance(1)?;
    assert!(!second.heartbeat()?);
    second.finish(TerminalStatus::Cancelled)?;
    let record = fixture.record(&id)?;
    assert_eq!(record.active_execution_ms, 10_000);
    assert!(
        record
            .tasks
            .values()
            .any(|task| task.state == TaskState::Stopped && task.ended_at.is_some())
    );
    assert_eq!(fixture.executor.entries.load(Ordering::SeqCst), 2);
    Ok(())
}

#[test]
fn ambiguous_preparation_cannot_be_refunded_by_a_stop_acknowledgement() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path(), Arc::new(ManualClock::new(1_000)), 10_000)?;
    let id = fixture.create(1)?;
    fixture
        .executor
        .uncertain_preparation
        .store(true, Ordering::SeqCst);
    fixture
        .runtime
        .execute(fixture.runtime.tick(4)?.pop().ok_or("dispatch absent")?)?;
    let record = fixture.record(&id)?;
    let task = record.tasks.values().next().ok_or("task absent")?;
    assert_eq!(task.state, TaskState::Uncertain);
    assert!(
        task.frozen
            .as_ref()
            .is_some_and(|start| !start.entered && start.execution_duration.is_some())
    );
    fixture.control.edit(
        &context()?,
        "stop-unknown",
        &id,
        TaskBatch {
            expected_generation: record.generation,
            changes: vec![TaskChange::Stop {
                task: task.id.clone(),
            }],
        },
    )?;
    let action = fixture
        .runtime
        .cancellation_actions(4)?
        .pop()
        .ok_or("cancel absent")?;
    let milkdrift_runtime::EffectAction::Cancel(cancellation) = action else {
        return Err("wrong cancellation action".into());
    };
    fixture.runtime.execute_cancellation(&cancellation)?;
    fixture.clock.advance(3_000)?;
    assert!(fixture.runtime.tick(4)?.is_empty());
    let record = fixture.record(&id)?;
    assert_eq!(record.active_execution_ms, 3_000);
    assert!(
        record
            .tasks
            .values()
            .all(|task| task.state == TaskState::Uncertain
                && task.cancellation_sent
                && task.ended_at.is_none())
    );
    WorkflowRecord::verify_import(
        fixture.store.as_ref(),
        fixture.store.workflow(&id)?.ok_or("snapshot absent")?,
    )?;
    assert_eq!(fixture.executor.entries.load(Ordering::SeqCst), 0);
    Ok(())
}

#[test]
fn concurrent_entries_cannot_both_reserve_the_same_remainder() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path(), Arc::new(ManualClock::new(1_000)), 6_000)?;
    let id = fixture.create(2)?;
    let mut dispatches = fixture.runtime.tick(4)?;
    let active = fixture.start(dispatches.pop().ok_or("first dispatch absent")?)?;
    fixture.clock.advance(1_000)?;
    fixture
        .runtime
        .execute(dispatches.pop().ok_or("second dispatch absent")?)?;
    assert_eq!(fixture.executor.entries.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.record(&id)?.active_execution_ms, 1_000);
    fixture.clock.advance(4_000)?;
    assert!(active.heartbeat()?);
    active.finish(TerminalStatus::Success)?;
    assert_eq!(fixture.record(&id)?.active_execution_ms, 5_000);
    Ok(())
}

#[test]
fn stopping_work_retains_its_maximum_until_terminal_proof() -> TestResult {
    // Both explicit early stop and deadline-triggered stop must keep the reservation,
    // independently of whether the adapter has acknowledged the cancellation request.
    for (elapsed, acknowledge) in [(2_000, false), (2_000, true), (4_000, false), (4_000, true)] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path(), Arc::new(ManualClock::new(1_000)), 4_000)?;
        let id = fixture.create(2)?;
        let mut dispatches = fixture.runtime.tick(4)?;
        let first_dispatch = dispatches.pop().ok_or("first dispatch absent")?;
        let first_id = TaskId::new(first_dispatch.node().as_str())?;
        let first = fixture.start(first_dispatch)?;
        fixture.clock.advance(elapsed)?;
        if elapsed < 4_000 {
            let record = fixture.record(&id)?;
            fixture.control.edit(
                &context()?,
                "early-stop",
                &id,
                TaskBatch {
                    expected_generation: record.generation,
                    changes: vec![TaskChange::Stop {
                        task: first_id.clone(),
                    }],
                },
            )?;
        }
        assert!(matches!(
            first.heartbeat_result()?,
            Err(ExecutorError::StopRequested { duration_exhausted }) if duration_exhausted == (elapsed >= 4_000)
        ));
        let (send, reply) = mpsc::sync_channel(1);
        first.steps.send(Step::Progress(send))?;
        assert!(matches!(
            reply.recv_timeout(WAIT)?,
            Err(ExecutorError::StopRequested { duration_exhausted }) if duration_exhausted == (elapsed >= 4_000)
        ));
        if acknowledge {
            let action = fixture
                .runtime
                .cancellation_actions(4)?
                .pop()
                .ok_or("cancel absent")?;
            let milkdrift_runtime::EffectAction::Cancel(cancellation) = action else {
                return Err("wrong cancellation action".into());
            };
            fixture.runtime.execute_cancellation(&cancellation)?;
        }
        fixture.executor.maximum_ms.store(6_000, Ordering::SeqCst);
        fixture
            .runtime
            .execute(dispatches.pop().ok_or("second dispatch absent")?)?;
        let record = fixture.record(&id)?;
        assert_eq!(fixture.executor.entries.load(Ordering::SeqCst), 1);
        assert_eq!(record.active_execution_ms, elapsed);
        let available = 6_000 - elapsed;
        assert!(record.wait_question.as_deref().is_some_and(|reason| reason
            .contains(&format!("cannot reserve 6000 ms ({available} ms available, 4000 ms reserved for live work)"))));
        let pending = record.tasks.get(&first_id).ok_or("first task absent")?;
        assert_eq!(pending.state, TaskState::Running);
        assert!(pending.stop_requested);
        assert_eq!(pending.cancellation_sent, acknowledge);
        assert!(pending.ended_at.is_none());
        first.finish(TerminalStatus::Cancelled)?;
        let record = fixture.record(&id)?;
        assert_eq!(record.active_execution_ms, elapsed);
        assert_eq!(
            record
                .tasks
                .get(&first_id)
                .ok_or("first task absent")?
                .state,
            TaskState::Stopped
        );
    }
    Ok(())
}

#[test]
fn concurrent_clocks_reach_exact_shared_boundary_before_continuing() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path(), Arc::new(ManualClock::new(1_000)), 5_000)?;
    let id = fixture.create(2)?;
    let mut dispatches = fixture.runtime.tick(4)?;
    let first = fixture.start(dispatches.pop().ok_or("first dispatch absent")?)?;
    let second = fixture.start(dispatches.pop().ok_or("second dispatch absent")?)?;
    fixture.clock.advance(4_999)?;
    assert!(first.heartbeat()?);
    assert_eq!(fixture.record(&id)?.active_execution_ms, 9_998);
    fixture.clock.advance(1)?;
    assert!(!second.heartbeat()?);
    let exhausted = fixture.record(&id)?;
    assert_eq!(exhausted.active_execution_ms, 10_000);
    assert!(
        exhausted
            .tasks
            .values()
            .all(|task| task.state == TaskState::Running && task.stop_requested)
    );
    assert_eq!(fixture.runtime.cancellation_actions(4)?.len(), 2);
    WorkflowRecord::verify_import(
        fixture.store.as_ref(),
        fixture.store.workflow(&id)?.ok_or("snapshot absent")?,
    )?;
    first.finish(TerminalStatus::Success)?;
    second.finish(TerminalStatus::Success)?;
    let settled = fixture.record(&id)?;
    assert_eq!(settled.active_execution_ms, 10_000);
    WorkflowRecord::verify_import(
        fixture.store.as_ref(),
        fixture.store.workflow(&id)?.ok_or("snapshot absent")?,
    )?;
    assert!(
        settled
            .tasks
            .values()
            .all(|task| task.state == TaskState::Completed)
    );
    assert!(fixture.runtime.tick(4)?.is_empty());
    Ok(())
}

#[test]
fn due_clocks_honor_an_earlier_shared_deadline_while_paused() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path(), Arc::new(ManualClock::new(1_000)), 5_000)?;
    let id = fixture.create(2)?;
    let runtime = &fixture.runtime;
    for bound in [0, 201] {
        assert!(runtime.tick_due(bound).is_err());
        assert!(runtime.process_deadlines(bound).is_err());
    }
    let mut starts = runtime.tick_due(2)?;
    let deadline = || {
        fixture
            .store
            .next_workflow_wake(WorkflowWakeReason::Deadline)
    };
    assert_eq!(deadline()?, None, "preparation has no execution clock");
    let first = fixture.start(starts.pop().ok_or("missing first start")?)?;
    let second = fixture.start(starts.pop().ok_or("missing second start")?)?;
    assert_eq!(deadline()?.ok_or("deadline absent")?.get(), 6_000);
    let record = fixture.record(&id)?;
    let mut limits = record.limits;
    limits.active_execution_ms = 6_999;
    fixture.control.edit(
        &context()?,
        "pause-and-tighten",
        &id,
        TaskBatch {
            expected_generation: record.generation,
            changes: vec![
                TaskChange::Wait {
                    question: "Keep future work paused".into(),
                },
                TaskChange::SetLimits { limits },
            ],
        },
    )?;
    let paused = fixture.record(&id)?;
    assert!(paused.pause.is_some());
    assert_eq!(deadline()?.ok_or("shared deadline absent")?.get(), 4_500);
    fixture.clock.advance(3_499)?;
    runtime.process_deadlines(1)?;
    assert!(runtime.tick_due(2)?.is_empty());
    assert_eq!(fixture.record(&id)?, paused);
    fixture.clock.advance(1)?;
    runtime.process_deadlines(1)?;
    let stopped = fixture.record(&id)?;
    assert_eq!(stopped.pause, paused.pause);
    assert_eq!(stopped.active_execution_ms, 7_000);
    assert!(
        stopped
            .tasks
            .values()
            .all(|task| task.stop_requested && task.state == TaskState::Running)
    );
    assert_eq!(deadline()?, None);
    assert_eq!(runtime.cancellation_actions(2)?.len(), 2);
    runtime.process_deadlines(1)?;
    assert_eq!(fixture.record(&id)?, stopped);
    first.finish(TerminalStatus::Cancelled)?;
    second.finish(TerminalStatus::Cancelled)?;
    Ok(())
}

#[test]
fn a_deferral_charging_the_last_millisecond_preserves_the_stop() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path(), Arc::new(ManualClock::new(1_000)), 10_000)?;
    let id = fixture.create(2)?;
    let mut starts = fixture.runtime.tick_due(2)?;
    let first = fixture.start(starts.pop().ok_or("missing first start")?)?;
    let second = starts.pop().ok_or("missing second start")?;
    fixture.control.edit(
        &context()?,
        "pause",
        &id,
        TaskBatch {
            expected_generation: fixture.record(&id)?.generation,
            changes: vec![TaskChange::Wait {
                question: "Keep future work paused".into(),
            }],
        },
    )?;
    fixture.clock.advance(10_000)?;
    fixture.runtime.execute(second)?;
    let held = fixture.record(&id)?;
    assert_eq!(held.active_execution_ms, 10_000);
    assert!(held.pause.is_some() && held.wait_question.is_some());
    assert!(held.tasks.values().all(|task| task.stop_requested));
    assert_eq!(fixture.executor.entries.load(Ordering::SeqCst), 1);
    assert_eq!(
        fixture
            .store
            .next_workflow_wake(WorkflowWakeReason::Deadline)?,
        None
    );
    let stops = fixture.runtime.cancellation_actions(2)?;
    assert_eq!(stops.len(), 2);
    for stop in stops {
        let milkdrift_runtime::EffectAction::Cancel(request) = stop else {
            return Err("wrong cancellation action".into());
        };
        fixture.runtime.execute_cancellation(&request)?;
    }
    first.finish(TerminalStatus::Cancelled)?;
    assert_eq!(fixture.store.active_workflow_starts()?, 0);
    Ok(())
}

#[test]
fn individual_deadline_keeps_charging_an_unsettled_attempt() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path(), Arc::new(ManualClock::new(1_000)), 2_000)?;
    let id = fixture.create(1)?;
    let active = fixture.start(
        fixture
            .runtime
            .tick_due(1)?
            .pop()
            .ok_or("missing dispatch")?,
    )?;
    let deadline = || {
        fixture
            .store
            .next_workflow_wake(WorkflowWakeReason::Deadline)
    };
    assert_eq!(deadline()?.ok_or("missing deadline")?.get(), 3_000);
    fixture.clock.advance(2_000)?;
    fixture.runtime.process_deadlines(1)?;
    assert!(
        fixture
            .record(&id)?
            .tasks
            .values()
            .all(|task| task.stop_requested)
    );
    assert_eq!(deadline()?.ok_or("missing shared deadline")?.get(), 11_000);
    active.lose_outcome()?;
    fixture.clock.advance(8_000)?;
    fixture.runtime.process_deadlines(1)?;
    let exhausted = fixture.record(&id)?;
    assert_eq!(exhausted.active_execution_ms, 10_000);
    assert!(exhausted.wait_question.is_some());
    assert!(
        exhausted
            .tasks
            .values()
            .all(|task| task.state == TaskState::Uncertain)
    );
    assert_eq!(deadline()?, None);
    assert_eq!(fixture.store.active_workflow_starts()?, 1);
    Ok(())
}

#[test]
fn acknowledged_cancel_and_restart_do_not_refund_unknown_execution() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let fixture = Fixture::open(root.path(), clock.clone(), 10_000)?;
    let id = fixture.create(1)?;
    let active = fixture.start(fixture.runtime.tick(4)?.pop().ok_or("dispatch absent")?)?;
    clock.advance(2_000)?;
    let record = fixture.record(&id)?;
    let task = record.tasks.keys().next().ok_or("task absent")?.clone();
    fixture.control.edit(
        &context()?,
        "stop",
        &id,
        TaskBatch {
            expected_generation: record.generation,
            changes: vec![TaskChange::Stop { task: task.clone() }],
        },
    )?;
    let cancellation = fixture
        .runtime
        .cancellation_actions(4)?
        .pop()
        .ok_or("cancel absent")?;
    let milkdrift_runtime::EffectAction::Cancel(cancellation) = cancellation else {
        return Err("wrong cancellation action".into());
    };
    fixture.runtime.execute_cancellation(&cancellation)?;
    let cancelled = fixture.record(&id)?;
    assert!(
        cancelled
            .tasks
            .get(&task)
            .is_some_and(|task| task.state == TaskState::Running
                && task.cancellation_sent
                && task.ended_at.is_none())
    );
    active.lose_outcome()?;
    assert_eq!(fixture.record(&id)?.active_execution_ms, 2_000);
    let frozen = fixture
        .record(&id)?
        .tasks
        .get(&task)
        .ok_or("task absent")?
        .frozen
        .clone();
    drop(fixture);
    clock.advance(3_000)?;
    let restarted = Fixture::open(root.path(), clock.clone(), 1_000)?;
    restarted.runtime.recover()?;
    assert!(restarted.runtime.tick(1)?.is_empty());
    let recovered = restarted.record(&id)?;
    assert_eq!(recovered.active_execution_ms, 5_000);
    assert_eq!(
        recovered
            .tasks
            .get(&task)
            .ok_or("task absent")?
            .frozen
            .as_ref()
            .map(|start| &start.dispatch),
        frozen.as_ref().map(|start| &start.dispatch)
    );
    restarted.add(&id, "after-restart")?;
    restarted.runtime.execute(
        restarted
            .runtime
            .tick(4)?
            .pop()
            .ok_or("new dispatch absent")?,
    )?;
    assert_eq!(restarted.executor.entries.load(Ordering::SeqCst), 0);
    assert_eq!(restarted.record(&id)?.active_execution_ms, 5_000);
    clock.advance(5_000)?;
    assert!(restarted.runtime.tick(4)?.is_empty());
    let exhausted = restarted.record(&id)?;
    assert_eq!(exhausted.active_execution_ms, 10_000);
    assert!(
        exhausted
            .tasks
            .get(&task)
            .is_some_and(|task| task.state == TaskState::Uncertain && task.ended_at.is_none())
    );
    Ok(())
}

#[test]
fn missing_enforceable_duration_refuses_entry_and_old_document_version_refuses_mutation()
-> TestResult {
    for count in [1, 2] {
        refuse_unknown_document(count)?;
    }
    Ok(())
}

fn refuse_unknown_document(count: usize) -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path(), Arc::new(ManualClock::new(1_000)), u64::MAX)?;
    let id = fixture.create(count)?;
    fixture
        .runtime
        .execute(fixture.runtime.tick(4)?.pop().ok_or("dispatch absent")?)?;
    assert_eq!(fixture.executor.entries.load(Ordering::SeqCst), 0);
    let mut snapshot = fixture.store.workflow(&id)?.ok_or("snapshot absent")?;
    let prior = snapshot.generation;
    snapshot.generation = prior.checked_add(1).ok_or("generation overflow")?;
    let document = snapshot
        .document
        .as_object_mut()
        .ok_or("workflow document is not an object")?;
    document.insert("generation".into(), serde_json::json!(snapshot.generation));
    document.insert("schema_version".into(), serde_json::json!(1));
    assert!(
        fixture
            .store
            .commit_workflow(milkdrift_persistence::WorkflowCommit {
                method_activation: None,
                project_guard: None,
                project_id: None,
                lineage_changes: Default::default(),
                input_bindings: Vec::new(),
                task_rows: Default::default(),
                expected_generation: Some(prior),
                snapshot: snapshot.clone(),
                command: None,
            })
            .is_err()
    );
    let saved = fixture
        .store
        .workflow(&id)?
        .ok_or("missing saved document")?;
    let mut broken = saved.document.clone();
    broken
        .as_object_mut()
        .ok_or("missing document")?
        .insert("schema_version".into(), 1.into());
    let faults = Arc::new(super::tasks::read_faults::ReadFaults::new(
        fixture.store.clone(),
    ));
    let runtime = TaskRuntime::new(
        faults.clone(),
        fixture.executor.clone(),
        Arc::new(PermitAuthority),
        fixture.clock.clone(),
        Arc::new(SequentialIdGenerator::new("fault-version", 1)?),
    );
    faults.next_document(broken.clone())?;
    assert!(matches!(
        runtime.workflow(&id),
        Err(RuntimeError::InvalidHistory(_))
    ));
    // A parked workflow receives no automatic selection. When a second
    // start still occupies a slot, even an explicit check must refuse.
    assert!(fixture.runtime.tick_due(4)?.is_empty());
    if count == 2 {
        faults.next_document(broken)?;
        assert!(matches!(
            runtime.tick(4),
            Err(RuntimeError::InvalidHistory(_))
        ));
    }
    assert_eq!(
        fixture.store.workflow(&id)?.ok_or("snapshot absent")?,
        saved
    );
    Ok(())
}
