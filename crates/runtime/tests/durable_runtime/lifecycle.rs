//! Pauses, temporary contention and recovery use the maintained store and execution boundary.
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use milkdrift_authority::{AuthorityBudget, AuthorityEvaluator};
use milkdrift_blueprint::{
    TaskBatch, TaskChange, TaskId, TaskInputValue, WorkflowCreate, WorkflowId,
};
use milkdrift_capability::{CapabilityDescriptorDocument, CapabilityRequirement};
use milkdrift_control::TaskControlService;
use milkdrift_persistence::{WorkflowStorageLimits, WorkflowStore, WorkflowWakeReason};
use milkdrift_redb_store::{RedbStore, RedbStoreConfig};
use milkdrift_runtime::{
    DeterministicExecutor, EffectAction, ExecutionDispatch, ExecutorError, ManualClock,
    PreparedExecution, ResolvedCapability, SequentialIdGenerator, TaskExecutor, TaskRuntime,
    TaskState, WorkflowRecord,
};

use super::{
    InvocationAllowance, RevocableAuthority, TaskStoreClock, TestResult, context, request,
    task_reads::capacity,
};

#[path = "lifecycle/saturation.rs"]
mod saturation;

type PreparationHook = Box<dyn FnOnce() -> TestResult + Send>;

struct LifecycleExecutor {
    inner: DeterministicExecutor,
    unavailable: Mutex<Option<String>>,
    busy: Mutex<Option<String>>,
    preparation_hook: Mutex<Option<PreparationHook>>,
    prepared: AtomicUsize,
    deferrals: AtomicUsize,
    settlements: AtomicUsize,
    fail_cleanup: AtomicBool,
}

struct PreparedClaim<'a>(&'a AtomicUsize);

impl Drop for PreparedClaim<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl TaskExecutor for LifecycleExecutor {
    fn resolve(
        &self,
        requirement: &CapabilityRequirement,
        now: u64,
    ) -> Result<ResolvedCapability, ExecutorError> {
        let unavailable = self
            .unavailable
            .lock()
            .map_err(|_| ExecutorError::Boundary("resolution fixture lock".into()))?
            .take();
        if let Some(reason) = unavailable {
            return Err(ExecutorError::CapacityUnavailable(reason));
        }
        self.inner.resolve(requirement, now)
    }

    fn prepare_exact_entry<'a>(
        &'a self,
        dispatch: &ExecutionDispatch,
    ) -> Result<PreparedExecution<'a>, ExecutorError> {
        if self
            .busy
            .lock()
            .map_err(|_| ExecutorError::Boundary("busy fixture lock".into()))?
            .as_deref()
            == Some(dispatch.node().as_str())
        {
            return Err(ExecutorError::NativePathBusy);
        }
        let prepared = self.inner.prepare_exact_entry(dispatch)?;
        self.prepared.fetch_add(1, Ordering::SeqCst);
        let claim = PreparedClaim(&self.prepared);
        let handle = PreparedExecution::new(
            dispatch,
            prepared.admission_envelope().clone(),
            move |dispatch, reporter| {
                let result = prepared.enter(dispatch, reporter);
                drop(claim);
                result
            },
        );
        let hook = self
            .preparation_hook
            .lock()
            .map_err(|_| ExecutorError::Boundary("preparation fixture lock".into()))?
            .take();
        if let Some(hook) = hook {
            hook().map_err(|error| ExecutorError::BoundaryBeforeEntry(error.to_string()))?;
        }
        Ok(handle)
    }

    fn defer_before_entry(&self, _dispatch: &ExecutionDispatch) -> Result<(), ExecutorError> {
        assert_eq!(self.prepared.load(Ordering::SeqCst), 0);
        self.deferrals.fetch_add(1, Ordering::SeqCst);
        if self.fail_cleanup.load(Ordering::SeqCst) {
            return Err(ExecutorError::Boundary(
                "cleanup outcome unavailable".into(),
            ));
        }
        Ok(())
    }

    fn settle(&self, _dispatch: &ExecutionDispatch) -> Result<(), ExecutorError> {
        assert_eq!(self.prepared.load(Ordering::SeqCst), 0);
        self.settlements.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn cancel(
        &self,
        request: &milkdrift_capability::CancellationRequest,
    ) -> Result<milkdrift_capability::CancellationAcknowledgement, ExecutorError> {
        self.inner.cancel(request)
    }
}

struct Fixture {
    runtime: Arc<TaskRuntime>,
    executor: Arc<LifecycleExecutor>,
    control: Arc<TaskControlService>,
    store: Arc<RedbStore>,
}

impl Fixture {
    fn open(
        root: &std::path::Path,
        authority: Arc<dyn AuthorityEvaluator>,
        clock: Arc<ManualClock>,
    ) -> TestResult<Self> {
        Self::open_with_storage_limits(root, authority, clock, WorkflowStorageLimits::default())
    }

    fn open_with_storage_limits(
        root: &std::path::Path,
        authority: Arc<dyn AuthorityEvaluator>,
        clock: Arc<ManualClock>,
        limits: WorkflowStorageLimits,
    ) -> TestResult<Self> {
        Self::open_with_slots(root, authority, clock, limits, 1)
    }

