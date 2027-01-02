//! Start with one task. Only an explicit delegation lets its response propose more work.
use crate::{error::CliError, session::CliSession, workflow_args::StartArgs};
use milkdrift_capability::{PROJECT_CHECK, PROJECT_CHECK_BYTES, PROJECT_CHECK_MEDIA};
use milkdrift_control_protocol::tasks::{
    ChangeWorkflowRequest, CreateWorkflowRequest, DependencyPredicateDto, InputBinding, InputValue,
    NewTaskDto, TaskActionPolicyDto, TaskCapabilityAuthoringDto, TaskChangeDto, TaskDefinitionDto,
    TaskOutputDeclarationDto, TaskOutputPortDto, TaskSessionDto, TaskStateDto,
};
use std::{collections::BTreeMap, path::Path};

pub(super) async fn execute(session: &CliSession, args: &StartArgs) -> Result<(), CliError> {
    let (client, choices) = super::pinned_session(session).await?;
    let contract = select(&choices, args.agent.as_deref())?;
    let mut definition = definition(contract, &args.instructions)?;
    if args.check_project {
        let port = project_check(contract).ok_or(CliError::Guidance(
            "Run workflow capabilities and choose a model with project checks available using --agent.",
        ))?;
        if !args.delegate {
            definition.outputs.insert(
                port.name.clone(),
                TaskOutputDeclarationDto {
                    required: true,
                    media_type: port.media_type.clone(),
                    max_bytes: port.max_bytes,
                },
            );
        }
    }
    if args.delegate {
        if contract.category != "model" || !contract.supports_actions {
            return Err(CliError::Guidance(
                "--delegate requires a model that can propose tasks. Run workflow capabilities and choose one with --agent, or omit --delegate for a single task.",
            ));
        }
        definition.actions = Some(TaskActionPolicyDto {
            automatic_repair: true,
            require_project_check: args.check_project,
        });
    }
    if let Some((path, key, maximum)) = input_slot(
        contract,
        args.text_file.as_deref(),
        choices.input_limit_bytes,
    )? {
        let bytes = session.read_bounded(path, maximum, "text input").await?;
        let text = String::from_utf8(bytes)
            .map_err(|_| CliError::Guidance("--text-file requires UTF-8 text."))?;
        definition.inputs.insert(
            key.to_owned(),
            InputBinding::Inline {
                value: InputValue::Text { text },
            },
        );
    }
    if let Some((id, expected_generation)) = args.project.as_ref().zip(args.project_generation) {
        definition.execution =
            milkdrift_control_protocol::task_execution::TaskExecutionDto::Project {
                expected_generation,
            };
        if args.preview {
            let request = milkdrift_control_protocol::projects::ProjectPreviewRequest {
                project_id: id.clone(),
                definition,
            };
            let resolved = client.preview_project(&request).await?;
            confirm_preview(&request.definition, &resolved, id, expected_generation)?;
            return crate::command::project::preview(session, &resolved);
        }
    }
    let request = CreateWorkflowRequest {
        project_id: args.project.clone(),
        request_id: request_id(session)?,
        title: definition.title.clone(),
        description: String::new(),
        tasks: vec![NewTaskDto {
            alias: "work".into(),
            definition,
        }],
        inputs: BTreeMap::new(),
        // Pending proposals also block completion. A batch that only adds work
        // can finish once that work settles without another planning round.
        finish_when_settled: true,
        limits: None,
    };
    super::display::receipt(
        session,
        "workflow.start",
        &client.create_workflow(&request).await?,
    )
}

