//! Order a decision after a real progress commit and before the next effect.
use super::super::RevocableAuthority;
use super::{Failure, Faults, TaskStoreClock, TestResult, context, request};
use milkdrift_blueprint::{TaskBatch, TaskChange, TaskPathAccess, TaskTool};
use milkdrift_capability::{
    AdmissionBound, CancellationAcknowledgement, CancellationRequest, CapabilityDescriptorDocument,
    CapabilityRequirement, ErrorClass, InvocationAdmissionEnvelope as Envelope, InvocationCounts,
    InvocationEvent, InvocationEventKind, InvocationFailure, InvocationTerminal, SideEffectClass,
    TerminalStatus,
};
use milkdrift_control::TaskControlService;
use milkdrift_persistence::{NativePathClaim, NativePathClaimStore, NativePathRoot};
use milkdrift_redb_store::{FaultPoint, RedbStore, RedbStoreConfig};
use milkdrift_runtime::{
    DeterministicExecutor, ExecutionDispatch, ExecutorError, ManualClock, PreparedExecution,
    ResolvedCapability, SequentialIdGenerator, StepKind, StepRequest, TaskExecutor, TaskRuntime,
    TaskState,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

type Intervention = Box<dyn FnOnce() -> TestResult + Send>;
struct Loop {
    inner: DeterministicExecutor,
    store: Arc<RedbStore>,
    after_reply: Mutex<Option<Intervention>>,
    writes: AtomicUsize,
}

impl TaskExecutor for Loop {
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
                    identity: "step-entry-directory".into(),
                    write: root.write,
                }],
            })
            .map_err(|error| ExecutorError::BoundaryBeforeEntry(error.to_string()))?;
        Ok(PreparedExecution::new(
            dispatch,
            Envelope::not_applicable().with_nested_invocations(InvocationCounts::new(0, 1)),
            move |dispatch, reporter| {
                let charge = Envelope::not_applicable();
                let step = |sequence, kind| StepRequest {
                    sequence,
                    kind,
                    selection: dispatch.resolution(),
                    input_digest: *blake3::hash(&sequence.to_le_bytes()).as_bytes(),
                    charge: &charge,
                    authority: dispatch.entry_authorization().request(),
                };
                let excessive = charge
                    .clone()
                    .with_execution_duration_ms(AdmissionBound::Bounded(1));
                assert!(
                    reporter
                        .enter_step(&StepRequest {
                            charge: &excessive,
                            ..step(1, StepKind::Provider)
                        })
                        .is_err()
                );
                assert!(reporter.enter_step(&step(1, StepKind::Provider))?);
                assert!(reporter.enter_step(&step(1, StepKind::Provider)).is_err());
                assert!(reporter.enter_step(&step(2, StepKind::ReadFile)).is_err());
                let emit = |seq, kind| {
                    reporter.invocation(InvocationEvent::new(
                        dispatch.request().invocation().clone(),
                        seq,
                        kind,
                    )?)
                };
                emit(
                    1,
                    InvocationEventKind::Progress {
                        message: "model reply".into(),
                        completed_units: None,
                        total_units: None,
                    },
                )?;
                let hook = self
                    .after_reply
                    .lock()
                    .map_err(|_| ExecutorError::Boundary("fixture lock".into()))?
                    .take()
                    .ok_or_else(|| ExecutorError::Boundary("replayed provider".into()))?;
                hook().map_err(|e| ExecutorError::Boundary(e.to_string()))?;
                let entered = reporter.enter_step(&step(2, StepKind::WriteFile))?;
                if entered {
                    self.writes.fetch_add(1, Ordering::SeqCst);
                    assert!(reporter.enter_step(&step(2, StepKind::WriteFile)).is_err());
                    assert!(reporter.enter_step(&step(3, StepKind::WriteFile)).is_err());
                }
                let terminal = if entered {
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
                emit(2, InvocationEventKind::Terminal { terminal })?;
                Ok(())
            },
        ))
    }

    fn cancel(
        &self,
        request: &CancellationRequest,
    ) -> Result<CancellationAcknowledgement, ExecutorError> {
        self.inner.cancel(request)
    }

    fn settle(&self, dispatch: &ExecutionDispatch) -> Result<(), ExecutorError> {
        self.store
            .release_native_paths(dispatch.attempt().as_str())
            .map_err(|error| ExecutorError::Boundary(error.to_string()))
    }
}

#[derive(Clone, Copy, Debug)]
enum Decision {
    Pause,
    Revoke,
    Lose(FaultPoint),
}

