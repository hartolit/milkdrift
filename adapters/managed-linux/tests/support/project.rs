//! Exercise one real registered installation through TaskRuntime and its normal
//! host. A subprocess lets us interrupt the owner after a container opens a
//! project FIFO, without manufacturing an entry record or a stop observation.
#[path = "model.rs"]
mod model;
use super::{Result, operation, owner, support};
use milkdrift_authority::{
    AuthorityBudget, AuthorityDecisionSnapshot, AuthorityError, AuthorityEvaluator,
    AuthorityOperation, AuthorityRequest, DecisionReasonCode, PolicyId,
};
use milkdrift_blueprint::{
    NewTask, ProjectEnvironment, ProjectSettings, TaskBatch, TaskChange, TaskDefinition,
    TaskExecution, TaskId, TaskInputBinding, TaskInputValue, TaskPathAccess, TaskProjectAccess,
    TaskProjectBinding, TaskProjectFolder, TaskTool, WorkflowCreate, WorkflowId, WorkflowLimits,
};
use milkdrift_capability::{
    CapabilityCategory, CapabilityDescriptor, CapabilityObservation, CapabilityRequirement,
    OperationId, SideEffectClass,
    managed::{DataDisposition, ManagedAction, ManagedName},
};
use milkdrift_capability_host::{
    CapabilityHost, CapabilitySelectionPolicy, HostConfig, StoreInvocationDataAccess,
    capture_native_project_root,
};
use milkdrift_managed_linux::{
    LinuxManagedPlatform, LinuxManagerConfig, LinuxRecipe, ManagedWorkerAdapter, ModelService,
};
use milkdrift_persistence::{
    ArtifactReadAuthority, DaemonDisplayName, NativePathClaim, NativePathClaimStore,
    PersistenceError, ProjectMutation, ProjectOperation, ProjectRecord, ProjectStore,
    WorkflowReader, WorkflowStore,
    managed::{ApprovedSetup, ManagedResourceStore, ManagedUsePhase, managed_use_id},
};
use milkdrift_redb_store::{RedbStore, RedbStoreConfig, StoreClock};
use milkdrift_runtime::{
    BoundaryClock, ExecutionDispatch, ManualClock, SequentialIdGenerator, TaskRuntime, TaskState,
};
use rustix::fs::{CWD, Mode, OFlags, mkfifoat, open};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Write,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

const ACTOR: &str = "human:managed";
const INTERRUPT: &str = "interrupt-worker";
const INSTALLATION: &str = "project-test";
const CLOCK: u64 = 1_000;
const MONTH: u64 = 30 * 24 * 60 * 60 * 1_000;

struct Allow;
impl AuthorityEvaluator for Allow {
    fn evaluate(
        &self,
        request: &AuthorityRequest,
    ) -> std::result::Result<AuthorityDecisionSnapshot, AuthorityError> {
        AuthorityDecisionSnapshot::from_evaluation(
            PolicyId::new("managed-project")?,
            1,
            request.clone(),
            vec![DecisionReasonCode::Allowed],
            AuthorityBudget {
                cost_minor: Some(1000),
                duration_ms: Some(10_000_000),
                invocations: Some(64),
                artifact_bytes: Some(67_108_864),
                units: Some(100_000),
                concurrency: Some(4),
            },
            SideEffectClass::Unknown,
        )
    }
}
struct Clock(Arc<ManualClock>);
impl StoreClock for Clock {
    fn now(&self) -> std::result::Result<milkdrift_persistence::TimestampMillis, PersistenceError> {
        self.0
            .now()
            .map_err(|error| PersistenceError::InvalidDocument(error.to_string()))
    }
}

