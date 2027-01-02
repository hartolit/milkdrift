//! Immutable model bytes are consumed by production control, including refusal and replay.
#[path = "model_admission/assessment.rs"]
mod assessment;
#[path = "model_admission/authoring.rs"]
mod authoring;
#[path = "model_admission/capacity.rs"]
mod capacity;
#[path = "model_admission/grant.rs"]
mod grant;
#[path = "model_admission/legacy.rs"]
mod legacy;
#[path = "model_admission/plans.rs"]
mod plans;
#[cfg(unix)]
#[path = "model_admission/projects.rs"]
mod projects;
#[path = "model_admission/steering.rs"]
mod steering;
#[path = "model_admission/uncertain.rs"]
mod uncertain;
use milkdrift_authority::{
    ActorRef, AuthorityBudget, AuthorityDecisionSnapshot, AuthorityError, AuthorityEvaluator,
    AuthorityOperation, AuthorityRequest, DecisionReasonCode, GrantDigest, GrantId, PolicyId,
};
use milkdrift_blueprint::{
    TaskActionPolicy, TaskBatch, TaskChange, TaskDefinition, TaskId, TaskInputBinding,
    TaskInputValue, TaskTool, WorkflowCreate, WorkflowId,
};
use milkdrift_capability::{
    AdmissionBound, BoundedJson, CancellationAcknowledgement, CancellationRequest,
    CapabilityDescriptorDocument, CapabilityRequirement, InvocationAdmissionEnvelope,
    InvocationEvent, InvocationEventKind, InvocationFailure, InvocationTerminal, OperationId,
    ResolvedCapabilitySnapshot, SideEffectClass, TerminalStatus,
};
use milkdrift_capability_host::{
    AdapterExecutionContext, CapabilityHost, CapabilitySelectionPolicy, HostConfig,
    InvocationDataAccess, MaterializationLimits, StoreInvocationDataAccess,
};
use milkdrift_control::{ActorAuthorityContext, TaskControlService};
use milkdrift_model::{FinishReason, ModelResponse, ModelResponseDocument, Usage};
use milkdrift_persistence::{
    ArtifactReadAuthority, EvidenceId, PersistenceError, StorageFailureClass, WorkflowCommit,
    WorkflowStore,
};
use milkdrift_redb_store::{
    FaultInjector, FaultPoint, RedbStore, RedbStoreConfig, injected_failure,
};
use milkdrift_runtime::{
    CommandAuthorityClaim, DeterministicExecutor, ExecutionDispatch, ExecutorError,
    ModelAdmissionStatus, PreparedExecution, ResolvedCapability, SequentialIdGenerator,
    SystemBoundaryClock, TaskExecutor, TaskRuntime,
};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
type AfterEntry = Box<dyn FnOnce() -> Result<(), ExecutorError> + Send>;

struct Scoped;
impl AuthorityEvaluator for Scoped {
    fn evaluate(
        &self,
        request: &AuthorityRequest,
    ) -> Result<AuthorityDecisionSnapshot, AuthorityError> {
        FixtureGrant::default().evaluate(request)
    }
}

struct FixtureGrant {
    paths: Vec<milkdrift_authority::FilesystemScope>,
    invocations: u64,
    duration_ms: Option<u64>,
}

impl Default for FixtureGrant {
    fn default() -> Self {
        Self {
            paths: Vec::new(),
            invocations: 128,
            duration_ms: None,
        }
    }
}

impl AuthorityEvaluator for FixtureGrant {
    fn evaluate(
        &self,
        request: &AuthorityRequest,
    ) -> Result<AuthorityDecisionSnapshot, AuthorityError> {
        let deny = request.operation == AuthorityOperation::InvokeCapability
            && request
                .resources
                .filesystem
                .iter()
                .any(|path| !self.paths.contains(path));
        AuthorityDecisionSnapshot::from_evaluation(
            PolicyId::new("test.model-control")?,
            1,
            request.clone(),
            vec![if deny {
                DecisionReasonCode::Revoked
            } else {
                DecisionReasonCode::Allowed
            }],
            AuthorityBudget {
                invocations: Some(self.invocations),
                duration_ms: self.duration_ms,
                artifact_bytes: Some(16_777_216),
                concurrency: Some(64),
                ..AuthorityBudget::default()
            },
            SideEffectClass::Unknown,
        )
    }
}

#[derive(Default)]
struct Fault(Mutex<Option<(FaultPoint, bool)>>);
impl FaultInjector for Fault {
    fn check(&self, point: FaultPoint) -> Result<(), PersistenceError> {
        let mut state = self.0.lock().map_err(|_| injected_failure(point))?;
        if let Some((armed, capacity)) = *state
            && armed == point
        {
            *state = None;
            return Err(if capacity {
                PersistenceError::Storage {
                    class: StorageFailureClass::ResourceExhausted,
                    message: "fixture receipt capacity exhausted".into(),
                }
            } else {
                injected_failure(point)
            });
        }
        Ok(())
    }
}

