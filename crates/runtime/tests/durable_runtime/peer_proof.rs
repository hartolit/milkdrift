//! A late peer answer supplements the original report on its exact dispatch.
use super::{TestResult, context, request, task_store};
use milkdrift_authority::{
    AccessMode, AuthorityBudget, AuthorityDecisionSnapshot, AuthorityError, AuthorityEvaluator,
    AuthorityRequest, DecisionReasonCode, FilesystemScope, PolicyId,
};
use milkdrift_blueprint::{
    TaskBatch, TaskChange, TaskId, TaskPathAccess, WorkflowDecision, WorkflowId, WorkflowOperation,
};
use milkdrift_capability::{
    AdmissionBound, CancellationAcknowledgement, CancellationRequest, CapabilityDescriptorDocument,
    CapabilityId, CapabilityRequirement, ErrorClass, InvocationAdmissionEnvelope, InvocationEvent,
    InvocationEventKind, InvocationFailure, InvocationId, InvocationTerminal, SideEffectClass,
    TerminalStatus,
};
use milkdrift_control::TaskControlService;
use milkdrift_persistence::{
    NativePathClaim, NativePathClaimStore, NativePathRoot, PersistenceError, WorkflowStore,
};
use milkdrift_redb_store::RedbStore;
use milkdrift_runtime::{
    DeterministicExecutor, ExecutionDispatch, ExecutorError, ManualClock, PeerBinding,
    PeerObservationProof, PeerRecovery, PreparedExecution, ResolvedCapability,
    SequentialIdGenerator, TaskExecutor, TaskRecord, TaskRuntime, TaskState, WorkflowRecord,
};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

const CAPABILITY: &str = "peer-measure";
const ACTOR: &str = "human:task-test";
const OBSERVE: &[u8] = br#"{"operation":"observe"}"#;

struct MeasureOnce;

impl AuthorityEvaluator for MeasureOnce {
    fn evaluate(
        &self,
        request: &AuthorityRequest,
    ) -> Result<AuthorityDecisionSnapshot, AuthorityError> {
        AuthorityDecisionSnapshot::from_evaluation(
            PolicyId::new("test.peer-proof")?,
            1,
            request.clone(),
            vec![DecisionReasonCode::Allowed],
            AuthorityBudget {
                duration_ms: Some(100),
                invocations: Some(1),
                concurrency: Some(1),
                artifact_bytes: Some(u64::MAX),
                ..AuthorityBudget::default()
            },
            SideEffectClass::Unknown,
        )
    }
}

struct Peer {
    inner: DeterministicExecutor,
    store: Arc<RedbStore>,
    calls: AtomicUsize,
    releases: AtomicUsize,
}

fn saved_before_staging(
    store: &RedbStore,
    dispatch: &ExecutionDispatch,
) -> TestResult<PeerBinding> {
    let id = WorkflowId::new(dispatch.run().as_str())?;
    let task = TaskId::new(dispatch.node().as_str())?;
    let generation = store.workflow(&id)?.ok_or("missing workflow")?.generation;
    let committed: TaskRecord = serde_json::from_value(
        store
            .workflow_task(&id, generation, &task)?
            .ok_or("missing task")?,
    )?;
    let start = committed.frozen.ok_or("missing frozen start")?;
    assert!(start.entered && start.reports.is_empty());
    assert_eq!(&start.dispatch, dispatch);
    Ok(start
        .peer
        .ok_or("handoff acknowledged before commit")?
        .binding)
}

