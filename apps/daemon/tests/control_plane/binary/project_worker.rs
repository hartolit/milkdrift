//! Exercise the real child process, project pin helper and managed owner through separate grants.
use super::*;
use milkdrift_authority::{AccessMode, FilesystemScope};
use milkdrift_capability::managed::{
    MANAGED_SCHEMA_VERSION, ManagedAction, ManagedName, ManagedRequest,
};
use milkdrift_control_protocol::{
    methods::{
        MethodCommandDto, MethodCommandRequest, MethodExportDto, MethodSelectionDto,
        MethodTemplateDto,
    },
    projects::{
        ProjectCommandDto, ProjectCommandRequest, ProjectEnvironmentDto, ProjectSettingsDto,
    },
    task_execution::{TaskExecutionDto, TaskProjectAccessDto},
    tasks::TaskOutputDeclarationDto,
};
use milkdrift_managed_linux::{LinuxManagerConfig, LinuxRecipe};
use std::{os::unix::fs::PermissionsExt, path::PathBuf};

fn directory_from(name: &str) -> TestResult<PathBuf> {
    let path = PathBuf::from(std::env::var(name)?);
    assert!(
        path.is_absolute() && path.is_dir(),
        "{name} must name an absolute directory"
    );
    Ok(path)
}

#[tokio::test]
#[ignore = "requires an approved local worker image and disposable rootless Podman installation"]
async fn public_project_worker_selection_and_method_activation() -> TestResult {
    let recipe_file = PathBuf::from(std::env::var("MILKDRIFT_LINUX_RECIPE")?);
    let recipe = LinuxRecipe::from_json(&fs::read(&recipe_file)?)?.reference()?;
    let directory = tempfile::Builder::new()
        .prefix("project-client-")
        .tempdir_in(directory_from("MILKDRIFT_LINUX_EVIDENCE_PARENT")?)?;
    let mut config = configuration_document_with_process_profiles(&directory, 32, vec![])?;
    let root = directory.keep();
    let manager = root.join("manager");
    let project = root.join("folder");
    let quadlet = tempfile::tempdir_in(directory_from("MILKDRIFT_QUADLET_TEST_PARENT")?)?.keep();
    fs::create_dir(&manager)?;
    fs::create_dir(&project)?;
    for folder in [&root, &manager, &project, &quadlet] {
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
    }
    fs::write(project.join("brief"), b"paired measurement")?;
    let actor = config.actors.get_mut(1).ok_or("missing project actor")?;
    actor.preset = AuthorityPresetConfig::MethodOwner;
    actor.authority = ActorGrantConfig::dangerous_administrator();
    actor.authority.resources.daemon.configuration = false;
    actor.authority.resources.filesystem = vec![FilesystemScope::from_canonical_host_path(
        &project,
        [AccessMode::Read].into(),
    )?];
    config.adapters.managed_linux = Some(LinuxManagerConfig {
        state_root: manager,
        quadlet_directory: quadlet,
        systemd_directory: directory_from("MILKDRIFT_SYSTEMD_TEST_DIRECTORY")?,
        recipes: vec![recipe_file],
    });
    let path = root.join("daemon.toml");
    fs::write(&path, toml::to_string(&config)?)?;
    let daemon = start(&path, Url::parse("http://127.0.0.1:0/")?, &root).await?;
    let user = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let request = ManagedRequest {
        schema_version: MANAGED_SCHEMA_VERSION,
        command: ManagedName::new("prepare")?,
        installation: ManagedName::new("pair")?,
        expected_version: 0,
        action: ManagedAction::Prepare {
            recipe: recipe.clone(),
        },
    };
    assert!(user.manage_resources(&request).await.is_err());
    let preview = daemon.client.manage_resources(&request).await?;
    assert_eq!(preview.state, "prepared", "{:?}", preview.diagnostics);
    let response = daemon
        .client
        .manage_resources(&ManagedRequest {
            command: ManagedName::new("apply")?,
            action: ManagedAction::Apply { recipe },
            ..request.clone()
        })
        .await?;
    // Mutations return the accepted intent. Read the observed installation separately.
    assert!(response.pending.is_some());
    let inspect = ManagedRequest {
        command: ManagedName::new("inspect")?,
        action: ManagedAction::Inspect {},
        ..request.clone()
    };
    let installed = daemon.client.manage_resources(&inspect).await?;
    assert!(installed.pending.is_none(), "{:?}", installed.diagnostics);
    let result = exercise(&user, &daemon.endpoint, &root).await;
    let state = daemon.client.manage_resources(&inspect).await?;
    assert!(state.blockers.is_empty(), "{:?}", state.blockers);
    daemon
        .client
        .manage_resources(&ManagedRequest {
            command: ManagedName::new("remove")?,
            expected_version: state.version,
            action: ManagedAction::Remove {},
            ..request
        })
        .await?;
    let removed = daemon.client.manage_resources(&inspect).await?;
    fs::write(
        root.join("removal.json"),
        serde_json::to_vec_pretty(&removed)?,
    )?;
    assert_eq!(removed.state, "removed", "{:?}", removed.diagnostics);
    assert!(
        !user
            .project_environments()
            .await?
            .items
            .iter()
            .any(|e| e.available && matches!(e.environment, ProjectEnvironmentDto::Podman { .. }))
    );
    assert_eq!(fs::read(project.join("brief"))?, b"paired measurement");
    daemon.stop()?;
    result
}