struct ResponseExecutor {
    resolver: DeterministicExecutor,
    quote_duration: bool,
    native: CapabilityHost,
    data: Arc<StoreInvocationDataAccess>,
    response: Mutex<Option<ModelResponse>>,
    publish_text: AtomicBool,
    publish_check: AtomicBool,
    failure: Mutex<Option<InvocationFailure>>,
    preparation_contested: AtomicBool,
    uncertain: AtomicBool,
    after_entry: Mutex<Option<AfterEntry>>,
}
impl TaskExecutor for ResponseExecutor {
    fn model_budget(
        &self,
        _model: &ResolvedCapabilitySnapshot,
        _processes: &[ResolvedCapabilitySnapshot],
        maximum_calls: u32,
        _attached: bool,
    ) -> Option<InvocationAdmissionEnvelope> {
        self.quote_duration.then(|| {
            // One second per provider turn, including the first request.
            let maximum_ms = (u64::from(maximum_calls) + 1) * 1_000;
            InvocationAdmissionEnvelope::not_applicable()
                .with_execution_duration_ms(AdmissionBound::Bounded(maximum_ms))
        })
    }

    fn pin_project_paths(
        &self,
        binding: &milkdrift_blueprint::TaskProjectBinding,
    ) -> Result<Vec<milkdrift_blueprint::TaskProjectFolder>, ExecutorError> {
        self.native.pin_project_paths(binding)
    }

    fn resolve(
        &self,
        requirement: &CapabilityRequirement,
        now: u64,
    ) -> Result<ResolvedCapability, ExecutorError> {
        #[cfg(unix)]
        if requirement.operation().as_str() == "workspace.execute" {
            return projects::worker_resolver()
                .map_err(|error| ExecutorError::BoundaryBeforeEntry(error.to_string()))?
                .resolve(requirement, now);
        }
        #[cfg(unix)]
        if requirement
            .exact_capability()
            .is_some_and(|id| id.as_str() == projects::ASSISTANT)
        {
            return projects::assistant_resolver()
                .map_err(|error| ExecutorError::BoundaryBeforeEntry(error.to_string()))?
                .resolve(requirement, now);
        }
        self.resolver.resolve(requirement, now)
    }
    fn prepare_exact_entry<'a>(
        &'a self,
        dispatch: &ExecutionDispatch,
    ) -> Result<PreparedExecution<'a>, ExecutorError> {
        if self.preparation_contested.swap(false, Ordering::SeqCst) {
            return Err(ExecutorError::Overloaded(
                "another worker may own this invocation".into(),
            ));
        }
        let response = self
            .response
            .lock()
            .map_err(|_| ExecutorError::BoundaryBeforeEntry("fixture lock unavailable".into()))?
            .clone()
            .ok_or_else(|| ExecutorError::BoundaryBeforeEntry("fixture response absent".into()))?;
        let calls = if dispatch.task_tools().is_empty() {
            0
        } else {
            dispatch.maximum_tool_calls()
        };
        let envelope = self
            .model_budget(
                dispatch.resolution(),
                &[],
                calls,
                dispatch.project_binding().is_some(),
            )
            .unwrap_or_else(InvocationAdmissionEnvelope::not_applicable);
        Ok(PreparedExecution::new(
            dispatch,
            envelope,
            move |dispatch, reporter| {
                let after_entry = self
                    .after_entry
                    .lock()
                    .map_err(|_| {
                        ExecutorError::BoundaryAfterEntry("fixture callback unavailable".into())
                    })?
                    .take();
                if let Some(after_entry) = after_entry {
                    after_entry()?;
                }
                let failure = self
                    .failure
                    .lock()
                    .map_err(|_| {
                        ExecutorError::BoundaryAfterEntry("fixture failure unavailable".into())
                    })?
                    .take();
                if let Some(failure) = failure {
                    reporter.invocation(InvocationEvent::new(
                        dispatch.request().invocation().clone(),
                        1,
                        InvocationEventKind::Terminal {
                            terminal: InvocationTerminal::new(
                                TerminalStatus::Failure,
                                Vec::new(),
                                Some(failure),
                                None,
                                SideEffectClass::None,
                            )?,
                        },
                    )?)?;
                    return Ok(());
                }
                let fail = |error: Box<dyn std::error::Error>| {
                    ExecutorError::BoundaryAfterEntry(error.to_string())
                };
                let context = AdapterExecutionContext::from_dispatch(dispatch)
                    .map_err(|error| fail(Box::new(error)))?;
                let document = ModelResponseDocument::new(response);
                let bytes = document
                    .to_canonical_json()
                    .map_err(|error| fail(Box::new(error)))?;
                let mut publications = vec![(
                    "model_response",
                    "application/vnd.milkdrift.model-response.v1+json",
                    bytes.as_slice(),
                )];
                if self.publish_text.load(Ordering::SeqCst) && !document.body().text().is_empty() {
                    publications.push((
                        "final_text",
                        "text/plain",
                        document.body().text().as_bytes(),
                    ));
                }
                // Simulate the host's independent publication. A provider
                // reply cannot toggle this fixture or provide the receipt.
                if dispatch.project_check() && self.publish_check.load(Ordering::SeqCst) {
                    publications.push((
                        milkdrift_capability::PROJECT_CHECK,
                        milkdrift_capability::PROJECT_CHECK_MEDIA,
                        br#"{"schema_version":1,"status":"passed","call":1,"result":{"identity":"fixture","digest":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","media_type":"application/json","size_bytes":2}}"#,
                    ));
                }
                let mut outputs = Vec::new();
                let mut sequence = 1;
                for (name, media, content) in publications {
                    let reference = self
                        .data
                        .publish_bytes(
                            &context,
                            dispatch.request(),
                            name,
                            media,
                            content,
                            MaterializationLimits {
                                max_files: 1,
                                max_file_bytes: 2_097_152,
                                max_total_bytes: 2_097_152,
                                max_path_bytes: 4096,
                                max_directory_depth: 8,
                                chunk_bytes: 262_144,
                            },
                        )
                        .map_err(|error| fail(Box::new(error)))?;
                    reporter.invocation(InvocationEvent::new(
                        dispatch.request().invocation().clone(),
                        sequence,
                        InvocationEventKind::Output {
                            name: name.into(),
                            reference: reference.clone(),
                        },
                    )?)?;
                    outputs.push(reference);
                    sequence += 1;
                }
                if self.uncertain.load(Ordering::SeqCst) {
                    return Err(ExecutorError::BoundaryAfterEntry(
                        "fixture lost terminal report".into(),
                    ));
                }
                reporter.invocation(InvocationEvent::new(
                    dispatch.request().invocation().clone(),
                    sequence,
                    InvocationEventKind::Terminal {
                        terminal: InvocationTerminal::new(
                            TerminalStatus::Success,
                            outputs,
                            None,
                            None,
                            SideEffectClass::None,
                        )?,
                    },
                )?)?;
                Ok(())
            },
        ))
    }

    fn cancel(
        &self,
        request: &CancellationRequest,
    ) -> Result<CancellationAcknowledgement, ExecutorError> {
        self.resolver.cancel(request)
    }
}