impl TaskExecutor for Peer {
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
                "expected one test path".into(),
            ));
        };
        self.store
            .claim_native_paths(&NativePathClaim {
                owner: dispatch.attempt().to_string(),
                roots: vec![NativePathRoot {
                    requested: root.path.as_str().into(),
                    physical: root.path.as_str().into(),
                    identity: "measurement-directory".into(),
                    write: root.write,
                }],
            })
            .map_err(|error| ExecutorError::BoundaryBeforeEntry(error.to_string()))?;
        Ok(PreparedExecution::new(
            dispatch,
            InvocationAdmissionEnvelope::not_applicable()
                .with_execution_duration_ms(AdmissionBound::Bounded(100)),
            move |dispatch, reporter| {
                let invocation = dispatch.request().invocation();
                let binding = PeerBinding {
                    peer: "lab".into(),
                    caller: "origin".into(),
                    request: format!("request:{invocation}"),
                    request_digest: format!("b3_{}", blake3::hash(invocation.as_str().as_bytes())),
                    invocation: invocation.to_string(),
                    deadline_unix_ms: 1100,
                    catalog_generation: 7,
                    registration_generation: dispatch.resolution().descriptor_revision(),
                };
                for wrong in [
                    PeerBinding {
                        peer: "other".into(),
                        ..binding.clone()
                    },
                    PeerBinding {
                        caller: "lab".into(),
                        ..binding.clone()
                    },
                    PeerBinding {
                        catalog_generation: 0,
                        ..binding.clone()
                    },
                    PeerBinding {
                        registration_generation: 4,
                        ..binding.clone()
                    },
                    PeerBinding {
                        invocation: "foreign".into(),
                        request: "request:foreign".into(),
                        ..binding.clone()
                    },
                    PeerBinding {
                        request: "other".into(),
                        ..binding.clone()
                    },
                    PeerBinding {
                        request_digest: String::new(),
                        ..binding.clone()
                    },
                    PeerBinding {
                        deadline_unix_ms: 1000,
                        ..binding.clone()
                    },
                ] {
                    assert!(reporter.bind_peer(wrong).is_err());
                }
                reporter.bind_peer(binding.clone())?;
                let saved = saved_before_staging(&self.store, dispatch)
                    .map_err(|error| ExecutorError::Boundary(error.to_string()))?;
                assert_eq!(saved, binding);
                assert!(reporter.bind_peer(binding).is_err());
                self.calls.fetch_add(1, Ordering::SeqCst);
                let terminal = InvocationTerminal::new(
                    TerminalStatus::Uncertain,
                    Vec::new(),
                    Some(InvocationFailure::new(
                        ErrorClass::Transport,
                        false,
                        "disconnect",
                        "No receipt arrived",
                        None,
                    )?),
                    None,
                    SideEffectClass::None,
                )?;
                let uncertain = InvocationEvent::new(
                    invocation.clone(),
                    1,
                    InvocationEventKind::Terminal { terminal },
                )?;
                reporter.invocation(uncertain.clone())?;
                reporter.invocation(uncertain)?;
                let terminal = InvocationTerminal::new(
                    TerminalStatus::Success,
                    Vec::new(),
                    None,
                    None,
                    SideEffectClass::None,
                )?;
                assert!(
                    reporter
                        .invocation(InvocationEvent::new(
                            invocation.clone(),
                            2,
                            InvocationEventKind::Terminal { terminal },
                        )?)
                        .is_err()
                );
                Ok(())
            },
        ))
    }

    fn settle(&self, dispatch: &ExecutionDispatch) -> Result<(), ExecutorError> {
        self.releases.fetch_add(1, Ordering::SeqCst);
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

fn open(
    root: &Path,
    clock: &Arc<ManualClock>,
) -> TestResult<(Arc<TaskRuntime>, Arc<Peer>, TaskControlService)> {
    let store = task_store(root, clock)?;
    let mut fixture: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../capability/tests/fixtures/descriptor-v1.json"
    ))?;
    let descriptor = fixture
        .get_mut("descriptor")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or("missing fixture descriptor")?;
    descriptor.insert("identity".into(), CAPABILITY.into());
    // The peer registry preserves the serving category when mapping locality.
    descriptor.insert("locality".into(), "peer".into());
    descriptor.insert("peer".into(), "lab".into());
    let descriptor = CapabilityDescriptorDocument::from_json(&serde_json::to_vec(&fixture)?)?;
    let peer = Arc::new(Peer {
        inner: DeterministicExecutor::new(descriptor.body().clone()),
        store: store.clone(),
        calls: AtomicUsize::new(0),
        releases: AtomicUsize::new(0),
    });
    let authority = Arc::new(MeasureOnce);
    let runtime = Arc::new(TaskRuntime::new(
        store.clone(),
        peer.clone(),
        authority.clone(),
        clock.clone(),
        Arc::new(SequentialIdGenerator::new("peer-proof", 1)?),
    ));
    let control = TaskControlService::new(runtime.clone(), authority, clock.clone(), store);
    Ok((runtime, peer, control))
}

fn row(runtime: &TaskRuntime, id: &WorkflowId) -> TestResult<WorkflowRecord> {
    runtime
        .workflow(id)?
        .ok_or_else(|| "missing workflow".into())
}

fn task(row: &WorkflowRecord) -> TestResult<&TaskRecord> {
    row.tasks
        .values()
        .next()
        .ok_or_else(|| "missing task".into())
}

fn recovery(task: &TaskRecord) -> TestResult<&PeerRecovery> {
    task.frozen
        .as_ref()
        .and_then(|start| start.peer.as_ref())
        .ok_or_else(|| "missing binding".into())
}