async fn exercise(user: &ControlClient, endpoint: &Url, directory: &Path) -> TestResult {
    let choice = user
        .project_environments()
        .await?
        .items
        .into_iter()
        .find(|e| e.available && matches!(e.environment, ProjectEnvironmentDto::Podman { .. }))
        .ok_or("worker unavailable")?;
    let ProjectEnvironmentDto::Podman {
        capability,
        operation,
        generation,
    } = choice.environment.clone()
    else {
        return Err("wrong worker".into());
    };
    let root = user
        .project_directories(None, None, 1)
        .await?
        .items
        .into_iter()
        .next()
        .ok_or("no readable root")?;
    let project = user
        .project_command(&ProjectCommandRequest {
            request_id: "attach".into(),
            command: ProjectCommandDto::Attach {
                name: "Measurements".into(),
                folder: root.path,
                settings: ProjectSettingsDto {
                    tool_assistant: None,
                    environment: choice.environment,
                    allow_changes: false,
                },
            },
        })
        .await?
        .project;
    let mut definition = task_definition(&capability, &operation);
    let port = user
        .task_session()
        .await?
        .authoring
        .into_iter()
        .find(|c| c.capability.id == capability && c.generation == generation)
        .and_then(|c| c.outputs.into_iter().find(|p| p.name == "worker_result"))
        .ok_or("worker port missing")?;
    definition.authoring_generation = Some(generation);
    definition.execution = TaskExecutionDto::Project {
        expected_generation: project.generation,
    };
    definition.outputs.insert(
        port.name,
        TaskOutputDeclarationDto {
            required: true,
            media_type: port.media_type,
            max_bytes: port.max_bytes,
        },
    );
    let command = |argv: &[&str]| {
        BTreeMap::from([(
            "command".into(),
            InputBinding::Inline {
                value: InputValue::Text {
                    text: serde_json::json!({"argv":argv}).to_string(),
                },
            },
        )])
    };
    definition.inputs = command(&["/usr/bin/pwd"]);
    let mut request = create_request("project-worker", false);
    request.project_id = Some(project.id);
    request.finish_when_settled = false;
    request
        .tasks
        .first_mut()
        .ok_or("no inspect task")?
        .definition = definition.clone();
    let receipt = user.create_workflow(&request).await?;
    let workflow = receipt.workflow_id;
    let task = receipt.aliases.get("inspect").ok_or("no initial alias")?;
    verify(
        user,
        &workflow,
        task,
        &capability,
        generation,
        "/project\n",
        false,
    )
    .await?;
    let (ok, text) = run_cli(
        endpoint,
        directory,
        "observer.token",
        "read-result",
        &["workflow", "result", &workflow, task],
        false,
    )?;
    assert!(
        ok && text.contains("/project · read only")
            && text.contains("Output worker_result")
            && text.contains("milkdrift artifact get "),
        "{text}"
    );
    definition.inputs = command(&["/usr/bin/cat", "brief"]);
    let call = |id: &str, command| MethodCommandRequest {
        request_id: id.into(),
        command,
    };
    let saved = user
        .method_command(&call(
            "save",
            MethodCommandDto::Save {
                method_id: None,
                expected_generation: 0,
                template: MethodTemplateDto {
                    name: "Read measurement brief".into(),
                    parameters: BTreeMap::new(),
                    instructions: BTreeMap::new(),
                    apply_instructions: BTreeMap::new(),
                    calls: vec![],
                    tasks: vec![NewTaskDto {
                        alias: "read".into(),
                        definition,
                    }],
                    exports: BTreeMap::from([(
                        "measurement".into(),
                        MethodExportDto {
                            task: "read".into(),
                            output: "worker_result".into(),
                        },
                    )]),
                },
            },
        ))
        .await?;
    let selection = MethodSelectionDto {
        workflow_id: workflow.clone(),
        method_id: saved.id,
        bindings: BTreeMap::new(),
        prerequisites: BTreeMap::new(),
        purpose: "Read the paired fixture".into(),
        automatic: false,
        reviewer: None,
    };
    let preview = user.preview_method(&selection).await?;
    let queued = user
        .method_command(&call(
            "queue",
            MethodCommandDto::Queue {
                use_id: None,
                expected_version: 0,
                selection,
                interface: preview.interface,
                envelope: preview.envelope,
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
    let accepted = user.method_command(&activate).await?;
    assert_eq!(user.method_command(&activate).await?, accepted);
    let task = accepted
        .aliases
        .get("read")
        .ok_or("missing expanded alias")?;
    verify(
        user,
        &workflow,
        task,
        &capability,
        generation,
        "paired measurement",
        true,
    )
    .await
}

async fn verify(
    user: &ControlClient,
    workflow: &str,
    task: &str,
    capability: &str,
    generation: u64,
    expected: &str,
    expanded: bool,
) -> TestResult {
    let read = wait_task(user, workflow, task, TaskStateDto::Completed).await?;
    assert_eq!(read.method_origin.is_some(), expanded);
    let result = read.result.ok_or("result hidden")?;
    let worker = result.project_worker.ok_or("worker selection hidden")?;
    assert_eq!(worker.access, TaskProjectAccessDto::Read);
    assert_eq!(worker.directory, "/project");
    assert_eq!(worker.capability, capability);
    assert_eq!(worker.generation, generation);
    let output = result
        .outputs
        .get("worker_result")
        .ok_or("missing named output")?;
    let artifact = output.artifact_id.as_deref().ok_or("output hidden")?;
    let bytes = user
        .artifact_range(
            artifact,
            0,
            output.bytes.checked_sub(1).ok_or("empty output")?,
        )
        .await?
        .bytes;
    let value: serde_json::Value = serde_json::from_slice(&bytes)?;
    assert_eq!(value.get("stdout").and_then(|v| v.as_str()), Some(expected));
    Ok(())
}
