use super::{ActorSession, Owner, PublicFailure, failure, mapping, runtime_failure};
use milkdrift_authority::{AuthorityOperation, RequestedResourceFacts};
use milkdrift_blueprint::{TaskId, TaskInputBinding, TaskInputValue, WorkflowId};
use milkdrift_control_protocol::{
    Cursor, ErrorCode,
    tasks::{
        TaskCapability, TaskReadDto, TaskResultDto, TaskSessionDto, TaskStateDto, TaskSummaryDto,
        WorkflowReadDto,
    },
};
use milkdrift_runtime::{TaskRecord, TaskRows, TaskSelection, TaskState};
use std::collections::BTreeMap;

mod content;
mod search;

impl Owner {
    pub(in crate::host) fn task_session(
        &self,
        session: &ActorSession,
    ) -> Result<TaskSessionDto, PublicFailure> {
        self.authorize(
            session,
            AuthorityOperation::NegotiateControlProtocol,
            RequestedResourceFacts::empty(),
            "task:session",
        )?;
        // Reviewers and storage managers can reconnect without catalog access.
        // Keep the full catalog checks for callers entitled to request authoring options.
        let (capabilities, authoring, filesystem_roots) = if session
            .grant
            .operations()
            .contains(&AuthorityOperation::ListCapabilities)
        {
            // Both lists must describe the same authorized descriptor revisions.
            let generations = self.task_generations(session)?;
            let capabilities = generations
                .iter()
                .flat_map(|generation| {
                    generation
                        .operation_contracts
                        .keys()
                        .map(|operation| TaskCapability {
                            id: generation.capability.to_string(),
                            operation: operation.to_string(),
                        })
                })
                .collect();
            (
                capabilities,
                Self::authoring_for(generations),
                Self::task_filesystem_roots(session),
            )
        } else {
            (Vec::new(), Vec::new(), Vec::new())
        };
        let metadata = self.daemon_metadata(session)?;
        let operations = session.grant.operations();
        Ok(TaskSessionDto {
            can_inspect_projects: operations.contains(&AuthorityOperation::InspectProject),
            can_manage_projects: operations.contains(&AuthorityOperation::ManageProject),
            can_use_methods: operations.contains(&AuthorityOperation::UseMethod),
            can_edit_methods: operations.contains(&AuthorityOperation::EditMethod),
            host_capacity: self.host_capacity(session)?,
            can_inspect_workflows: operations.contains(&AuthorityOperation::InspectRun),
            can_create: operations.contains(&AuthorityOperation::CreateRun)
                && operations.contains(&AuthorityOperation::StartRun),
            authoring,
            filesystem_roots,
            input_limit_bytes: u32::try_from(milkdrift_blueprint::MAX_TASK_TEXT_BYTES)
                .map_err(failure)?,
            task_output_limit_bytes: milkdrift_blueprint::MAX_TASK_OUTPUT_BYTES,
            daemon_id: self.host_id.to_string(),
            daemon_name: metadata.name,
            daemon_name_generation: metadata.generation,
            can_rename_daemon: metadata.can_rename,
            actor_id: session.actor.to_string(),
            limits: mapping::limits(&milkdrift_blueprint::WorkflowLimits::default()),
            capabilities,
        })
    }

    fn task_rows(
        &self,
        session: &ActorSession,
        id: &WorkflowId,
        generation: Option<u64>,
        selection: TaskSelection<'_>,
    ) -> Result<TaskRows, PublicFailure> {
        self.authorize_task_workflow(session, id, AuthorityOperation::InspectRun)?;
        let rows = self
            .workflow()?
            .tasks
            .task_rows(id, generation, selection)
            .map_err(runtime_failure)?
            .ok_or_else(super::super::read_model::not_found)?;
        crate::host::delivery::tasks(&rows.tasks);
        Ok(rows)
    }

