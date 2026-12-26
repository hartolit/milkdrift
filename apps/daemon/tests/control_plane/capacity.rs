//! A page presents the whole workflow's obligations. Only an independent
//! health grant can reveal shared capacity, even to a workflow inspector.
use super::support::*;
use milkdrift_control_protocol::tasks::WorkflowWaitsDto;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlapping_waits_and_reservations_cover_every_page_during_a_pause() -> TestResult {
    let directory = TempDir::new()?;
    let profile = configured_process_profile(&directory)?;
    let mut config = configuration_document_with_process_profiles(&directory, 32, vec![profile])?;
    config
        .actors
        .first_mut()
        .ok_or("controller missing")?
        .authority
        .budget
        .concurrency = Some(2);
    config.runtime.active_limits.rows = 52;
    config.runtime.active_limits.edges = 50;
    config.runtime.active_limits.checks = 152;
    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let owner = &daemon.client;
    let mut request = create_request("capacity", false);
    let mut limits = owner.task_session().await?.limits;
    limits.tasks = 51;
    request.limits = Some(limits);
    let accepted = owner.create_workflow(&request).await?;
    let id = &accepted.workflow_id;
    let producer = accepted.aliases.get("inspect").ok_or("producer missing")?;
    wait_task(owner, id, producer, TaskStateDto::Queued).await?;
    let mut generation = owner.workflow(id).await?.generation;
    for batch in 0..2 {
        let mut changes = Vec::new();
        if batch == 0 {
            changes.push(TaskChangeDto::Wait {
                question: "Keep the measurement paused?".into(),
            });
        }
        for index in 0..25 {
            let mut definition = task_definition("golden-local-process", "process.execute");
            definition.dependencies.push(producer.clone());
            definition.dependency_predicates.insert(
                producer.clone(),
                milkdrift_control_protocol::tasks::DependencyPredicateDto::Success,
            );
            changes.push(TaskChangeDto::Add {
                alias: format!("consumer-{batch}-{index}"),
                definition,
            });
        }
        let edit = ChangeWorkflowRequest {
            request_id: format!("add-{batch}"),
            expected_generation: generation,
            changes,
        };
        let receipt = owner.change_workflow(id, &edit).await?;
        assert_eq!(owner.change_workflow(id, &edit).await?, receipt);
        generation = receipt.generation;
    }

    let first = owner.workflow(id).await?;
    let cursor = first
        .next_task_cursor
        .as_deref()
        .ok_or("missing continuation")?;
    let second = owner.workflow_page(id, Some(cursor)).await?;
    assert_eq!((first.tasks.len(), second.tasks.len()), (50, 1));
    assert_eq!(second.generation, generation);
    assert_eq!(first.capacity, second.capacity);
    assert!(first.pause.is_some());
    assert_eq!(first.wait_question, None);
    let view = &first.capacity;
    assert_eq!(view.live_tasks, 51);
    assert_eq!(view.open_proposals, 0);
    assert_eq!(view.pending_releases, 0);
    assert_eq!(view.live_limit, 4_096);
    assert_eq!(view.retained_limit, 16_384);
    assert_eq!(view.active_starts, 0);
    assert_eq!(view.effective_concurrency, 2);
    assert_eq!(first.limits.concurrent_tasks, 4);
    assert!(view.runtime_reserved_bytes > 0);
    assert_eq!(view.reserved_receipts, 51);
    assert_eq!(view.promised_output_bytes, 51 * 2_097_152);
    assert!(view.task_bytes > 0);
    assert_eq!(view.model_admission_wait, None);
    assert_eq!(view.exhausted, ["admissions"]);
    assert_eq!(
        view.waits,
        WorkflowWaitsDto {
            missing_input: 51,
            dependencies: 50,
            busy: 0,
            uncertain: 0,
            stopping: 0,
            unmet: 0,
            exhausted_lineages: 0,
        }
    );
    let host = owner
        .task_session()
        .await?
        .host_capacity
        .ok_or("missing host usage")?;
    assert_eq!(host.active, view.active);
    assert_eq!(host.active.rows, 52);
    assert_eq!(host.active.edges, 50);
    assert_eq!(host.active.checks, 152);
    assert_eq!(host.active.reservations, 51);
    assert!(host.active.bytes > view.promised_output_bytes);
    assert_eq!(host.exhausted, ["rows", "edges", "checks"]);
    // The host also reserves one receipt for the next storage approval.
    assert_eq!(host.receipt_entries.protected, 52);
    assert_eq!(host.receipt_entries.charged, 55);
    assert_eq!(host.receipt_entries.limit, 100_000);
    assert_eq!(host.receipt_bytes.limit, 256 * 1024 * 1024);
    assert!(host.receipt_bytes.charged > host.receipt_bytes.protected);
    assert!(host.receipt_bytes.protected > 0);
    assert_eq!(host.history_bytes.limit, 1024 * 1024 * 1024);
    assert!(host.history_bytes.charged > host.history_bytes.protected);
    assert!(
        host.history_bytes.protected >= view.runtime_reserved_bytes + view.promised_output_bytes
    );

    let supply = ChangeWorkflowRequest {
        request_id: "supply".into(),
        expected_generation: generation,
        changes: vec![TaskChangeDto::BindInput {
            name: "brief".into(),
            value: InputValue::Text {
                text: "Ready when resumed".into(),
            },
        }],
    };
    owner.change_workflow(id, &supply).await?;
    let supplied = owner.workflow(id).await?;
    assert_eq!(supplied.pause, first.pause);
    assert_eq!(supplied.capacity.waits.missing_input, 0);
    assert_eq!(supplied.capacity.waits.dependencies, 50);
    assert_eq!(supplied.capacity.exhausted, view.exhausted);
    assert_eq!(supplied.capacity.active, view.active);
    daemon.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_capacity_requires_the_health_operation_and_resource_on_every_session() -> TestResult {
    let directory = TempDir::new()?;
    let profile = configured_process_profile(&directory)?;
    let mut config = configuration_document_with_process_profiles(&directory, 32, vec![profile])?;
    let daemon = start(config.clone().validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let receipt = daemon
        .client
        .create_workflow(&create_request("visible", false))
        .await?;
    let id = &receipt.workflow_id;
    let task = receipt.aliases.get("inspect").ok_or("missing task")?;
    wait_task(&daemon.client, id, task, TaskStateDto::Queued).await?;
    let original = daemon.client.workflow(id).await?;
    let other = daemon
        .client
        .create_workflow(&create_request("other", false))
        .await?;
    assert_eq!(daemon.client.workflow(id).await?, original);
    daemon.stop().await?;

    for (revision, preset, detailed, exposed) in [
        (2, AuthorityPresetConfig::Observer, true, true),
        (3, AuthorityPresetConfig::Observer, false, false),
        (4, AuthorityPresetConfig::Invoker, true, false),
    ] {
        let observer = config.actors.get_mut(1).ok_or("observer missing")?;
        observer.grant_revision = revision;
        observer.preset = preset;
        observer.authority.resources.daemon.detailed_health = detailed;
        observer.authority.resources.workflow_run = WorkflowRunScope::Workflow {
            workflow: WorkflowId::new(id)?,
        };
        let daemon = start(config.clone().validate(directory.path())?, CONTROLLER_TOKEN).await?;
        let reader = client(&daemon.endpoint, OBSERVER_TOKEN)?;
        let session = reader.task_session().await?;
        assert_eq!(session.host_capacity.is_some(), exposed);
        let raw: serde_json::Value = reqwest::Client::new()
            .get(daemon.endpoint.join("v1/session")?)
            .bearer_auth(OBSERVER_TOKEN)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(raw.pointer("/value/host_capacity").is_some(), exposed);
        if let Some(capacity) = session.host_capacity {
            assert_eq!(capacity.active.reservations, 2);
            let json = serde_json::to_string(&capacity)?;
            assert!(!json.contains(id));
            assert!(!json.contains(&other.workflow_id));
            assert!(!json.contains(task));
        }
        if preset == AuthorityPresetConfig::Observer {
            assert_eq!(reader.workflow(id).await?.capacity, original.capacity);
        } else {
            assert!(matches!(
                reader.workflow(id).await,
                Err(ClientError::Api(error)) if error.code == ErrorCode::Unauthorized
            ));
        }
        assert!(matches!(
            reader.workflow(&other.workflow_id).await,
            Err(ClientError::Api(error)) if error.code == ErrorCode::Unauthorized
        ));
        daemon.stop().await?;
    }
    Ok(())
}
