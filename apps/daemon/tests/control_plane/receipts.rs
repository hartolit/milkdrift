//! An older public request can identify an acceptance without authorizing another command.
use super::support::*;
use milkdrift_control_protocol::tasks::WorkflowReceiptQuery;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn historical_receipt_misses_cannot_create_or_edit_work() -> TestResult {
    let directory = TempDir::new()?;
    let profile = configured_process_profile(&directory)?;
    let plan = configuration_with_process_profiles(&directory, 32, vec![profile])?;
    let daemon = start(plan.clone(), CONTROLLER_TOKEN).await?;
    let owner = &daemon.client;
    let create = create_request("recover-create", false);
    let body = serde_json::to_value(&create)?;
    let query = WorkflowReceiptQuery {
        major: 3,
        minor: 3,
        workflow: None,
    };
    assert!(matches!(
        owner.verify_workflow_receipt(&query, &body).await,
        Err(ClientError::Api(error)) if error.code == ErrorCode::NotFound
    ));
    assert!(owner.workflows("", None, 1).await?.items.is_empty());
    assert!(matches!(
        owner.workflow_receipt(&create.request_id).await,
        Err(ClientError::Api(error)) if error.code == ErrorCode::NotFound
    ));

    // Both missed requests must be admissible through the ordinary command path.
    let accepted = owner.create_workflow(&create).await?;
    let id = &accepted.workflow_id;
    let task = accepted.aliases.get("inspect").ok_or("missing task")?;
    wait_task(owner, id, task, TaskStateDto::Queued).await?;
    let edit = ChangeWorkflowRequest {
        request_id: "recover-edit".into(),
        expected_generation: owner.workflow(id).await?.generation,
        changes: vec![TaskChangeDto::Wait {
            question: "Keep this task paused?".into(),
        }],
    };
    let change = serde_json::to_value(&edit)?;
    let destination = WorkflowReceiptQuery {
        workflow: Some(id.clone()),
        ..query.clone()
    };
    assert!(matches!(
        owner.verify_workflow_receipt(&destination, &change).await,
        Err(ClientError::Api(error)) if error.code == ErrorCode::NotFound
    ));
    let before = owner.workflow(id).await?;
    assert_eq!(before.generation, edit.expected_generation);
    assert!(before.pause.is_none());
    assert!(matches!(
        owner.workflow_receipt(&edit.request_id).await,
        Err(ClientError::Api(error)) if error.code == ErrorCode::NotFound
    ));
    let edited = owner.change_workflow(id, &edit).await?;
    daemon.stop().await?;

    let daemon = start(plan, CONTROLLER_TOKEN).await?;
    let owner = &daemon.client;
    assert_eq!(
        owner.verify_workflow_receipt(&query, &body).await?,
        accepted
    );
    assert_eq!(
        owner.verify_workflow_receipt(&destination, &change).await?,
        edited
    );
    let mut omitted = body.clone();
    assert_eq!(
        omitted
            .as_object_mut()
            .ok_or("missing request")?
            .remove("limits"),
        Some(serde_json::Value::Null)
    );
    assert_eq!(
        serde_json::from_value::<CreateWorkflowRequest>(omitted.clone())?,
        create
    );
    for (route, original) in [(&query, &omitted), (&query, &change), (&destination, &body)] {
        assert!(matches!(
            owner.verify_workflow_receipt(route, original).await,
            Err(ClientError::Api(error)) if error.code == ErrorCode::Conflict
        ));
    }
    let unsupported = WorkflowReceiptQuery { minor: 4, ..query };
    assert!(matches!(
        owner.verify_workflow_receipt(&unsupported, &body).await,
        Err(ClientError::Api(error)) if error.code == ErrorCode::InvalidInput
    ));
    assert_eq!(owner.workflow(id).await?.generation, edited.generation);
    daemon.stop().await
}
