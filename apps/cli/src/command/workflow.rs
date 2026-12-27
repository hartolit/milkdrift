//! Ordinary workflows use daemon discovery and receipts, without local recovery files.
mod capacity;
mod direction;
mod display;
mod retention;
mod start;
use crate::{
    error::CliError,
    session::CliSession,
    workflow_args::{WorkflowArgs, WorkflowCommand},
};
use milkdrift_control_protocol::tasks::{
    ChangeWorkflowRequest, CreateWorkflowRequest, TaskChangeDto, TaskUploadRequest,
    WorkflowGrantDto, WorkflowReadDto, WorkflowRenewalDto,
};

pub(crate) async fn execute(session: &CliSession, args: &WorkflowArgs) -> Result<(), CliError> {
    match &args.command {
        WorkflowCommand::Start {
            instructions,
            agent,
            text_file,
            project,
            project_generation,
            preview,
        } => {
            start::execute(
                session,
                instructions,
                agent.as_deref(),
                text_file.as_deref(),
                project.as_deref().zip(*project_generation),
                *preview,
            )
            .await
        }
        WorkflowCommand::FollowUp {
            workflow,
            instructions,
            from,
            agent,
        } => {
            start::follow_up(
                session,
                workflow,
                instructions,
                from.as_deref(),
                agent.as_deref(),
            )
            .await
        }
        WorkflowCommand::List {
            search,
            limit,
            cursor,
            project,
            earlier,
        } => display::list(
            session,
            &session
                .client()
                .workflows_in_project(
                    search,
                    cursor.as_deref(),
                    *limit,
                    project.as_deref(),
                    *earlier,
                )
                .await?,
        ),
        WorkflowCommand::Show { workflow, cursor } => display::show(
            session,
            &session
                .client()
                .workflow_page(workflow, cursor.as_deref())
                .await?,
        ),
        WorkflowCommand::Capacity => {
            capacity::host(session, &session.client().task_session().await?)
        }
        WorkflowCommand::IncreaseCapacity { file } => {
            let document = session
                .read_json(
                    file,
                    milkdrift_control_protocol::MAX_DOCUMENT_BYTES,
                    "storage increase",
                )
                .await?;
            // Serde also accepts positional arrays for structs. Converting
            // those to named fields would approve a different request.
            let request = serde_json::from_value(document.clone()).map_err(|_| {
                CliError::Invalid("check the storage increase fields and amounts".into())
            })?;
            if serde_json::to_value(&request).map_err(|e| CliError::Internal(e.to_string()))?
                != document
            {
                return Err(CliError::Invalid(
                    "use named fields for the request and its delta".into(),
                ));
            }
            let receipt = session.client().increase_workflow_storage(&request).await?;
            capacity::approval(session, &receipt)
        }
        WorkflowCommand::CapacityReceipt {
            daemon_id,
            request_id,
        } => {
            let receipt = session
                .client()
                .workflow_storage_receipt(daemon_id, request_id)
                .await?;
            capacity::approval(session, &receipt)
        }
        WorkflowCommand::PreviewRetention {
            daemon_id,
            period_seconds,
            disable,
            output,
        } => {
            let period = match (period_seconds, disable) {
                (Some(seconds), false) => Some(seconds.get()),
                (None, true) => None,
                _ => return Err(CliError::Guidance("Supply --period-seconds or --disable.")),
            };
            retention::preview(session, daemon_id, period, output.as_deref()).await
        }
        WorkflowCommand::SetRetention {
            file,
            request,
            reason,
        } => retention::approve(session, file, request, reason).await,
        WorkflowCommand::RetentionReceipt {
            daemon_id,
            request_id,
        } => {
            let receipt = session
                .client()
                .workflow_retention_receipt(daemon_id, request_id)
                .await?;
            retention::receipt(session, &receipt)
        }
        WorkflowCommand::Create { file } => {
            let request: CreateWorkflowRequest = serde_json::from_value(
                session
                    .read_json(
                        file,
                        milkdrift_control_protocol::MAX_DOCUMENT_BYTES,
                        "task request",
                    )
                    .await?,
            )
            .map_err(|e| CliError::Invalid(e.to_string()))?;
            display::receipt(
                session,
                "workflow.create",
                &session.client().create_workflow(&request).await?,
            )
        }
        WorkflowCommand::Edit {
            workflow,
            file,
            preview,
        } => {
            let request: ChangeWorkflowRequest = serde_json::from_value(
                session
                    .read_json(
                        file,
                        milkdrift_control_protocol::MAX_DOCUMENT_BYTES,
                        "task changes",
                    )
                    .await?,
            )
            .map_err(|e| CliError::Invalid(e.to_string()))?;
            if *preview {
                preview_change(session, workflow, &request).await
            } else {
                session.output(
                    "workflow.edit",
                    &session.client().change_workflow(workflow, &request).await?,
                )
            }
        }
        WorkflowCommand::PreviewDirection {
            workflow,
            decision,
            generation,
            output,
        } => direction::preview(session, workflow, decision, *generation, output.as_deref()).await,
        WorkflowCommand::Guide { review, request } => {
            direction::guide(session, review, request).await
        }
        WorkflowCommand::Renew {
            workflow,
            request,
            generation,
            account,
            tasks,
            model_batches,
            active_execution_ms,
            currency,
            reason,
            grant,
        } => {
            let renewal = WorkflowRenewalDto {
                grant: grant.as_ref().map(|offer| WorkflowGrantDto {
                    grant_id: offer.grant_id.clone(),
                    grant_revision: offer.grant_revision.clone(),
                    grant_digest: offer.grant_digest.clone(),
                    revocation_generation: offer.revocation_generation.clone(),
                }),
                expected_account: *account,
                tasks: *tasks,
                model_batches: *model_batches,
                active_execution_ms: *active_execution_ms,
                currency: currency.clone(),
                reason: reason.clone(),
            };
            let change = ChangeWorkflowRequest {
                request_id: request.clone(),
                expected_generation: *generation,
                changes: vec![TaskChangeDto::Renew {
                    renewal: renewal.clone(),
                }],
            };
            let receipt = session.client().change_workflow(workflow, &change).await?;
            if receipt.request_id != *request
                || receipt.workflow_id != *workflow
                || receipt.renewal.as_ref().map(|approval| &approval.request) != Some(&renewal)
            {
                return Err(CliError::Guidance(
                    "The reply did not confirm this renewal. Check workflow receipt with the original --request ID before trying again.",
                ));
            }
            display::receipt(session, "workflow.renew", &receipt)
        }
        WorkflowCommand::VerifyReceipt {
            file,
            protocol,
            workflow,
        } => {
            let invalid =
                || CliError::Invalid("supply the original control version as major.minor".into());
            let (major, minor) = protocol.split_once('.').ok_or_else(invalid)?;
            let query = milkdrift_control_protocol::tasks::WorkflowReceiptQuery {
                major: major.parse().map_err(|_| invalid())?,
                minor: minor.parse().map_err(|_| invalid())?,
                workflow: workflow.clone(),
            };
            let original = session
                .read_json(
                    file,
                    milkdrift_control_protocol::MAX_DOCUMENT_BYTES,
                    "original workflow request",
                )
                .await?;
            display::receipt(
                session,
                "workflow.verify-receipt",
                &session
                    .client()
                    .verify_workflow_receipt(&query, &original)
                    .await?,
            )
        }
        WorkflowCommand::Receipt { request } => display::receipt(
            session,
            "workflow.receipt",
            &session.client().workflow_receipt(request).await?,
        ),
        WorkflowCommand::Task { workflow, task } => session.output(
            "workflow.task",
            &session.client().task(workflow, task).await?,
        ),
        WorkflowCommand::Result { workflow, task } => {
            read_result(session, workflow, task.as_deref()).await
        }
        WorkflowCommand::Reconcile { workflow, task } => {
            submit_control(
                session,
                workflow,
                "workflow.reconcile",
                TaskChangeDto::Reconcile { task: task.clone() },
            )
            .await
        }
        WorkflowCommand::Pause { workflow, question } => {
            submit_control(
                session,
                workflow,
                "workflow.pause",
                TaskChangeDto::Wait {
                    question: question.clone(),
                },
            )
            .await
        }
        WorkflowCommand::Resume {
            workflow,
            pause_generation,
        } => {
            submit_control(
                session,
                workflow,
                "workflow.resume",
                TaskChangeDto::Resume {
                    pause_generation: *pause_generation,
                },
            )
            .await
        }
        WorkflowCommand::Stop { workflow, task } => {
            let snapshot = session.client().workflow(workflow).await?;
            let selected = session.client().task(workflow, task).await?;
            session.output(
                "workflow.stop",
                &session
                    .client()
                    .change_workflow(
                        workflow,
                        &ChangeWorkflowRequest {
                            request_id: selected.stop_request_id.clone(),
                            expected_generation: snapshot.generation,
                            changes: vec![TaskChangeDto::Stop { task: task.clone() }],
                        },
                    )
                    .await?,
            )
        }
        WorkflowCommand::Upload { file, request } => {
            let bytes = session
                .read_bounded(
                    file,
                    milkdrift_blueprint::MAX_TASK_TEXT_BYTES,
                    "task text file",
                )
                .await?;
            let text = String::from_utf8(bytes)
                .map_err(|_| CliError::Invalid("task file must contain UTF-8 text".into()))?;
            let name = file
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| CliError::Invalid("input file requires a UTF-8 basename".into()))?;
            session.output(
                "workflow.upload",
                &session
                    .client()
                    .upload_task_input(&TaskUploadRequest {
                        request_id: request.clone(),
                        name: name.into(),
                        media_type: "text/plain".into(),
                        text,
                    })
                    .await?,
            )
        }
        WorkflowCommand::Capabilities => {
            display::capabilities(session, &session.client().task_session().await?)
        }
    }
}

