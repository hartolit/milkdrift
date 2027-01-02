use crate::{
    error::CliError,
    project_args::{EnvironmentArgs, EnvironmentKind, ProjectArgs, ProjectCommand},
    session::CliSession,
};
use milkdrift_control_protocol::projects::{
    ProjectCommandDto, ProjectCommandRequest, ProjectEnvironmentDto, ProjectSettingsDto,
};

pub(super) async fn execute(session: &CliSession, args: &ProjectArgs) -> Result<(), CliError> {
    let client = session.client();
    let command = match &args.command {
        ProjectCommand::List { limit, cursor } => {
            return session.output(
                "project.list",
                &client.projects(cursor.as_deref(), *limit).await?,
            );
        }
        ProjectCommand::Show { project } => {
            return session.output("project.show", &client.project(project).await?);
        }
        ProjectCommand::Directories {
            parent,
            cursor,
            limit,
        } => {
            return session.output(
                "project.directories",
                &client
                    .project_directories(parent.as_deref(), cursor.as_deref(), *limit)
                    .await?,
            );
        }
        ProjectCommand::Environments => {
            return session.output(
                "project.environments",
                &client.project_environments().await?,
            );
        }
        ProjectCommand::Receipt { request } => {
            return session.output("project.receipt", &client.project_receipt(request).await?);
        }
        ProjectCommand::Preview { file } => {
            let value = session
                .read_json(
                    file,
                    milkdrift_control_protocol::MAX_DOCUMENT_BYTES,
                    "project preview",
                )
                .await?;
            let request =
                serde_json::from_value(value).map_err(|e| CliError::Invalid(e.to_string()))?;
            return preview(session, &client.preview_project(&request).await?);
        }
        ProjectCommand::Attach { name, folder } => ProjectCommandDto::Attach {
            name: name.clone(),
            folder: folder.clone(),
            settings: initial_settings(),
        },
        ProjectCommand::Rename {
            project,
            name,
            expected_generation,
        } => ProjectCommandDto::Rename {
            project_id: project.clone(),
            expected_generation: *expected_generation,
            name: name.clone(),
        },
        ProjectCommand::Settings {
            project,
            expected_generation,
            settings,
        } => ProjectCommandDto::Settings {
            project_id: project.clone(),
            expected_generation: *expected_generation,
            settings: environment_settings(settings)?,
        },
        ProjectCommand::Remove {
            project,
            expected_generation,
        } => ProjectCommandDto::Remove {
            project_id: project.clone(),
            expected_generation: *expected_generation,
        },
        ProjectCommand::Associate {
            project,
            workflow,
            expected_generation,
        } => ProjectCommandDto::Associate {
            project_id: project.clone(),
            expected_generation: *expected_generation,
            workflow_id: workflow.clone(),
        },
    };
    let request = ProjectCommandRequest {
        request_id: session
            .cli()
            .command_id
            .clone()
            .ok_or_else(|| CliError::Internal("missing command identity".into()))?,
        command,
    };
    session.output("project.command", &client.project_command(&request).await?)
}

