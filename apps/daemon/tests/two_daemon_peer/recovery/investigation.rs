//! Carry the original question through the local project and remote measurement.
//! Only the disposable project worker sees the local fixture file.
#[path = "investigation/returning.rs"]
mod returning;

use super::*;
use milkdrift_authority::{AccessMode, FilesystemScope};
use milkdrift_capability::managed::{
    MANAGED_SCHEMA_VERSION, ManagedAction, ManagedName, ManagedRequest, ManagedResponse,
    RecipeReference,
};
use milkdrift_control_protocol::{
    methods::{
        MethodCallDto, MethodCommandDto, MethodCommandRequest, MethodExportDto, MethodParameterDto,
        MethodSelectionDto, MethodTemplateDto,
    },
    projects::{
        ProjectCommandDto, ProjectCommandRequest, ProjectEnvironmentDto, ProjectSettingsDto,
    },
    task_execution::{TaskExecutionDto, TaskProjectAccessDto},
    tasks::{
        CreateWorkflowRequest, DependencyPredicateDto, InputBinding, InputValue, NewTaskDto,
        TaskDefinitionDto, TaskOutputDeclarationDto,
    },
};
use milkdrift_managed_linux::{LinuxManagerConfig, LinuxRecipe};
use std::{collections::BTreeMap, os::unix::fs::PermissionsExt};

fn directory(name: &str) -> TestResult<PathBuf> {
    let path = PathBuf::from(std::env::var(name)?);
    if !path.is_absolute() || !path.is_dir() {
        return Err(format!("expected absolute directory in {name}").into());
    }
    Ok(path)
}

pub(super) fn prepare(root: &TempDir, config: &mut DaemonConfig) -> TestResult {
    let manager = root.path().join("manager");
    let project = root.path().join("folder");
    let quadlet = tempfile::tempdir_in(directory("MILKDRIFT_QUADLET_TEST_PARENT")?)?.keep();
    fs::create_dir(&manager)?;
    fs::create_dir(&project)?;
    for folder in [root.path(), &manager, &project, &quadlet] {
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
    }
    let actor = config
        .actors
        .iter_mut()
        .find(|actor| actor.actor == "human:measurement-owner")
        .ok_or("missing measurement owner")?;
    actor.preset = AuthorityPresetConfig::MethodOwner;
    actor.authority.resources.daemon.configuration = false;
    let scratch = config.data_root.join("execution");
    fs::create_dir_all(&scratch)?;
    for folder in [&config.data_root, &scratch] {
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
    }
    let helper = super::super::process::executable_for(root)?;
    actor.authority.resources.filesystem = vec![
        FilesystemScope::from_canonical_host_path(&project, [AccessMode::Read].into())?,
        FilesystemScope::from_canonical_host_path(
            &scratch,
            [AccessMode::Read, AccessMode::Write].into(),
        )?,
        FilesystemScope::from_canonical_host_path(
            helper
                .parent()
                .ok_or("missing fixture executable directory")?,
            [AccessMode::Execute].into(),
        )?,
    ];
    config.adapters.managed_linux = Some(LinuxManagerConfig {
        state_root: manager,
        quadlet_directory: quadlet,
        systemd_directory: directory("MILKDRIFT_SYSTEMD_TEST_DIRECTORY")?,
        recipes: vec![std::env::var("MILKDRIFT_LINUX_RECIPE")?.into()],
    });
    Ok(())
}

fn host() -> ProjectSettingsDto {
    ProjectSettingsDto {
        tool_assistant: None,
        environment: ProjectEnvironmentDto::Host,
        allow_changes: false,
    }
}

pub(super) fn standalone() -> TaskExecutionDto {
    TaskExecutionDto::Explicit {
        expected_generation: 1,
        settings: host(),
        access: TaskProjectAccessDto::None,
        tools: vec![],
    }
}

fn managed(key: &str, action: ManagedAction) -> TestResult<ManagedRequest> {
    Ok(ManagedRequest {
        schema_version: MANAGED_SCHEMA_VERSION,
        command: ManagedName::new(key)?,
        installation: ManagedName::new("pair")?,
        expected_version: 0,
        action,
    })
}