struct Fixture {
    store: Arc<RedbStore>,
    runtime: Arc<TaskRuntime>,
    executor: Arc<ResponseExecutor>,
    control: Arc<TaskControlService>,
    faults: Arc<Fault>,
}
impl Fixture {
    fn open(path: &Path) -> TestResult<Self> {
        Self::with_time(
            path,
            Arc::new(SystemBoundaryClock),
            RedbStoreConfig::new(path),
        )
    }

    fn with_time(
        path: &Path,
        clock: Arc<dyn milkdrift_runtime::BoundaryClock>,
        config: RedbStoreConfig,
    ) -> TestResult<Self> {
        Self::with_instance(path, clock, config, "model-control")
    }

    fn with_instance(
        path: &Path,
        clock: Arc<dyn milkdrift_runtime::BoundaryClock>,
        config: RedbStoreConfig,
        instance: &str,
    ) -> TestResult<Self> {
        Self::with_grant(path, clock, config, instance, FixtureGrant::default())
    }

    fn with_grant(
        path: &Path,
        clock: Arc<dyn milkdrift_runtime::BoundaryClock>,
        config: RedbStoreConfig,
        instance: &str,
        grant: FixtureGrant,
    ) -> TestResult<Self> {
        let faults = Arc::new(Fault::default());
        let store = Arc::new(RedbStore::open_with_config(
            config.with_fault_injector(faults.clone()),
        )?);
        let descriptor = CapabilityDescriptorDocument::from_json(include_bytes!(
            "../../capability/tests/fixtures/descriptor-v1.json"
        ))?;
        let native = CapabilityHost::new(
            HostConfig {
                max_registrations: 1,
                max_generations_per_capability: 1,
                max_concurrent_per_generation: 1,
                observation_stale_after_ms: 100,
            },
            CapabilitySelectionPolicy::priorities(BTreeMap::new()),
        )?;
        native.install_native_path_store(store.clone(), vec![path.canonicalize()?])?;
        let executor = Arc::new(ResponseExecutor {
            native,
            resolver: DeterministicExecutor::new(descriptor.body().clone()),
            quote_duration: grant.duration_ms.is_some(),
            data: Arc::new(StoreInvocationDataAccess::new(
                store.clone(),
                path.join("materialized"),
                ArtifactReadAuthority::Authorized {
                    actor: ActorRef::new("test:reader")?,
                    evidence: EvidenceId::new("test-model-read")?,
                },
            )?),
            response: Mutex::new(None),
            publish_text: AtomicBool::new(false),
            publish_check: AtomicBool::new(false),
            failure: Mutex::new(None),
            preparation_contested: AtomicBool::new(false),
            uncertain: AtomicBool::new(false),
            after_entry: Mutex::new(None),
        });
        let authority = Arc::new(grant);
        let runtime = Arc::new(
            TaskRuntime::new(
                store.clone(),
                executor.clone(),
                authority.clone(),
                clock.clone(),
                Arc::new(SequentialIdGenerator::new(instance, 1)?),
            )
            .with_planning_project(TaskControlService::planning_project(store.clone()))
            .with_maximum_active_tasks(64)?,
        );
        let control = Arc::new(
            TaskControlService::new(runtime.clone(), authority, clock, store.clone())
                .with_projects(store.clone())
                .with_methods(store.clone()),
        );
        Ok(Self {
            store,
            runtime,
            executor,
            control,
            faults,
        })
    }
    fn start(
        &self,
        repair: bool,
    ) -> TestResult<(WorkflowId, TaskId, ExecutionDispatch, TaskDefinition)> {
        self.start_with_inputs(repair, BTreeMap::new())
    }
    fn start_with_inputs(
        &self,
        repair: bool,
        inputs: BTreeMap<String, TaskInputBinding>,
    ) -> TestResult<(WorkflowId, TaskId, ExecutionDispatch, TaskDefinition)> {
        let definition: TaskDefinition = serde_json::from_value(
            serde_json::json!({"title":"Plan work","instructions":"Return the next structured batch","inputs":inputs,"capability":CapabilityRequirement::new(OperationId::new("model.generate")?),"actions":TaskActionPolicy { automatic_repair:repair, require_project_check:false }}),
        )?;
        let create: WorkflowCreate = serde_json::from_value(
            serde_json::json!({"title":"Automatic admission","tasks":[{"alias":"planner","definition":definition}]}),
        )?;
        let receipt = self.control.create(&actor()?, "create-model", create)?;
        let dispatch = self.runtime.tick(1)?.pop().ok_or("source did not start")?;
        let source = TaskId::new(dispatch.node().as_str())?;
        Ok((receipt.workflow, source, dispatch, definition))
    }
    fn respond(
        &self,
        dispatch: ExecutionDispatch,
        text: &str,
        structured: Option<serde_json::Value>,
    ) -> TestResult {
        self.respond_with_finish(dispatch, text, structured, FinishReason::Stop)
    }
    fn respond_with_finish(
        &self,
        dispatch: ExecutionDispatch,
        text: &str,
        structured: Option<serde_json::Value>,
        finish: FinishReason,
    ) -> TestResult {
        *self
            .executor
            .response
            .lock()
            .map_err(|_| "fixture lock poisoned")? = Some(ModelResponse::new(
            text.to_owned(),
            structured.map(BoundedJson::new).transpose()?,
            Vec::new(),
            finish,
            Usage {
                input_units: None,
                output_units: None,
                cached_input_units: None,
                cost_micros: None,
                currency: None,
            },
            BTreeMap::new(),
        )?);
        self.runtime.execute(dispatch)?;
        Ok(())
    }
    fn process(&self) -> Result<(), milkdrift_control::ControlError> {
        self.control.process_model_admissions(self.store.as_ref())
    }
    fn generation(&self, workflow: &WorkflowId, source: &TaskId) -> TestResult<u64> {
        Ok(self
            .runtime
            .workflow(workflow)?
            .ok_or("workflow absent")?
            .tasks
            .get(source)
            .and_then(|task| task.frozen.as_ref())
            .ok_or("frozen source absent")?
            .accepted_generation)
    }
}
fn actor() -> TestResult<ActorAuthorityContext> {
    Ok(ActorAuthorityContext::new(
        ActorRef::new("human:model-author")?,
        CommandAuthorityClaim::new(
            GrantId::new("grant:model-author")?,
            1,
            GrantDigest::new(format!("b3_{}", "0".repeat(64)))?,
            0,
        )?,
    ))
}