fn guide(
    runtime: &TaskRuntime,
    id: &WorkflowId,
    key: &str,
    decision: WorkflowDecision,
) -> TestResult {
    let expected_generation = row(runtime, id)?.generation;
    let preview = runtime
        .preview_direction(ACTOR, id, expected_generation, &decision, None)?
        .proof;
    runtime.edit(
        ACTOR,
        key,
        id,
        TaskBatch {
            expected_generation,
            changes: vec![TaskChange::Guide { decision, preview }],
        },
    )?;
    Ok(())
}

fn start(
    root: &Path,
    clock: &Arc<ManualClock>,
) -> TestResult<(WorkflowId, TaskId, NativePathClaim)> {
    start_peer(root, clock, false)
}

fn start_peer(
    root: &Path,
    clock: &Arc<ManualClock>,
    planner: bool,
) -> TestResult<(WorkflowId, TaskId, NativePathClaim)> {
    let (runtime, peer, control) = open(root, clock)?;
    let mut create = request()?;
    create.finish_when_settled = false;
    create.limits.active_execution_ms = 100;
    let definition = &mut create.tasks.first_mut().ok_or("missing task")?.definition;
    definition.capability = definition
        .capability
        .clone()
        .exact(CapabilityId::new(CAPABILITY)?);
    definition.inputs.clear();
    if planner {
        definition.actions = Some(milkdrift_blueprint::TaskActionPolicy {
            automatic_repair: true,
            require_project_check: false,
        });
    }
    definition.paths.push(TaskPathAccess {
        path: FilesystemScope::from_canonical_host_path(
            &root.canonicalize()?,
            [AccessMode::Write].into(),
        )?
        .root()
        .to_owned(),
        write: true,
    });
    let id = control.create(&context()?, "create", create)?.workflow;
    let task_id = task(&row(&runtime, &id)?)?.id.clone();
    if !planner {
        guide(
            &runtime,
            &id,
            "enroll",
            WorkflowDecision::Enroll {
                objective: "Measure the sample".into(),
                reason: "Check its size".into(),
                operations: vec![WorkflowOperation {
                    capability: CAPABILITY.into(),
                    operation: "model.generate".into(),
                    generation: 3,
                    allow_tools: false,
                    allow_writes: true,
                }],
                checks: Vec::new(),
                carry: vec![task_id.clone()],
            },
        )?;
    }
    let dispatch = runtime.tick_due(1)?.pop().ok_or("missing dispatch")?;
    let owner = dispatch.attempt().to_string();
    runtime.execute(dispatch)?;
    assert_eq!(peer.calls.load(Ordering::SeqCst), 1);
    assert_eq!(peer.releases.load(Ordering::SeqCst), 0);
    let claim = peer
        .store
        .native_path_claim(&owner)?
        .ok_or("writer released on disconnect")?;
    let row = row(&runtime, &id)?;
    let task = task(&row)?;
    assert_eq!(task.state, TaskState::Uncertain);
    assert_eq!(
        task.result
            .as_ref()
            .ok_or("missing report")?
            .terminal
            .status(),
        TerminalStatus::Uncertain
    );
    assert_eq!(recovery(task)?.binding.deadline_unix_ms, 1100);
    Ok((id, task_id, claim))
}

fn success(
    binding: &PeerBinding,
    invocation: &str,
    archived: bool,
) -> TestResult<PeerObservationProof> {
    let terminal = InvocationTerminal::new(
        TerminalStatus::Success,
        Vec::new(),
        None,
        None,
        SideEffectClass::None,
    )?;
    Ok(PeerObservationProof::Terminal {
        binding: binding.clone(),
        execution: "remote-execution".into(),
        events: vec![InvocationEvent::new(
            InvocationId::new(invocation)?,
            1,
            InvocationEventKind::Terminal { terminal },
        )?],
        archived,
        missing: false,
    })
}