async fn attach(
    root: &TempDir,
    operator: &ControlClient,
    owner: &ControlClient,
    workflow: &str,
    installation: &mut Option<Installation>,
) -> TestResult {
    let recipe = LinuxRecipe::from_json(&fs::read(std::env::var("MILKDRIFT_LINUX_RECIPE")?)?)?
        .reference()?;
    let preview = managed(
        "prepare",
        ManagedAction::Prepare {
            recipe: recipe.clone(),
        },
    )?;
    assert!(owner.manage_resources(&preview).await.is_err());
    let prepared = operator.manage_resources(&preview).await?;
    assert_eq!(prepared.state, "prepared");
    assert_eq!(prepared.version, 0, "expected a fresh installation");
    // Apply can lose its response after the daemon has accepted it.
    // Save the intended generation before submitting the mutation.
    *installation = Some(Installation {
        recipe: recipe.clone(),
        generation: prepared.generation,
    });
    let accepted = operator
        .manage_resources(&managed("apply", ManagedAction::Apply { recipe })?)
        .await?;
    assert!(accepted.pending.is_some());
    let observed = operator
        .manage_resources(&managed("inspect", ManagedAction::Inspect {})?)
        .await?;
    assert!(observed.pending.is_none(), "{:?}", observed.diagnostics);
    let project = owner
        .project_command(&ProjectCommandRequest {
            request_id: "attach".into(),
            command: ProjectCommandDto::Attach {
                name: "Delivery evidence".into(),
                folder: root
                    .path()
                    .join("folder")
                    .to_str()
                    .ok_or("expected UTF-8 test path")?
                    .into(),
                settings: host(),
            },
        })
        .await?
        .project;
    assert_eq!(project.generation, 1);
    owner
        .project_command(&ProjectCommandRequest {
            request_id: "associate".into(),
            command: ProjectCommandDto::Associate {
                project_id: project.id,
                expected_generation: project.generation,
                workflow_id: workflow.into(),
            },
        })
        .await?;
    Ok(())
}

async fn task(
    owner: &ControlClient,
    capability: &str,
    title: &str,
    output: &str,
) -> TestResult<TaskDefinitionDto> {
    let choice = owner
        .task_session()
        .await?
        .authoring
        .into_iter()
        .find(|c| c.capability.id == capability)
        .ok_or("missing authoring choice")?;
    let port = choice
        .outputs
        .into_iter()
        .find(|p| p.name == output)
        .ok_or("named port unavailable")?;
    Ok(TaskDefinitionDto {
        execution: TaskExecutionDto::Standalone,
        authoring_generation: Some(choice.generation),
        actions: None,
        tools: vec![],
        title: title.into(),
        description: "Investigate delayed updates across two clients.".into(),
        instructions: title.into(),
        capability: choice.capability,
        inputs: BTreeMap::new(),
        dependency_predicates: BTreeMap::new(),
        dependencies: vec![],
        outputs: BTreeMap::from([(
            port.name,
            TaskOutputDeclarationDto {
                required: true,
                media_type: port.media_type,
                max_bytes: port.max_bytes,
            },
        )]),
        required: true,
        corrective_of: None,
        paths: vec![],
    })
}