struct Running {
    runtime: TaskRuntime,
    registry: Arc<CapabilityHost>,
    data: Arc<StoreInvocationDataAccess>,
}
struct Lane {
    root: PathBuf,
    project: PathBuf,
    config: LinuxManagerConfig,
}
impl Lane {
    fn new() -> Result<Self> {
        let parent = std::env::var_os("MILKDRIFT_LINUX_EVIDENCE_PARENT")
            .map_or_else(std::env::temp_dir, PathBuf::from);
        let root = tempfile::Builder::new()
            .prefix("milkdrift-project-lifecycle-")
            .tempdir_in(parent)?
            .keep();
        let quadlet = tempfile::tempdir_in(std::env::var("MILKDRIFT_QUADLET_TEST_PARENT")?)?.keep();
        let project = root.join("project");
        fs::create_dir(&project)?;
        let state_root = root.join("manager");
        fs::create_dir(&state_root)?;
        for path in [&root, &quadlet, &state_root, &project] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
        #[expect(
            clippy::print_stderr,
            reason = "Report the exact retained physical evidence and inventory before any external operation"
        )]
        {
            eprintln!(
                "Project lifecycle root {}, Quadlet {}",
                root.display(),
                quadlet.display()
            );
        }
        let mut recipe =
            LinuxRecipe::from_json(include_bytes!("../fixtures/owned-recipe-v2.json"))?;
        recipe.worker_image = std::env::var("MILKDRIFT_PROJECT_WORKER_IMAGE")?;
        recipe.task_timeout_ms = 30_000;
        recipe.output_bytes = 65_536;
        recipe.model_service = ModelService::Disabled {};
        recipe.data_disposition = DataDisposition::DeleteOnRemoval;
        let mut recipes = Vec::new();
        for name in ["original", "replacement"] {
            recipe.name = ManagedName::new(name)?;
            let path = root.join(format!("{name}.json"));
            fs::write(&path, serde_json::to_vec(&recipe)?)?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
            recipes.push(path);
        }
        Ok(Self {
            root,
            project,
            config: LinuxManagerConfig {
                state_root,
                quadlet_directory: quadlet,
                systemd_directory: PathBuf::from(std::env::var(
                    "MILKDRIFT_SYSTEMD_TEST_DIRECTORY",
                )?),
                recipes,
            },
        })
    }

    fn recipe(&self, name: &str) -> Result<LinuxRecipe> {
        Ok(LinuxRecipe::from_json(&fs::read(
            self.root.join(format!("{name}.json")),
        )?)?)
    }
    fn open(&self, clock: Arc<ManualClock>) -> Result<(Arc<RedbStore>, Arc<LinuxManagedPlatform>)> {
        let db = RedbStoreConfig::new(self.root.join("store")).with_clock(Arc::new(Clock(clock)));
        Ok((
            Arc::new(RedbStore::open_with_config(db)?),
            Arc::new(LinuxManagedPlatform::new(self.config.clone())?),
        ))
    }
    fn runtime(
        &self,
        store: Arc<RedbStore>,
        platform: Arc<LinuxManagedPlatform>,
        setup: &ApprovedSetup,
        clock: Arc<ManualClock>,
        prefix: &str,
    ) -> Result<Running> {
        let isolated = self.root.join("worker-files");
        let data = Arc::new(
            StoreInvocationDataAccess::new(
                store.clone(),
                isolated.clone(),
                ArtifactReadAuthority::PublicOnly,
            )?
            .with_task_authority(Arc::new(Allow), clock.clone()),
        );
        let registry = Arc::new(CapabilityHost::new(
            HostConfig {
                max_registrations: 3,
                max_generations_per_capability: 1,
                max_concurrent_per_generation: 1,
                observation_stale_after_ms: MONTH * 2,
            },
            CapabilitySelectionPolicy::priorities(BTreeMap::new()),
        )?);
        registry.install_native_path_store(store.clone(), vec![self.config.state_root.clone()])?;
        let worker = worker(setup)?;
        let adapter =
            ManagedWorkerAdapter::new(platform, store.clone(), setup.clone(), data.clone())?
                .with_project_pin_helper(PathBuf::from(std::env::var(
                    "MILKDRIFT_PROJECT_PIN_HELPER",
                )?));
        registry.register(
            worker.clone(),
            Arc::new(adapter),
            Some(CapabilityObservation::new(
                worker.identity().clone(),
                CLOCK,
                true,
                0,
                "verified worker",
            )?),
        )?;
        register_host(&registry, data.clone(), &self.project, &isolated)?;
        let runtime = TaskRuntime::new(
            store,
            registry.clone(),
            Arc::new(Allow),
            clock,
            Arc::new(SequentialIdGenerator::new(prefix, 1)?),
        );
        Ok(Running {
            runtime,
            registry,
            data,
        })
    }
}