async fn submit_control(
    session: &CliSession,
    workflow: &str,
    kind: &str,
    change: TaskChangeDto,
) -> Result<(), CliError> {
    let client = session.client();
    let identity = client.task_session().await?.daemon_id;
    let client = client.clone().with_daemon_identity(&identity)?;
    let request = ChangeWorkflowRequest {
        request_id: start::request_id(session)?,
        expected_generation: client.workflow(workflow).await?.generation,
        changes: vec![change],
    };
    display::receipt(
        session,
        kind,
        &client.change_workflow(workflow, &request).await?,
    )
}

async fn read_result(
    session: &CliSession,
    workflow: &str,
    task: Option<&str>,
) -> Result<(), CliError> {
    let client = session.client();
    if let Some(task) = task {
        return display::result(
            session,
            workflow,
            task,
            &client.task_result(workflow, task).await?,
        );
    }

    // Keep discovery and the subsequent read on the same daemon. A page with one
    // task does not establish that it is the only task in the workflow.
    let identity = client.task_session().await?.daemon_id;
    let client = client.clone().with_daemon_identity(&identity)?;
    let snapshot = client.workflow(workflow).await?;
    let task = only_result(&snapshot, session.cli().json)?;
    display::result(
        session,
        workflow,
        task,
        &client.task_result(workflow, task).await?,
    )
}