    fn open_with_slots(
        root: &std::path::Path,
        authority: Arc<dyn AuthorityEvaluator>,
        clock: Arc<ManualClock>,
        limits: WorkflowStorageLimits,
        slots: u32,
    ) -> TestResult<Self> {
        let mut descriptor: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../capability/tests/fixtures/descriptor-v1.json"
        ))?;
        descriptor
            .get_mut("descriptor")
            .and_then(serde_json::Value::as_object_mut)
            .ok_or("descriptor absent")?
            .insert("category".into(), serde_json::json!({"type":"process"}));
        let descriptor =
            CapabilityDescriptorDocument::from_json(&serde_json::to_vec(&descriptor)?)?;
        let executor = Arc::new(LifecycleExecutor {
            inner: DeterministicExecutor::new(descriptor.body().clone()),
            unavailable: Mutex::new(None),
            busy: Mutex::new(None),
            preparation_hook: Mutex::new(None),
            prepared: AtomicUsize::new(0),
            deferrals: AtomicUsize::new(0),
            settlements: AtomicUsize::new(0),
            fail_cleanup: AtomicBool::new(false),
        });
        let store = Arc::new(RedbStore::open_with_config(
            RedbStoreConfig::new(root)
                .with_clock(Arc::new(TaskStoreClock(clock.clone())))
                .with_workflow_limits(limits),
        )?);
        let runtime = Arc::new(
            TaskRuntime::new(
                store.clone(),
                executor.clone(),
                authority.clone(),
                clock.clone(),
                Arc::new(SequentialIdGenerator::new("lifecycle", 1)?),
            )
            .with_maximum_active_tasks(slots)?,
        );
        let control = Arc::new(TaskControlService::new(
            runtime.clone(),
            authority,
            clock,
            store.clone(),
        ));
        Ok(Self {
            runtime,
            executor,
            control,
            store,
        })
    }

    fn record(&self, workflow: &WorkflowId) -> TestResult<WorkflowRecord> {
        self.runtime
            .workflow(workflow)?
            .ok_or_else(|| "workflow absent".into())
    }

    fn resume(&self, workflow: &WorkflowId) -> TestResult<TaskChange> {
        Ok(TaskChange::Resume {
            pause_generation: self
                .record(workflow)?
                .pause
                .ok_or("pause absent")?
                .generation,
        })
    }

    fn edit(&self, workflow: &WorkflowId, key: &str, change: TaskChange) -> TestResult {
        self.control.edit(
            &context()?,
            key,
            workflow,
            TaskBatch {
                expected_generation: self.record(workflow)?.generation,
                changes: vec![change],
            },
        )?;
        Ok(())
    }
}

fn ready() -> TestResult<WorkflowCreate> {
    let mut create = request()?;
    create.inputs.insert(
        "manifest".into(),
        TaskInputValue::Text {
            text: "captured".into(),
        },
    );
    create.limits.concurrent_tasks = 1;
    Ok(create)
}

#[test]
fn supplying_input_preserves_human_wait_and_old_continue_cannot_release_a_later_wait() -> TestResult
{
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1000)),
    )?;
    let workflow = fixture
        .control
        .create(&context()?, "create", request()?)?
        .workflow;
    fixture.edit(
        &workflow,
        "pause",
        TaskChange::Wait {
            question: "Choose the review scope".into(),
        },
    )?;
    let original = fixture.resume(&workflow)?;
    fixture.edit(
        &workflow,
        "input",
        TaskChange::BindInput {
            name: "manifest".into(),
            value: TaskInputValue::Text {
                text: "now supplied".into(),
            },
        },
    )?;
    assert_eq!(
        fixture
            .record(&workflow)?
            .pause
            .as_ref()
            .map(|p| p.question.as_str()),
        Some("Choose the review scope")
    );
    assert!(fixture.runtime.tick(1)?.is_empty());
    assert_eq!(fixture.resume(&workflow)?, original);
    assert!(
        fixture
            .edit(&workflow, "continue-without-name", TaskChange::Continue)
            .is_err()
    );
    let resume = TaskBatch {
        expected_generation: fixture.record(&workflow)?.generation,
        changes: vec![fixture.resume(&workflow)?],
    };
    let receipt = fixture
        .control
        .edit(&context()?, "continue", &workflow, resume.clone())?;
    fixture.edit(
        &workflow,
        "pause-again",
        TaskChange::Wait {
            question: "A different decision".into(),
        },
    )?;
    assert_eq!(
        fixture
            .control
            .edit(&context()?, "continue", &workflow, resume.clone())?,
        receipt
    );
    assert!(
        fixture
            .control
            .edit(&context()?, "stale-new-continue", &workflow, resume)
            .is_err()
    );
    assert_eq!(
        fixture
            .record(&workflow)?
            .pause
            .as_ref()
            .map(|p| p.question.as_str()),
        Some("A different decision")
    );
    assert!(fixture.runtime.tick(1)?.is_empty());
    assert!(
        fixture
            .edit(&workflow, "stale-id-current-generation", original)
            .is_err()
    );
    fixture.edit(&workflow, "continue-current", fixture.resume(&workflow)?)?;
    fixture
        .runtime
        .execute(fixture.runtime.tick(1)?.pop().ok_or("ready start absent")?)?;
    assert_eq!(fixture.executor.inner.entry_count(), 1);
    Ok(())
}