fn worker(setup: &ApprovedSetup) -> Result<&CapabilityDescriptor> {
    setup
        .capabilities
        .iter()
        .find(|d| *d.category() == CapabilityCategory::Process)
        .ok_or_else(|| "verified worker missing".into())
}
fn registration(path: &Path, worker: &CapabilityDescriptor) -> Result<ProjectRecord> {
    Ok(ProjectRecord {
        id: "project:podman".into(),
        name: DaemonDisplayName::new("Attached project")?,
        generation: 1,
        folder: capture_native_project_root(path, true)?,
        settings: ProjectSettings {
            tool_assistant: None,
            environment: ProjectEnvironment::Podman {
                capability: worker.identity().as_str().into(),
                operation: "workspace.execute".into(),
                generation: worker.descriptor_revision(),
            },
            allow_changes: true,
        },
    })
}

enum ProjectCommand<'a> {
    Worker(&'a [&'a str]),
    Host,
    Model,
}
fn submit(
    runtime: &TaskRuntime,
    registration: &ProjectRecord,
    key: &str,
    command: ProjectCommand<'_>,
    access: TaskProjectAccess,
) -> Result<WorkflowId> {
    let folder = &registration.folder;
    let project_folder = TaskProjectFolder {
        physical: folder.physical.to_string_lossy().into_owned(),
        requested: folder.requested.to_string_lossy().into_owned(),
        identity: folder.identity.clone(),
    };
    let paths = vec![TaskPathAccess {
        path: project_folder.requested.clone(),
        write: access == TaskProjectAccess::Write,
    }];
    let mut settings = registration.settings.clone();
    if matches!(command, ProjectCommand::Host) {
        settings.environment = ProjectEnvironment::Process {
            capability: "host-writer".into(),
            operation: "process.execute".into(),
            generation: 1,
        };
    }
    let (capability, operation) = match &settings.environment {
        ProjectEnvironment::Podman {
            capability,
            operation,
            ..
        }
        | ProjectEnvironment::Process {
            capability,
            operation,
            ..
        } => (capability, operation),
        ProjectEnvironment::Host => return Err("unconfigured test process".into()),
    };
    let capability = CapabilityRequirement::new(OperationId::new(operation)?)
        .exact(milkdrift_capability::CapabilityId::new(capability)?);
    let inputs = if let ProjectCommand::Worker(argv) = command {
        BTreeMap::from([(
            "command".into(),
            TaskInputBinding::Inline {
                value: TaskInputValue::Text {
                    text: serde_json::json!({"argv":argv}).to_string(),
                },
            },
        )])
    } else {
        BTreeMap::new()
    };
    let (capability, tools) = if matches!(command, ProjectCommand::Model) {
        (
            CapabilityRequirement::new(OperationId::new("model.generate")?)
                .exact(milkdrift_capability::CapabilityId::new("controlled-model")?),
            vec![TaskTool::Process { capability }],
        )
    } else {
        (capability, Vec::new())
    };
    let definition = TaskDefinition {
        execution: TaskExecution::Bound {
            binding: TaskProjectBinding {
                project_id: registration.id.clone(),
                generation: registration.generation,
                paths: paths.clone(),
                scopes: vec![project_folder.clone()],
                folder: project_folder,
                settings,
                access,
                tools: tools.clone(),
            },
        },
        title: key.into(),
        description: String::new(),
        instructions: "Run this one approved command".into(),
        capability,
        inputs,
        dependencies: BTreeSet::new(),
        dependency_predicates: Default::default(),
        outputs: BTreeMap::new(),
        required: true,
        corrective_of: None,
        paths,
        tools,
        actions: None,
    };
    let request = WorkflowCreate {
        project_id: Some(registration.id.clone()),
        title: key.into(),
        description: String::new(),
        tasks: vec![NewTask {
            alias: TaskId::new("work")?,
            definition,
        }],
        inputs: BTreeMap::new(),
        limits: WorkflowLimits {
            tool_calls_per_task: 1,
            ..WorkflowLimits::default()
        },
        finish_when_settled: true,
    };
    let mut caller = support::caller()?;
    caller.operation = AuthorityOperation::StartRun;
    caller.resources.workflow = Some(TaskRuntime::workflow_identity(ACTOR, key)?);
    let decision = Allow.evaluate(&caller)?;
    let receipt = runtime.create(ACTOR, key, request.clone(), decision.clone())?;
    assert_eq!(runtime.create(ACTOR, key, request, decision)?, receipt);
    Ok(receipt.workflow)
}
fn take(runtime: &TaskRuntime, id: &WorkflowId) -> Result<ExecutionDispatch> {
    let dispatch = runtime.tick(1)?.pop().ok_or("dispatch missing")?;
    assert_eq!(dispatch.run().as_str(), id.as_str());
    Ok(dispatch)
}
fn state(runtime: &TaskRuntime, id: &WorkflowId, expected: TaskState) -> Result<TaskId> {
    let record = runtime.workflow(id)?.ok_or("workflow missing")?;
    let task = record.tasks.values().next().ok_or("task missing")?;
    assert_eq!(
        task.state, expected,
        "task {:?}, reason {:?}, result {:?}",
        task.id, task.reason, task.result
    );
    Ok(task.id.clone())
}