#[test]
fn late_peer_proof_wakes_a_review_with_the_same_entry_and_no_extra_charge() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1000));
    let (id, task_id, _) = start(root.path(), &clock)?;
    let (runtime, peer, control) = open(root.path(), &clock)?;
    runtime.recover()?;
    let owner = context()?;
    let expected_generation = row(&runtime, &id)?.generation;
    let decision = WorkflowDecision::Assess {
        check: "objective".into(),
        reviewer: CAPABILITY.into(),
        sources: vec![task_id.clone()],
        round_limit: 1,
        stall_limit: 1,
        reason: "Review the peer measurement once its result is known".into(),
    };
    let review = control.preview_direction(&owner, &id, expected_generation, &decision)?;
    control.edit(
        &owner,
        "review",
        &id,
        TaskBatch {
            expected_generation,
            changes: vec![TaskChange::Guide {
                decision,
                preview: review.proof,
            }],
        },
    )?;
    let before = row(&runtime, &id)?;
    assert!(runtime.next_assessment(&id)?.is_none());
    let target = runtime.next_peer_lookup()?.ok_or("missing lookup")?;
    let binding = target.binding();
    runtime.observe_peer(&target, success(binding, &binding.invocation, false)?)?;
    let request = runtime.next_assessment(&id)?.ok_or("missing review")?;
    let [TaskChange::Add { definition, .. }] = request.batch.changes.as_slice() else {
        return Err("expected one review".into());
    };
    let (_, json) = definition
        .instructions
        .split_once("bytes): ")
        .ok_or("missing manifest")?;
    let manifest: serde_json::Value = serde_json::from_str(json)?;
    assert_eq!(
        manifest
            .pointer("/observations/0/task")
            .and_then(serde_json::Value::as_str),
        Some(task_id.as_str())
    );
    assert_eq!(
        manifest.pointer("/observations/0/entered"),
        Some(&serde_json::Value::Bool(true))
    );
    assert_eq!(
        manifest.pointer("/observations/0/state"),
        Some(&serde_json::to_value(TaskState::Completed)?)
    );
    let after = row(&runtime, &id)?;
    assert_eq!(after.committed_allowance, before.committed_allowance);
    assert_eq!(after.assessment.get("objective").map(|p| p.rounds), Some(0));
    assert_eq!(peer.calls.load(Ordering::SeqCst), 0);
    assert_eq!(peer.releases.load(Ordering::SeqCst), 1);
    Ok(())
}

#[test]
fn late_planner_success_is_reviewable_but_never_admitted_automatically() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1000));
    let (id, task_id, _) = start_peer(root.path(), &clock, true)?;
    let (runtime, _, _control) = open(root.path(), &clock)?;
    let target = runtime
        .next_peer_lookup()?
        .ok_or("missing planner lookup")?;
    let binding = target.binding();
    runtime.observe_peer(&target, success(binding, &binding.invocation, true)?)?;
    let after = row(&runtime, &id)?;
    let decision = after.admissions.get(&task_id).ok_or("missing review")?;
    assert!(task(&after)?.requires_review(decision));
    assert!(!decision.repair_allowed);
    assert!(runtime.next_model_response(&id, None)?.is_none());
    Ok(())
}

#[test]
fn operator_replays_late_success_without_replacing_uncertainty_or_reopening_redirected_work()
-> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1000));
    let (id, task_id, mut competitor) = start(root.path(), &clock)?;
    let (runtime, peer, _control) = open(root.path(), &clock)?;
    runtime.recover()?;
    let before = row(&runtime, &id)?;
    assert_eq!(before.committed_allowance.duration_ms, Some(100));
    assert_eq!(before.committed_allowance.invocations, Some(1));
    let stale = runtime.peer_lookup(&id, &task_id, before.generation)?;
    guide(
        &runtime,
        &id,
        "redirect",
        WorkflowDecision::Redirect {
            objective: "Calibrate a separate instrument".into(),
            reason: "The sample is obsolete".into(),
            dissent: None,
            carry: Vec::new(),
        },
    )?;
    let binding = stale.binding();
    let proof = || success(binding, &binding.invocation, true);
    assert!(
        runtime
            .reconcile_peer(&stale, proof()?, ACTOR, "stale", OBSERVE)
            .is_err()
    );
    for advance in [0, 1000, 5000] {
        clock.advance(advance)?;
        let due = runtime.next_peer_lookup()?.ok_or("retry absent")?;
        assert_eq!(due.binding(), binding);
        runtime.observe_peer(&due, PeerObservationProof::Pending)?;
        assert!(runtime.next_peer_lookup()?.is_none());
    }
    clock.advance(1000)?;
    assert!(runtime.next_peer_lookup()?.is_none());
    let parked = row(&runtime, &id)?;
    assert_eq!(recovery(task(&parked)?)?.attempts, 3);
    assert!(parked.active_execution_ms > parked.limits.active_execution_ms);
    assert_eq!(task(&parked)?.state, TaskState::Uncertain);
    competitor.owner = "competing-writer".into();
    assert!(matches!(
        peer.store.claim_native_paths(&competitor),
        Err(PersistenceError::NativePathContention)
    ));

    let target = runtime.peer_lookup(&id, &task_id, parked.generation)?;
    let receipt = runtime.reconcile_peer(&target, proof()?, ACTOR, "observe", OBSERVE)?;
    let resolved = row(&runtime, &id)?;
    let old = task(&before)?;
    let new = task(&resolved)?;
    assert_eq!(new.state, TaskState::Completed);
    assert_eq!(new.result, old.result);
    assert_eq!(
        new.frozen.as_ref().ok_or("lost start")?.reports,
        old.frozen.as_ref().ok_or("missing start")?.reports
    );
    assert_eq!(
        new.effective_result()
            .ok_or("missing proof")?
            .terminal
            .status(),
        TerminalStatus::Success
    );
    assert!(
        recovery(new)?
            .resolution
            .as_ref()
            .is_some_and(|resolution| resolution.archived)
    );
    assert_eq!(resolved.active_execution_ms, 7000);
    assert_eq!(resolved.committed_allowance, before.committed_allowance);
    assert!(
        !resolved
            .steering
            .as_ref()
            .ok_or("lost redirect")?
            .permits(new)
    );
    assert_eq!(peer.store.active_workflow_starts()?, 0);
    peer.store.claim_native_paths(&competitor)?;
    assert_eq!(
        runtime.reconcile_peer(
            &target,
            PeerObservationProof::Pending,
            ACTOR,
            "observe",
            OBSERVE
        )?,
        receipt
    );
    assert!(
        runtime
            .reconcile_peer(
                &target,
                proof()?,
                ACTOR,
                "observe",
                br#"{"operation":"changed"}"#
            )
            .is_err()
    );
    assert_eq!(row(&runtime, &id)?.generation, resolved.generation);
    assert!(runtime.tick_due(1)?.is_empty());
    assert_eq!(peer.calls.load(Ordering::SeqCst), 0);
    assert_eq!(peer.releases.load(Ordering::SeqCst), 1);
    Ok(())
}