fn only_result(snapshot: &WorkflowReadDto, json: bool) -> Result<&str, CliError> {
    if snapshot.expired_tasks > 0 {
        if snapshot.task_count == 0 {
            return Err(CliError::Guidance(
                "Task detail has expired. This workflow has no retained task to select.",
            ));
        }
        if !json && display::result_choices(snapshot)? {
            return Err(CliError::Guidance(
                "Some task detail has expired. Choose a retained result above or use --from TASK for workflow follow-up. Run workflow show WORKFLOW to inspect other tasks.",
            ));
        }
        return Err(CliError::Guidance(
            "Some task detail has expired. Run workflow show WORKFLOW and select a retained task ID with TASK for workflow result or --from TASK for workflow follow-up.",
        ));
    }
    let (1, [only], None) = (
        snapshot.task_count,
        snapshot.tasks.as_slice(),
        &snapshot.next_task_cursor,
    ) else {
        if !json && display::result_choices(snapshot)? {
            return Err(CliError::Guidance(
                "Choose a result above or use --from TASK for workflow follow-up. Run workflow show WORKFLOW to inspect other tasks.",
            ));
        }
        return Err(CliError::Guidance(
            "Run workflow show WORKFLOW to find the task ID. Specify TASK for workflow result or --from TASK for workflow follow-up.",
        ));
    };
    if !only.has_result {
        return Err(CliError::Guidance(
            "No result is available yet. Run workflow show WORKFLOW to inspect the task state and any waiting question.",
        ));
    }
    Ok(&only.id)
}