#[test]
fn pause_before_preparation_and_restart_keep_the_exact_start_without_charging_entry() -> TestResult
{
    for execute_before_restart in [false, true] {
        let root = tempfile::tempdir()?;
        let clock = Arc::new(ManualClock::new(1000));
        let authority = Arc::new(InvocationAllowance(Some(8)));
        let (workflow, frozen) = {
            let fixture = Fixture::open(root.path(), authority.clone(), clock.clone())?;
            let workflow = fixture
                .control
                .create(&context()?, "create", ready()?)?
                .workflow;
            let dispatch = fixture.runtime.tick(1)?.pop().ok_or("start absent")?;
            let frozen = fixture
                .record(&workflow)?
                .tasks
                .values()
                .next()
                .and_then(|task| task.frozen.clone())
                .ok_or("frozen start absent")?;
            fixture.edit(
                &workflow,
                "pause",
                TaskChange::Wait {
                    question: "Review before entering".into(),
                },
            )?;
            if execute_before_restart {
                fixture.runtime.execute(dispatch)?;
                assert_eq!(fixture.executor.deferrals.load(Ordering::SeqCst), 1);
            }
            assert_eq!(fixture.executor.inner.entry_count(), 0);
            (workflow, frozen)
        };
        // Waiting longer than the dispatch's original wall-clock lease must not spend active
        // execution time or require changing the already accepted dispatch.
        clock.advance(frozen.dispatch.lease_expires_at().get())?;
        let fixture = Fixture::open(root.path(), authority, clock)?;
        fixture.runtime.recover()?;
        let record = fixture.record(&workflow)?;
        let task = record.tasks.values().next().ok_or("task absent")?;
        assert_eq!(task.state, TaskState::Queued);
        assert_eq!(task.frozen.as_ref(), Some(&frozen));
        assert_eq!(record.active_execution_ms, 0);
        assert_eq!(record.committed_allowance, AuthorityBudget::default());
        assert!(fixture.runtime.tick(1)?.is_empty());
        fixture.edit(&workflow, "resume", fixture.resume(&workflow)?)?;
        let dispatch = fixture
            .runtime
            .tick(1)?
            .pop()
            .ok_or("resumed start absent")?;
        assert_eq!(dispatch, frozen.dispatch);
        fixture.runtime.execute(dispatch)?;
        assert_eq!(
            fixture.executor.inner.entry_count(),
            1,
            "resumed record: {:?}",
            fixture.record(&workflow)?
        );
        assert_eq!(
            fixture.record(&workflow)?.committed_allowance.invocations,
            Some(1)
        );
    }
    Ok(())
}

#[test]
fn pause_and_stop_during_preparation_drop_the_handle_before_releasing_claims() -> TestResult {
    for stop in [false, true] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(
            root.path(),
            Arc::new(InvocationAllowance(Some(8))),
            Arc::new(ManualClock::new(1000)),
        )?;
        let workflow = fixture
            .control
            .create(&context()?, "create", ready()?)?
            .workflow;
        let dispatch = fixture.runtime.tick(1)?.pop().ok_or("start absent")?;
        let task = TaskId::new(dispatch.node().as_str())?;
        let runtime = fixture.runtime.clone();
        let control = fixture.control.clone();
        let executor = fixture.executor.clone();
        let id = workflow.clone();
        *fixture
            .executor
            .preparation_hook
            .lock()
            .map_err(|_| "hook lock")? = Some(Box::new(move || {
            let record = runtime.workflow(&id)?.ok_or("workflow absent")?;
            control.edit(
                &context()?,
                "during-prepare",
                &id,
                TaskBatch {
                    expected_generation: record.generation,
                    changes: vec![if stop {
                        TaskChange::Stop { task }
                    } else {
                        TaskChange::Wait {
                            question: "Hold prepared work".into(),
                        }
                    }],
                },
            )?;
            for action in runtime.cancellation_actions(1)? {
                if let EffectAction::Cancel(dispatch) = action {
                    runtime.execute_cancellation(&dispatch)?;
                }
            }
            assert_eq!(executor.prepared.load(Ordering::SeqCst), 1);
            assert_eq!(executor.settlements.load(Ordering::SeqCst), 0);
            assert_eq!(executor.deferrals.load(Ordering::SeqCst), 0);
            Ok(())
        }));
        fixture.runtime.execute(dispatch.clone())?;
        let record = fixture.record(&workflow)?;
        let retained = record.tasks.values().next().ok_or("task absent")?;
        assert_eq!(
            retained.state,
            if stop {
                TaskState::Stopped
            } else {
                TaskState::Queued
            }
        );
        assert_eq!(
            retained.frozen.as_ref().map(|start| &start.dispatch),
            Some(&dispatch)
        );
        assert_eq!(fixture.executor.inner.entry_count(), 0);
        assert_eq!(fixture.executor.prepared.load(Ordering::SeqCst), 0);
        assert_eq!(record.committed_allowance, AuthorityBudget::default());
        if !stop {
            fixture.edit(&workflow, "resume", fixture.resume(&workflow)?)?;
            let retry = fixture
                .runtime
                .tick(1)?
                .pop()
                .ok_or("resumed start absent")?;
            assert_eq!(retry, dispatch);
            fixture.runtime.execute(retry)?;
            assert_eq!(fixture.executor.inner.entry_count(), 1);
        }
    }
    Ok(())
}