fn confirm_preview(
    requested: &TaskDefinitionDto,
    resolved: &TaskDefinitionDto,
    project: &str,
    generation: u64,
) -> Result<(), CliError> {
    use milkdrift_control_protocol::{
        projects::ProjectEnvironmentDto,
        task_execution::{TaskExecutionDto, TaskProjectAccessDto},
        tasks::TaskToolDto,
    };
    let mismatch = CliError::Guidance(
        "Preview did not confirm the requested project, model or checks. Review the project and run --preview again.",
    );
    let TaskExecutionDto::Bound { binding } = &resolved.execution else {
        return Err(mismatch);
    };
    if binding.project_id != project
        || binding.generation != generation
        || requested.capability != resolved.capability
        || requested.authoring_generation != resolved.authoring_generation
        || requested.actions != resolved.actions
        || requested.outputs.get(PROJECT_CHECK) != resolved.outputs.get(PROJECT_CHECK)
    {
        return Err(mismatch);
    }
    if requested.outputs.contains_key(PROJECT_CHECK)
        || requested
            .actions
            .as_ref()
            .is_some_and(|policy| policy.require_project_check)
    {
        let ProjectEnvironmentDto::Podman {
            capability,
            operation,
            ..
        } = &binding.settings.environment
        else {
            return Err(mismatch);
        };
        if !binding.settings.allow_changes
            || binding.access != TaskProjectAccessDto::Write
            || !matches!(binding.tools.as_slice(), [TaskToolDto::Process { capability: worker }]
                if &worker.id == capability && &worker.operation == operation)
        {
            return Err(mismatch);
        }
    }
    Ok(())
}

pub(super) fn project_check(contract: &TaskCapabilityAuthoringDto) -> Option<&TaskOutputPortDto> {
    if contract.category != "model" || !contract.supports_tools {
        return None;
    }
    contract.outputs.iter().find(|port| {
        port.name == PROJECT_CHECK
            && !port.required
            && port.media_type.as_deref() == Some(PROJECT_CHECK_MEDIA)
            && port.max_bytes == PROJECT_CHECK_BYTES
    })
}

pub(super) async fn follow_up(
    session: &CliSession,
    workflow: &str,
    instructions: &str,
    from: Option<&str>,
    agent: Option<&str>,
) -> Result<(), CliError> {
    let (client, choices) = super::pinned_session(session).await?;
    let snapshot = client.workflow(workflow).await?;
    if snapshot.checked_goal_needs_restart {
        return Err(CliError::Guidance(
            "The planner needs a new goal. Include any answer in the instructions for workflow start --delegate --check-project.",
        ));
    }
    if snapshot.require_project_check {
        return Err(CliError::Guidance(
            "This plan requires a passing project check. Correct a failed worker or start a new goal with workflow start --delegate --check-project.",
        ));
    }
    let task = match from {
        Some(task) => task,
        None => super::only_result(&snapshot, session.cli().json)?,
    };
    let source = client.task(workflow, task).await?;
    let Some(output) = source.result.and_then(|result| result.follow_up_output) else {
        return Err(CliError::Guidance(if !snapshot.can_edit {
            "Follow-up adds a task. Use an account with permission to edit this workflow."
        } else if source.result_restricted || source.state != TaskStateDto::Completed {
            "Follow-up requires a completed task with a readable result. Inspect the source with workflow task WORKFLOW TASK."
        } else {
            "The daemon offered no answer for follow-up. Inspect the source with workflow task WORKFLOW TASK. Use workflow edit to connect a specific named output."
        }));
    };
    let contract = if agent.is_some() {
        select(&choices, agent)?
    } else {
        let previous = &source.definition.capability;
        choices.authoring.iter().find(|item| {
            item.capability == *previous && choices.capabilities.contains(previous)
                && source.frozen.as_ref().is_some_and(|start| start.capability_generation == item.generation)
        }).ok_or(CliError::Guidance(
            "The original executor is unavailable or has changed. Choose a current model with --agent from workflow capabilities.",
        ))?
    };
    if contract.category != "model"
        || !contract.allows_additional_inputs
        || !contract.inputs.is_empty()
    {
        return Err(CliError::Guidance(
            "Choose a model that accepts context with --agent. Use workflow edit for named executor inputs.",
        ));
    }

    // Reference the immutable publication. The displayed preview may be partial
    // and may also contain provider metadata that the model should never receive.
    let mut definition = definition(contract, instructions)?;
    if let Some(id) = snapshot.project_id.as_deref() {
        let project = client.project(id).await?;
        definition.execution =
            milkdrift_control_protocol::task_execution::TaskExecutionDto::Explicit {
                expected_generation: project.generation,
                settings: milkdrift_control_protocol::projects::ProjectSettingsDto {
                    tool_assistant: None,
                    environment: milkdrift_control_protocol::projects::ProjectEnvironmentDto::Host,
                    allow_changes: false,
                },
                access: milkdrift_control_protocol::task_execution::TaskProjectAccessDto::None,
                tools: Vec::new(),
            };
    }
    definition.dependencies.push(task.to_owned());
    definition
        .dependency_predicates
        .insert(task.to_owned(), DependencyPredicateDto::Success);
    definition.inputs.insert(
        "context".into(),
        InputBinding::TaskOutput {
            task: task.to_owned(),
            output,
            optional: false,
        },
    );
    let request = ChangeWorkflowRequest {
        request_id: request_id(session)?,
        expected_generation: snapshot.generation,
        changes: vec![TaskChangeDto::Add {
            alias: "work".into(),
            definition,
        }],
    };
    super::display::receipt(
        session,
        "workflow.follow-up",
        &client.change_workflow(workflow, &request).await?,
    )
}