#[test]
fn ordinary_proposals_neither_offer_nor_accept_continue() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let (workflow, source, dispatch, _) = fixture.start(false)?;
    let request = serde_json::to_string(dispatch.request().inputs())?;
    assert!(request.contains("question"));
    assert!(!request.contains("continue"));
    let batch = TaskBatch {
        expected_generation: fixture.generation(&workflow, &source)?,
        changes: vec![TaskChange::Continue],
    };
    fixture.respond(dispatch, "Resume", Some(serde_json::to_value(batch)?))?;
    fixture.process()?;
    let record = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("workflow absent")?;
    assert_eq!(
        record
            .admissions
            .get(&source)
            .ok_or("admission absent")?
            .status,
        ModelAdmissionStatus::Rejected
    );
    assert_eq!(record.admitted_model_batches, 0);
    Ok(())
}

#[test]
fn model_rejection_requires_open_attempts_but_skips_unrelated_queued_tasks() -> TestResult {
    for open in [false, true] {
        reject_with_unreadable_neighbor(open)?;
    }
    Ok(())
}

fn reject_with_unreadable_neighbor(open: bool) -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let (workflow, source, dispatch, mut definition) = fixture.start(false)?;
    fixture.respond(dispatch, "no structured actions", None)?;
    let mut snapshot = fixture
        .store
        .workflow(&workflow)?
        .ok_or("missing snapshot")?;
    definition.actions = None;
    fixture.control.edit(
        &actor()?,
        "add-neighbor",
        &workflow,
        TaskBatch {
            expected_generation: snapshot.generation,
            changes: vec![TaskChange::Add {
                alias: TaskId::new("other")?,
                definition,
            }],
        },
    )?;
    if open {
        let start = fixture
            .runtime
            .tick(1)?
            .pop()
            .ok_or("missing neighbor start")?;
        assert_ne!(start.node().as_str(), source.as_str());
    }
    let record = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("missing workflow")?;
    let neighbor = record
        .tasks
        .values()
        .find(|task| task.id != source)
        .ok_or("missing neighbor")?;
    let mut unreadable = serde_json::to_value(neighbor)?;
    unreadable
        .as_object_mut()
        .ok_or("missing task")?
        .remove("state")
        .ok_or("missing state")?;
    snapshot = fixture
        .store
        .workflow(&workflow)?
        .ok_or("missing snapshot")?;
    snapshot.generation = record
        .generation
        .checked_add(1)
        .ok_or("generation overflow")?;
    snapshot
        .document
        .as_object_mut()
        .ok_or("missing metadata")?
        .insert("generation".into(), snapshot.generation.into());
    fixture.store.commit_workflow(WorkflowCommit {
        method_activation: None,
        project_guard: None,
        project_id: None,
        expected_generation: Some(record.generation),
        snapshot,
        task_rows: BTreeMap::from([(neighbor.id.clone(), unreadable)]),
        lineage_changes: Default::default(),
        input_bindings: Vec::new(),
        command: None,
    })?;
    let selected = fixture
        .runtime
        .next_model_response(&workflow, None)?
        .ok_or("missing response")?;
    assert_eq!(selected.task.id, source);
    assert_eq!(selected.admission.status, ModelAdmissionStatus::Pending);
    assert!(fixture.runtime.workflow(&workflow).is_err());
    if open {
        // A refusal can stop work. It must still account for every open start.
        assert!(fixture.process().is_err());
    } else {
        fixture.process()?;
        assert!(
            fixture
                .runtime
                .next_model_response(&workflow, None)?
                .is_none()
        );
        let record = fixture
            .runtime
            .task_window(&workflow, milkdrift_runtime::TaskSelection::One(&source))?
            .ok_or("missing decision")?;
        assert_eq!(
            record
                .admissions
                .get(&source)
                .ok_or("missing rejection")?
                .status,
            ModelAdmissionStatus::Rejected
        );
        assert!(record.header.activity.wait_question.is_some());
        assert!(fixture.runtime.workflow(&workflow).is_err());
    }
    assert_eq!(
        fixture
            .store
            .workflow_header(&workflow)?
            .ok_or("missing header")?
            .generation,
        selected
            .generation
            .checked_add(u64::from(!open))
            .ok_or("generation overflow")?
    );
    Ok(())
}