#[test]
fn repeated_busy_start_yields_same_workflow_and_global_slots_without_growing_history() -> TestResult
{
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1000)),
    )?;
    let mut create = ready()?;
    let mut other = create.tasks.first().ok_or("task absent")?.clone();
    other.alias = TaskId::new("other")?;
    create.tasks.push(other);
    let workflow = fixture
        .control
        .create(&context()?, "create", create)?
        .workflow;
    let dispatch = fixture.runtime.tick(1)?.pop().ok_or("first start absent")?;
    *fixture.executor.busy.lock().map_err(|_| "busy lock")? =
        Some(dispatch.node().as_str().to_owned());
    fixture.runtime.execute(dispatch.clone())?;
    let frozen = fixture
        .record(&workflow)?
        .tasks
        .get(&TaskId::new(dispatch.node().as_str())?)
        .and_then(|task| task.frozen.clone())
        .ok_or("busy start absent")?;
    let decision = fixture.record(&workflow)?.decision_generation;
    let next = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("unrelated task starved")?;
    assert_ne!(next.node(), dispatch.node());
    assert!(
        fixture.runtime.tick(1)?.is_empty(),
        "busy start must respect global capacity"
    );
    fixture.runtime.execute(next)?;
    assert_eq!(fixture.executor.inner.entry_count(), 1);
    let global = fixture
        .control
        .create(&context()?, "other-workflow", ready()?)?
        .workflow;
    for _ in 0..4 {
        if let Some(next) = fixture.runtime.tick(1)?.pop() {
            fixture.runtime.execute(next)?;
        }
    }
    assert!(
        fixture
            .record(&global)?
            .tasks
            .values()
            .all(|task| task.state == TaskState::Completed)
    );
    let before = fixture.record(&workflow)?;
    let usage = fixture.store.workflow_storage_usage()?;
    for _ in 0..64 {
        let batch = fixture.runtime.tick(1)?;
        assert!(batch.len() <= 1);
        for retry in batch {
            assert_eq!(retry, dispatch);
            fixture.runtime.execute(retry)?;
        }
    }
    let after = fixture.record(&workflow)?;
    let retained = after
        .tasks
        .get(&TaskId::new(dispatch.node().as_str())?)
        .ok_or("busy task absent")?;
    assert_eq!(retained.state, TaskState::Queued);
    assert_eq!(retained.reason.as_deref(), Some("Project is in use"));
    assert_eq!(retained.frozen.as_ref(), Some(&frozen));
    assert_eq!(after.decision_generation, before.decision_generation);
    assert!(
        after.decision_generation > decision,
        "the other task's initial start is a decision"
    );
    assert_eq!(after.committed_allowance, before.committed_allowance);
    assert_eq!(after.active_execution_ms, before.active_execution_ms);
    assert_eq!(after.tasks.len(), before.tasks.len());
    assert_eq!(after.admitted_tasks, before.admitted_tasks);
    let after_usage = fixture.store.workflow_storage_usage()?;
    assert_eq!(after_usage.receipt_entries, usage.receipt_entries);
    assert_eq!(after_usage.receipt_bytes, usage.receipt_bytes);
    assert!(
        after_usage.history_bytes <= usage.history_bytes + 16,
        "only bounded generation digits may grow"
    );
    // The snapshot read before these retries still authorizes a pause: only progress changed.
    fixture.control.edit(
        &context()?,
        "pause-after-retries",
        &workflow,
        TaskBatch {
            expected_generation: before.generation,
            changes: vec![TaskChange::Wait {
                question: "Pause the busy task".into(),
            }],
        },
    )?;
    for _ in 0..2 {
        assert!(fixture.runtime.tick(1)?.is_empty());
    }
    let paused = fixture.record(&workflow)?;
    assert!(
        fixture
            .control
            .edit(
                &context()?,
                "stale-control",
                &workflow,
                TaskBatch {
                    expected_generation: before.generation,
                    changes: vec![fixture.resume(&workflow)?],
                }
            )
            .is_err()
    );
    assert!(
        fixture
            .control
            .edit(
                &context()?,
                "future-control",
                &workflow,
                TaskBatch {
                    expected_generation: paused.generation + 1,
                    changes: vec![fixture.resume(&workflow)?],
                }
            )
            .is_err()
    );
    fixture.edit(&workflow, "resume-busy", fixture.resume(&workflow)?)?;
    *fixture.executor.busy.lock().map_err(|_| "busy lock")? = None;
    for _ in 0..2 {
        if let Some(retry) = fixture.runtime.tick(1)?.pop() {
            assert_eq!(retry, dispatch);
            fixture.runtime.execute(retry)?;
        }
    }
    assert_eq!(fixture.executor.inner.entry_count(), 3);
    Ok(())
}

#[test]
fn a_busy_start_sleeps_until_retry_and_requests_help_at_its_original_expiry() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let authority = Arc::new(InvocationAllowance(Some(8)));
    let (workflow, dispatch) = {
        let fixture = Fixture::open(root.path(), authority.clone(), clock.clone())?;
        let workflow = fixture
            .control
            .create(&context()?, "initial", ready()?)?
            .workflow;
        let dispatch = fixture
            .runtime
            .tick_due(1)?
            .pop()
            .ok_or("dispatch absent")?;
        *fixture.executor.busy.lock().map_err(|_| "busy lock")? =
            Some(dispatch.node().as_str().to_owned());
        fixture.runtime.execute(dispatch.clone())?;
        let queued = fixture.record(&workflow)?;
        assert_eq!(queued.active_execution_ms, 0);
        assert_eq!(capacity(&fixture.runtime, &workflow)?.busy, 1);
        assert_eq!(fixture.store.active_workflow_starts()?, 0);
        assert_eq!(
            fixture
                .store
                .next_workflow_wake(WorkflowWakeReason::Schedule)?
                .ok_or("retry absent")?
                .get(),
            2_000
        );
        clock.advance(999)?;
        assert!(fixture.runtime.tick_due(1)?.is_empty());
        assert_eq!(fixture.record(&workflow)?, queued);
        clock.advance(1)?;
        let retry = fixture.runtime.tick_due(1)?.pop().ok_or("retry absent")?;
        assert_eq!(retry, dispatch);
        fixture.runtime.execute(retry)?;
        assert_eq!(fixture.executor.deferrals.load(Ordering::SeqCst), 2);
        (workflow, dispatch)
    };
    let fixture = Fixture::open(root.path(), authority, clock.clone())?;
    fixture.runtime.recover()?;
    assert!(fixture.runtime.tick_due(1)?.is_empty());
    clock.advance(299_000)?;
    assert!(fixture.runtime.tick_due(1)?.is_empty());
    let held = fixture.record(&workflow)?;
    assert_eq!(capacity(&fixture.runtime, &workflow)?.busy, 0);
    assert!(
        held.wait_question
            .as_deref()
            .is_some_and(|question| question.contains("five minutes"))
    );
    assert_eq!(held.active_execution_ms, 0);
    assert_eq!(held.committed_allowance, AuthorityBudget::default());
    assert_eq!(
        fixture
            .store
            .next_workflow_wake(WorkflowWakeReason::Schedule)?,
        None
    );
    assert!(fixture.runtime.tick(1)?.is_empty());
    assert_eq!(fixture.record(&workflow)?, held);
    fixture.edit(&workflow, "continue", TaskChange::Continue)?;
    let retry = fixture
        .runtime
        .tick_due(1)?
        .pop()
        .ok_or("retry after continue absent")?;
    assert_eq!(retry, dispatch);
    fixture.runtime.execute(retry)?;
    assert_eq!(fixture.executor.inner.entry_count(), 1);
    Ok(())
}

