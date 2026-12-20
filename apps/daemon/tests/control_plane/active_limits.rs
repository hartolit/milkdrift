//! A smaller active window preserves earlier promises across a daemon restart.
use super::support::*;
use milkdrift_control_protocol::tasks::{WorkflowReadDto, WorkflowReceipt};

async fn queued_work(
    client: &ControlClient,
    request: &CreateWorkflowRequest,
) -> TestResult<(WorkflowReceipt, WorkflowReadDto)> {
    let receipt = client.create_workflow(request).await?;
    let task = receipt.aliases.get("inspect").ok_or("missing task")?;
    wait_task(client, &receipt.workflow_id, task, TaskStateDto::Queued).await?;
    let view = client.workflow(&receipt.workflow_id).await?;
    assert_eq!(view.admitted_tasks, 1);
    Ok((receipt, view))
}

async fn refused(
    client: &ControlClient,
    key: &str,
    result: Result<WorkflowReceipt, ClientError>,
    limit: u64,
) -> TestResult {
    let Err(ClientError::Api(error)) = result else {
        return Err(format!("expected reservation refusal, observed {result:?}").into());
    };
    assert_eq!(error.code, ErrorCode::Overload);
    assert!(error.retryable);
    assert_eq!(
        error.details.get("limit").map(String::as_str),
        Some("workflow.active.reservations")
    );
    assert!(error.message.contains("workflow.active.reservations"));
    assert!(error.message.contains(&format!("limit of {limit}.")));
    assert!(matches!(
        client.workflow_receipt(key).await,
        Err(ClientError::Api(error)) if error.code == ErrorCode::NotFound
    ));
    Ok(())
}

async fn stop_queued(client: &ControlClient, before: &WorkflowReadDto) -> TestResult {
    let task = before.tasks.first().ok_or("queued task absent")?;
    let stop = ChangeWorkflowRequest {
        request_id: task.stop_request_id.clone(),
        expected_generation: before.generation,
        changes: vec![TaskChangeDto::Stop {
            task: task.id.clone(),
        }],
    };
    let stopped = client.change_workflow(&before.id, &stop).await?;
    assert_eq!(client.change_workflow(&before.id, &stop).await?, stopped);
    let after = client.workflow(&before.id).await?;
    assert_eq!(after.account, before.account);
    assert_eq!(after.admitted_tasks, before.admitted_tasks);
    assert_eq!(after.capacity.live_tasks, 0);
    assert_eq!(after.capacity.waits.unmet, 1);
    assert_eq!(after.capacity.promised_output_bytes, 0);
    assert!(matches!(
        after.tasks.as_slice(),
        [task] if task.state == TaskStateDto::Stopped && task.started_at.is_none()
    ));
    Ok(())
}

async fn reservations(client: &ControlClient, active: u64, limit: u64) -> TestResult {
    let host = client
        .task_session()
        .await?
        .host_capacity
        .ok_or("missing host usage")?;
    assert_eq!(host.active.reservations, active);
    assert_eq!(host.active_limits.reservations, limit);
    if active >= limit {
        assert_eq!(host.exhausted, ["reservations"]);
    } else {
        assert!(host.exhausted.is_empty());
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn aggregate_reservations_refuse_whole_commands_and_release_without_refunds() -> TestResult {
    let directory = TempDir::new()?;
    let profile = configured_process_profile(&directory)?;
    let mut config = configuration_document_with_process_profiles(&directory, 32, vec![profile])?;
    config.runtime.active_limits.reservations = 2;
    let path = directory.path().join("daemon.toml");
    fs::write(&path, toml::to_string(&config)?)?;
    let daemon = start(DaemonConfig::load(&path)?, CONTROLLER_TOKEN).await?;
    let client = &daemon.client;
    let original = create_request("first", false);
    let (receipt, first) = queued_work(client, &original).await?;
    let (_, second) = queued_work(client, &create_request("second", false)).await?;
    reservations(client, 2, 2).await?;
    let next = create_request("third", false);
    refused(
        client,
        &next.request_id,
        client.create_workflow(&next).await,
        2,
    )
    .await?;

    let edit = ChangeWorkflowRequest {
        request_id: "hold-and-add".into(),
        expected_generation: first.generation,
        changes: vec![
            TaskChangeDto::Wait {
                question: "Which measurements should be compared?".into(),
            },
            TaskChangeDto::Add {
                alias: "compare".into(),
                definition: task_definition("golden-local-process", "process.execute"),
            },
        ],
    };
    refused(
        client,
        &edit.request_id,
        client.change_workflow(&first.id, &edit).await,
        2,
    )
    .await?;
    assert_eq!(client.workflow(&first.id).await?, first);
    assert_eq!(client.workflows("", None, 10).await?.items.len(), 2);
    daemon.stop().await?;

    config.runtime.active_limits.reservations = 1;
    fs::write(&path, toml::to_string(&config)?)?;
    let daemon = start(DaemonConfig::load(&path)?, CONTROLLER_TOKEN).await?;
    let client = &daemon.client;
    assert_eq!(client.create_workflow(&original).await?, receipt);
    let mut conflict = original;
    conflict.title.push_str(" changed");
    assert!(matches!(
        client.create_workflow(&conflict).await,
        Err(ClientError::Api(error)) if error.code == ErrorCode::Conflict
    ));
    refused(
        client,
        &edit.request_id,
        client.change_workflow(&first.id, &edit).await,
        1,
    )
    .await?;
    assert_eq!(client.workflow(&first.id).await?, first);
    assert_eq!(client.workflow(&second.id).await?, second);
    reservations(client, 2, 1).await?;
    stop_queued(client, &second).await?;
    reservations(client, 1, 1).await?;
    refused(
        client,
        &next.request_id,
        client.create_workflow(&next).await,
        1,
    )
    .await?;
    stop_queued(client, &first).await?;
    reservations(client, 0, 1).await?;
    let (accepted, _) = queued_work(client, &next).await?;
    assert_eq!(client.create_workflow(&next).await?, accepted);
    assert_eq!(client.workflows("", None, 10).await?.items.len(), 3);
    daemon.stop().await
}