#[test]
fn production_control_reads_saved_structured_response_after_restart_exactly_once() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let (workflow, source, dispatch, mut definition) = fixture.start(false)?;
    definition.actions = None;
    let batch = TaskBatch {
        expected_generation: fixture.generation(&workflow, &source)?,
        changes: vec![TaskChange::Add {
            alias: TaskId::new("research")?,
            definition,
        }],
    };
    fixture.respond(
        dispatch,
        "proposed research",
        Some(serde_json::to_value(batch)?),
    )?;
    let before = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("workflow absent")?;
    let response = before
        .admissions
        .get(&source)
        .ok_or("pending absent")?
        .response
        .clone();
    assert_eq!(
        before
            .admissions
            .get(&source)
            .ok_or("pending absent")?
            .status,
        ModelAdmissionStatus::Pending
    );
    drop(fixture);
    let fixture = Fixture::open(root.path())?;
    fixture.runtime.recover()?;
    fixture.process()?;
    let accepted = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("workflow absent")?;
    let admission = accepted.admissions.get(&source).ok_or("admission absent")?;
    assert_eq!(accepted.tasks.len(), 2);
    assert_eq!(accepted.admitted_model_batches, 1);
    assert_eq!(admission.status, ModelAdmissionStatus::Accepted);
    assert_eq!(admission.response, response);
    let aliases = admission.aliases.clone();
    fixture.process()?;
    let replay = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("workflow absent")?;
    assert_eq!(replay.tasks.len(), 2);
    assert_eq!(replay.admitted_model_batches, 1);
    assert_eq!(
        replay
            .admissions
            .get(&source)
            .ok_or("admission absent")?
            .aliases,
        aliases
    );
    Ok(())
}

#[test]
fn malicious_text_and_out_of_grant_tool_batches_never_create_partial_work() -> TestResult {
    for structured in [false, true] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let (workflow, source, dispatch, mut definition) = fixture.start(false)?;
        definition.actions = None;
        definition.tools = vec![TaskTool::WriteFile];
        definition.paths = vec![milkdrift_blueprint::TaskPathAccess {
            path: root.path().to_string_lossy().into_owned(),
            write: true,
        }];
        let batch = TaskBatch {
            expected_generation: fixture.generation(&workflow, &source)?,
            changes: vec![
                TaskChange::BindInput {
                    name: "must-not-be-accepted".into(),
                    value: milkdrift_blueprint::TaskInputValue::Text {
                        text: "partial".into(),
                    },
                },
                TaskChange::Add {
                    alias: TaskId::new("forbidden")?,
                    definition,
                },
            ],
        };
        let value = serde_json::to_value(batch)?;
        fixture.respond(
            dispatch,
            &value.to_string(),
            structured.then_some(value.clone()),
        )?;
        fixture.process()?;
        let result = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("workflow absent")?;
        assert_eq!(result.tasks.len(), 1);
        assert!(!result.inputs.contains_key("must-not-be-accepted"));
        assert_eq!(result.admitted_model_batches, 0);
        assert_eq!(
            result
                .admissions
                .get(&source)
                .ok_or("admission absent")?
                .status,
            ModelAdmissionStatus::Rejected
        );
        assert!(
            !result
                .admissions
                .get(&source)
                .ok_or("admission absent")?
                .repair_allowed
        );
        fixture.process()?;
        assert_eq!(
            fixture
                .runtime
                .workflow(&workflow)?
                .ok_or("workflow absent")?
                .rejected_responses,
            1
        );
    }
    Ok(())
}

#[test]
fn malformed_output_is_the_only_reason_to_try_format_feedback() -> TestResult {
    for (malformed, change_before_refusal) in [(false, true), (true, true), (true, false)] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let (workflow, source, dispatch, _) = fixture.start(true)?;
        let proposed = serde_json::to_value(TaskBatch {
            expected_generation: fixture.generation(&workflow, &source)?,
            changes: vec![TaskChange::BindInput {
                name: "brief".into(),
                value: TaskInputValue::Text {
                    text: "Restore the original subject".into(),
                },
            }],
        })?;
        fixture.respond(dispatch, "old plan", (!malformed).then_some(proposed))?;
        if !change_before_refusal {
            fixture.process()?;
            assert!(
                fixture
                    .runtime
                    .next_model_response(&workflow, None)?
                    .ok_or("missing feedback opportunity")?
                    .admission
                    .repair_allowed
            );
        }
        let before = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("missing workflow")?;
        fixture.control.edit(
            &actor()?,
            "change-brief",
            &workflow,
            TaskBatch {
                expected_generation: before.generation,
                changes: vec![TaskChange::BindInput {
                    name: "brief".into(),
                    value: TaskInputValue::Text {
                        text: "Review a different subject".into(),
                    },
                }],
            },
        )?;
        fixture.process()?;
        fixture.process()?;
        let held = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("missing workflow")?;
        let proposal = held.admissions.get(&source).ok_or("missing refusal")?;
        assert_eq!(proposal.status, ModelAdmissionStatus::Rejected);
        assert!(!proposal.repair_allowed);
        assert!(proposal.receipt_key.is_none());
        assert_eq!(held.tasks.len(), 1);
        assert_eq!(
            held.inputs.get("brief"),
            Some(&TaskInputValue::Text {
                text: "Review a different subject".into()
            })
        );
        assert!(fixture.runtime.tick(1)?.is_empty());
    }
    Ok(())
}