#[test]
fn pause_revocation_and_lost_replies_between_model_and_tool_never_replay_the_parent() -> TestResult
{
    for decision in [
        Decision::Pause,
        Decision::Revoke,
        Decision::Lose(FaultPoint::BeforeCommandCommit),
        Decision::Lose(FaultPoint::AfterCommandCommit),
    ] {
        let root = tempfile::tempdir()?;
        let clock = Arc::new(ManualClock::new(1000));
        let authority = Arc::new(RevocableAuthority(AtomicBool::new(false)));
        let faults = Arc::new(Faults::default());
        let descriptor = CapabilityDescriptorDocument::from_json(include_bytes!(
            "../../../capability/tests/fixtures/descriptor-v1.json"
        ))?;
        let open = || -> TestResult<_> {
            let store = Arc::new(RedbStore::open_with_config(
                RedbStoreConfig::new(root.path())
                    .with_clock(Arc::new(TaskStoreClock(clock.clone())))
                    .with_fault_injector(faults.clone()),
            )?);
            let executor = Arc::new(Loop {
                inner: DeterministicExecutor::new(descriptor.body().clone()),
                store: store.clone(),
                after_reply: Mutex::new(None),
                writes: AtomicUsize::new(0),
            });
            let runtime = Arc::new(TaskRuntime::new(
                store.clone(),
                executor.clone(),
                authority.clone(),
                clock.clone(),
                Arc::new(SequentialIdGenerator::new("loop", 1)?),
            ));
            let control = Arc::new(TaskControlService::new(
                runtime.clone(),
                authority.clone(),
                clock.clone(),
                store,
            ));
            Ok((runtime, control, executor))
        };
        let (runtime, control, executor) = open()?;
        let mut create = request()?;
        create.finish_when_settled = false;
        create.limits.tool_calls_per_task = 1;
        let definition = &mut create.tasks.first_mut().ok_or("source absent")?.definition;
        definition.inputs.clear();
        definition.tools = vec![TaskTool::WriteFile];
        definition.paths = vec![TaskPathAccess {
            path: milkdrift_authority::FilesystemScope::from_canonical_host_path(
                &root.path().canonicalize()?,
                [milkdrift_authority::AccessMode::Write].into(),
            )?
            .root()
            .to_owned(),
            write: true,
        }];
        let id = control.create(&context()?, "create", create)?.workflow;
        let dispatch = runtime.tick(1)?.pop().ok_or("start absent")?;
        let intervene = {
            let control = Arc::downgrade(&control);
            let runtime = Arc::downgrade(&runtime);
            let id = id.clone();
            let authority = authority.clone();
            let faults = faults.clone();
            move || -> TestResult {
                match decision {
                    Decision::Pause => {
                        let row = runtime
                            .upgrade()
                            .ok_or("runtime gone")?
                            .workflow(&id)?
                            .ok_or("workflow absent")?;
                        control.upgrade().ok_or("control gone")?.edit(
                            &context()?,
                            "pause",
                            &id,
                            TaskBatch {
                                expected_generation: row.generation,
                                changes: vec![TaskChange::Wait {
                                    question: "Check the reply first".into(),
                                }],
                            },
                        )?;
                    }
                    Decision::Revoke => authority.0.store(true, Ordering::SeqCst),
                    Decision::Lose(point) => faults.arm(Failure {
                        point,
                        skip: 0,
                        persistent: false,
                    })?,
                }
                Ok(())
            }
        };
        *executor.after_reply.lock().map_err(|_| "fixture lock")? = Some(Box::new(intervene));
        let attempt = dispatch.attempt().clone();
        runtime.execute(dispatch)?;
        assert!(
            executor
                .store
                .native_path_claim(attempt.as_str())?
                .is_none()
        );
        let before = runtime.workflow(&id)?.ok_or("workflow absent")?;
        let written = usize::from(matches!(
            decision,
            Decision::Lose(FaultPoint::AfterCommandCommit)
        ));
        assert_eq!(
            faults.failures.load(Ordering::SeqCst),
            usize::from(matches!(decision, Decision::Lose(_)))
        );
        assert_eq!(
            executor.writes.load(Ordering::SeqCst),
            written,
            "{decision:?}"
        );
        let task = before.tasks.values().next().ok_or("task absent")?;
        assert_eq!(
            task.state,
            if written == 1 {
                TaskState::Completed
            } else {
                TaskState::Failed
            },
            "{decision:?} {task:?}"
        );
        let ledger = task
            .frozen
            .as_ref()
            .and_then(|s| s.steps.as_ref())
            .ok_or("step account absent")?;
        assert_eq!(ledger.entries.len(), 1 + written);
        assert_eq!(before.committed_allowance.invocations, Some(2));
        drop(control);
        drop(runtime);
        drop(executor);
        authority.0.store(false, Ordering::SeqCst);
        let (runtime, control, _executor) = open()?;
        runtime.recover()?;
        let row = runtime.workflow(&id)?.ok_or("lost workflow")?;
        assert_eq!(row.tasks, before.tasks);
        assert_eq!(row.pause.is_some(), matches!(decision, Decision::Pause));
        if let Some(pause) = row.pause {
            control.edit(
                &context()?,
                "resume",
                &id,
                TaskBatch {
                    expected_generation: row.generation,
                    changes: vec![TaskChange::Resume {
                        pause_generation: pause.generation,
                    }],
                },
            )?;
        }
        assert!(runtime.tick(1)?.is_empty());
        assert_eq!(
            runtime
                .workflow(&id)?
                .ok_or("workflow absent")?
                .committed_allowance,
            before.committed_allowance
        );
    }
    Ok(())
}