#[test]
fn a_retry_expiring_during_preparation_cannot_cross_final_entry() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let fixture = Fixture::open(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        clock.clone(),
    )?;
    let id = fixture
        .control
        .create(&context()?, "initial", ready()?)?
        .workflow;
    let dispatch = fixture
        .runtime
        .tick_due(1)?
        .pop()
        .ok_or("dispatch absent")?;
    *fixture.executor.busy.lock().map_err(|_| "busy lock")? =
        Some(dispatch.node().as_str().to_owned());
    fixture.runtime.execute(dispatch.clone())?;
    clock.advance(1_000)?;
    let retry = fixture.runtime.tick_due(1)?.pop().ok_or("retry absent")?;
    assert_eq!(retry, dispatch);
    *fixture.executor.busy.lock().map_err(|_| "busy lock")? = None;
    *fixture
        .executor
        .preparation_hook
        .lock()
        .map_err(|_| "hook lock")? = Some(Box::new(move || {
        clock.advance(299_000)?;
        Ok(())
    }));
    fixture.runtime.execute(retry)?;
    assert_eq!(fixture.executor.prepared.load(Ordering::SeqCst), 0);
    assert_eq!(fixture.executor.deferrals.load(Ordering::SeqCst), 2);
    assert_eq!(fixture.executor.inner.entry_count(), 0);
    let held = fixture.record(&id)?;
    assert!(held.wait_question.is_some());
    assert_eq!(held.active_execution_ms, 0);
    assert_eq!(fixture.store.active_workflow_starts()?, 0);
    assert!(fixture.runtime.tick_due(1)?.is_empty());
    fixture.edit(&id, "continue", TaskChange::Continue)?;
    let resumed = fixture
        .runtime
        .tick_due(1)?
        .pop()
        .ok_or("no resumed start")?;
    assert_eq!(resumed, dispatch);
    fixture.runtime.execute(resumed)?;
    assert_eq!(fixture.executor.inner.entry_count(), 1);
    Ok(())
}

#[test]
fn releasing_a_neighbor_allows_one_early_try_at_a_busy_start() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1_000)),
    )?;
    fixture.control.create(&context()?, "busy", ready()?)?;
    let dispatch = fixture
        .runtime
        .tick_due(1)?
        .pop()
        .ok_or("dispatch absent")?;
    *fixture.executor.busy.lock().map_err(|_| "busy lock")? =
        Some(dispatch.node().as_str().to_owned());
    fixture.runtime.execute(dispatch.clone())?;
    assert!(fixture.runtime.tick_due(1)?.is_empty());
    fixture.control.create(&context()?, "neighbor", ready()?)?;
    let other = fixture
        .runtime
        .tick_due(1)?
        .pop()
        .ok_or("neighbor absent")?;
    assert_ne!(other.run(), dispatch.run());
    fixture.runtime.execute(other)?;
    assert!(fixture.runtime.has_released_resources());
    let retry = fixture.runtime.tick_due(1)?.pop().ok_or("no early retry")?;
    assert_eq!(retry, dispatch);
    fixture.runtime.execute(retry)?;
    assert!(!fixture.runtime.has_released_resources());
    assert!(fixture.runtime.tick_due(1)?.is_empty());
    assert_eq!(fixture.executor.inner.entry_count(), 1);
    Ok(())
}

#[test]
fn a_release_during_a_partial_selection_still_wakes_the_busy_neighbor() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open_with_slots(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1_000)),
        WorkflowStorageLimits::default(),
        2,
    )?;
    let actor = context()?;
    let runtime = &fixture.runtime;
    fixture.control.create(&actor, "busy", ready()?)?;
    let busy = runtime.tick_due(1)?.pop().ok_or("missing busy start")?;
    *fixture.executor.busy.lock().map_err(|_| "busy lock")? = Some(busy.node().as_str().to_owned());
    runtime.execute(busy.clone())?;
    fixture.control.create(&actor, "neighbor", ready()?)?;
    let neighbor = runtime.tick_due(1)?.pop().ok_or("missing neighbor")?;
    let wide = fixture
        .control
        .create(&actor, "wide", wide_inputs()?)?
        .workflow;
    assert!(runtime.tick_due(1)?.is_empty());
    assert!(!runtime.has_released_resources());
    runtime.execute(neighbor)?;
    let resumed = runtime
        .tick_due(1)?
        .pop()
        .ok_or("selection did not resume")?;
    assert_eq!(resumed.run().as_str(), wide.as_str());
    // Completing a normally due selection cannot spend an intervening
    // release. The other free slot can retry without advancing time.
    assert!(runtime.has_released_resources());
    let early = runtime.tick_due(1)?.pop().ok_or("missing early retry")?;
    assert_eq!(early, busy);
    runtime.execute(early)?;
    assert!(!runtime.has_released_resources());
    assert!(runtime.tick_due(1)?.is_empty());
    *fixture.executor.busy.lock().map_err(|_| "busy lock")? = None;
    runtime.execute(resumed)?;
    let last = runtime.tick_due(1)?.pop().ok_or("missing second release")?;
    assert_eq!(last, busy);
    runtime.execute(last)?;
    assert_eq!(fixture.executor.inner.entry_count(), 3);
    Ok(())
}