    pub(in crate::host) fn read_task_workflow(
        &self,
        session: &ActorSession,
        workflow: &str,
        cursor: Option<&str>,
    ) -> Result<WorkflowReadDto, PublicFailure> {
        let id = WorkflowId::new(workflow).map_err(failure)?;
        let feed = format!("workflow-tasks:{}:{id}", self.host_id);
        let binding = session.cursor_binding(&feed);
        let after = cursor
            .map(|cursor| {
                let cursor: Cursor =
                    serde_json::from_value(serde_json::Value::String(cursor.into()))
                        .map_err(failure)?;
                cursor
                    .key_for_bound(&feed, &binding, session.cursor_key())
                    .map_err(failure)
            })
            .transpose()?;
        let after = after.map(TaskId::new).transpose().map_err(failure)?;
        let record = self.task_window(
            session,
            &id,
            TaskSelection::Page {
                after: after.as_ref(),
                limit: 50,
            },
        )?;
        crate::host::delivery::tasks(&record.tasks);
        let mut tasks = record.tasks.values().peekable();
        let mut page = Vec::new();
        let mut page_bytes = 0;
        while page.len() < 50 {
            let Some(task) = tasks.peek() else {
                break;
            };
            let summary = task_summary(id.as_str(), task);
            let bytes = serde_json::to_vec(&summary).map_err(failure)?.len();
            if page_bytes + bytes > 900_000 && !page.is_empty() {
                break;
            }
            tasks.next();
            page_bytes += bytes;
            page.push(summary);
        }
        let next_task_cursor = if tasks.peek().is_some() || record.next.is_some() {
            page.last()
                .map(|task| {
                    let cursor = Cursor::new_bound_key(
                        &feed,
                        &task.id,
                        binding.clone(),
                        &binding.grant_digest,
                        session.cursor_key(),
                    )
                    .map_err(failure)?;
                    serde_json::to_value(cursor)
                        .map_err(failure)?
                        .as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| failure("cursor encoding failed"))
                })
                .transpose()?
        } else {
            None
        };
        let permitted = |operation| {
            session.grant.operations().contains(&operation)
                && self
                    .authorize_task_workflow(session, &id, operation)
                    .is_ok()
        };
        let owner = session.context.actor().as_str() == record.owner_actor;
        let can_edit = permitted(AuthorityOperation::Apply);
        let can_renew = !owner && permitted(AuthorityOperation::RenewWorkflow);
        let (execution_grant, offered_grant) =
            super::grants::review(self.workflow()?, &record, owner, can_renew)?;
        Ok(WorkflowReadDto {
            checked_goal_needs_restart: record.checked_goal_needs_restart,
            require_project_check: record.require_project_check,
            project_id: self.visible_project(session, &record.header.workflow)?,
            review: Some(super::direction::review(
                &record,
                session,
                &page,
                can_edit,
                permitted,
                |artifact| match self.artifact_range(session, artifact, 0, 1, "review-explanation")
                {
                    Ok(_) => Ok(true),
                    Err(error)
                        if matches!(
                            error.code,
                            ErrorCode::Unauthorized
                                | ErrorCode::Unauthenticated
                                | ErrorCode::NotFound
                        ) =>
                    {
                        Ok(false)
                    }
                    Err(error) => Err(error),
                },
            )?),
            capacity: super::capacity::workflow(&record)?,
            execution_grant,
            offered_grant,
            can_renew,
            can_edit,
            can_stop: permitted(AuthorityOperation::Cancel),
            spending_currency: record.spending_currency,
            account: milkdrift_control_protocol::tasks::WorkflowAccountDto {
                revision: record.account.revision,
                tasks: record.account.tasks,
                model_batches: record.account.model_batches,
                active_execution_ms: record.account.active_execution_ms,
            },
            supplied_inputs: self.supplied_input_reads(session, record.inputs.iter(), 65_536)?,
            wait_question: record.header.activity.wait_question,
            pause: record.pause.as_ref().map(|pause| {
                milkdrift_control_protocol::tasks::WorkflowPauseDto {
                    generation: pause.generation,
                    question: pause.question.clone(),
                }
            }),
            admitted_tasks: record.admitted_tasks,
            admitted_model_batches: record.admitted_model_batches,
            rejected_responses: record.rejected_responses,
            active_execution_ms: record.active_execution_ms,
            admissions: page
                .iter()
                .filter_map(|task| {
                    record
                        .admissions
                        .iter()
                        .find(|(id, _)| id.as_str() == task.id)
                })
                .map(|(source, admission)| {
                    let task = record
                        .tasks
                        .get(source)
                        .ok_or_else(|| failure("admission source missing"))?;
                    self.model_admission_read(
                        session,
                        source,
                        admission,
                        task.requires_review(admission),
                    )
                })
                .collect::<Result<_, _>>()?,
            id: id.to_string(),
            title: record.header.title,
            description: record.header.description,
            generation: record.header.generation,
            state: record.header.activity.state,
            created_at: record.header.activity.created_at,
            updated_at: record.header.updated_at.get(),
            limits: mapping::limits(&record.limits),
            tasks: page,
            task_count: record.header.activity.task_count,
            expired_tasks: record.header.activity.expired_tasks,
            next_task_cursor,
        })
    }

    fn task_read(
        &self,
        session: &ActorSession,
        workflow: &WorkflowId,
        task: &TaskRecord,
    ) -> Result<TaskReadDto, PublicFailure> {
        let result = task
            .effective_result()
            .map(|result| {
                let content = self.task_content(session, result, &mut Default::default())?;
                let digest = format!("b3_{}", blake3::hash(&content.bytes));
                let full_text = std::str::from_utf8(&content.bytes);
                let text_unavailable = full_text.is_err();
                let full_text = full_text.unwrap_or_default();
                let text = preview(full_text, 16_384).to_owned();
                let text_truncated = text.len() != full_text.len();
                let input_digests = task
                    .frozen
                    .as_ref()
                    .map(|start| {
                        start
                            .inputs
                            .iter()
                            .filter_map(|(name, value)| {
                                match self.input_visible(session, start, name, value) {
                                    Ok(true) => Some(Ok((name, value))),
                                    Ok(false) => None,
                                    Err(error) => Some(Err(error)),
                                }
                            })
                            .map(|item| {
                                let (name, value) = item?;
                                let digest = match value {
                                    TaskInputValue::TextFile { digest, .. } => digest.clone(),
                                    TaskInputValue::Text { text } => {
                                        format!("b3_{}", blake3::hash(text.as_bytes()))
                                    }
                                    other => format!(
                                        "b3_{}",
                                        blake3::hash(&serde_json::to_vec(other).map_err(failure)?)
                                    ),
                                };
                                Ok((name.clone(), digest))
                            })
                            .collect::<Result<BTreeMap<_, _>, PublicFailure>>()
                    })
                    .transpose()?
                    .unwrap_or_default();
                Ok::<_, PublicFailure>(TaskResultDto {
                    project_worker: None,
                    follow_up_output: content.follow_up_output(
                        task.state,
                        session
                            .grant
                            .operations()
                            .contains(&AuthorityOperation::Apply)
                            && self
                                .authorize_task_workflow(
                                    session,
                                    workflow,
                                    AuthorityOperation::Apply,
                                )
                                .is_ok(),
                    ),
                    outputs: content.outputs,
                    digest,
                    text_unavailable,
                    text,
                    text_truncated,
                    artifacts: content.artifacts,
                    input_digests,
                })
            })
            .transpose();
        let (mut result, result_restricted) = match result {
            Ok(result) => (result, false),
            Err(error)
                if matches!(
                    error.code,
                    ErrorCode::Unauthorized | ErrorCode::Unauthenticated | ErrorCode::NotFound
                ) =>
            {
                (None, true)
            }
            Err(error) => return Err(error),
        };
        let mut definition = mapping::definition(&task.definition)?;
        if let Some(binding) = task.definition.execution.binding()
            && let Err(error) = self.authorized_project(
                session,
                &binding.project_id,
                AuthorityOperation::InspectProject,
            )
        {
            if !matches!(error.code, ErrorCode::NotFound | ErrorCode::Unauthorized) {
                return Err(error);
            }
            // Workflow visibility does not disclose another filesystem scope. Keep the
            // task inspectable while making this incomplete projection impossible to reuse.
            definition.execution =
                milkdrift_control_protocol::task_execution::TaskExecutionDto::Restricted;
            definition.paths.clear();
            definition.tools.clear();
        }
        if let Some(result) = &mut result
            && let milkdrift_control_protocol::task_execution::TaskExecutionDto::Bound { binding } =
                &definition.execution
            && let milkdrift_control_protocol::projects::ProjectEnvironmentDto::Podman {
                capability,
                generation,
                ..
            } = &binding.settings.environment
        {
            result.project_worker = Some(milkdrift_control_protocol::tasks::ProjectWorkerDto {
                capability: capability.clone(),
                generation: *generation,
                access: binding.access,
                directory: "/project".into(),
            });
        }
        Ok(TaskReadDto {
            method_origin: self.method_origin(session, workflow, task)?,
            peer_recovery: self.peer_recovery(session, workflow, task),
            inline_inputs: self.supplied_input_reads(
                session,
                task.definition
                    .inputs
                    .iter()
                    .filter_map(|(name, binding)| match binding {
                        TaskInputBinding::Inline { value } => Some((name, value)),
                        _ => None,
                    }),
                65_536,
            )?,
            supplied_inputs: BTreeMap::new(),
            origin: None,
            id: task.id.to_string(),
            version: task.version,
            definition,
            state: match task.state {
                TaskState::Queued => TaskStateDto::Queued,
                TaskState::Running => TaskStateDto::Running,
                TaskState::Completed => TaskStateDto::Completed,
                TaskState::Failed => TaskStateDto::Failed,
                TaskState::Stopped => TaskStateDto::Stopped,
                TaskState::Uncertain => TaskStateDto::Uncertain,
            },
            reason: task_reason(task, result.is_some() && !result_restricted),
            started_at: task.started_at.map(|time| time.get()),
            ended_at: task.ended_at.map(|time| time.get()),
            stop_requested: task.stop_requested,
            stop_request_id: format!("stop:{}:{}", workflow, task.id),
            frozen: task
                .frozen
                .as_ref()
                .map(|start| frozen(self, session, start))
                .transpose()?,
            result,
            result_restricted,
        })
    }

    fn input_visible(
        &self,
        session: &ActorSession,
        start: &milkdrift_runtime::FrozenTaskStart,
        name: &str,
        value: &TaskInputValue,
    ) -> Result<bool, PublicFailure> {
        let mut artifacts = Vec::new();
        match value {
            TaskInputValue::TextFile {
                source_artifact: Some(artifact),
                ..
            } => artifacts.push(artifact.clone()),
            TaskInputValue::Artifact { reference } => {
                artifacts.push(reference.identity().to_owned())
            }
            TaskInputValue::Json { value }
                if matches!(
                    start.definition.inputs.get(name),
                    Some(TaskInputBinding::SettledOutcome { .. })
                ) =>
            {
                if let Some(result) = value.get("result").filter(|result| !result.is_null()) {
                    let result: milkdrift_runtime::TaskResult =
                        serde_json::from_value(result.clone()).map_err(failure)?;
                    artifacts.extend(
                        result
                            .terminal
                            .outputs()
                            .iter()
                            .chain(result.outputs.values())
                            .map(|output| output.identity().to_owned()),
                    );
                    artifacts.sort();
                    artifacts.dedup();
                }
            }
            _ => {}
        }
        for artifact in artifacts {
            match self.artifact_range(session, &artifact, 0, 1, "task-frozen-input") {
                Ok(_) => {}
                Err(error)
                    if matches!(
                        error.code,
                        ErrorCode::Unauthorized | ErrorCode::Unauthenticated | ErrorCode::NotFound
                    ) =>
                {
                    return Ok(false);
                }
                Err(error) => return Err(error),
            }
        }
        Ok(true)
    }

    pub(in crate::host) fn read_task(
        &self,
        session: &ActorSession,
        workflow: &str,
        task: &str,
    ) -> Result<TaskReadDto, PublicFailure> {
        let id = WorkflowId::new(workflow).map_err(failure)?;
        let task_id = TaskId::new(task).map_err(failure)?;
        let record = self.task_window(session, &id, TaskSelection::One(&task_id))?;
        crate::host::delivery::tasks(&record.tasks);
        let task = record
            .tasks
            .get(&task_id)
            .ok_or_else(super::super::read_model::not_found)?;
        let mut read = self.task_read(session, &id, task)?;
        if record.steering.as_ref().is_some_and(|s| !s.permits(task))
            && let Some(result) = &mut read.result
        {
            result.follow_up_output = None;
        }
        read.supplied_inputs = self.supplied_input_reads(session, record.inputs.iter().filter(|(name, _)| task.definition.inputs.values().any(|binding| matches!(binding, TaskInputBinding::Supplied { name: selected, .. } if selected == *name))), 65_536)?;
        read.origin = record
            .admissions
            .iter()
            .find(|(_, admission)| admission.aliases.values().any(|id| id == &task.id))
            .map(|(source, admission)| self.model_admission_read(session, source, admission, false))
            .transpose()?;
        Ok(read)
    }

    fn model_admission_read(
        &self,
        session: &ActorSession,
        source: &milkdrift_blueprint::TaskId,
        admission: &milkdrift_runtime::ModelAdmission,
        review_required: bool,
    ) -> Result<milkdrift_control_protocol::tasks::ModelAdmissionDto, PublicFailure> {
        let response_digest = match admission.response.as_ref() {
            Some(reference) => match self.artifact_metadata(session, reference.identity()) {
                Ok(_) => Some(reference.digest().to_owned()),
                Err(error)
                    if matches!(
                        error.code,
                        ErrorCode::Unauthorized | ErrorCode::Unauthenticated | ErrorCode::NotFound
                    ) =>
                {
                    None
                }
                Err(error) => return Err(error),
            },
            None => None,
        };
        Ok(milkdrift_control_protocol::tasks::ModelAdmissionDto {
            task_id: source.to_string(),
            review_required,
            status: serde_json::to_value(admission.status)
                .map_err(failure)?
                .as_str()
                .ok_or_else(|| failure("admission state encoding failed"))?
                .to_owned(),
            response_digest,
            reason: admission.reason.clone(),
            receipt_key: admission.receipt_key.clone(),
            aliases: admission
                .aliases
                .iter()
                .map(|(alias, id)| (alias.to_string(), id.to_string()))
                .collect(),
        })
    }

    pub(in crate::host) fn read_task_result(
        &self,
        session: &ActorSession,
        workflow: &str,
        task: &str,
    ) -> Result<TaskResultDto, PublicFailure> {
        let task = self.read_task(session, workflow, task)?;
        if task.result_restricted {
            return Err(super::super::read_model::unauthorized());
        }
        task.result.ok_or_else(|| {
            PublicFailure::new(ErrorCode::NotFound, "task has no retained result", false)
        })
    }
}