pub(super) async fn result(
    owner: &ControlClient,
    workflow: &str,
    id: &str,
    name: &str,
) -> TestResult<(TaskReadDto, Vec<u8>)> {
    let deadline = Instant::now() + RUN_OBSERVATION_TIMEOUT;
    loop {
        let task = read_before(deadline, owner.task(workflow, id)).await?;
        if task.state == TaskStateDto::Completed {
            let output = task
                .result
                .as_ref()
                .and_then(|result| result.outputs.get(name))
                .ok_or("named output missing")?;
            let artifact = output.artifact_id.as_deref().ok_or("named output hidden")?;
            let bytes = read_before(
                deadline,
                owner.artifact_range(
                    artifact,
                    0,
                    output.bytes.checked_sub(1).ok_or("empty answer")?,
                ),
            )
            .await?
            .bytes;
            return Ok((task, bytes));
        }
        if Instant::now() >= deadline
            || matches!(
                task.state,
                TaskStateDto::Failed | TaskStateDto::Stopped | TaskStateDto::Uncertain
            )
        {
            return Err(format!("expected a completed {name}: {task:?}").into());
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

async fn change(
    owner: &ControlClient,
    workflow: &str,
    id: &str,
    changes: Vec<TaskChangeDto>,
) -> TestResult<WorkflowReceipt> {
    let request = ChangeWorkflowRequest {
        request_id: id.into(),
        expected_generation: owner.workflow(workflow).await?.generation,
        changes,
    };
    Ok(owner.change_workflow(workflow, &request).await?)
}

fn text(value: &str) -> InputBinding {
    InputBinding::Inline {
        value: InputValue::Text { text: value.into() },
    }
}

fn supplied(name: &str) -> InputBinding {
    InputBinding::Supplied {
        name: name.into(),
        optional: false,
    }
}

fn export(task: &str, output: &str) -> MethodExportDto {
    MethodExportDto {
        task: task.into(),
        output: output.into(),
    }
}

fn call(id: &str, command: MethodCommandDto) -> MethodCommandRequest {
    MethodCommandRequest {
        request_id: id.into(),
        command,
    }
}

async fn compare(
    root: &TempDir,
    endpoint: &Url,
    owner: &ControlClient,
    reports: &WorkflowReceipt,
    remote: &str,
) -> TestResult {
    let workflow = reports.workflow_id.as_str();
    let start = Instant::now();
    let observation = owner.workflow(workflow).await?;
    let brief=serde_json::json!({"fixture":"direct-read","workflow":workflow,"generation":observation.generation,
        "round_trip_us":u64::try_from(start.elapsed().as_micros())?}).to_string();
    fs::write(root.path().join("folder/brief"), &brief)?;
    let choice = owner
        .project_environments()
        .await?
        .items
        .into_iter()
        .find(|e| e.available && matches!(e.environment, ProjectEnvironmentDto::Podman { .. }))
        .ok_or("missing project worker")?;
    let ProjectEnvironmentDto::Podman {
        ref capability,
        generation,
        ..
    } = choice.environment
    else {
        return Err("not a project worker".into());
    };
    let mut reader = task(
        owner,
        capability,
        "Read the paired measurement",
        "worker_result",
    )
    .await?;
    assert_eq!(reader.authoring_generation, Some(generation));
    reader.execution = TaskExecutionDto::Explicit {
        expected_generation: 1,
        settings: ProjectSettingsDto {
            tool_assistant: None,
            environment: choice.environment,
            allow_changes: false,
        },
        access: TaskProjectAccessDto::Read,
        tools: vec![],
    };
    reader.inputs.insert(
        "command".into(),
        text(r#"{"argv":["/usr/bin/cat","brief"]}"#),
    );
    let mut clock = task(
        owner,
        "controlled-model",
        "Calibrate the client clock",
        "final_text",
    )
    .await?;
    clock.execution = standalone();
    clock.inputs.insert("reading".into(), supplied("reading"));
    // Review the actual executor generations before queueing. The preview
    // and activation must stay bound to the same direction.
    super::redirect::enroll(owner, reports, remote, &[], &[&reader, &clock]).await?;
    let mut template = MethodTemplateDto {
        name: "Calibrate clocks".into(),
        parameters: BTreeMap::from([("reading".into(), MethodParameterDto::LateText)]),
        instructions: BTreeMap::from([("rule".into(), "Report clock error.".into())]),
        apply_instructions: BTreeMap::from([("calibrate".into(), vec!["rule".into()])]),
        calls: vec![],
        tasks: vec![NewTaskDto {
            alias: "calibrate".into(),
            definition: clock,
        }],
        exports: BTreeMap::from([("offset".into(), export("calibrate", "final_text"))]),
    };
    let calibration = owner
        .method_command(&call(
            "clock-v1",
            MethodCommandDto::Save {
                method_id: None,
                expected_generation: 0,
                template: template.clone(),
            },
        ))
        .await?;
    let procedure = owner
        .method_command(&call(
            "save-comparison",
            MethodCommandDto::Save {
                method_id: None,
                expected_generation: 0,
                template: MethodTemplateDto {
                    name: "Compare delivery".into(),
                    parameters: BTreeMap::from([("fixture".into(), MethodParameterDto::LateText)]),
                    instructions: BTreeMap::new(),
                    apply_instructions: BTreeMap::new(),
                    calls: vec![MethodCallDto {
                        alias: "clock".into(),
                        method_id: calibration.id.clone(),
                        bindings: BTreeMap::from([("reading".into(), "fixture".into())]),
                    }],
                    tasks: vec![NewTaskDto {
                        alias: "direct".into(),
                        definition: reader,
                    }],
                    exports: BTreeMap::from([
                        ("measurement".into(), export("direct", "worker_result")),
                        ("offset".into(), export("clock", "offset")),
                    ]),
                },
            },
        ))
        .await?;
    let selection = MethodSelectionDto {
        workflow_id: workflow.into(),
        method_id: procedure.id,
        bindings: BTreeMap::from([("fixture".into(), supplied("local-clock"))]),
        prerequisites: BTreeMap::new(),
        purpose: "Pair the direct control with a separate calibration.".into(),
        automatic: false,
        reviewer: None,
    };
    let preview = owner.preview_method(&selection).await?;
    let queued = owner
        .method_command(&call(
            "queue-pair",
            MethodCommandDto::Queue {
                use_id: None,
                expected_version: 0,
                selection,
                interface: preview.interface,
                envelope: preview.envelope,
            },
        ))
        .await?;
    template
        .instructions
        .insert("rule".into(), "Report error in microseconds.".into());
    owner
        .method_command(&call(
            "clock-v2",
            MethodCommandDto::Save {
                method_id: Some(calibration.id.clone()),
                expected_generation: calibration.generation,
                template,
            },
        ))
        .await?;
    let activate = call(
        &queued.id,
        MethodCommandDto::Activate {
            use_id: queued.id.clone(),
            expected_version: queued.generation,
        },
    );
    let accepted = returning::activate(endpoint, owner, &activate).await?;
    let id = accepted
        .aliases
        .get("clock:calibrate")
        .ok_or("missing nested calibration")?;
    let local = owner.task(workflow, id).await?;
    assert_eq!(local.state, TaskStateDto::Queued);
    assert!(local.frozen.is_none() && local.definition.instructions.contains("microseconds"));
    let mut definition = local.definition;
    definition.instructions.push_str(" Keep both endpoints.");
    change(
        owner,
        workflow,
        "local-rule",
        vec![TaskChangeDto::Revise {
            task: id.clone(),
            expected_version: local.version,
            definition,
        }],
    )
    .await?;
    let revised = owner.task(workflow, id).await?;
    let origin = revised.method_origin.ok_or("local edit lost its source")?;
    assert!(
        origin.local_changes
            && origin
                .sources
                .iter()
                .any(|source| source.id == calibration.id && source.generation == 2)
    );
    change(
        owner,
        workflow,
        "provide-clock",
        vec![TaskChangeDto::BindInput {
            name: "local-clock".into(),
            value: InputValue::Text {
                text: brief.clone(),
            },
        }],
    )
    .await?;
    result(owner, workflow, id, "final_text").await?;
    let (read, bytes) = result(
        owner,
        workflow,
        accepted
            .aliases
            .get("direct")
            .ok_or("missing direct task")?,
        "worker_result",
    )
    .await?;
    let worker = read
        .result
        .and_then(|r| r.project_worker)
        .ok_or("missing worker evidence")?;
    assert_eq!(worker.access, TaskProjectAccessDto::Read);
    assert_eq!(worker.generation, generation);
    assert_eq!(worker.directory, "/project");
    let output: serde_json::Value = serde_json::from_slice(&bytes)?;
    assert_eq!(
        output.get("stdout").and_then(|v| v.as_str()),
        Some(brief.as_str())
    );
    fs::write(
        root.path().join("comparison.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "workflow":workflow,"origin":origin,"activation":accepted,"worker":worker,"direct":output
        }))?,
    )?;
    Ok(())
}

pub(super) async fn begin(
    root: &TempDir,
    operator: &ControlClient,
    owner: &ControlClient,
    request: CreateWorkflowRequest,
    endpoint: &Url,
    traces: Option<&super::redirect::Traces>,
    installation: &mut Option<Installation>,
) -> TestResult<WorkflowReceipt> {
    let workflow = returning::plain(endpoint, owner).await?;
    let reports = super::redirect::comparison(owner, &workflow, traces).await?;
    assert_eq!(reports.workflow_id, workflow);
    attach(root, operator, owner, &workflow, installation).await?;
    let remote = &request
        .tasks
        .first()
        .ok_or("missing peer task")?
        .definition
        .capability
        .id;
    compare(root, endpoint, owner, &reports, remote).await?;
    assert!(request.inputs.is_empty());
    let additions = request
        .tasks
        .into_iter()
        .map(|mut task| {
            task.definition.execution = standalone();
            TaskChangeDto::Add {
                alias: task.alias,
                definition: task.definition,
            }
        })
        .collect();
    change(owner, &workflow, &request.request_id, additions).await
}

pub(super) struct Installation {
    recipe: RecipeReference,
    generation: u64,
}

impl Installation {
    fn remove_request(&self, installed: &ManagedResponse) -> TestResult<ManagedRequest> {
        let mut remove = managed("remove", ManagedAction::Remove {})?;
        if installed.installation != remove.installation
            || installed.recipe.as_ref() != Some(&self.recipe)
            || installed.generation != self.generation
            || installed.pending.is_some()
            || !installed.blockers.is_empty()
            || !matches!(installed.state.as_str(), "running" | "stopped")
            || installed.observed_running.is_none()
            || installed.observed_running != installed.desired_running
        {
            return Err(
                "retaining changed, blocked or uncertain installation, inspect inspection.json"
                    .into(),
            );
        }
        remove.expected_version = installed.version;
        Ok(remove)
    }

    pub(super) async fn remove(self, root: &TempDir, endpoint: &Url) -> TestResult {
        let operator = control_client(endpoint, OPERATOR_TOKEN)?;
        let inspect = managed("inspect", ManagedAction::Inspect {})?;
        let installed = operator.manage_resources(&inspect).await?;
        let inspection = fs::write(
            root.path().join("inspection.json"),
            serde_json::to_vec_pretty(&installed)?,
        );
        let remove = self.remove_request(&installed)?;
        // Even a lost reply must be followed by an independent inspection.
        // Do not retry the mutation or treat acceptance as proof of removal.
        let acceptance = operator.manage_resources(&remove).await;
        let state = operator.manage_resources(&inspect).await?;
        fs::write(
            root.path().join("removal.json"),
            serde_json::to_vec_pretty(&state)?,
        )?;
        if state.state != "removed" || state.pending.is_some() || !state.blockers.is_empty() {
            return Err(format!(
                "removal unconfirmed ({:?}), response {acceptance:?}",
                state.diagnostics
            )
            .into());
        }
        let owner = control_client(endpoint, OWNER_TOKEN)?;
        if owner
            .project_environments()
            .await?
            .items
            .iter()
            .any(|e| e.available && matches!(e.environment, ProjectEnvironmentDto::Podman { .. }))
        {
            return Err("project worker still advertised after removal".into());
        }
        acceptance?;
        inspection?;
        Ok(())
    }
}

pub(super) fn verify_brief(root: &TempDir, workflow: &str) -> TestResult {
    let direct: serde_json::Value =
        serde_json::from_slice(&fs::read(root.path().join("folder/brief"))?)?;
    assert_eq!(
        direct.get("workflow").and_then(|v| v.as_str()),
        Some(workflow)
    );
    Ok(())
}

#[test]
fn cleanup_preserves_uncertain_or_changed_installations() -> TestResult {
    let expected = Installation {
        recipe: RecipeReference {
            name: ManagedName::new("probe")?,
            digest: blake3::hash(b"disposable-recipe").to_string(),
        },
        generation: 1,
    };
    let mut observed = ManagedResponse {
        accepted_evaluation: None,
        evaluation: None,
        schema_version: MANAGED_SCHEMA_VERSION,
        installation: ManagedName::new("pair")?,
        version: 19,
        generation: 1,
        state: "running".into(),
        desired_running: Some(true),
        observed_running: Some(true),
        recipe: Some(expected.recipe.clone()),
        resources: vec![],
        blockers: vec![],
        pending: None,
        capabilities: vec![],
        diagnostics: vec![],
    };
    let request = expected.remove_request(&observed)?;
    assert_eq!(request.expected_version, 19);
    assert_eq!(request.action, ManagedAction::Remove {});
    observed.observed_running = None;
    assert!(expected.remove_request(&observed).is_err());
    observed.observed_running = Some(true);
    observed.pending = Some("apply".into());
    assert!(expected.remove_request(&observed).is_err());
    observed.pending = None;
    observed
        .blockers
        .push(milkdrift_capability::managed::ManagedBlocker {
            use_id: "reader".into(),
            execution: "measurement".into(),
            generation: 1,
            claim: 1,
            editing: vec![],
            state: "uncertain".into(),
        });
    assert!(expected.remove_request(&observed).is_err());
    observed.blockers.clear();
    observed.generation = 2;
    assert!(expected.remove_request(&observed).is_err());
    observed.generation = 1;
    observed.recipe = None;
    assert!(expected.remove_request(&observed).is_err());
    Ok(())
}

// The measuring process gets only an observer credential for a separate
// fixture on its host. The owner of the investigation never reads that store.
pub(super) async fn measurement(
    serving: &TempDir,
    host: &DaemonConfig,
    fixture: &mut Option<crate::RunningDaemon>,
) -> TestResult {
    let root = tempfile::tempdir_in(serving.path())?;
    let mut config = origin_configuration(
        &root,
        &Url::parse("http://127.0.0.1:0/")?,
        Recovery::Redirect,
    )?;
    config.host_id = "populated-fixture".into();
    config.peers = PeerHostConfig::Disabled;
    let observer = config
        .actors
        .iter_mut()
        .find(|actor| actor.actor == "human:measurement-review")
        .ok_or("missing observer")?;
    observer.preset = AuthorityPresetConfig::Observer;
    observer.authority.resources.daemon.configuration = false;
    let path = serving.path().join("timing.token");
    let mut entropy = [0; 32];
    getrandom::fill(&mut entropy).map_err(|_| "could not issue read credential")?;
    write_secret(&path, blake3::hash(&entropy).to_hex().as_str())?;
    config.secret_sources.insert(
        observer.credential_ref.clone(),
        SecretSourceConfig::File { path },
    );
    let daemon = fixture.insert(
        start_plan(
            config.validate(root.path())?,
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?,
        )
        .await?,
    );
    // Keep this store under the serving root through shutdown, including
    // when an error interrupts population partway through.
    drop(root.keep());
    let owner = control_client(&daemon.endpoint, OWNER_TOKEN)?;
    let mut first = None;
    for index in 0..16 {
        let request: CreateWorkflowRequest = serde_json::from_value(serde_json::json!({
            "request_id":format!("prior-{index}"),"title":format!("Earlier reading {index}"),"description":"Completed before the timed read",
            "tasks":[{"alias":"prior","definition":{
                "title":"Inspect local fixture","description":"Report its name","instructions":"Read the assigned fixture.",
                "capability":{"id":"golden-local-process","operation":"process.execute"},
                "inputs":{},"outputs":{},"dependencies":[],"required":true,"paths":[]
            }}],"inputs":{},"finish_when_settled":true,"limits":null
        }))?;
        let created = owner.create_workflow(&request).await?;
        crate::completed_tasks(&owner, &created.workflow_id).await?;
        first.get_or_insert(created.workflow_id);
    }
    let workflow = first.ok_or("no prior workflows")?;
    let observed = owner.workflow(&workflow).await?;
    fs::write(
        serving.path().join("expected.json"),
        serde_json::to_vec(&serde_json::json!({
            "workflow":workflow,"generation":observed.generation,"installation":"populated-fixture"
        }))?,
    )?;
    let profile = host
        .adapters
        .process_profiles
        .first()
        .ok_or("no measurement profile")?;
    let mut document: serde_json::Value = serde_json::from_slice(&fs::read(profile)?)?;
    let body = document.get_mut("profile").ok_or("missing profile")?;
    let binary = Path::new(
        body.get("executable")
            .and_then(|v| v.as_str())
            .ok_or("no local executable")?,
    )
    .with_file_name("connected-tasks");
    let bytes = fs::read(&binary)?;
    *body.get_mut("executable").ok_or("missing executable")? = serde_json::json!(binary);
    *body
        .pointer_mut("/implementation/content_digest")
        .ok_or("missing digest")? = serde_json::json!(format!("b3_{}", blake3::hash(&bytes)));
    *body
        .pointer_mut("/implementation/size_bytes")
        .ok_or("missing size")? = serde_json::json!(bytes.len());
    *body
        .get_mut("arguments")
        .ok_or("missing process arguments")? = serde_json::json!([
        "peer-read",
        "--root",
        serving.path(),
        "--port",
        daemon.endpoint.port().ok_or("missing port")?.to_string(),
        "--workflow",
        workflow
    ]);
    fs::write(profile, serde_json::to_vec(&document)?)?;
    Ok(())
}

pub(super) async fn check_measurement(
    serving: &TempDir,
    origin: &TempDir,
    owner: &ControlClient,
    workflow: &str,
    measured: &str,
) -> TestResult {
    let (task, bytes) = result(owner, workflow, measured, "host_result").await?;
    assert_eq!(
        task.peer_recovery.as_ref().map(|p| p.status.as_str()),
        Some("resolved")
    );
    assert_eq!(bytes, fs::read(serving.path().join("observation.json"))?);
    let read: serde_json::Value = serde_json::from_slice(&bytes)?;
    let expected: serde_json::Value =
        serde_json::from_slice(&fs::read(serving.path().join("expected.json"))?)?;
    for field in ["installation", "workflow", "generation"] {
        assert_eq!(read.get(field), expected.get(field));
    }
    for field in ["setup_us", "read_us"] {
        assert!(
            read.get(field)
                .and_then(|v| v.as_u64())
                .is_some_and(|us| us > 0)
        );
    }
    fs::write(origin.path().join("late-read.json"), bytes)?;
    Ok(())
}