/// Inspection preserves every requested guard; only the daemon can decide admission.
async fn preview_change(
    session: &CliSession,
    workflow: &str,
    request: &ChangeWorkflowRequest,
) -> Result<(), CliError> {
    if request
        .changes
        .iter()
        .any(|change| matches!(change, TaskChangeDto::Guide { .. }))
    {
        return Err(CliError::Guidance(
            "Use workflow preview-direction WORKFLOW DECISION.json --generation N to review this decision with the daemon. Keep the proof in a private file.",
        ));
    }
    let snapshot = session.client().workflow(workflow).await?;
    let mut requested_versions = std::collections::BTreeSet::new();
    for change in &request.changes {
        match change {
            TaskChangeDto::Revise {
                task,
                expected_version,
                ..
            }
            | TaskChangeDto::Remove {
                task,
                expected_version,
            } => {
                requested_versions.insert((task.as_str(), *expected_version));
            }
            TaskChangeDto::AdoptCorrection { redirects, .. } => {
                requested_versions.extend(
                    redirects
                        .iter()
                        .map(|redirect| (redirect.consumer.as_str(), redirect.expected_version)),
                );
            }
            _ => {}
        }
    }
    let mut guards = Vec::new();
    for (id, expected_version) in requested_versions {
        let task = session.client().task(workflow, id).await?;
        guards.push(serde_json::json!({
            "task": id,
            "expected_version": expected_version,
            "observed_version": task.version,
            "version_matches": expected_version == task.version,
            "state": task.state,
            "started_at": task.started_at,
        }));
    }
    if !session.cli().json {
        use crate::output::line;
        line(format_args!(
            "Proposed changes for {}  request {}",
            workflow.escape_debug(),
            request.request_id.escape_debug()
        ))?;
        let generation = if request.expected_generation == snapshot.generation {
            "matches"
        } else {
            "stale"
        };
        line(format_args!(
            "Workflow generation expected {}  observed {}  {generation}",
            request.expected_generation, snapshot.generation
        ))?;
        if !guards.is_empty() {
            line(format_args!("Guarded tasks and current versions"))?;
            line(format_args!(
                "{}",
                serde_json::to_string_pretty(&guards)
                    .map_err(|error| CliError::Internal(error.to_string()))?
            ))?;
        }
        line(format_args!("Exact proposed request"))?;
        line(format_args!(
            "{}",
            serde_json::to_string_pretty(request)
                .map_err(|error| CliError::Internal(error.to_string()))?
        ))?;
        return line(format_args!(
            "No changes submitted. Review stale versions with workflow show and workflow task before creating a new request. The daemon checks the complete batch at submission."
        ));
    }
    session.output(
        "workflow.edit.preview",
        &serde_json::json!({
            "request": request,
            "observed_generation": snapshot.generation,
            "generation_matches": request.expected_generation == snapshot.generation,
            "guarded_tasks": guards,
            "workflow": snapshot,
            "notice": "Inspection only; no changes submitted. Refresh and review stale definitions before creating a new request. The daemon checks complete admission atomically on submission.",
        }),
    )
}