fn gate(path: &Path, timeout: Duration, mut check: impl FnMut() -> Result) -> Result<File> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        check()?;
        match open(
            path,
            OFlags::WRONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW,
            Mode::empty(),
        ) {
            Ok(fd) => return Ok(File::from(fd)),
            Err(rustix::io::Errno::NXIO) => std::thread::sleep(Duration::from_millis(25)),
            Err(error) => return Err(error.into()),
        }
    }
    Err("worker never opened the FIFO before its deadline".into())
}

fn contend(
    runtime: &TaskRuntime,
    store: &RedbStore,
    project: &ProjectRecord,
    clock: &ManualClock,
) -> Result<WorkflowId> {
    let folder = &project.folder.physical;
    let fifo = folder.join("gate");
    mkfifoat(CWD, &fifo, Mode::RUSR | Mode::WUSR)?;
    let id = submit(
        runtime,
        project,
        "attached-writer",
        ProjectCommand::Worker(&["/usr/bin/cp", "gate", "edited"]),
        TaskProjectAccess::Write,
    )?;
    let dispatch = take(runtime, &id)?;
    let use_id = managed_use_id(dispatch.request().invocation());
    let owner = dispatch.attempt().to_string();
    let host = std::thread::scope(|scope| -> Result<WorkflowId> {
        let running = scope.spawn(|| runtime.execute(dispatch));
        let mut writer = gate(&fifo, Duration::from_secs(30), || {
            if running.is_finished() {
                state(runtime, &id, TaskState::Running)?;
            }
            Ok(())
        })?;
        let usage = store.managed_use(&use_id)?.ok_or("physical hold absent")?;
        assert!(matches!(usage.phase, ManagedUsePhase::Entered { .. }));
        assert_eq!(usage.binding.generation, 1);
        assert!(store.native_path_claim(&owner)?.is_some());
        let host = submit(
            runtime,
            project,
            "competing-host",
            ProjectCommand::Host,
            TaskProjectAccess::Write,
        )?;
        runtime.execute(take(runtime, &host)?)?;
        state(runtime, &host, TaskState::Queued)?;
        assert!(!folder.join("host-wrote").exists());
        writer.write_all(b"new project bytes")?;
        drop(writer);
        running.join().map_err(|_| "worker panicked")??;
        Ok(host)
    })?;
    state(runtime, &id, TaskState::Completed)?;
    assert_eq!(fs::read(folder.join("edited"))?, b"new project bytes");
    assert!(store.native_path_claim(&owner)?.is_none() && store.managed_use(&use_id)?.is_none());
    clock.advance(1_001)?;
    runtime.execute(take(runtime, &host)?)?;
    state(runtime, &host, TaskState::Completed)?;
    assert!(folder.join("host-wrote").exists());
    Ok(id)
}