#[test]
fn feedback_storage_faults_retry_the_same_response_without_disabling_or_duplicating_repair()
-> TestResult {
    for point in [
        FaultPoint::BeforeCommandCommit,
        FaultPoint::AfterCommandCommit,
    ] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let (workflow, source, dispatch, _) = fixture.start(true)?;
        fixture.respond(
            dispatch,
            "invalid action shape",
            Some(serde_json::json!({"not":"a task batch"})),
        )?;
        fixture.process()?;
        *fixture.faults.0.lock().map_err(|_| "fault lock poisoned")? = Some((point, false));
        assert!(fixture.process().is_err());
        let interrupted = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("workflow absent")?;
        let admission = interrupted
            .admissions
            .get(&source)
            .ok_or("admission absent")?;
        if point == FaultPoint::BeforeCommandCommit {
            assert_eq!(admission.status, ModelAdmissionStatus::Rejected);
            assert!(admission.repair_allowed);
            assert_eq!(interrupted.tasks.len(), 1);
        } else {
            assert_eq!(admission.status, ModelAdmissionStatus::Repaired);
            assert_eq!(interrupted.tasks.len(), 2);
        }
        drop(fixture);
        let fixture = Fixture::open(root.path())?;
        fixture.process()?;
        fixture.process()?;
        let recovered = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("workflow absent")?;
        assert_eq!(recovered.tasks.len(), 2);
        assert_eq!(recovered.admitted_model_batches, 1);
        assert_eq!(
            recovered
                .admissions
                .get(&source)
                .ok_or("admission absent")?
                .status,
            ModelAdmissionStatus::Repaired
        );
    }
    Ok(())
}

#[test]
fn storage_capacity_refuses_impossible_actions_but_preserves_committed_admissions() -> TestResult {
    for repair in [false, true] {
        for point in [
            FaultPoint::BeforeCommandCommit,
            FaultPoint::AfterCommandCommit,
        ] {
            let root = tempfile::tempdir()?;
            let fixture = Fixture::open(root.path())?;
            let (workflow, source, dispatch, _) = fixture.start(true)?;
            let structured = if repair {
                serde_json::json!({"not":"a task batch"})
            } else {
                serde_json::to_value(TaskBatch {
                    expected_generation: fixture.generation(&workflow, &source)?,
                    changes: vec![TaskChange::Wait {
                        question: "Review the result".into(),
                    }],
                })?
            };
            fixture.respond(dispatch, "result", Some(structured))?;
            if repair {
                fixture.process()?;
            }
            *fixture.faults.0.lock().map_err(|_| "fault lock poisoned")? = Some((point, true));
            fixture.process()?;
            let record = fixture
                .runtime
                .workflow(&workflow)?
                .ok_or("workflow absent")?;
            let admission = record.admissions.get(&source).ok_or("admission absent")?;
            if point == FaultPoint::BeforeCommandCommit {
                assert_eq!(admission.status, ModelAdmissionStatus::Rejected);
                assert!(!admission.repair_allowed);
                assert_eq!(record.admitted_model_batches, 0);
                assert_eq!(record.tasks.len(), 1);
                assert!(
                    record
                        .wait_question
                        .as_deref()
                        .is_some_and(|reason| reason.contains("capacity"))
                );
            } else {
                assert_eq!(
                    admission.status,
                    if repair {
                        ModelAdmissionStatus::Repaired
                    } else {
                        ModelAdmissionStatus::Accepted
                    }
                );
                assert_eq!(record.admitted_model_batches, 1);
                assert_eq!(record.tasks.len(), if repair { 2 } else { 1 });
            }
            fixture.process()?;
            assert_eq!(
                fixture
                    .runtime
                    .workflow(&workflow)?
                    .ok_or("workflow absent")?,
                record
            );
        }
    }
    Ok(())
}