fn wide_inputs() -> TestResult<WorkflowCreate> {
    let mut create = ready()?;
    for i in 0..255 {
        create
            .inputs
            .insert(format!("unused-{i}"), TaskInputValue::Absent);
    }
    Ok(create)
}

#[test]
fn expiry_leaves_a_partial_read_at_its_original_generation_until_dispatch() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let fixture = Fixture::open(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        clock.clone(),
    )?;
    let actor = context()?;
    let runtime = &fixture.runtime;
    let mut create = wide_inputs()?;
    let mut extra = create.tasks.first().ok_or("missing first task")?.clone();
    extra.alias = TaskId::new("withdraw")?;
    create.tasks.push(extra);
    let receipt = fixture.control.create(&actor, "initial", create)?;
    let id = &receipt.workflow;
    let task = super::addition_reads::allocated(&receipt, "withdraw")?;
    let removed = fixture.control.edit(
        &actor,
        "remove",
        id,
        TaskBatch {
            expected_generation: receipt.generation,
            changes: vec![TaskChange::Remove {
                task: task.clone(),
                expected_version: 1,
            }],
        },
    )?;
    clock.advance(30 * 24 * 60 * 60 * 1_000)?;
    let due = fixture
        .store
        .next_workflow_expiry()?
        .ok_or("no due settlement")?;
    assert!(runtime.tick_due(1)?.is_empty());
    assert!(!runtime.process_expiry()?);
    assert_eq!(fixture.store.next_workflow_expiry()?, Some(due));
    assert_eq!(fixture.record(id)?.generation, removed.generation);
    let start = runtime.tick_due(1)?.pop().ok_or("lost the partial read")?;
    assert!(runtime.process_expiry()?);
    assert!(!fixture.record(id)?.tasks.contains_key(&task));
    assert!(fixture.store.next_workflow_expiry()?.is_none());
    runtime.execute(start)?;
    assert_eq!(fixture.executor.inner.entry_count(), 1);
    Ok(())
}

#[test]
fn continuing_an_early_retry_cannot_authorize_another_page_of_busy_attempts() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open_with_slots(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1_000)),
        WorkflowStorageLimits::default(),
        2,
    )?;
    let actor = context()?;
    let runtime = &fixture.runtime;
    let refuse_once = || -> TestResult {
        *fixture
            .executor
            .unavailable
            .lock()
            .map_err(|_| "capacity lock")? = Some("busy".to_owned());
        Ok(())
    };
    for key in ["left", "right"] {
        let receipt = fixture.control.create(&actor, key, wide_inputs()?)?;
        refuse_once()?;
        assert!(runtime.tick_due(1)?.is_empty());
        assert!(runtime.tick_due(1)?.is_empty());
        assert!(!runtime.has_released_resources());
        assert_eq!(capacity(runtime, &receipt.workflow)?.busy, 1);
    }
    fixture.control.create(&actor, "neighbor", ready()?)?;
    runtime.execute(runtime.tick_due(1)?.pop().ok_or("missing neighbor")?)?;
    // An early read spans the 200-row boundary. Its second turn can
    // finish that exact read, but cannot wake the other delayed task.
    refuse_once()?;
    assert!(runtime.tick_due(2)?.is_empty());
    assert!(runtime.has_released_resources());
    assert!(runtime.tick_due(2)?.is_empty());
    assert!(!runtime.has_released_resources());
    assert!(runtime.tick_due(2)?.is_empty());
    assert_eq!(fixture.executor.inner.entry_count(), 1);
    assert_eq!(
        fixture
            .store
            .next_workflow_wake(WorkflowWakeReason::Schedule)?
            .ok_or("missing delayed retry")?
            .get(),
        2_000
    );
    Ok(())
}

#[test]
fn unresolved_pre_entry_cleanup_remains_uncertain_after_stop_and_restart() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1000));
    let authority = Arc::new(InvocationAllowance(Some(8)));
    let (workflow, frozen, charged) = {
        let fixture = Fixture::open(root.path(), authority.clone(), clock.clone())?;
        let workflow = fixture
            .control
            .create(&context()?, "create", ready()?)?
            .workflow;
        let charged = fixture.store.workflow_storage_usage()?.active;
        assert_eq!((charged.rows, charged.reservations), (2, 1));
        let dispatch = fixture.runtime.tick(1)?.pop().ok_or("start absent")?;
        let task = TaskId::new(dispatch.node().as_str())?;
        *fixture.executor.busy.lock().map_err(|_| "busy lock")? =
            Some(dispatch.node().as_str().to_owned());
        fixture.executor.fail_cleanup.store(true, Ordering::SeqCst);
        fixture.runtime.execute(dispatch)?;
        fixture.edit(&workflow, "stop-uncertain", TaskChange::Stop { task })?;
        for action in fixture.runtime.cancellation_actions(1)? {
            if let EffectAction::Cancel(dispatch) = action {
                fixture.runtime.execute_cancellation(&dispatch)?;
            }
        }
        let record = fixture.record(&workflow)?;
        let task = record.tasks.values().next().ok_or("task absent")?;
        assert_eq!(task.state, TaskState::Uncertain);
        let frozen = task.frozen.clone().ok_or("frozen start absent")?;
        assert!(!frozen.entered);
        assert!(frozen.execution_duration.is_some());
        assert_eq!(fixture.executor.inner.entry_count(), 0);
        assert_eq!(fixture.executor.settlements.load(Ordering::SeqCst), 0);
        assert_eq!(fixture.store.workflow_storage_usage()?.active, charged);
        (workflow, frozen, charged)
    };
    let fixture = Fixture::open(root.path(), authority, clock)?;
    fixture.runtime.recover()?;
    let record = fixture.record(&workflow)?;
    let task = record.tasks.values().next().ok_or("task absent")?;
    assert_eq!(task.state, TaskState::Uncertain);
    assert_eq!(task.frozen.as_ref(), Some(&frozen));
    let window = capacity(&fixture.runtime, &workflow)?;
    assert_eq!((window.uncertain, window.stopping, window.busy), (1, 1, 0));
    assert_eq!(window.active, charged);
    assert_eq!(fixture.store.workflow_storage_usage()?.active, charged);
    assert!(fixture.runtime.tick(1)?.is_empty());
    assert_eq!(fixture.executor.inner.entry_count(), 0);
    assert_eq!(fixture.executor.deferrals.load(Ordering::SeqCst), 0);
    assert_eq!(fixture.executor.settlements.load(Ordering::SeqCst), 0);
    Ok(())
}

