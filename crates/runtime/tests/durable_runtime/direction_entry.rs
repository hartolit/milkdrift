//! Order a redirect on either side of freeze, external entry and a tool step.
#[path = "direction_continuation.rs"]
mod continuation;

use super::{RevocableAuthority, TestResult, context, request, runtime_and_store, task_store};
use milkdrift_blueprint::{
    TaskBatch, TaskChange, TaskId, TaskPathAccess, TaskTool, WorkflowCreate, WorkflowDecision,
    WorkflowId, WorkflowOperation,
};
use milkdrift_capability::{
    CancellationAcknowledgement, CancellationRequest, CapabilityDescriptorDocument, CapabilityId,
    CapabilityRequirement, ErrorClass, InvocationAdmissionEnvelope as Envelope, InvocationCounts,
    InvocationEvent, InvocationEventKind, InvocationFailure, InvocationTerminal,
    ResolvedCapabilitySnapshot, SideEffectClass, TerminalStatus,
};
use milkdrift_control::TaskControlService;
use milkdrift_persistence::{
    NativePathClaim, NativePathClaimStore, NativePathRoot, WorkflowStore, WorkflowWakeReason,
};
use milkdrift_redb_store::RedbStore;
use milkdrift_runtime::{
    DeterministicExecutor, EffectAction, ExecutionDispatch, ExecutorError, ManualClock,
    PreparedExecution, ResolvedCapability, SequentialIdGenerator, StepKind, StepRequest,
    TaskExecutor, TaskRuntime, TaskState,
};
use std::sync::{
    Arc, OnceLock, Weak,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

const CAPABILITY: &str = "anthropic-primary";

fn ready() -> TestResult<WorkflowCreate> {
    let mut create = request()?;
    create.finish_when_settled = false;
    let task = &mut create.tasks.first_mut().ok_or("missing source")?.definition;
    task.inputs.clear();
    task.capability = task
        .capability
        .clone()
        .exact(CapabilityId::new(CAPABILITY)?);
    Ok(create)
}

fn preview(
    runtime: &TaskRuntime,
    id: &WorkflowId,
    decision: WorkflowDecision,
) -> TestResult<TaskBatch> {
    let expected_generation = runtime.workflow(id)?.ok_or("workflow absent")?.generation;
    let review = runtime.preview_direction(
        context()?.actor().as_str(),
        id,
        expected_generation,
        &decision,
        None,
    )?;
    Ok(TaskBatch {
        expected_generation,
        changes: vec![TaskChange::Guide {
            decision,
            preview: review.proof,
        }],
    })
}

fn enroll(runtime: &TaskRuntime, id: &WorkflowId, generation: u64) -> TestResult<Vec<TaskId>> {
    let row = runtime.workflow(id)?.ok_or("workflow absent")?;
    let carry: Vec<_> = row.tasks.keys().cloned().collect();
    let writing = row
        .tasks
        .values()
        .any(|task| task.definition.paths.iter().any(|path| path.write));
    let batch = preview(
        runtime,
        id,
        WorkflowDecision::Enroll {
            objective: "Inspect both manifests".into(),
            reason: "Confirm the relevant dependencies".into(),
            operations: vec![WorkflowOperation {
                capability: CAPABILITY.into(),
                operation: "model.generate".into(),
                generation,
                allow_tools: writing,
                allow_writes: writing,
            }],
            checks: Vec::new(),
            carry: carry.clone(),
        },
    )?;
    runtime.edit(context()?.actor().as_str(), "enroll", id, batch)?;
    Ok(carry)
}

fn replacement(carry: Vec<TaskId>) -> WorkflowDecision {
    WorkflowDecision::Redirect {
        objective: "Inspect only the second manifest".into(),
        reason: "The first package has been retired".into(),
        dissent: None,
        carry,
    }
}

fn redirect(runtime: &TaskRuntime, id: &WorkflowId, carry: Vec<TaskId>) -> TestResult {
    let batch = preview(runtime, id, replacement(carry))?;
    runtime.edit(context()?.actor().as_str(), "redirect", id, batch)?;
    Ok(())
}

#[test]
fn carry_rejects_a_replaced_supplied_input_even_after_freeze() -> TestResult {
    use milkdrift_blueprint::{TaskInputBinding, TaskInputValue};
    let root = tempfile::tempdir()?;
    let (runtime, executor, control, _store) = runtime_and_store(
        root.path(),
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        Arc::new(ManualClock::new(1000)),
        1,
    )?;
    let mut create = ready()?;
    create.inputs.insert(
        "brief".into(),
        TaskInputValue::Text {
            text: "first".into(),
        },
    );
    create
        .tasks
        .first_mut()
        .ok_or("missing source")?
        .definition
        .inputs
        .insert(
            "source".into(),
            TaskInputBinding::Supplied {
                name: "brief".into(),
                optional: false,
            },
        );
    let id = control.create(&context()?, "create", create)?.workflow;
    let tasks = enroll(&runtime, &id, 3)?;
    let dispatch = runtime.tick_due(1)?.pop().ok_or("missing frozen start")?;
    preview(&runtime, &id, replacement(tasks.clone()))?;
    runtime.edit(
        context()?.actor().as_str(),
        "replace",
        &id,
        TaskBatch {
            expected_generation: runtime.workflow(&id)?.ok_or("workflow absent")?.generation,
            changes: vec![TaskChange::BindInput {
                name: "brief".into(),
                value: TaskInputValue::Text {
                    text: "second".into(),
                },
            }],
        },
    )?;
    assert!(preview(&runtime, &id, replacement(tasks)).is_err());
    redirect(&runtime, &id, vec![])?;
    runtime.execute(dispatch)?;
    assert_eq!(executor.entry_count(), 0);
    Ok(())
}

#[test]
fn omitted_first_task_cannot_take_the_last_slot_or_keep_a_schedule_wake() -> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, executor, control, store) = runtime_and_store(
        root.path(),
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        Arc::new(ManualClock::new(1000)),
        1,
    )?;
    let mut create = ready()?;
    let mut other = create.tasks.first().ok_or("missing task")?.clone();
    other.alias = TaskId::new("other")?;
    create.tasks.push(other);
    let id = control.create(&context()?, "create", create)?.workflow;
    let tasks = enroll(&runtime, &id, 3)?;
    let [first, second] = tasks.as_slice() else {
        return Err("expected two tasks".into());
    };
    redirect(&runtime, &id, vec![second.clone()])?;
    let dispatch = runtime.tick_due(1)?.pop().ok_or("survivor was starved")?;
    assert_eq!(dispatch.node().as_str(), second.as_str());
    runtime.execute(dispatch)?;
    let row = runtime.workflow(&id)?.ok_or("workflow absent")?;
    let old = row.tasks.get(first).ok_or("earlier work absent")?;
    assert!(old.frozen.is_none());
    assert_eq!(old.state, TaskState::Queued);
    assert_eq!(
        row.tasks.get(second).ok_or("survivor absent")?.state,
        TaskState::Completed
    );
    assert_eq!(executor.entry_count(), 1);
    assert!(
        store
            .next_workflow_wake(WorkflowWakeReason::Schedule)?
            .is_none()
    );
    assert!(runtime.tick_due(1)?.is_empty());
    Ok(())
}