#[test]
fn uncertain_responses_do_not_starve_later_settled_admissions() -> TestResult {
    let root = tempfile::tempdir()?;
    // All 32 unresolved clocks keep accumulating in production. Keep this fairness
    // case independent of machine load and the separate elapsed-time stop tests.
    struct FixedStoreTime;
    impl milkdrift_redb_store::StoreClock for FixedStoreTime {
        fn now(&self) -> Result<milkdrift_persistence::TimestampMillis, PersistenceError> {
            Ok(milkdrift_persistence::TimestampMillis::new(1_000))
        }
    }
    let fixture = Fixture::with_time(
        root.path(),
        Arc::new(milkdrift_runtime::ManualClock::new(1_000)),
        RedbStoreConfig::new(root.path()).with_clock(Arc::new(FixedStoreTime)),
    )?;
    let definition: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title":"Return actions", "instructions":"Return a structured batch",
        "capability":CapabilityRequirement::new(OperationId::new("model.generate")?),
        "actions":{"automatic_repair":false}
    }))?;
    let tasks = (0..32)
        .map(|index| serde_json::json!({"alias":format!("source_{index}"),"definition":definition}))
        .collect::<Vec<_>>();
    let mut create: WorkflowCreate =
        serde_json::from_value(serde_json::json!({"title":"Admission fairness","tasks":tasks}))?;
    create.limits.concurrent_tasks = 64;
    let created = fixture.control.create(&actor()?, "fairness", create)?;
    let before = fixture
        .runtime
        .workflow(&created.workflow)?
        .ok_or("workflow absent")?;
    fixture.control.edit(
        &actor()?,
        "add-last",
        &created.workflow,
        TaskBatch {
            expected_generation: before.generation,
            changes: vec![TaskChange::Add {
                alias: TaskId::new("last")?,
                definition,
            }],
        },
    )?;
    let mut dispatches = fixture.runtime.tick(32)?;
    dispatches.extend(fixture.runtime.tick(1)?);
    assert_eq!(dispatches.len(), 33);
    dispatches.sort_by(|left, right| left.node().cmp(right.node()));
    let settled = dispatches.pop().ok_or("last source absent")?;
    let settled_id = TaskId::new(settled.node().as_str())?;
    fixture.executor.uncertain.store(true, Ordering::SeqCst);
    for dispatch in dispatches {
        fixture.respond(dispatch, "terminal evidence unavailable", None)?;
    }
    fixture.executor.uncertain.store(false, Ordering::SeqCst);
    fixture.respond(settled, "completed without structured actions", None)?;
    let before = fixture
        .runtime
        .workflow(&created.workflow)?
        .ok_or("workflow absent")?;
    assert_eq!(before.admissions.len(), 33);
    let selected = fixture
        .runtime
        .next_model_response(&created.workflow, None)?
        .ok_or("later response was skipped")?;
    assert_eq!(selected.task.id, settled_id);
    assert_eq!(selected.generation, before.generation);
    assert!(
        fixture
            .runtime
            .next_model_response(&created.workflow, Some(&settled_id))?
            .is_none()
    );
    assert_eq!(
        before
            .tasks
            .values()
            .filter(|task| task.state == milkdrift_runtime::TaskState::Uncertain)
            .count(),
        32
    );
    fixture.process()?;
    let after = fixture
        .runtime
        .workflow(&created.workflow)?
        .ok_or("workflow absent")?;
    assert_eq!(
        after
            .admissions
            .get(&settled_id)
            .ok_or("settled admission absent")?
            .status,
        ModelAdmissionStatus::Rejected
    );
    assert_eq!(
        after
            .admissions
            .values()
            .filter(|admission| admission.status == ModelAdmissionStatus::Pending)
            .count(),
        32
    );
    assert_eq!(after.rejected_responses, 1);
    Ok(())
}

#[test]
fn explicit_wait_survives_rejection_and_restart_until_authorized_continuation() -> TestResult {
    for wait_during_entry in [true, false] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let (workflow, source, dispatch, _) = fixture.start(true)?;
        let pause = {
            let runtime = fixture.runtime.clone();
            let control = fixture.control.clone();
            let workflow = workflow.clone();
            move || -> Result<(), ExecutorError> {
                let pause = || -> TestResult {
                    let record = runtime.workflow(&workflow)?.ok_or("workflow absent")?;
                    control.edit(
                        &actor()?,
                        "explicit-wait",
                        &workflow,
                        TaskBatch {
                            expected_generation: record.generation,
                            changes: vec![TaskChange::Wait {
                                question: "Review before any further work".into(),
                            }],
                        },
                    )?;
                    Ok(())
                };
                pause().map_err(|error| ExecutorError::BoundaryAfterEntry(error.to_string()))
            }
        };
        if wait_during_entry {
            *fixture
                .executor
                .after_entry
                .lock()
                .map_err(|_| "fixture lock poisoned")? = Some(Box::new(pause));
        } else {
            fixture.respond(
                dispatch.clone(),
                "invalid actions",
                Some(serde_json::json!({"invalid":true})),
            )?;
            fixture.process()?;
            pause()?;
            drop(pause);
        }
        if wait_during_entry {
            fixture.respond(
                dispatch,
                "invalid actions",
                Some(serde_json::json!({"invalid":true})),
            )?;
        }
        fixture.process()?;
        fixture
            .runtime
            .refuse_model_repair(&workflow, &source, "a pause won the race")?;
        let paused = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("workflow absent")?;
        assert_eq!(
            paused.pause.as_ref().map(|p| p.question.as_str()),
            Some("Review before any further work")
        );
        assert_eq!(paused.model_admission_wait.as_ref(), Some(&source));
        assert_eq!(paused.tasks.len(), 1);
        assert_eq!(paused.rejected_responses, 1);
        assert!(
            paused
                .admissions
                .get(&source)
                .ok_or("admission absent")?
                .repair_allowed
        );
        drop(fixture);
        let fixture = Fixture::open(root.path())?;
        fixture.process()?;
        assert!(fixture.runtime.tick(1)?.is_empty());
        assert_eq!(
            fixture
                .runtime
                .workflow(&workflow)?
                .ok_or("workflow absent")?,
            paused
        );
        fixture.control.edit(
            &actor()?,
            "explicit-continue",
            &workflow,
            TaskBatch {
                expected_generation: paused.generation,
                changes: vec![TaskChange::Resume {
                    pause_generation: paused.pause.ok_or("pause absent")?.generation,
                }],
            },
        )?;
        fixture.process()?;
        let resumed = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("workflow absent")?;
        assert_eq!(resumed.tasks.len(), 2);
        assert_eq!(resumed.rejected_responses, 1);
        assert_eq!(resumed.admitted_model_batches, 1);
        fixture.verify_import(&workflow)?;
        assert_eq!(resumed.model_admission_wait, None);
        assert_eq!(resumed.wait_question, None);
        assert_eq!(resumed.pause, None);
        assert_eq!(
            resumed
                .admissions
                .get(&source)
                .ok_or("admission absent")?
                .status,
            ModelAdmissionStatus::Repaired
        );
        assert_eq!(fixture.runtime.tick(1)?.len(), 1);
    }
    Ok(())
}

