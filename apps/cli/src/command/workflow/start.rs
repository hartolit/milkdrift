//! Compose a single ordinary task from the daemon's current authoring contract.
use crate::{error::CliError, session::CliSession};
use milkdrift_control_protocol::tasks::{
    ChangeWorkflowRequest, CreateWorkflowRequest, InputBinding, InputValue, NewTaskDto,
    TaskCapabilityAuthoringDto, TaskChangeDto, TaskDefinitionDto, TaskReadDto, TaskSessionDto,
    TaskStateDto,
};
use std::{collections::BTreeMap, path::Path};

pub(super) async fn execute(
    session: &CliSession,
    instructions: &str,
    agent: Option<&str>,
    text_file: Option<&Path>,
) -> Result<(), CliError> {
    let choices = session.client().task_session().await?;
    let client = session
        .client()
        .clone()
        .with_daemon_identity(&choices.daemon_id)?;
    let contract = select(&choices, agent)?;
    let mut definition = definition(contract, instructions)?;
    if let Some((path, key, maximum)) = input_slot(contract, text_file, choices.input_limit_bytes)?
    {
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
    let request = CreateWorkflowRequest {
        request_id: request_id(session)?,
        title: definition.title.clone(),
        description: String::new(),
        tasks: vec![NewTaskDto {
            alias: "work".into(),
            definition,
        }],
        inputs: BTreeMap::new(),
        finish_when_settled: true,
        limits: None,
    };
    super::display::receipt(
        session,
        "workflow.start",
        &client.create_workflow(&request).await?,
    )
}

pub(super) async fn follow_up(
    session: &CliSession,
    workflow: &str,
    instructions: &str,
    from: Option<&str>,
    agent: Option<&str>,
) -> Result<(), CliError> {
    let choices = session.client().task_session().await?;
    let client = session
        .client()
        .clone()
        .with_daemon_identity(&choices.daemon_id)?;
    let snapshot = client.workflow(workflow).await?;
    let task = match from {
        Some(task) => task,
        None => super::only_result(&snapshot)?,
    };
    let source = client.task(workflow, task).await?;
    let output = follow_up_output(&source)?;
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
    definition.dependencies.push(task.to_owned());
    definition.inputs.insert(
        "context".into(),
        InputBinding::TaskOutput {
            task: task.to_owned(),
            output: output.to_owned(),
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

fn follow_up_output(source: &TaskReadDto) -> Result<&str, CliError> {
    if source.state != TaskStateDto::Completed || source.result_restricted {
        return Err(CliError::Guidance(
            "Follow-up requires a completed task with a readable result. Inspect the source with workflow task.",
        ));
    }
    if let Some(result) = &source.result {
        if result.outputs.get("final_text").is_some_and(|answer| {
            answer.available && answer.media_type.as_deref() == Some("text/plain")
        }) {
            return Ok("final_text");
        }
        if result.outputs.len() == 1
            && let Some((name, output)) = result.outputs.first_key_value()
            && output.available
            && output
                .media_type
                .as_deref()
                .is_some_and(|kind| kind.starts_with("text/"))
        {
            return Ok(name);
        }
    }
    Err(CliError::Guidance(
        "No unambiguous text output is available. Use workflow edit to connect a specific named output.",
    ))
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
        title,
        instructions: instructions.into(),
        description: String::new(),
        capability: contract.capability.clone(),
        authoring_generation: Some(contract.generation),
        inputs: BTreeMap::new(),
        outputs: BTreeMap::new(),
        dependencies: Vec::new(),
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