fn register_host(
    registry: &CapabilityHost,
    data: Arc<StoreInvocationDataAccess>,
    folder: &Path,
    isolated: &Path,
) -> Result {
    use milkdrift_local_process::{LocalProcessAdapter, ProcessProfileDocument};
    use std::io::Read;
    let executable = Path::new("/usr/bin/touch").canonicalize()?;
    let mut bytes = Vec::new();
    File::open(&executable)?
        .take(1_048_577)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 1_048_576 {
        return Err("host fixture executable exceeds 1 MiB".into());
    }
    let mut document: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../local-process/tests/fixtures/process-profile-v2.json"
    ))?;
    let profile = document
        .get_mut("profile")
        .ok_or("missing process profile")?;
    for (field, value) in [
        ("capability", serde_json::json!("host-writer")),
        ("revision", serde_json::json!(1)),
        ("descriptor_revision", serde_json::json!(1)),
        (
            "side_effect",
            serde_json::json!(SideEffectClass::NonIdempotentWrite),
        ),
        ("executable", serde_json::json!(executable)),
        (
            "implementation",
            serde_json::json!({"content_digest":format!("b3_{}",blake3::hash(&bytes)),"size_bytes":bytes.len(),"package_revision":"host-touch","documentation_reference":"urn:milkdrift:host-touch"}),
        ),
        ("arguments", serde_json::json!(["host-wrote"])),
        ("working_directory", serde_json::json!({"type":"project"})),
        (
            "filesystem_roots",
            serde_json::json!([
                {"path":executable.parent().ok_or("executable parent missing")?,"access":"execute"},
                {"path":folder,"access":"read_write"},
                {"path":isolated,"access":"read_write"}
            ]),
        ),
    ] {
        *profile
            .get_mut(field)
            .ok_or("missing host profile setting")? = value;
    }
    let profile =
        ProcessProfileDocument::from_json(&serde_json::to_vec(&document)?)?.into_profile();
    let adapter = Arc::new(LocalProcessAdapter::new(
        profile,
        data,
        Arc::new(milkdrift_capability_host::InMemorySecretResolver::new()),
    )?);
    registry.register(
        adapter.descriptor().clone(),
        adapter.clone(),
        Some(CapabilityObservation::new(
            adapter.descriptor().identity().clone(),
            CLOCK,
            true,
            0,
            "host writer ready",
        )?),
    )?;
    Ok(())
}