#[test]
fn dismissing_rejected_actions_does_not_clear_a_distinct_explicit_wait() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let (workflow, source, dispatch, _) = fixture.start(false)?;
    fixture.respond(dispatch, "missing actions", None)?;
    fixture.process()?;
    let rejected = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("workflow absent")?;
    assert_eq!(rejected.model_admission_wait, Some(source.clone()));
    fixture.control.edit(
        &actor()?,
        "wait-and-dismiss",
        &workflow,
        TaskBatch {
            expected_generation: rejected.generation,
            changes: vec![
                TaskChange::Wait {
                    question: "Inspect outputs before continuing".into(),
                },
                TaskChange::DismissAdmission {
                    task: source.clone(),
                },
            ],
        },
    )?;
    let dismissed = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("workflow absent")?;
    assert_eq!(
        dismissed.pause.as_ref().map(|p| p.question.as_str()),
        Some("Inspect outputs before continuing")
    );
    assert_eq!(dismissed.model_admission_wait, None);
    assert_eq!(
        dismissed
            .admissions
            .get(&source)
            .ok_or("admission absent")?
            .status,
        ModelAdmissionStatus::Dismissed
    );
    Ok(())
}

#[test]
fn feedback_preserves_colliding_frozen_inputs_and_refuses_full_input_capacity() -> TestResult {
    for full in [false, true] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let count = if full { 64 } else { 2 };
        let inputs = (0..count)
            .map(|index| {
                let name = if index == 0 {
                    "rejected_response".to_owned()
                } else {
                    format!("rejected_response_{index}")
                };
                (
                    name,
                    TaskInputBinding::Inline {
                        value: TaskInputValue::Text {
                            text: format!("original frozen value {index}"),
                        },
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();
        let (workflow, source, dispatch, _) = fixture.start_with_inputs(true, inputs.clone())?;
        fixture.respond(dispatch, "invalid actions", None)?;
        fixture.process()?;
        fixture.process()?;
        let record = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("workflow absent")?;
        let admission = record.admissions.get(&source).ok_or("admission absent")?;
        if full {
            assert_eq!(record.tasks.len(), 1);
            assert_eq!(admission.status, ModelAdmissionStatus::Rejected);
            assert!(!admission.repair_allowed);
            assert!(
                admission
                    .reason
                    .as_deref()
                    .is_some_and(|reason| reason.contains("64 frozen inputs"))
            );
            assert_eq!(
                record
                    .tasks
                    .get(&source)
                    .ok_or("source absent")?
                    .definition
                    .inputs,
                inputs
            );
        } else {
            assert_eq!(record.tasks.len(), 2);
            assert_eq!(admission.status, ModelAdmissionStatus::Repaired);
            let feedback = record
                .tasks
                .values()
                .find(|task| task.id != source)
                .ok_or("feedback absent")?;
            assert_eq!(feedback.definition.inputs.len(), 3);
            assert!(
                !feedback
                    .definition
                    .instructions
                    .contains("Return the next structured batch")
            );
            for (name, original) in inputs {
                assert_eq!(feedback.definition.inputs.get(&name), Some(&original));
            }
            assert_eq!(
                feedback.definition.inputs.get("rejected_response_2"),
                Some(&TaskInputBinding::Inline {
                    value: TaskInputValue::Artifact {
                        reference: admission.response.clone().ok_or("response absent")?
                    }
                })
            );
            assert!(
                feedback
                    .definition
                    .instructions
                    .contains("rejected response is supplied as input rejected_response_2")
            );
            let retry = fixture.runtime.tick(1)?.pop().ok_or("missing retry")?;
            let request = authoring::model_request(&retry)?;
            assert_eq!(
                request
                    .body()
                    .structured_output()
                    .ok_or("missing edit schema")?
                    .name(),
                "milkdrift_task_batch"
            );
            fixture.respond(retry, "Second malformed response", None)?;
            fixture.process()?;
            fixture.process()?;
            let second = fixture
                .runtime
                .tick(1)?
                .pop()
                .ok_or("missing second retry")?;
            let next = fixture
                .runtime
                .workflow(&workflow)?
                .ok_or("missing workflow")?;
            let task = next
                .tasks
                .get(&TaskId::new(second.node().as_str())?)
                .ok_or("missing retry task")?;
            assert_eq!(task.definition.inputs.len(), 3);
            for name in ["rejected_response", "rejected_response_1"] {
                assert_eq!(
                    task.definition.inputs.get(name),
                    feedback.definition.inputs.get(name)
                );
            }
            assert_eq!(
                task.definition.inputs.get("rejected_response_2"),
                Some(&TaskInputBinding::Inline {
                    value: TaskInputValue::Artifact {
                        reference: next
                            .admissions
                            .get(&feedback.id)
                            .and_then(|entry| entry.response.clone())
                            .ok_or("missing latest response")?
                    }
                })
            );
        }
    }
    Ok(())
}