#[test]
fn offline_legacy_wait_keeps_a_pause_start_and_receipt_at_row_cutover() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1000)),
    )?;
    let create = ready()?;
    let receipt = fixture
        .control
        .create(&context()?, "old-create", create.clone())?;
    let workflow = &receipt.workflow;
    let dispatch = fixture.runtime.tick(1)?.pop().ok_or("missing dispatch")?;
    let mut snapshot = fixture.store.workflow(workflow)?.ok_or("workflow absent")?;
    let prior = snapshot.generation;
    let doc = snapshot.document.as_object_mut().ok_or("document absent")?;
    doc.remove("pause");
    let retained = doc
        .remove("recent_acceptances")
        .ok_or("missing acceptance history")?;
    doc.remove("account").ok_or("account absent")?;
    doc.insert("schema_version".into(), 3.into());
    doc.insert("generation".into(), snapshot.generation.into());
    doc.insert("decision_generation".into(), snapshot.generation.into());
    doc.insert("wait_question".into(), "Review old request".into());
    doc.insert("inputs".into(), serde_json::to_value(&create.inputs)?);
    let mut historical = milkdrift_persistence::LegacyWorkflowSnapshot {
        workflow: snapshot.workflow.clone(),
        generation: snapshot.generation,
        title: snapshot.title.clone(),
        description: snapshot.description.clone(),
        owner_actor: snapshot.owner_actor.clone(),
        updated_at: snapshot.updated_at,
        document: snapshot.document.clone(),
        entered_invocations: snapshot.entered_invocations.clone(),
        managed_executions: snapshot.managed_executions.clone(),
        artifact_capacity: milkdrift_blueprint::MAX_TASK_OUTPUT_BYTES,
        // Schema 3 reserved report and terminal bytes, less the encoded empty report array.
        reserved_bytes: 2 * 262_144 - 2,
        reserved_receipts: snapshot.reserved_receipts,
    };
    let current = fixture
        .runtime
        .workflow(workflow)?
        .ok_or("workflow absent")?;
    historical
        .document
        .as_object_mut()
        .ok_or("legacy document absent")?
        .insert("tasks".into(), serde_json::to_value(&*current.tasks)?);
    let inspected = milkdrift_runtime::WorkflowRecord::inspect_legacy(historical.clone())?;
    assert_eq!(inspected.account, current.account);
    let mut ambiguous = historical.clone();
    ambiguous
        .document
        .as_object_mut()
        .ok_or("document absent")?
        .insert("account".into(), serde_json::to_value(current.account)?);
    assert!(WorkflowRecord::inspect_legacy(ambiguous).is_err());
    for field in [
        "/admitted_tasks",
        "/admitted_model_batches",
        "/limits/tasks",
        "/limits/model_batches",
    ] {
        let mut malformed = historical.clone();
        *malformed
            .document
            .pointer_mut(field)
            .ok_or("missing account")? = u64::MAX.into();
        assert!(
            matches!(
                WorkflowRecord::inspect_legacy(malformed),
                Err(milkdrift_runtime::RuntimeError::InvalidHistory(_))
            ),
            "{field}"
        );
    }
    assert_eq!(
        inspected
            .pause
            .as_ref()
            .map(|pause| pause.question.as_str()),
        Some("Review old request")
    );
    // Online readers refuse the old envelope. Only a checked projection
    // of the historical state can be paired with the original task rows.
    assert!(
        milkdrift_runtime::WorkflowRecord::from_snapshot(fixture.store.as_ref(), snapshot.clone())
            .is_err()
    );
    let projected = WorkflowRecord::project_legacy(historical.clone())?;
    assert_eq!(projected.inputs, create.inputs);
    assert!(projected.snapshot.input_heads.is_empty());
    assert!(projected.snapshot.work_index.is_some());
    assert!(projected.snapshot.activity.wakes.is_none());
    assert_eq!(projected.snapshot.reserved_bytes, historical.reserved_bytes);
    assert!(snapshot.reserved_bytes > projected.snapshot.reserved_bytes);
    let mut staged = projected.snapshot.clone();
    staged.input_heads.clone_from(&snapshot.input_heads);
    let upgrade = WorkflowRecord::upgrade_work_index(fixture.store.as_ref(), staged, 20)?;
    assert_eq!(upgrade.previous, projected.snapshot.work_index);
    snapshot.work_index = upgrade.work_index;
    snapshot.load = Some(upgrade.load);
    snapshot.activity = projected.snapshot.activity;
    snapshot.reserved_receipts = upgrade.reserved_receipts;
    snapshot.reserved_bytes = upgrade.reserved_bytes;
    snapshot.document = projected.snapshot.document;
    assert_eq!(
        snapshot.document.get("schema_version"),
        Some(&serde_json::json!(7))
    );
    assert!(snapshot.document.get("recent_acceptances").is_none());
    // The test destination already holds a current creation receipt. Keep
    // its actual acceptance window when installing the simulated old pause.
    let fields = snapshot
        .document
        .as_object_mut()
        .ok_or("missing metadata")?;
    fields.insert("schema_version".into(), 8.into());
    fields.insert("recent_acceptances".into(), retained);
    // The test store already has this generation's task rows. Use its
    // next guarded write to install the verified converted metadata.
    snapshot.generation += 1;
    *snapshot
        .document
        .get_mut("generation")
        .ok_or("missing generation")? = snapshot.generation.into();
    assert!(snapshot.document.get("inputs").is_none());
    assert!(snapshot.document.get("tasks").is_none());
    let mut wrong_proof = historical.clone();
    wrong_proof
        .entered_invocations
        .push(dispatch.request().invocation().clone());
    assert!(milkdrift_runtime::WorkflowRecord::inspect_legacy(wrong_proof).is_err());
    let mut wrong_allowance = historical.clone();
    wrong_allowance.reserved_bytes = 0;
    assert!(milkdrift_runtime::WorkflowRecord::inspect_legacy(wrong_allowance).is_err());
    historical.artifact_capacity = 0;
    assert!(milkdrift_runtime::WorkflowRecord::inspect_legacy(historical).is_err());
    fixture
        .store
        .commit_workflow(milkdrift_persistence::WorkflowCommit {
            method_activation: None,
            project_guard: None,
            project_id: None,
            released_pins: Default::default(),
            lineage_changes: Default::default(),
            input_bindings: Vec::new(),
            task_rows: Default::default(),
            expected_generation: Some(prior),
            snapshot: milkdrift_persistence::WorkflowSnapshot {
                input_heads: Default::default(),
                ..snapshot.clone()
            },
            command: None,
        })?;
    let pause = fixture.resume(workflow)?;
    assert_eq!(fixture.store.workflow(workflow)?.as_ref(), Some(&snapshot));
    fixture.runtime.recover()?;
    assert!(fixture.runtime.tick(1)?.is_empty());
    assert_eq!(fixture.resume(workflow)?, pause);
    assert_eq!(
        fixture.control.create(&context()?, "old-create", create)?,
        receipt
    );
    assert_eq!(
        fixture
            .store
            .workflow(workflow)?
            .ok_or("record absent")?
            .document
            .get("schema_version"),
        Some(&serde_json::json!(8))
    );
    fixture.edit(workflow, "answer", pause)?;
    assert_eq!(fixture.runtime.tick(1)?, vec![dispatch.clone()]);
    fixture.runtime.execute(dispatch)?;
    assert_eq!(fixture.executor.inner.entry_count(), 1);
    Ok(())
}