fn volume(
    runtime: &TaskRuntime,
    descriptor: &CapabilityDescriptor,
    key: &str,
    argv: &[&str],
) -> Result {
    let request = WorkflowCreate {
        project_id: None,
        title: key.into(),
        description: String::new(),
        tasks: vec![NewTask {
            alias: TaskId::new("working")?,
            definition: TaskDefinition {
                execution: TaskExecution::Standalone,
                title: key.into(),
                description: String::new(),
                instructions: "Check the separate owned volume".into(),
                capability: CapabilityRequirement::new(OperationId::new("workspace.execute")?)
                    .exact(descriptor.identity().clone()),
                inputs: BTreeMap::from([(
                    "command".into(),
                    TaskInputBinding::Inline {
                        value: TaskInputValue::Json {
                            value: serde_json::json!({"argv":argv}),
                        },
                    },
                )]),
                dependencies: BTreeSet::new(),
                dependency_predicates: Default::default(),
                outputs: BTreeMap::new(),
                required: true,
                corrective_of: None,
                paths: Vec::new(),
                tools: Vec::new(),
                actions: None,
            },
        }],
        inputs: BTreeMap::new(),
        limits: WorkflowLimits::default(),
        finish_when_settled: true,
    };
    let mut caller = support::caller()?;
    caller.operation = AuthorityOperation::StartRun;
    caller.resources.workflow = Some(TaskRuntime::workflow_identity(ACTOR, key)?);
    let id = runtime
        .create(ACTOR, key, request, Allow.evaluate(&caller)?)?
        .workflow;
    runtime.execute(take(runtime, &id)?)?;
    state(runtime, &id, TaskState::Completed)?;
    Ok(())
}

fn exercise(lane: &Lane) -> Result {
    let clock = Arc::new(ManualClock::new(CLOCK));
    let (store, platform) = lane.open(clock.clone())?;
    let manager = owner(store.clone(), platform.clone());
    let name = ManagedName::new(INSTALLATION)?;
    operation(
        &manager,
        &store,
        &name,
        "apply",
        ManagedAction::Apply {
            recipe: lane.recipe("original")?.reference()?,
        },
    )?;
    let record = store
        .managed_installation(&name)?
        .ok_or("installation absent")?;
    assert!(record.pending.is_none(), "{:?}", record.view());
    let setup = record.current.ok_or("verified setup missing")?;
    let worker = worker(&setup)?;
    let project = registration(&lane.project, worker)?;
    let request = ProjectOperation {
        actor: support::caller()?.actor,
        key: "attach".into(),
        canonical_request: br#"{"request_id":"attach"}"#.to_vec(),
        project: project.clone(),
        workflow: None,
    };
    store.mutate_project(request, ProjectMutation::Attach(project.clone()))?;
    let Running {
        runtime,
        registry,
        data,
    } = lane.runtime(store.clone(), platform, &setup, clock.clone(), "physical")?;
    volume(
        &runtime,
        worker,
        "own",
        &["/usr/bin/touch", "/workspace/owned"],
    )?;
    let read = submit(
        &runtime,
        &project,
        "read",
        ProjectCommand::Worker(&["/usr/bin/cat", "original"]),
        TaskProjectAccess::Read,
    )?;
    runtime.execute(take(&runtime, &read)?)?;
    state(&runtime, &read, TaskState::Completed)?;
    let denied = submit(
        &runtime,
        &project,
        "deny",
        ProjectCommand::Worker(&["/usr/bin/touch", "denied"]),
        TaskProjectAccess::Read,
    )?;
    runtime.execute(take(&runtime, &denied)?)?;
    state(&runtime, &denied, TaskState::Failed)?;
    assert!(!lane.project.join("denied").exists());
    model::run(&runtime, &registry, data, store.clone(), &project)?;
    let write = contend(&runtime, &store, &project, &clock)?;
    volume(
        &runtime,
        worker,
        "retained",
        &["/usr/bin/test", "-f", "/workspace/owned"],
    )?;
    assert!(!lane.project.join("owned").exists());
    // Withdraw an unstarted task. Its neighbour keeps its published output,
    // native claim history and managed start under the ordinary retention rule.
    let withdrawn = submit(
        &runtime,
        &project,
        "obsolete",
        ProjectCommand::Worker(&["/usr/bin/touch", "obsolete"]),
        TaskProjectAccess::Write,
    )?;
    let task = state(&runtime, &withdrawn, TaskState::Queued)?;
    let receipt = runtime.edit(
        ACTOR,
        "withdraw",
        &withdrawn,
        TaskBatch {
            expected_generation: 1,
            changes: vec![TaskChange::Remove {
                task: task.clone(),
                expected_version: 1,
            }],
        },
    )?;
    let write_task = state(&runtime, &write, TaskState::Completed)?;
    clock.advance(MONTH)?;
    assert!(runtime.collect_workflow_task(&withdrawn, receipt.generation, &task)?);
    let compact = store
        .workflow(&withdrawn)?
        .ok_or("withdrawn workflow missing")?;
    assert!(
        store
            .workflow_expired_task(&withdrawn, compact.generation, &task)?
            .is_some()
    );
    let protected = store.workflow(&write)?.ok_or("managed history missing")?;
    assert!(!runtime.collect_workflow_task(&write, protected.generation, &write_task)?);
    assert!(!lane.project.join("obsolete").exists());
    store.verify_managed_integrity()?;
    fs::write(
        lane.root.join("execution.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "read":read,"denied":denied,"write":write,"worker_generation":worker.descriptor_revision(),
            "host_writer_waited_then_wrote":true,"owned_volume_marker_preserved":true,
            "collected":withdrawn,"retained_managed_start":true, "controlled_model_rounds":2, "process_tool_calls":1, "child_hold_released_before_followup":true
        }))?,
    )?;
    Ok(())
}