#[test]
fn repeated_and_foreign_evidence_cannot_overwrite_the_first_resolution() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1000));
    let (id, task_id, _) = start(root.path(), &clock)?;
    let (runtime, peer, _control) = open(root.path(), &clock)?;
    let due = runtime.next_peer_lookup()?.ok_or("lookup absent")?;
    let binding = due.binding();
    runtime.observe_peer(&due, success(binding, &binding.invocation, false)?)?;
    let first = row(&runtime, &id)?;
    let accepted = recovery(task(&first)?)?;
    assert!(accepted.resolution.is_some());
    let target = runtime.peer_lookup(&id, &task_id, first.generation)?;
    runtime.reconcile_peer(
        &target,
        success(binding, &binding.invocation, true)?,
        ACTOR,
        "duplicate",
        OBSERVE,
    )?;
    let same = row(&runtime, &id)?;
    assert_eq!(recovery(task(&same)?)?, accepted);
    let target = runtime.peer_lookup(&id, &task_id, same.generation)?;
    runtime.reconcile_peer(
        &target,
        success(binding, "foreign", false)?,
        ACTOR,
        "foreign",
        OBSERVE,
    )?;
    let disputed = row(&runtime, &id)?;
    let record = recovery(task(&disputed)?)?;
    assert!(record.dispute.is_some());
    assert_eq!(record.resolution, accepted.resolution);
    assert_eq!(task(&disputed)?.state, TaskState::Completed);
    assert!(
        runtime
            .peer_lookup(&id, &task_id, disputed.generation)
            .is_err()
    );
    assert_eq!(peer.calls.load(Ordering::SeqCst), 0);
    assert_eq!(peer.releases.load(Ordering::SeqCst), 1);
    Ok(())
}

#[test]
fn conflicting_digest_before_any_resolution_parks_the_physical_hold() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1000));
    let (id, task_id, claim) = start(root.path(), &clock)?;
    let (runtime, peer, _control) = open(root.path(), &clock)?;
    let due = runtime.next_peer_lookup()?.ok_or("lookup absent")?;
    let digest = blake3::hash(b"competing request").to_string();
    runtime.observe_peer(
        &due,
        PeerObservationProof::Conflict {
            observed_digest: digest.clone(),
        },
    )?;
    let disputed = row(&runtime, &id)?;
    let task = task(&disputed)?;
    assert_eq!(task.state, TaskState::Uncertain);
    assert_eq!(recovery(task)?.dispute.as_ref(), Some(&digest));
    assert!(recovery(task)?.resolution.is_none());
    assert!(runtime.next_peer_lookup()?.is_none());
    assert!(
        runtime
            .peer_lookup(&id, &task_id, disputed.generation)
            .is_err()
    );
    assert_eq!(
        peer.store.native_path_claim(&claim.owner)?.as_ref(),
        Some(&claim)
    );
    assert_eq!(peer.calls.load(Ordering::SeqCst), 0);
    assert_eq!(peer.releases.load(Ordering::SeqCst), 0);
    Ok(())
}