pub(super) fn request_id(session: &CliSession) -> Result<String, CliError> {
    session
        .cli()
        .command_id
        .clone()
        .ok_or_else(|| CliError::Internal("missing command identity".into()))
}

fn definition(
    contract: &TaskCapabilityAuthoringDto,
    instructions: &str,
) -> Result<TaskDefinitionDto, CliError> {
    if instructions.trim().is_empty()
        || instructions.len() > milkdrift_blueprint::MAX_TASK_TEXT_BYTES
    {
        return Err(CliError::Guidance(
            "Supply nonempty instructions of at most 16 KiB.",
        ));
    }
    let first_line = instructions.trim().lines().next().unwrap_or_default();
    let title = first_line
        .split_at(first_line.floor_char_boundary(96))
        .0
        .trim_end()
        .to_owned();
    Ok(TaskDefinitionDto {
        execution: Default::default(),
        title,
        instructions: instructions.into(),
        description: String::new(),
        capability: contract.capability.clone(),
        authoring_generation: Some(contract.generation),
        inputs: BTreeMap::new(),
        outputs: BTreeMap::new(),
        dependencies: Vec::new(),
        dependency_predicates: BTreeMap::new(),
        paths: Vec::new(),
        tools: Vec::new(),
        required: true,
        corrective_of: None,
        actions: None,
    })
}

fn select<'a>(
    session: &'a TaskSessionDto,
    agent: Option<&str>,
) -> Result<&'a TaskCapabilityAuthoringDto, CliError> {
    let mut choices = session
        .capabilities
        .iter()
        .filter(|cap| agent.is_none_or(|id| cap.id == id));
    let selected = choices.next().ok_or(CliError::Guidance("No matching executor is available to this account. Run workflow capabilities to inspect the daemon."))?;
    if choices.next().is_some() {
        return Err(CliError::Guidance(
            "Several executors match. Choose an exact --agent ID from workflow capabilities, or use workflow create to specify an operation.",
        ));
    }
    session.authoring.iter().find(|item| item.capability == *selected)
        .ok_or(CliError::Guidance("The daemon has no current authoring contract for this executor. Refresh workflow capabilities."))
}

fn input_slot<'a, 'p>(
    contract: &'a TaskCapabilityAuthoringDto,
    file: Option<&'p Path>,
    maximum: u32,
) -> Result<Option<(&'p Path, &'a str, usize)>, CliError> {
    let mut required = contract.inputs.iter().filter(|slot| slot.required);
    let first = required.next();
    if required.next().is_some() {
        return Err(CliError::Guidance(
            "This executor needs several named inputs. Use workflow create to connect them.",
        ));
    }
    let Some(path) = file else {
        return if first.is_some() {
            Err(CliError::Guidance(
                "This executor needs an input. Supply --text-file or use workflow create for other sources.",
            ))
        } else {
            Ok(None)
        };
    };
    let slot = first.or(match contract.inputs.as_slice() {
        [slot] => Some(slot),
        _ => None,
    });
    if let Some(slot) = slot {
        return Ok(Some((
            path,
            &slot.name,
            usize::try_from(slot.max_bytes)
                .unwrap_or(usize::MAX)
                .min(maximum as usize),
        )));
    }
    if contract.inputs.is_empty() && contract.allows_additional_inputs {
        return Ok(Some((path, "context", maximum as usize)));
    }
    Err(CliError::Guidance(
        "This executor has no unambiguous text input. Use workflow create to select the inputs.",
    ))
}