pub(super) fn preview(
    session: &CliSession,
    definition: &milkdrift_control_protocol::tasks::TaskDefinitionDto,
) -> Result<(), CliError> {
    use crate::output::line;
    use milkdrift_control_protocol::{
        task_execution::{TaskExecutionDto, TaskProjectAccessDto},
        tasks::TaskToolDto,
    };
    if session.cli().json {
        return session.output("project.preview", definition);
    }
    let TaskExecutionDto::Bound { binding } = &definition.execution else {
        return Err(CliError::Internal("missing project selection".into()));
    };
    let generation = definition
        .authoring_generation
        .ok_or_else(|| CliError::Internal("missing executor generation".into()))?;
    line(format_args!(
        "Preview only · {} · generation {}",
        binding.project_id.escape_debug(),
        binding.generation
    ))?;
    line(format_args!(
        "Executor  {} · {} · generation {}",
        definition.capability.id.escape_debug(),
        definition.capability.operation.escape_debug(),
        generation
    ))?;
    if let Some(policy) = &definition.actions {
        let retries = if policy.automatic_repair { "on" } else { "off" };
        line(format_args!(
            "Task proposals enabled · automatic format retries {retries}"
        ))?;
        if definition.inputs.is_empty()
            && let Some(model) = &binding.settings.tool_assistant
        {
            line(format_args!(
                "Tool assistant  {} · generation {} · may receive the goal and inspection instructions\n  Read only on the host  {}",
                model.capability.escape_debug(),
                model.generation,
                binding.folder.requested.escape_debug()
            ))?;
        }
        if policy.require_project_check {
            line(format_args!(
                "The final worker must pass the installed project check. The planner provides no check receipt."
            ))?;
        }
    }
    if definition
        .outputs
        .get(milkdrift_capability::PROJECT_CHECK)
        .is_some_and(|port| port.required)
    {
        line(format_args!(
            "The worker's project check must pass for this task to succeed."
        ))?;
    }
    let location = match &binding.settings.environment {
        ProjectEnvironmentDto::Host => "Host file tools".to_owned(),
        ProjectEnvironmentDto::Podman {
            capability,
            operation,
            generation,
        } => format!(
            "Rootless Podman · {} · {} · generation {generation} · /project",
            capability.escape_debug(),
            operation.escape_debug()
        ),
        ProjectEnvironmentDto::Process {
            capability,
            operation,
            generation,
        } => format!(
            "Host process {} · {} · generation {generation}",
            capability.escape_debug(),
            operation.escape_debug()
        ),
    };
    let access = match binding.access {
        TaskProjectAccessDto::None => "None",
        TaskProjectAccessDto::Read => "Read only",
        TaskProjectAccessDto::Write => "Read and write",
    };
    line(format_args!("Environment  {location}    Access  {access}"))?;
    let tools = binding
        .tools
        .iter()
        .map(|tool| match tool {
            TaskToolDto::ReadFile => "Read files".to_owned(),
            TaskToolDto::WriteFile => "Write files".to_owned(),
            TaskToolDto::Process { capability } => format!("Run {}", capability.id.escape_debug()),
        })
        .collect::<Vec<_>>()
        .join(", ");
    line(format_args!(
        "Model tools  {}",
        if tools.is_empty() { "None" } else { &tools }
    ))?;
    for (path, scope) in binding.paths.iter().zip(&binding.scopes) {
        line(format_args!(
            "{}  {}",
            if path.write { "Write" } else { "Read" },
            scope.physical.escape_debug()
        ))?;
        if scope.requested != scope.physical {
            line(format_args!(
                "  Selected as  {}",
                scope.requested.escape_debug()
            ))?;
        }
    }
    Ok(())
}

fn initial_settings() -> ProjectSettingsDto {
    ProjectSettingsDto {
        tool_assistant: None,
        environment: ProjectEnvironmentDto::Host,
        allow_changes: false,
    }
}

fn environment_settings(args: &EnvironmentArgs) -> Result<ProjectSettingsDto, CliError> {
    let environment = match args.environment {
        EnvironmentKind::Host => {
            if args.capability.is_some()
                || args.operation.is_some()
                || args.environment_generation.is_some()
            {
                return Err(CliError::Invalid(
                    "host file tools accept no process capability or generation".into(),
                ));
            }
            ProjectEnvironmentDto::Host
        }
        EnvironmentKind::Process | EnvironmentKind::Podman => {
            let capability = args.capability.clone().ok_or_else(|| {
                CliError::Invalid("configured environments require --capability".into())
            })?;
            let operation = args.operation.clone().ok_or_else(|| {
                CliError::Invalid("configured environments require --operation".into())
            })?;
            let generation = args.environment_generation.ok_or_else(|| {
                CliError::Invalid("configured environments require --environment-generation".into())
            })?;
            if matches!(args.environment, EnvironmentKind::Podman) {
                ProjectEnvironmentDto::Podman {
                    capability,
                    operation,
                    generation,
                }
            } else {
                ProjectEnvironmentDto::Process {
                    capability,
                    operation,
                    generation,
                }
            }
        }
    };
    Ok(ProjectSettingsDto {
        tool_assistant: args
            .tool_assistant
            .as_ref()
            .zip(args.assistant_generation)
            .map(|(capability, generation)| {
                milkdrift_control_protocol::projects::ProjectToolAssistantDto {
                    capability: capability.clone(),
                    generation,
                }
            }),
        environment,
        allow_changes: args.allow_changes,
    })
}