fn frozen(
    owner: &Owner,
    session: &ActorSession,
    start: &milkdrift_runtime::FrozenTaskStart,
) -> Result<milkdrift_control_protocol::tasks::FrozenTaskDto, PublicFailure> {
    use milkdrift_control_protocol::tasks::{FrozenInputDto, FrozenTaskDto};
    let mut remaining = 16_384;
    let inputs = start
        .inputs
        .iter()
        .map(|(key, value)| {
            if !owner.input_visible(session, start, key, value)? {
                return Ok((
                    key.clone(),
                    FrozenInputDto {
                        restricted: true,
                        kind: "restricted".into(),
                        name: None,
                        text: None,
                        text_truncated: false,
                        digest: None,
                        artifact_id: None,
                    },
                ));
            }
            let (kind, name, text, digest, artifact_id) = match value {
                TaskInputValue::Text { text } => (
                    "text",
                    None,
                    Some(text.clone()),
                    Some(format!("b3_{}", blake3::hash(text.as_bytes()))),
                    None,
                ),
                TaskInputValue::TextFile {
                    name,
                    text,
                    digest,
                    source_artifact,
                } => (
                    "text_file",
                    Some(name.clone()),
                    Some(text.clone()),
                    Some(digest.clone()),
                    source_artifact.clone(),
                ),
                TaskInputValue::Json { value } => {
                    let text = serde_json::to_string(value).map_err(failure)?;
                    let digest = format!("b3_{}", blake3::hash(text.as_bytes()));
                    ("json", None, Some(text), Some(digest), None)
                }
                TaskInputValue::Artifact { reference } => (
                    "artifact",
                    None,
                    None,
                    Some(reference.digest().into()),
                    Some(reference.identity().into()),
                ),
                TaskInputValue::Absent => ("absent", None, None, None, None),
            };
            let mut text_truncated = false;
            let text = text.map(|text| {
                let selected = preview(&text, remaining).to_owned();
                text_truncated = selected.len() != text.len();
                remaining = remaining.saturating_sub(selected.len());
                selected
            });
            Ok((
                key.clone(),
                FrozenInputDto {
                    restricted: false,
                    kind: kind.into(),
                    name,
                    text,
                    text_truncated,
                    digest,
                    artifact_id,
                },
            ))
        })
        .collect::<Result<_, PublicFailure>>()?;
    let basis = start.dispatch.execution_authority();
    Ok(FrozenTaskDto {
        inputs,
        capability_generation: start.dispatch.resolution().descriptor_revision(),
        actor_id: basis.actor().to_string(),
        grant_id: basis.grant().to_string(),
        grant_revision: basis.grant_revision(),
        entered: start.entered,
    })
}