#[test]
fn revocation_before_redispatch_prevents_preparation() -> TestResult {
    let root = tempfile::tempdir()?;
    let authority = Arc::new(RevocableAuthority(AtomicBool::new(false)));
    let fixture = Fixture::open(
        root.path(),
        authority.clone(),
        Arc::new(ManualClock::new(1000)),
    )?;
    let workflow = fixture
        .control
        .create(&context()?, "create", ready()?)?
        .workflow;
    let dispatch = fixture.runtime.tick(1)?.pop().ok_or("start absent")?;
    fixture.runtime.recover()?;
    authority.0.store(true, Ordering::SeqCst);
    assert!(fixture.runtime.tick(1)?.is_empty());
    let record = fixture.record(&workflow)?;
    let task = record.tasks.values().next().ok_or("task absent")?;
    assert_eq!(task.state, TaskState::Failed);
    assert_eq!(
        task.frozen.as_ref().ok_or("start absent")?.dispatch,
        dispatch
    );
    assert_eq!(fixture.executor.prepared.load(Ordering::SeqCst), 0);
    assert_eq!(fixture.executor.inner.entry_count(), 0);
    // No worker receives a revoked dispatch. The live scheduler still owes
    // this frozen attempt one release, even if the daemon never restarts.
    assert!(fixture.runtime.tick(1)?.is_empty());
    assert_eq!(fixture.executor.settlements.load(Ordering::SeqCst), 1);
    fixture.runtime.recover()?;
    assert_eq!(fixture.executor.settlements.load(Ordering::SeqCst), 1);
    Ok(())
}

#[test]
fn resumed_start_still_rechecks_authority_before_entry() -> TestResult {
    let root = tempfile::tempdir()?;
    let authority = Arc::new(RevocableAuthority(AtomicBool::new(false)));
    let fixture = Fixture::open(
        root.path(),
        authority.clone(),
        Arc::new(ManualClock::new(1000)),
    )?;
    let workflow = fixture
        .control
        .create(&context()?, "create", ready()?)?
        .workflow;
    let dispatch = fixture.runtime.tick(1)?.pop().ok_or("start absent")?;
    fixture.edit(
        &workflow,
        "pause",
        TaskChange::Wait {
            question: "Wait for access review".into(),
        },
    )?;
    fixture.runtime.execute(dispatch.clone())?;
    fixture.edit(&workflow, "resume", fixture.resume(&workflow)?)?;
    let retry = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("resumed start absent")?;
    assert_eq!(retry, dispatch);
    authority.0.store(true, Ordering::SeqCst);
    fixture.runtime.execute(retry)?;
    assert_eq!(fixture.executor.inner.entry_count(), 0);
    assert!(
        fixture
            .record(&workflow)?
            .tasks
            .values()
            .all(|task| task.state == TaskState::Failed)
    );
    assert_eq!(fixture.executor.settlements.load(Ordering::SeqCst), 1);
    Ok(())
}