#[test]
fn direction_distinguishes_unknown_effects_from_a_changed_generation() -> TestResult {
    let mut fixture: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../capability/tests/fixtures/descriptor-v1.json"
    ))?;
    *fixture
        .pointer_mut("/descriptor/operations/model.generate/side_effect")
        .ok_or("missing effect")? = "unknown".into();
    // The deterministic process fixture has a bounded admission envelope.
    *fixture
        .pointer_mut("/descriptor/category")
        .ok_or("missing category")? = serde_json::json!({"type": "process"});
    let descriptor = CapabilityDescriptorDocument::from_json(&serde_json::to_vec(&fixture)?)?;
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1000));
    let store = task_store(root.path(), &clock)?;
    let authority = Arc::new(RevocableAuthority(AtomicBool::new(false)));
    let executor = Arc::new(DeterministicExecutor::new(descriptor.body().clone()));
    let runtime = Arc::new(TaskRuntime::new(
        store.clone(),
        executor.clone(),
        authority.clone(),
        clock.clone(),
        Arc::new(SequentialIdGenerator::new("review", 1)?),
    ));
    let control = TaskControlService::new(runtime.clone(), authority, clock, store);
    let id = control.create(&context()?, "create", ready()?)?.workflow;
    let dispatch = runtime.tick_due(1)?.pop().ok_or("missing frozen start")?;
    let generation = enroll(&runtime, &id, 2)
        .err()
        .ok_or("accepted the wrong generation")?
        .to_string();
    assert!(
        generation.contains("operation or generation"),
        "{generation}"
    );
    let effects = enroll(&runtime, &id, 3)
        .err()
        .ok_or("accepted unknown effects without write permission")?
        .to_string();
    assert!(
        effects.contains("unknown effects") && effects.contains("write permission"),
        "{effects}"
    );
    assert!(
        runtime
            .workflow(&id)?
            .ok_or("workflow absent")?
            .steering
            .is_none()
    );
    runtime.execute(dispatch)?;
    let next = control.create(&context()?, "second", ready()?)?.workflow;
    enroll(&runtime, &next, 3)?;
    let before = runtime.workflow(&next)?.ok_or("workflow absent")?;
    assert!(runtime.tick_due(1)?.is_empty());
    let after = runtime.workflow(&next)?.ok_or("workflow absent")?;
    let task = after.tasks.values().next().ok_or("missing task")?;
    assert!(
        task.reason
            .as_deref()
            .is_some_and(|s| s.contains("unknown effects"))
    );
    assert!(task.frozen.is_none());
    assert_eq!(before.committed_allowance, after.committed_allowance);
    assert_eq!(executor.entry_count(), 1);
    Ok(())
}