const CHILD_ROOT: &str = "MILKDRIFT_INTERRUPTION_FIXTURE";
fn child(root: PathBuf) -> Result {
    let lane = Lane {
        project: root.join("project"),
        config: LinuxManagerConfig {
            state_root: root.join("manager"),
            quadlet_directory: PathBuf::from(std::env::var("MILKDRIFT_INTERRUPTION_QUADLET")?),
            systemd_directory: PathBuf::from(std::env::var("MILKDRIFT_SYSTEMD_TEST_DIRECTORY")?),
            recipes: vec![root.join("original.json"), root.join("replacement.json")],
        },
        root,
    };
    let clock = Arc::new(ManualClock::new(MONTH + 10_000));
    let (store, platform) = lane.open(clock.clone())?;
    let project = store.project("project:podman")?.ok_or("project absent")?;
    assert_eq!(project.folder.physical, lane.project);
    let setup = store
        .managed_installation(&ManagedName::new(INSTALLATION)?)?
        .ok_or("installation missing")?
        .current
        .ok_or("no current setup")?;
    let runtime = lane
        .runtime(store, platform, &setup, clock, "interrupted")?
        .runtime;
    runtime.recover()?;
    let id = submit(
        &runtime,
        &project,
        INTERRUPT,
        ProjectCommand::Worker(&["/usr/bin/cp", "hold", "interrupted-write"]),
        TaskProjectAccess::Write,
    )?;
    runtime.execute(take(&runtime, &id)?)?;
    Err("worker returned without physical interruption".into())
}