fn state(task: &TaskRecord) -> TaskStateDto {
    public_state(task.state)
}
pub(super) fn public_state(state: TaskState) -> TaskStateDto {
    match state {
        TaskState::Queued => TaskStateDto::Queued,
        TaskState::Running => TaskStateDto::Running,
        TaskState::Completed => TaskStateDto::Completed,
        TaskState::Failed => TaskStateDto::Failed,
        TaskState::Stopped => TaskStateDto::Stopped,
        TaskState::Uncertain => TaskStateDto::Uncertain,
    }
}
// A stop can supersede the failure summary. Keep its status first and
// explain the original failure only in a detail read that can see the result.
fn task_reason(task: &TaskRecord, include_result: bool) -> Option<String> {
    let reason = task.reason.as_ref()?;
    let Some(failure) = task
        .effective_result()
        .and_then(|result| result.terminal.failure())
    else {
        return Some(reason.clone());
    };
    let message = || {
        if failure.message().is_empty() {
            failure.code().to_owned()
        } else {
            format!("{} ({})", failure.message(), failure.code())
        }
    };
    if *reason == format!("{failure:?}") {
        return Some(message());
    }
    if include_result && task.stop_requested && task.state == TaskState::Uncertain {
        let detail = format!("{reason}\nEarlier failure · {}", message());
        return Some(preview(&detail, 4096).to_owned());
    }
    Some(reason.clone())
}

fn task_summary(workflow: &str, task: &TaskRecord) -> TaskSummaryDto {
    TaskSummaryDto {
        id: task.id.to_string(),
        version: task.version,
        title: task.definition.title.clone(),
        description: task.definition.description.clone(),
        dependencies: task
            .definition
            .dependencies
            .iter()
            .map(ToString::to_string)
            .collect(),
        state: state(task),
        entered: task.frozen.as_ref().is_some_and(|start| start.entered),
        reason: task_reason(task, false),
        started_at: task.started_at.map(|t| t.get()),
        ended_at: task.ended_at.map(|t| t.get()),
        stop_requested: task.stop_requested,
        stop_request_id: format!("stop:{workflow}:{}", task.id),
        has_result: task.effective_result().is_some(),
    }
}

fn preview(text: &str, maximum: usize) -> &str {
    milkdrift_contracts::truncate_utf8(text, maximum)
}