#[test]
fn unreviewed_executor_revision_cannot_freeze_or_spend() -> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, executor, control, _) = runtime_and_store(
        root.path(),
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        Arc::new(ManualClock::new(1000)),
        1,
    )?;
    let id = control.create(&context()?, "create", ready()?)?.workflow;
    enroll(&runtime, &id, 2)?;
    let before = runtime.workflow(&id)?.ok_or("workflow absent")?;
    assert!(runtime.tick_due(1)?.is_empty());
    let row = runtime.workflow(&id)?.ok_or("workflow absent")?;
    let task = row.tasks.values().next().ok_or("task absent")?;
    assert!(task.frozen.is_none());
    assert_eq!(task.state, TaskState::Failed);
    assert!(
        task.reason
            .as_deref()
            .is_some_and(|s| s.contains("operation or generation"))
    );
    assert_eq!(executor.entry_count(), 0);
    assert_eq!(row.committed_allowance, before.committed_allowance);
    Ok(())
}

#[test]
fn freeze_invalidates_preview_then_redirect_survives_restart_even_behind_pause() -> TestResult {
    for paused in [false, true] {
        let root = tempfile::tempdir()?;
        let clock = Arc::new(ManualClock::new(1000));
        let authority = Arc::new(RevocableAuthority(AtomicBool::new(false)));
        let open = || runtime_and_store(root.path(), authority.clone(), clock.clone(), 1);
        let (id, dispatch, allowance) = {
            let (runtime, _, control, _) = open()?;
            let id = control.create(&context()?, "create", ready()?)?.workflow;
            enroll(&runtime, &id, 3)?;
            let stale = preview(&runtime, &id, replacement(Vec::new()))?;
            let start = runtime.tick_due(1)?.pop().ok_or("missing start")?;
            assert!(
                runtime
                    .edit(context()?.actor().as_str(), "stale", &id, stale)
                    .is_err()
            );
            let frozen = runtime.workflow(&id)?.ok_or("workflow absent")?;
            if paused {
                control.edit(
                    &context()?,
                    "pause",
                    &id,
                    TaskBatch {
                        expected_generation: frozen.generation,
                        changes: vec![TaskChange::Wait {
                            question: "Check scope first".into(),
                        }],
                    },
                )?;
                runtime.execute(start.clone())?;
                let deferred = runtime.workflow(&id)?.ok_or("workflow absent")?;
                assert_eq!(
                    deferred.tasks.values().next().ok_or("missing task")?.state,
                    TaskState::Queued
                );
            }
            redirect(&runtime, &id, Vec::new())?;
            (id, start, frozen.committed_allowance)
        };
        let (runtime, executor, _, store) = open()?;
        runtime.recover()?;
        assert!(runtime.tick_due(1)?.is_empty());
        if paused {
            let Some(EffectAction::Cancel(request)) = runtime.cancellation_actions(1)?.pop() else {
                return Err("a paused frozen start lost its cancellation wake".into());
            };
            runtime.execute_cancellation(&request)?;
        }
        let row = runtime.workflow(&id)?.ok_or("workflow absent")?;
        let task = row.tasks.values().next().ok_or("missing task")?;
        let proof = task.frozen.as_ref().ok_or("missing frozen start")?;
        assert_eq!(task.state, TaskState::Stopped);
        assert_eq!(proof.dispatch, dispatch);
        assert!(!proof.entered && proof.execution_duration.is_none());
        assert_eq!(row.committed_allowance, allowance);
        assert_eq!(store.active_workflow_starts()?, 0);
        assert!(runtime.execute(dispatch).is_err());
        assert_eq!(executor.entry_count(), 0);
        for reason in [
            WorkflowWakeReason::Cancel,
            WorkflowWakeReason::Release,
            WorkflowWakeReason::Schedule,
        ] {
            assert!(store.next_workflow_wake(reason)?.is_none());
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Moment {
    Preparing,
    CleanupFails,
    BeforeTool,
    AfterTool,
}

struct Race {
    inner: DeterministicExecutor,
    store: Arc<RedbStore>,
    unreviewed: ResolvedCapabilitySnapshot,
    moment: Moment,
    target: OnceLock<(Weak<TaskRuntime>, WorkflowId)>,
    held: AtomicBool,
    cleanups: AtomicUsize,
    writes: AtomicUsize,
}

impl Race {
    fn intervene(&self) -> Result<(), ExecutorError> {
        let (runtime, id) = self
            .target
            .get()
            .ok_or_else(|| ExecutorError::Boundary("missing target".into()))?;
        let runtime = runtime
            .upgrade()
            .ok_or_else(|| ExecutorError::Boundary("lost runtime".into()))?;
        redirect(&runtime, id, Vec::new())
            .map_err(|error| ExecutorError::Boundary(error.to_string()))
    }
}

struct Handle<'a>(&'a AtomicBool);

impl Drop for Handle<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl TaskExecutor for Race {
    fn resolve(
        &self,
        requirement: &CapabilityRequirement,
        now: u64,
    ) -> Result<ResolvedCapability, ExecutorError> {
        self.inner.resolve(requirement, now)
    }

    fn prepare_exact_entry<'a>(
        &'a self,
        dispatch: &ExecutionDispatch,
    ) -> Result<PreparedExecution<'a>, ExecutorError> {
        let [root] = dispatch.native_path_claims() else {
            return Err(ExecutorError::InvalidDispatch(
                "expected one test root".into(),
            ));
        };
        self.store
            .claim_native_paths(&NativePathClaim {
                owner: dispatch.attempt().to_string(),
                roots: vec![NativePathRoot {
                    requested: root.path.as_str().into(),
                    physical: root.path.as_str().into(),
                    identity: "direction-entry-directory".into(),
                    write: root.write,
                }],
            })
            .map_err(|error| ExecutorError::BoundaryBeforeEntry(error.to_string()))?;
        assert!(!self.held.swap(true, Ordering::SeqCst));
        let handle = Handle(&self.held);
        if matches!(self.moment, Moment::Preparing | Moment::CleanupFails) {
            self.intervene()?;
        }
        Ok(PreparedExecution::new(
            dispatch,
            Envelope::not_applicable().with_nested_invocations(InvocationCounts::new(0, 1)),
            move |dispatch, reporter| {
                drop(handle);
                let charge = Envelope::not_applicable();
                let step = |sequence, kind| StepRequest {
                    sequence,
                    kind,
                    selection: dispatch.resolution(),
                    input_digest: *blake3::hash(&sequence.to_le_bytes()).as_bytes(),
                    charge: &charge,
                    authority: dispatch.entry_authorization().request(),
                };
                // A permitted parent cannot authorize a different generation.
                // A refusal consumes neither the position nor its allowance.
                assert!(!reporter.enter_step(&StepRequest {
                    selection: &self.unreviewed,
                    ..step(1, StepKind::Provider)
                })?);
                assert!(reporter.enter_step(&step(1, StepKind::Provider))?);
                if self.moment == Moment::BeforeTool {
                    self.intervene()?;
                }
                let admitted = reporter.enter_step(&step(2, StepKind::WriteFile))?;
                if self.moment == Moment::AfterTool {
                    self.intervene()?;
                }
                let terminal = if admitted {
                    self.writes.fetch_add(1, Ordering::SeqCst);
                    InvocationTerminal::new(
                        TerminalStatus::Success,
                        Vec::new(),
                        None,
                        None,
                        SideEffectClass::Unknown,
                    )?
                } else {
                    InvocationTerminal::new(
                        TerminalStatus::Failure,
                        Vec::new(),
                        Some(InvocationFailure::new(
                            ErrorClass::InvalidRequest,
                            false,
                            "partial",
                            "Stopped after model reply",
                            None,
                        )?),
                        None,
                        SideEffectClass::None,
                    )?
                };
                reporter.invocation(InvocationEvent::new(
                    dispatch.request().invocation().clone(),
                    1,
                    InvocationEventKind::Terminal { terminal },
                )?)?;
                Ok(())
            },
        ))
    }

    fn defer_before_entry(&self, dispatch: &ExecutionDispatch) -> Result<(), ExecutorError> {
        assert!(!self.held.load(Ordering::SeqCst));
        self.cleanups.fetch_add(1, Ordering::SeqCst);
        if self.moment == Moment::CleanupFails {
            return Err(ExecutorError::Boundary("cleanup unconfirmed".into()));
        }
        self.settle(dispatch)
    }

    fn settle(&self, dispatch: &ExecutionDispatch) -> Result<(), ExecutorError> {
        assert!(!self.held.load(Ordering::SeqCst));
        self.store
            .release_native_paths(dispatch.attempt().as_str())
            .map_err(|error| ExecutorError::Boundary(error.to_string()))
    }

    fn cancel(
        &self,
        request: &CancellationRequest,
    ) -> Result<CancellationAcknowledgement, ExecutorError> {
        self.inner.cancel(request)
    }
}