fn interrupt(lane: &Lane) -> Result<File> {
    let fifo = lane.project.join("hold");
    mkfifoat(CWD, &fifo, Mode::RUSR | Mode::WUSR)?;
    let mut child = std::process::Command::new(std::env::current_exe()?)
        .env(CHILD_ROOT, &lane.root)
        .env(
            "MILKDRIFT_INTERRUPTION_QUADLET",
            &lane.config.quadlet_directory,
        )
        .args([
            "--ignored",
            "--exact",
            "project::real_linux_project_lifecycle",
            "--nocapture",
        ])
        .spawn()?;
    // Only the actual worker opens this FIFO for reading. Keep the write end
    // open while the parent reopens the store and fences the interrupted use.
    let hold = gate(&fifo, Duration::from_secs(30), || {
        if let Some(status) = child.try_wait()? {
            return Err(format!("worker owner exited early {status}").into());
        }
        Ok(())
    });
    if child.try_wait()?.is_none() {
        child.kill()?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while child.try_wait()?.is_none() {
            if Instant::now() >= deadline {
                return Err("interrupted worker owner was not reaped".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    hold
}

fn recover(lane: &Lane) -> Result {
    let clock = Arc::new(ManualClock::new(MONTH + 20_000));
    let (store, platform) = lane.open(clock.clone())?;
    let manager = owner(store.clone(), platform.clone());
    manager.recover_startup()?;
    let name = ManagedName::new(INSTALLATION)?;
    let record = store
        .managed_installation(&name)?
        .ok_or("installation absent")?;
    let [usage] = record.uses.as_slice() else {
        return Err("interrupted worker hold missing".into());
    };
    assert!(matches!(usage.phase, ManagedUsePhase::Entered { .. }));
    let setup = record.current.as_ref().ok_or("verified setup missing")?;
    let runtime = lane
        .runtime(store.clone(), platform, setup, clock, "recovered")?
        .runtime;
    runtime.recover()?;
    let id = TaskRuntime::workflow_identity(ACTOR, INTERRUPT)?;
    state(&runtime, &id, TaskState::Uncertain)?;
    let writer = NativePathClaim {
        owner: "host-after-interruption".into(),
        roots: vec![capture_native_project_root(&lane.project, true)?],
    };
    assert!(matches!(
        store.claim_native_paths(&writer),
        Err(PersistenceError::NativePathContention)
    ));
    assert!(
        operation(
            &manager,
            &store,
            &name,
            "refuse-busy",
            ManagedAction::Remove {}
        )
        .is_err()
    );
    operation(
        &manager,
        &store,
        &name,
        "fence",
        ManagedAction::Resolve {
            use_id: usage.id.clone(),
            expected_claim: usage.claim,
        },
    )?;
    assert!(store.managed_use(&usage.id)?.is_none());
    state(&runtime, &id, TaskState::Uncertain)?;
    // Removing the container proves it stopped. The missing task result
    // still protects the native directory until authorized settlement.
    assert!(matches!(
        store.claim_native_paths(&writer),
        Err(PersistenceError::NativePathContention)
    ));
    store.verify_managed_integrity()?;
    operation(
        &manager,
        &store,
        &name,
        "replace",
        ManagedAction::Update {
            recipe: lane.recipe("replacement")?.reference()?,
            allow_interruption: true,
        },
    )?;
    let replacement = store
        .managed_installation(&name)?
        .ok_or("replacement missing")?;
    assert!(replacement.pending.is_none(), "{:?}", replacement.view());
    assert_eq!(replacement.generation, 2);
    operation(&manager, &store, &name, "remove", ManagedAction::Remove {})?;
    let removed = store
        .managed_installation(&name)?
        .ok_or("tombstone missing")?;
    assert!(removed.removed, "{:?}", removed.view());
    store.verify_managed_integrity()?;
    fs::write(
        lane.root.join("recovery.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "workflow":id,"outcome":"uncertain","claim":usage.claim,
            "reopened_writer_blocked":true,"fence_verified":true,"generation":replacement.generation,"removed":true,
        }))?,
    )?;
    Ok(())
}

#[test]
#[ignore = "uses an approved local image, disposable rootless Podman and systemd test directories"]
fn real_linux_project_lifecycle() -> Result {
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        return child(PathBuf::from(root));
    }
    let lane = Lane::new()?;
    let edited = lane.project.join("edited");
    fs::write(lane.project.join("original"), b"preserved")?;
    fs::write(&edited, b"initial")?;
    fs::set_permissions(&edited, fs::Permissions::from_mode(0o640))?;
    let before = edited.metadata()?;
    exercise(&lane)?;
    let hold = interrupt(&lane)?;
    recover(&lane)?;
    drop(hold);
    let after = edited.metadata()?;
    assert_eq!(
        (after.uid(), after.gid(), after.mode()),
        (before.uid(), before.gid(), before.mode())
    );
    assert_eq!(fs::read(&edited)?, b"new project bytes");
    assert_eq!(fs::read(lane.project.join("original"))?, b"preserved");
    assert_eq!(fs::read(lane.project.join("from-model"))?, b"preserved");
    assert!(lane.project.join("host-wrote").exists());
    Ok(())
}
