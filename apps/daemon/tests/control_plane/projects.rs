//! Project authority, selection and recovery through the public clients.
use super::support::*;
use milkdrift_control_protocol::projects::{
    ProjectCommandDto, ProjectCommandRequest, ProjectEnvironmentDto, ProjectSettingsDto,
};
fn settings(write: bool) -> ProjectSettingsDto {
    ProjectSettingsDto {
        tool_assistant: None,
        environment: ProjectEnvironmentDto::Host,
        allow_changes: write,
    }
}
fn command(key: &str, command: ProjectCommandDto) -> ProjectCommandRequest {
    ProjectCommandRequest {
        request_id: key.into(),
        command,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn operator_files_and_their_ancestors_are_protected_but_sibling_projects_remain_usable()
-> TestResult {
    let directory = TempDir::new()?;
    let profile = configured_process_profile(&directory)?;
    let mut config = configuration_document_with_process_profiles(&directory, 32, vec![])?;
    owner(&mut config)?;
    let configuration = directory.path().join("configuration");
    let credentials = directory.path().join("credentials");
    let profiles = directory.path().join("profiles");
    for folder in [&configuration, &credentials, &profiles] {
        fs::create_dir(folder)?;
    }
    let credential = credentials.join("controller.token");
    fs::rename(directory.path().join("controller.token"), &credential)?;
    config.secret_sources.insert(
        "credential:controller".into(),
        SecretSourceConfig::File { path: credential },
    );
    let protected_profile = profiles.join("process.json");
    fs::copy(profile, &protected_profile)?;
    config.adapters.process_profiles.push(protected_profile);
    let source = configuration.join("daemon.toml");
    fs::write(&source, toml::to_string(&config)?)?;
    let daemon = start(DaemonConfig::load(&source)?, CONTROLLER_TOKEN).await?;
    for (index, folder) in [
        configuration.as_path(),
        credentials.as_path(),
        profiles.as_path(),
        directory.path(),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(
            daemon
                .client
                .project_command(&command(
                    &format!("protected-file-{index}"),
                    ProjectCommandDto::Attach {
                        name: "Forbidden operator files".into(),
                        folder: folder.to_string_lossy().into_owned(),
                        settings: settings(false),
                    },
                ))
                .await
                .is_err()
        );
    }
    // Directory ancestry is precise: a sibling does not expose the protected file.
    let sibling = configuration.join("project");
    fs::create_dir(&sibling)?;
    let project = daemon
        .client
        .project_command(&command(
            "safe-sibling",
            ProjectCommandDto::Attach {
                name: "Sibling project".into(),
                folder: sibling.to_string_lossy().into_owned(),
                settings: settings(false),
            },
        ))
        .await?
        .project;
    assert_eq!(
        daemon.client.project(&project.id).await?.availability,
        "available"
    );
    assert_eq!(
        fs::read_to_string(credentials.join("controller.token"))?,
        CONTROLLER_TOKEN
    );
    daemon.stop().await
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn root_directory_choices_respect_page_size_and_actor_bound_continuations() -> TestResult {
    use milkdrift_authority::{AccessMode, FilesystemScope};
    let directory = TempDir::new()?;
    let roots = TempDir::new()?;
    let first = roots.path().join("first");
    let second = roots.path().join("second");
    fs::create_dir(&first)?;
    fs::create_dir(&second)?;
    let mut config = configuration_document_with_process_profiles(&directory, 32, vec![])?;
    owner(&mut config)?;
    config
        .actors
        .first_mut()
        .ok_or("controller absent")?
        .authority
        .resources
        .filesystem = [&first, &second]
        .into_iter()
        .map(|root| {
            FilesystemScope::from_canonical_host_path(
                root,
                std::collections::BTreeSet::from([AccessMode::Read]),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let first_page = daemon.client.project_directories(None, None, 1).await?;
    assert_eq!(first_page.items.len(), 1);
    let cursor = first_page
        .next_cursor
        .as_deref()
        .ok_or("next root page absent")?;
    let second_page = daemon
        .client
        .project_directories(None, Some(cursor), 1)
        .await?;
    assert_eq!(second_page.items.len(), 1);
    assert_ne!(
        first_page.items.first().ok_or("first root absent")?.path,
        second_page.items.first().ok_or("second root absent")?.path
    );
    assert!(second_page.next_cursor.is_none());
    assert!(
        client(&daemon.endpoint, OBSERVER_TOKEN)?
            .project_directories(None, Some(cursor), 1)
            .await
            .is_err()
    );
    daemon.stop().await
}
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn aliases_conflict_replaced_roots_become_unavailable_and_storage_is_protected() -> TestResult
{
    let directory = TempDir::new()?;
    let folders = TempDir::new()?;
    let original = folders.path().join("project");
    std::fs::create_dir(&original)?;
    let alias = folders.path().join("alias");
    std::os::unix::fs::symlink(&original, &alias)?;
    let mut config = configuration_document_with_process_profiles(&directory, 32, vec![])?;
    owner(&mut config)?;
    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let attached = daemon
        .client
        .project_command(&command(
            "original",
            ProjectCommandDto::Attach {
                name: "Original".into(),
                folder: original.to_string_lossy().into_owned(),
                settings: settings(false),
            },
        ))
        .await?
        .project;
    assert!(
        daemon
            .client
            .project_command(&command(
                "alias",
                ProjectCommandDto::Attach {
                    name: "Alias".into(),
                    folder: alias.to_string_lossy().into_owned(),
                    settings: settings(false)
                }
            ))
            .await
            .is_err()
    );
    assert!(
        daemon
            .client
            .project_command(&command(
                "store",
                ProjectCommandDto::Attach {
                    name: "Forbidden".into(),
                    folder: directory.path().join("data").to_string_lossy().into_owned(),
                    settings: settings(false)
                }
            ))
            .await
            .is_err()
    );
    std::fs::rename(&original, folders.path().join("moved"))?;
    std::fs::create_dir(&original)?;
    assert_ne!(
        daemon.client.project(&attached.id).await?.availability,
        "available"
    );
    assert!(
        daemon
            .client
            .project_command(&command(
                "unavailable-settings",
                ProjectCommandDto::Settings {
                    project_id: attached.id,
                    expected_generation: 1,
                    settings: settings(true)
                }
            ))
            .await
            .is_err()
    );
    daemon.stop().await
}

fn owner(config: &mut DaemonConfig) -> TestResult {
    let actor = config.actors.first_mut().ok_or("missing fixture actor")?;
    actor.preset = AuthorityPresetConfig::ProjectOwner;
    actor.authority.resources.daemon.configuration = false;
    Ok(())
}
use milkdrift_control_protocol::{
    projects::ProjectPreviewRequest,
    task_execution::{TaskExecutionDto, TaskProjectAccessDto},
};
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn accepted_project_bindings_survive_settings_edits_and_exact_replay() -> TestResult {
    let directory = TempDir::new()?;
    let project_folder = directory.path().join("bound-project");
    fs::create_dir(&project_folder)?;
    let profile = configured_process_profile(&directory)?;
    let mut document: serde_json::Value = serde_json::from_slice(&fs::read(&profile)?)?;
    *document
        .pointer_mut("/profile/working_directory")
        .ok_or("working directory missing")? = serde_json::json!({"type":"project"});
    fs::write(&profile, serde_json::to_vec(&document)?)?;
    let mut config = configuration_document_with_process_profiles(&directory, 32, vec![profile])?;
    owner(&mut config)?;
    let daemon = start(config.clone().validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let process_settings = ProjectSettingsDto {
        tool_assistant: None,
        environment: ProjectEnvironmentDto::Process {
            capability: "golden-local-process".into(),
            operation: "process.execute".into(),
            generation: 2,
        },
        allow_changes: true,
    };
    let project = daemon
        .client
        .project_command(&ProjectCommandRequest {
            request_id: "task-project".into(),
            command: ProjectCommandDto::Attach {
                name: "Bound task project".into(),
                folder: project_folder.to_string_lossy().into_owned(),
                settings: process_settings.clone(),
            },
        })
        .await?
        .project;
    let mut create = create_request("project-bound-work", false);
    create.project_id = Some(project.id.clone());
    create
        .tasks
        .first_mut()
        .ok_or("task missing")?
        .definition
        .execution = TaskExecutionDto::Project {
        expected_generation: 1,
    };
    let preview = ProjectPreviewRequest {
        project_id: project.id.clone(),
        definition: create
            .tasks
            .first()
            .ok_or("missing task")?
            .definition
            .clone(),
    };
    let effective = daemon.client.preview_project(&preview).await?;
    assert!(matches!(
        effective.execution,
        TaskExecutionDto::Bound { .. }
    ));
    assert_eq!(effective.authoring_generation, Some(2));
    let accepted = daemon.client.create_workflow(&create).await?;
    let task_id = accepted
        .aliases
        .get("inspect")
        .ok_or("accepted alias missing")?;
    let original = wait_task(
        &daemon.client,
        &accepted.workflow_id,
        task_id,
        TaskStateDto::Queued,
    )
    .await?;
    let TaskExecutionDto::Bound { binding } = &original.definition.execution else {
        return Err("accepted project task lacks binding".into());
    };
    assert_eq!(binding.generation, 1);
    assert_eq!(binding.access, TaskProjectAccessDto::Write);
    assert_eq!(
        binding.folder.physical,
        project_folder.canonicalize()?.to_string_lossy()
    );
    assert!(
        binding.tools.is_empty(),
        "direct process needs no model tool catalog"
    );

    daemon
        .client
        .project_command(&ProjectCommandRequest {
            request_id: "change-defaults".into(),
            command: ProjectCommandDto::Settings {
                project_id: project.id.clone(),
                expected_generation: 1,
                settings: ProjectSettingsDto {
                    tool_assistant: None,
                    environment: ProjectEnvironmentDto::Host,
                    allow_changes: false,
                },
            },
        })
        .await?;
    assert_eq!(daemon.client.create_workflow(&create).await?, accepted);
    let mut definition = original.definition.clone();
    definition.title = "Only the title changed".into();
    let edit = ChangeWorkflowRequest {
        request_id: "bound-title-edit".into(),
        expected_generation: daemon
            .client
            .workflow(&accepted.workflow_id)
            .await?
            .generation,
        changes: vec![TaskChangeDto::Revise {
            task: task_id.clone(),
            expected_version: original.version,
            definition,
        }],
    };
    let edited = daemon
        .client
        .change_workflow(&accepted.workflow_id, &edit)
        .await?;
    let retained = daemon.client.task(&accepted.workflow_id, task_id).await?;
    assert_eq!(retained.definition.execution, original.definition.execution);
    assert_eq!(retained.definition.paths, original.definition.paths);

    let mut stale = create.clone();
    stale.request_id = "stale-project-choice".into();
    let error = daemon
        .client
        .create_workflow(&stale)
        .await
        .err()
        .ok_or("stale choice accepted")?;
    assert!(matches!(error, ClientError::Api(error) if error.code == ErrorCode::Conflict));
    let mut explicit = create.clone();
    explicit.request_id = "explicit-current-choice".into();
    explicit
        .tasks
        .first_mut()
        .ok_or("task missing")?
        .definition
        .execution = TaskExecutionDto::Explicit {
        expected_generation: 2,
        settings: process_settings,
        access: TaskProjectAccessDto::Write,
        tools: Vec::new(),
    };
    assert!(daemon.client.create_workflow(&explicit).await.is_err());
    assert!(daemon.client.preview_project(&preview).await.is_err());
    assert_eq!(
        daemon
            .client
            .workflows_in_project("", None, 50, Some(&project.id), false)
            .await?
            .items
            .len(),
        1
    );
    let observer = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    assert!(observer.project(&project.id).await.is_err());
    assert!(
        daemon
            .client
            .project_command(&command(
                "used",
                ProjectCommandDto::Remove {
                    project_id: project.id.clone(),
                    expected_generation: 2
                }
            ))
            .await
            .is_err()
    );
    daemon.stop().await?;

    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    assert_eq!(daemon.client.create_workflow(&create).await?, accepted);
    assert_eq!(
        daemon
            .client
            .change_workflow(&accepted.workflow_id, &edit)
            .await?,
        edited
    );
    assert_eq!(
        daemon
            .client
            .task(&accepted.workflow_id, task_id)
            .await?
            .definition
            .execution,
        original.definition.execution
    );
    daemon.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_recovers_registration_and_associates_without_rewriting_queued_access() -> TestResult {
    let directory = TempDir::new()?;
    let profile = configured_process_profile(&directory)?;
    let mut config = configuration_document_with_process_profiles(&directory, 32, vec![profile])?;
    owner(&mut config)?;
    let folder = directory.path().join("notes");
    fs::create_dir(&folder)?;
    let native = folder.to_str().ok_or("fixture path")?;
    let daemon = start(config.clone().validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let attach = ["project", "attach", "Notes", native];
    let receipt = cli_ok(&daemon, &directory, "cli-attach", &attach)?;
    let id = receipt
        .pointer("/project/id")
        .and_then(serde_json::Value::as_str)
        .ok_or("project id")?;
    let mut create = create_request("queued-before-association", false);
    let task = &mut create.tasks.first_mut().ok_or("task")?.definition;
    task.paths
        .push(milkdrift_control_protocol::tasks::PathAccess {
            path: native.into(),
            write: false,
        });
    let accepted = daemon.client.create_workflow(&create).await?;
    let workflow = &accepted.workflow_id;
    let task = accepted.aliases.get("inspect").ok_or("alias")?;
    let before = wait_task(&daemon.client, workflow, task, TaskStateDto::Queued).await?;
    assert_eq!(
        daemon
            .client
            .workflows_in_project("", None, 10, None, true)
            .await?
            .items
            .len(),
        1
    );
    cli_ok(
        &daemon,
        &directory,
        "group",
        &[
            "project",
            "associate",
            id,
            workflow,
            "--expected-generation",
            "1",
        ],
    )?;
    let after = daemon.client.task(workflow, task).await?;
    assert_eq!(after.definition, before.definition);
    assert_eq!(after.definition.execution, TaskExecutionDto::Standalone);
    assert_eq!(daemon.client.create_workflow(&create).await?, accepted);
    assert!(
        daemon
            .client
            .workflows_in_project("", None, 10, None, true)
            .await?
            .items
            .is_empty()
    );
    assert_eq!(
        daemon
            .client
            .workflows_in_project("", None, 10, Some(id), false)
            .await?
            .items
            .len(),
        1
    );
    daemon.stop().await?;
    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    assert_eq!(
        cli_ok(
            &daemon,
            &directory,
            "recover",
            &["project", "receipt", "cli-attach"]
        )?,
        receipt
    );
    assert_eq!(cli_ok(&daemon, &directory, "cli-attach", &attach)?, receipt);
    assert!(
        !cli(
            &daemon,
            &directory,
            "cli-attach",
            &["project", "attach", "Changed", native],
            true
        )?
        .0
    );
    assert_eq!(
        daemon
            .client
            .workflow(workflow)
            .await?
            .project_id
            .as_deref(),
        Some(id)
    );
    let unused = directory.path().join("unused");
    fs::create_dir(&unused)?;
    let project = daemon
        .client
        .project_command(&command(
            "temporary",
            ProjectCommandDto::Attach {
                name: "Temporary".into(),
                folder: unused.to_string_lossy().into(),
                settings: settings(false),
            },
        ))
        .await?
        .project;
    let note = unused.join("notes.txt");
    fs::write(&note, b"external edit")?;
    cli_ok(
        &daemon,
        &directory,
        "forget",
        &[
            "project",
            "remove",
            &project.id,
            "--expected-generation",
            "1",
        ],
    )?;
    assert_eq!(fs::read(&note)?, b"external edit");
    assert!(daemon.client.project(&project.id).await.is_err());
    daemon.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_process_enters_the_selected_folder_and_requires_current_permission() -> TestResult
{
    let directory = TempDir::new()?;
    let folder = directory.path().join("repository");
    fs::create_dir(&folder)?;
    fs::write(folder.join("repository.txt"), "disposable")?;
    let profile = configured_process_profile(&directory)?;
    let mut document: serde_json::Value = serde_json::from_slice(&fs::read(&profile)?)?;
    *document
        .pointer_mut("/profile/working_directory")
        .ok_or("cwd")? = serde_json::json!({"type":"project"});
    *document
        .pointer_mut("/profile/arguments")
        .ok_or("arguments")? = serde_json::json!(["placement", ".", "local"]);
    fs::write(&profile, serde_json::to_vec(&document)?)?;
    let mut config = configuration_document_with_process_profiles(&directory, 32, vec![profile])?;
    owner(&mut config)?;
    let observer = config.actors.get_mut(1).ok_or("observer")?;
    observer.authority.resources.workflow_run = WorkflowRunScope::Any;
    observer.authority.dangerous_allow_broad_authority = true;
    let daemon = start(config.clone().validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let project = daemon
        .client
        .project_command(&command(
            "register",
            ProjectCommandDto::Attach {
                name: "Repository".into(),
                folder: folder.to_string_lossy().into(),
                settings: ProjectSettingsDto {
                    tool_assistant: None,
                    environment: ProjectEnvironmentDto::Process {
                        capability: "golden-local-process".into(),
                        operation: "process.execute".into(),
                        generation: 2,
                    },
                    allow_changes: true,
                },
            },
        ))
        .await?
        .project;
    let review = |generation: &str| {
        cli(
            &daemon,
            &directory,
            "preview",
            &[
                "workflow",
                "start",
                "Inspect the repository",
                "--agent",
                "golden-local-process",
                "--project",
                &project.id,
                "--project-generation",
                generation,
                "--preview",
            ],
            false,
        )
    };
    let (ok, refusal) = review("2")?;
    assert!(!ok && refusal.contains("project show"), "{refusal}");
    let (ok, access) = review("1")?;
    assert!(
        ok && access.contains("Read and write") && access.contains("generation 2"),
        "{access}"
    );
    assert!(!folder.join("entries").exists());
    let mut create = create_request("process-in-project", true);
    create.project_id = Some(project.id.clone());
    let definition = &mut create.tasks.first_mut().ok_or("task")?.definition;
    definition.execution = TaskExecutionDto::Project {
        expected_generation: 1,
    };
    let mut preview = ProjectPreviewRequest {
        project_id: project.id.clone(),
        definition: definition.clone(),
    };
    daemon.client.preview_project(&preview).await?;
    preview.definition.execution = TaskExecutionDto::Explicit {
        expected_generation: 1,
        settings: settings(false),
        access: TaskProjectAccessDto::None,
        tools: vec![],
    };
    assert!(daemon.client.preview_project(&preview).await.is_err());
    let receipt = daemon.client.create_workflow(&create).await?;
    let task = receipt.aliases.get("inspect").ok_or("alias")?;
    wait_task(
        &daemon.client,
        &receipt.workflow_id,
        task,
        TaskStateDto::Completed,
    )
    .await?;
    let entries = folder.join("entries");
    assert_eq!(
        fs::read_to_string(&entries)?,
        "host=local repository=disposable\n"
    );
    let other = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let hidden = other.task(&receipt.workflow_id, task).await?;
    assert!(hidden.definition.paths.is_empty());
    assert_eq!(hidden.definition.execution, TaskExecutionDto::Restricted);
    assert!(!serde_json::to_string(&hidden)?.contains(folder.to_str().ok_or("folder")?));
    create.request_id = "after-grant-change".into();
    daemon
        .client
        .preview_project(&ProjectPreviewRequest {
            project_id: project.id.clone(),
            definition: create.tasks.first().ok_or("task")?.definition.clone(),
        })
        .await?;
    daemon.stop().await?;
    let actor = config.actors.first_mut().ok_or("owner")?;
    actor.grant_revision += 1;
    actor.preset = AuthorityPresetConfig::Controller;
    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    assert!(daemon.client.create_workflow(&create).await.is_err());
    assert_eq!(
        fs::read_to_string(&entries)?,
        "host=local repository=disposable\n"
    );
    daemon.stop().await
}