#[test]
fn redirect_during_preparation_requires_cleanup_and_before_a_tool_prevents_only_new_entry()
-> TestResult {
    let bytes = include_bytes!("../../../capability/tests/fixtures/descriptor-v1.json");
    let descriptor = CapabilityDescriptorDocument::from_json(bytes)?;
    let mut next: serde_json::Value = serde_json::from_slice(bytes)?;
    *next
        .pointer_mut("/descriptor/descriptor_revision")
        .ok_or("missing fixture revision")? = 4.into();
    let changed = CapabilityDescriptorDocument::from_json(&serde_json::to_vec(&next)?)?;
    for moment in [
        Moment::Preparing,
        Moment::CleanupFails,
        Moment::BeforeTool,
        Moment::AfterTool,
    ] {
        let root = tempfile::tempdir()?;
        let clock = Arc::new(ManualClock::new(1000));
        let authority = Arc::new(RevocableAuthority(AtomicBool::new(false)));
        let open = || -> TestResult<_> {
            let store = task_store(root.path(), &clock)?;
            let executor = Arc::new(Race {
                inner: DeterministicExecutor::new(descriptor.body().clone()),
                store: store.clone(),
                unreviewed: ResolvedCapabilitySnapshot::from_descriptor(
                    changed.body(),
                    &milkdrift_capability::OperationId::new("model.generate")?,
                )?,
                moment,
                target: OnceLock::new(),
                held: AtomicBool::new(false),
                cleanups: AtomicUsize::new(0),
                writes: AtomicUsize::new(0),
            });
            let runtime = Arc::new(TaskRuntime::new(
                store.clone(),
                executor.clone(),
                authority.clone(),
                clock.clone(),
                Arc::new(SequentialIdGenerator::new("direction", 1)?),
            ));
            let control =
                TaskControlService::new(runtime.clone(), authority.clone(), clock.clone(), store);
            Ok((runtime, control, executor))
        };
        let (runtime, control, executor) = open()?;
        let mut create = ready()?;
        create.limits.tool_calls_per_task = 1;
        let task = &mut create.tasks.first_mut().ok_or("missing source")?.definition;
        task.tools = vec![TaskTool::WriteFile];
        task.paths = vec![TaskPathAccess {
            path: milkdrift_authority::FilesystemScope::from_canonical_host_path(
                &root.path().canonicalize()?,
                [milkdrift_authority::AccessMode::Write].into(),
            )?
            .root()
            .to_owned(),
            write: true,
        }];
        let id = control.create(&context()?, "create", create)?.workflow;
        let writers = enroll(&runtime, &id, 3)?;
        assert!(preview(&runtime, &id, replacement(writers)).is_err());
        assert!(
            executor
                .target
                .set((Arc::downgrade(&runtime), id.clone()))
                .is_ok()
        );
        let dispatch = runtime.tick_due(1)?.pop().ok_or("start absent")?;
        runtime.execute(dispatch.clone())?;
        let row = runtime.workflow(&id)?.ok_or("workflow absent")?;
        let task = row.tasks.values().next().ok_or("task absent")?;
        assert!(
            !row.steering
                .as_ref()
                .ok_or("missing direction")?
                .permits(task)
        );
        let frozen = task.frozen.as_ref().ok_or("lost frozen start")?;
        let entered = matches!(moment, Moment::BeforeTool | Moment::AfterTool);
        let written = usize::from(moment == Moment::AfterTool);
        assert_eq!(frozen.entered, entered, "{moment:?}");
        assert_eq!(
            executor.cleanups.load(Ordering::SeqCst),
            usize::from(!entered)
        );
        assert_eq!(
            task.state,
            match moment {
                Moment::Preparing => TaskState::Stopped,
                Moment::CleanupFails => TaskState::Uncertain,
                Moment::BeforeTool => TaskState::Failed,
                Moment::AfterTool => TaskState::Completed,
            },
            "{moment:?}"
        );
        if entered {
            assert!(!task.stop_requested);
            assert_eq!(
                frozen.steps.as_ref().ok_or("missing ledger")?.entries.len(),
                1 + written
            );
            assert_eq!(row.committed_allowance.invocations, Some(2));
        } else {
            assert!(task.stop_requested);
            assert!(frozen.steps.is_none());
            assert_eq!(
                frozen.execution_duration.is_some(),
                moment == Moment::CleanupFails
            );
        }
        let claim = executor
            .store
            .native_path_claim(dispatch.attempt().as_str())?;
        assert_eq!(claim.is_some(), moment == Moment::CleanupFails);
        assert_eq!(executor.writes.load(Ordering::SeqCst), written);
        drop(control);
        drop(runtime);
        drop(executor);
        let (reopened, _, executor) = open()?;
        reopened.recover()?;
        assert!(reopened.tick_due(1)?.is_empty());
        assert_eq!(
            executor
                .store
                .native_path_claim(dispatch.attempt().as_str())?,
            claim
        );
        assert!(reopened.execute(dispatch).is_err());
        let after = reopened.workflow(&id)?.ok_or("workflow absent")?;
        assert_eq!(after.committed_allowance, row.committed_allowance);
        assert_eq!(after.tasks, row.tasks);
        assert_eq!(executor.writes.load(Ordering::SeqCst), 0);
    }
    Ok(())
}
