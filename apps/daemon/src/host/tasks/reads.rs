use super::{ActorSession, Owner, PublicFailure, failure, mapping, runtime_failure};
use milkdrift_authority::{AuthorityOperation, RequestedResourceFacts};
use milkdrift_blueprint::{TaskId, TaskInputBinding, TaskInputValue, WorkflowId};
use milkdrift_control_protocol::{
    Cursor, ErrorCode,
    tasks::{
        TaskCapability, TaskPublishedOutputDto, TaskReadDto, TaskResultDto, TaskSessionDto,
        TaskStateDto, TaskSummaryDto, WorkflowPageDto, WorkflowReadDto, WorkflowSummaryDto,
    },
};
use milkdrift_persistence::WorkflowStore;
use milkdrift_runtime::{TaskRecord, TaskResult, TaskRows, TaskSelection, TaskState};
use std::collections::BTreeMap;

// Charge a single task page across the request, including rows fetched before an early match.
const SEARCH_TASK_LIMIT: u16 = 50;

struct SearchPosition {
    workflow: WorkflowId,
    task: Option<TaskId>,
}

impl SearchPosition {
    // Both IDs allow 128 ASCII bytes and neither allows spaces. Padding just the
    // workflow fits both in a 256-byte signed key while keeping a completed
    // workflow's ordinary, unpadded key distinct.
    const WORKFLOW_WIDTH: usize = 128;

    fn key(&self) -> String {
        match &self.task {
            None => self.workflow.to_string(),
            Some(task) => format!(
                "{:<width$}{task}",
                self.workflow.as_str(),
                width = Self::WORKFLOW_WIDTH
            ),
        }
    }

    fn parse(key: &str) -> Result<Self, PublicFailure> {
        if key.len() <= Self::WORKFLOW_WIDTH {
            return Ok(Self {
                workflow: WorkflowId::new(key).map_err(failure)?,
                task: None,
            });
        }
        let (workflow, task) = key
            .split_at_checked(Self::WORKFLOW_WIDTH)
            .ok_or_else(|| failure("invalid workflow search cursor"))?;
        Ok(Self {
            workflow: WorkflowId::new(workflow.trim_end_matches(' ')).map_err(failure)?,
            task: Some(TaskId::new(task).map_err(failure)?),
        })
    }
}

enum TaskSearch {
    Match,
    NoMatch,
    Continue(TaskId),
}

struct ResultContent {
    artifacts: Vec<String>,
    outputs: BTreeMap<String, TaskPublishedOutputDto>,
    bytes: Vec<u8>,
}

impl ResultContent {
    // Choose only among actual publications after all sibling access checks.
    // A provider's response envelope can accompany its named answer.
    fn follow_up_output(&self, state: TaskState, can_edit: bool) -> Option<String> {
        if state != TaskState::Completed || !can_edit || std::str::from_utf8(&self.bytes).is_err() {
            return None;
        }
        let (name, output) = match self.outputs.len() {
            1 => self.outputs.first_key_value()?,
            _ => self.outputs.get_key_value("final_text")?,
        };
        let media = output.media_type.as_deref()?;
        (output.available
            && output.artifact_id.is_some()
            && output.bytes <= milkdrift_blueprint::MAX_TASK_OUTPUT_BYTES
            && (media == "text/plain" || (self.outputs.len() == 1 && media.starts_with("text/"))))
        .then(|| name.clone())
    }
}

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
        let (capabilities, authoring, project_roots) = if session
            .grant
            .operations()
            .contains(&AuthorityOperation::ListCapabilities)
        {
            (
                self.capabilities(session)?,
                self.task_authoring(session)?,
                Self::task_project_roots(session),
            )
        } else {
            (Vec::new(), Vec::new(), Vec::new())
        };
        let capabilities = capabilities
            .into_iter()
            .filter(|capability| capability.current && !capability.draining)
            .flat_map(|capability| {
                capability
                    .operations
                    .into_iter()
                    .filter(|operation| {
                        !operation.starts_with("workflow.") && !operation.starts_with("controller.")
                    })
                    .map(move |operation| TaskCapability {
                        id: capability.capability_id.clone(),
                        operation,
                    })
            })
            .collect();
        let metadata = self.daemon_metadata(session)?;
        let operations = session.grant.operations();
        Ok(TaskSessionDto {
            host_capacity: self.host_capacity(session)?,
            can_inspect_workflows: operations.contains(&AuthorityOperation::InspectRun),
            can_create: operations.contains(&AuthorityOperation::CreateRun)
                && operations.contains(&AuthorityOperation::StartRun),
            authoring,
            project_roots,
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

    pub(in crate::host) fn task_workflows(
        &self,
        session: &ActorSession,
        search: &str,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<WorkflowPageDto, PublicFailure> {
        if !(1..=200).contains(&limit) || search.len() > 256 {
            return Err(failure("page bounds or search are invalid"));
        }
        if !session
            .grant
            .operations()
            .contains(&AuthorityOperation::InspectRun)
        {
            return Err(super::super::read_model::unauthorized());
        }
        let feed = format!("tasks:{}:{}", self.host_id, blake3::hash(search.as_bytes()));
        let binding = session.cursor_binding(&feed);
        let mut position = cursor
            .map(|cursor| {
                let cursor: Cursor =
                    serde_json::from_value(serde_json::Value::String(cursor.into()))
                        .map_err(failure)?;
                let key = cursor
                    .key_for_bound(&feed, &binding, session.cursor_key())
                    .map_err(failure)?;
                SearchPosition::parse(&key)
            })
            .transpose()?;
        // Pages are live. Recheck the current header and scope of an unfinished
        // workflow before scanning later identities, pinning reads to that header.
        let mut resume = match &position {
            Some(position) if position.task.is_some() => Some(
                self.store
                    .workflow_header(&position.workflow)
                    .map_err(failure)?
                    .ok_or_else(super::super::read_model::not_found)?,
            ),
            _ => None,
        };
        let mut remaining = SEARCH_TASK_LIMIT;
        let mut items = Vec::new();
        let search = search.to_lowercase();
        let mut next_cursor = None;
        let mut exhausted = false;
        let mut page_bytes = 0;
        'pages: for _ in 0..20 {
            let page = self
                .store
                .workflow_headers(
                    position.as_ref().map(|pos| pos.workflow.as_str()),
                    200 - u16::from(resume.is_some()),
                )
                .map_err(failure)?;
            for snapshot in resume.take().into_iter().chain(page.items) {
                if remaining == 0 || items.len() == usize::from(limit) {
                    break 'pages;
                }
                let previous = position.replace(SearchPosition {
                    workflow: snapshot.workflow.clone(),
                    task: None,
                });
                let mut resources = RequestedResourceFacts::empty();
                resources.workflow = Some(snapshot.workflow.clone());
                resources.run = Some(
                    milkdrift_workspace::RunId::new(snapshot.workflow.as_str()).map_err(failure)?,
                );
                if !self
                    .evaluate_authority(
                        session,
                        AuthorityOperation::InspectRun,
                        resources,
                        "task:list",
                    )?
                    .is_allowed()
                {
                    continue;
                }
                let title_matches = search.is_empty()
                    || snapshot.title.to_lowercase().contains(&search)
                    || snapshot.description.to_lowercase().contains(&search);

                if !title_matches {
                    let after = previous.as_ref().and_then(|pos| pos.task.as_ref());
                    match self.search_workflow_tasks(
                        session,
                        &snapshot,
                        &search,
                        after,
                        &mut remaining,
                    )? {
                        TaskSearch::Match => {}
                        TaskSearch::NoMatch => continue,
                        TaskSearch::Continue(task) => {
                            position = Some(SearchPosition {
                                workflow: snapshot.workflow,
                                task: Some(task),
                            });
                            break 'pages;
                        }
                    }
                }
                let summary = workflow_summary(snapshot);
                let bytes = serde_json::to_vec(&summary).map_err(failure)?.len();
                if page_bytes + bytes > 900_000 && !items.is_empty() {
                    position = previous;
                    break 'pages;
                }
                page_bytes += bytes;
                items.push(summary);
            }
            if page.next.is_none() {
                exhausted = true;
                break;
            }
            if remaining == 0 || items.len() == usize::from(limit) {
                break;
            }
        }
        if !exhausted && let Some(position) = position {
            // The grant digest is also a stable canonical digest for this disclosure decision.
            next_cursor = Some(
                serde_json::to_value(
                    Cursor::new_bound_key(
                        &feed,
                        &position.key(),
                        binding.clone(),
                        &binding.grant_digest,
                        session.cursor_key(),
                    )
                    .map_err(failure)?,
                )
                .map_err(failure)?
                .as_str()
                .ok_or_else(|| failure("cursor encoding failed"))?
                .to_owned(),
            );
        }
        Ok(WorkflowPageDto {
            items,
            next_cursor,
            truncated: !exhausted,
        })
    }

    fn search_workflow_tasks(
        &self,
        session: &ActorSession,
        header: &milkdrift_persistence::WorkflowHeader,
        search: &str,
        after: Option<&TaskId>,
        remaining: &mut u16,
    ) -> Result<TaskSearch, PublicFailure> {
        let rows = self.task_rows(
            session,
            &header.workflow,
            Some(header.generation),
            TaskSelection::Page {
                after,
                limit: *remaining,
            },
        )?;
        *remaining = remaining
            .checked_sub(u16::try_from(rows.tasks.len()).map_err(failure)?)
            .ok_or_else(|| failure("task search exceeded its page limit"))?;
        for task in rows.tasks.values() {
            if task.definition.title.to_lowercase().contains(search)
                || task.definition.description.to_lowercase().contains(search)
                || self.search_task_text(session, task, search)?
            {
                return Ok(TaskSearch::Match);
            }
        }
        Ok(rows.next.map_or(TaskSearch::NoMatch, TaskSearch::Continue))
    }

    fn task_rows(
        &self,
        session: &ActorSession,
        id: &WorkflowId,
        generation: Option<u64>,
        selection: TaskSelection<'_>,
    ) -> Result<TaskRows, PublicFailure> {
        self.authorize_task_workflow(session, id, AuthorityOperation::InspectRun)?;
        self.workflow()?
            .tasks
            .task_rows(id, generation, selection)
            .map_err(runtime_failure)?
            .ok_or_else(super::super::read_model::not_found)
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
        let can_renew = !owner && permitted(AuthorityOperation::RenewWorkflow);
        let (execution_grant, offered_grant) =
            super::grants::review(self.workflow()?, &record, owner, can_renew)?;
        Ok(WorkflowReadDto {
            capacity: super::capacity::workflow(&record)?,
            execution_grant,
            offered_grant,
            can_renew,
            can_edit: permitted(AuthorityOperation::Apply),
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
            .result
            .as_ref()
            .map(|result| {
                let content = self.task_content(session, result)?;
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
        let (result, result_restricted) = match result {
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
        Ok(TaskReadDto {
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
            definition: mapping::definition(&task.definition)?,
            state: match task.state {
                TaskState::Queued => TaskStateDto::Queued,
                TaskState::Running => TaskStateDto::Running,
                TaskState::Completed => TaskStateDto::Completed,
                TaskState::Failed => TaskStateDto::Failed,
                TaskState::Stopped => TaskStateDto::Stopped,
                TaskState::Uncertain => TaskStateDto::Uncertain,
            },
            reason: task.reason.clone(),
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

    fn search_task_text(
        &self,
        session: &ActorSession,
        task: &TaskRecord,
        search: &str,
    ) -> Result<bool, PublicFailure> {
        let Some(result) = &task.result else {
            return Ok(false);
        };
        match self.task_content(session, result) {
            Ok(content) => Ok(std::str::from_utf8(&content.bytes)
                .is_ok_and(|text| text.to_lowercase().contains(search))),
            Err(error)
                if matches!(
                    error.code,
                    ErrorCode::Unauthorized | ErrorCode::Unauthenticated | ErrorCode::NotFound
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    // Preview, search and download share all output checks. A readable text
    // sibling alone cannot disclose a result marked restricted in task detail.
    fn task_content(
        &self,
        session: &ActorSession,
        result: &TaskResult,
    ) -> Result<ResultContent, PublicFailure> {
        let artifacts = result
            .terminal
            .outputs()
            .iter()
            .map(|output| {
                self.artifact_metadata(session, output.identity())
                    .map(|metadata| metadata.artifact_id)
            })
            .collect::<Result<_, _>>()?;
        let outputs = result
            .outputs
            .iter()
            .map(|(name, output)| {
                self.artifact_range(session, output.identity(), 0, 1, "task-published-output")?;
                let metadata = self.artifact_metadata(session, output.identity())?;
                Ok((
                    name.clone(),
                    TaskPublishedOutputDto {
                        artifact_id: Some(metadata.artifact_id),
                        media_type: output.media_type().map(str::to_owned),
                        bytes: metadata.size,
                        available: true,
                    },
                ))
            })
            .collect::<Result<_, PublicFailure>>()?;
        Ok(ResultContent {
            artifacts,
            outputs,
            bytes: self.task_text_bytes(session, result)?,
        })
    }

    fn task_text_bytes(
        &self,
        session: &ActorSession,
        result: &TaskResult,
    ) -> Result<Vec<u8>, PublicFailure> {
        let mut bytes = Vec::new();
        let maximum =
            2_097_152usize.saturating_add(result.terminal.outputs().len().saturating_sub(1));
        // A model's answer is the first readable content; canonical response and tool evidence
        // remain in the complete download, in their retained order after that named output.
        let answer = result
            .outputs
            .get("final_text")
            .filter(|answer| result.terminal.outputs().contains(answer));
        let outputs = answer.into_iter().chain(
            result
                .terminal
                .outputs()
                .iter()
                .filter(|output| Some(*output) != answer),
        );
        for output in outputs.filter(|output| {
            output
                .media_type()
                .is_some_and(|media| media.starts_with("text/") || media.contains("json"))
        }) {
            if !bytes.is_empty() {
                bytes.push(b'\n');
            }
            let mut offset = 0;
            loop {
                let content = self.artifact_range(
                    session,
                    output.identity(),
                    offset,
                    524_288,
                    "task-result",
                )?;
                if bytes.len().saturating_add(content.bytes.len()) > maximum {
                    return Err(failure(
                        "combined text result exceeds 2 MiB; download individual artifacts",
                    ));
                }
                offset += u64::try_from(content.bytes.len()).map_err(failure)?;
                bytes.extend_from_slice(&content.bytes);
                if content.end {
                    break;
                }
                if content.bytes.is_empty() {
                    return Err(failure("artifact read made no progress"));
                }
            }
        }
        Ok(bytes)
    }

    pub(in crate::host) fn read_task_result_content(
        &self,
        session: &ActorSession,
        workflow: &str,
        task: &str,
    ) -> Result<String, PublicFailure> {
        let id = WorkflowId::new(workflow).map_err(failure)?;
        let task_id = TaskId::new(task).map_err(failure)?;
        let record = self.task_rows(session, &id, None, TaskSelection::One(&task_id))?;
        let result = record
            .tasks
            .get(&task_id)
            .and_then(|task| task.result.as_ref())
            .ok_or_else(super::super::read_model::not_found)?;
        String::from_utf8(self.task_content(session, result)?.bytes).map_err(|_| {
            failure("declared text output is not UTF-8; download individual artifacts")
        })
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
        let task = record
            .tasks
            .get(&task_id)
            .ok_or_else(super::super::read_model::not_found)?;
        let mut read = self.task_read(session, &id, task)?;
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
    match task.state {
        TaskState::Queued => TaskStateDto::Queued,
        TaskState::Running => TaskStateDto::Running,
        TaskState::Completed => TaskStateDto::Completed,
        TaskState::Failed => TaskStateDto::Failed,
        TaskState::Stopped => TaskStateDto::Stopped,
        TaskState::Uncertain => TaskStateDto::Uncertain,
    }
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
        reason: task.reason.clone(),
        started_at: task.started_at.map(|t| t.get()),
        ended_at: task.ended_at.map(|t| t.get()),
        stop_requested: task.stop_requested,
        stop_request_id: format!("stop:{workflow}:{}", task.id),
        has_result: task.result.is_some(),
    }
}
fn workflow_summary(header: milkdrift_persistence::WorkflowHeader) -> WorkflowSummaryDto {
    WorkflowSummaryDto {
        id: header.workflow.to_string(),
        title: header.title,
        description: header.description,
        generation: header.generation,
        state: header.activity.state,
        created_at: header.activity.created_at,
        updated_at: header.updated_at.get(),
        task_count: header.activity.task_count,
        expired_tasks: header.activity.expired_tasks,
    }
}

fn preview(text: &str, maximum: usize) -> &str {
    milkdrift_contracts::truncate_utf8(text, maximum)
}

#[cfg(test)]
mod tests {
    use super::{PublicFailure, SearchPosition, TaskId, WorkflowId, failure};

    #[test]
    fn follow_up_requires_a_readable_unambiguous_publication_and_edit_scope() {
        use super::{ResultContent, TaskPublishedOutputDto, TaskState};

        let output = TaskPublishedOutputDto {
            media_type: Some("text/markdown".into()),
            artifact_id: Some("answer".into()),
            bytes: 1,
            available: true,
        };
        let mut content = ResultContent {
            artifacts: vec!["answer".into()],
            outputs: [("report".into(), output.clone())].into(),
            bytes: vec![b'a'],
        };
        assert_eq!(
            content
                .follow_up_output(TaskState::Completed, true)
                .as_deref(),
            Some("report")
        );
        assert_eq!(content.follow_up_output(TaskState::Failed, true), None);
        assert_eq!(content.follow_up_output(TaskState::Completed, false), None);
        content.outputs.insert("another".into(), output.clone());
        assert_eq!(content.follow_up_output(TaskState::Completed, true), None);
        let answer = TaskPublishedOutputDto {
            media_type: Some("text/plain".into()),
            ..output
        };
        content.outputs.insert("final_text".into(), answer.clone());
        assert_eq!(
            content
                .follow_up_output(TaskState::Completed, true)
                .as_deref(),
            Some("final_text")
        );
        content.bytes = vec![255];
        assert_eq!(content.follow_up_output(TaskState::Completed, true), None);
        content.bytes = vec![b'a'];
        content.outputs.insert(
            "final_text".into(),
            TaskPublishedOutputDto {
                available: false,
                ..answer
            },
        );
        assert_eq!(content.follow_up_output(TaskState::Completed, true), None);
    }

    #[test]
    fn workflow_search_keys_distinguish_complete_and_partial_positions() -> Result<(), PublicFailure>
    {
        for id in ["w".to_owned(), "w".repeat(128)] {
            let workflow = WorkflowId::new(&id).map_err(failure)?;
            let complete = SearchPosition::parse(&id)?;
            assert_eq!(complete.workflow, workflow);
            assert!(complete.task.is_none());
            assert_eq!(complete.key(), id);
            for task in ["t".to_owned(), "t".repeat(128)] {
                let position = SearchPosition {
                    workflow: workflow.clone(),
                    task: Some(TaskId::new(&task).map_err(failure)?),
                };
                let key = position.key();
                assert_eq!(key.len(), 128 + task.len());
                let parsed = SearchPosition::parse(&key)?;
                assert_eq!(parsed.workflow, workflow);
                assert_eq!(parsed.task, position.task);
            }
        }
        Ok(())
    }

    #[test]
    fn invalid_workflow_search_positions_are_refused() {
        for invalid in [
            String::new(),
            format!("{:<128}", "w"),
            format!("{:<128}t", ""),
            format!("{:<128}t", "w x"),
            format!("{:<128}!bad", "w"),
            format!("{:<128}{}", "w", "t".repeat(129)),
            format!("{}雪", "w".repeat(127)),
        ] {
            assert!(SearchPosition::parse(&invalid).is_err());
        }
    }
}
