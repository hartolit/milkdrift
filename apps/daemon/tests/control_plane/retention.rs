//! An operator can review and change expiry without opening the affected workflows.
use super::support::*;
use milkdrift_control_protocol::{
    ErrorEnvelope, HostRole,
    tasks::{
        HostCapacityDto, IncreaseStorageRequest, RetentionPreviewDto, RetentionPreviewRequest,
        SetRetentionRequest, StorageAmountsDto, WorkflowReceiptQuery,
    },
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::time::{sleep, timeout};

const DAEMON: &str = "host:local";
const MONTH: u32 = 30 * 24 * 60 * 60;

fn configuration_with_manager(directory: &TempDir) -> TestResult<DaemonConfig> {
    let mut config = configuration_document_with_process_profiles(directory, 32, vec![])?;
    let manager = config.actors.get_mut(1).ok_or("manager missing")?;
    manager.preset = AuthorityPresetConfig::RetentionManager;
    manager.authority.resources.daemon.configuration = true;
    manager.authority.resources.daemon.detailed_health = true;
    Ok(config)
}

fn proposal(period_seconds: Option<u32>) -> RetentionPreviewRequest {
    RetentionPreviewRequest {
        daemon_id: DAEMON.into(),
        period_seconds,
    }
}

fn decision(key: &str, sample: &RetentionPreviewDto) -> SetRetentionRequest {
    SetRetentionRequest {
        request_id: key.into(),
        daemon_id: sample.daemon_id.clone(),
        expected_generation: sample.generation,
        period_seconds: sample.period_seconds,
        reason: "  Reviewed settled detail  ".into(),
        preview: sample.preview.clone(),
    }
}

async fn capacity(api: &ControlClient) -> TestResult<HostCapacityDto> {
    api.task_session()
        .await?
        .host_capacity
        .ok_or_else(|| "expected visible capacity".into())
}

fn refused<T>(result: Result<T, ClientError>, expected: ErrorCode) -> TestResult<ErrorEnvelope> {
    let error = result.err().ok_or("operation unexpectedly succeeded")?;
    let ClientError::Api(error) = error else {
        return Err(error.into());
    };
    assert_eq!(error.code, expected, "{}", error.message);
    assert!(!error.retryable);
    Ok(error)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_approval_expires_settled_detail_and_original_task_receipts_survive_restart()
-> TestResult {
    let directory = TempDir::new()?;
    let mut config = configuration_with_manager(&directory)?;
    config
        .adapters
        .process_profiles
        .push(configured_process_profile(&directory)?);
    let plan = config.validate(directory.path())?;
    let daemon = start(plan.clone(), CONTROLLER_TOKEN).await?;
    let owner = &daemon.client;
    let manager = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let off = manager.preview_workflow_retention(&proposal(None)).await?;
    assert_eq!(off.current_seconds, Some(MONTH));
    assert_eq!(off.cutoff, None);
    let disabled = manager
        .set_workflow_retention(&decision("disable", &off))
        .await?;
    assert_eq!(disabled.period_seconds, None);
    let paused_policy = capacity(&manager).await?;
    assert!(paused_policy.can_manage_retention && paused_policy.retention_seconds.is_none());

    // Neither task has the input to start. Stop just the optional one,
    // keeping the required work paused while the policy changes.
    let marker = "Retired measurement notes";
    let mut create = create_request("project", false);
    let mut optional = task_definition("golden-local-process", "process.execute");
    optional.required = false;
    optional.title = marker.into();
    create.tasks.push(NewTaskDto {
        alias: "notes".into(),
        definition: optional,
    });
    let created = owner.create_workflow(&create).await?;
    let id = &created.workflow_id;
    let live = created
        .aliases
        .get("inspect")
        .ok_or("required task missing")?;
    let old = created
        .aliases
        .get("notes")
        .ok_or("optional task missing")?;
    wait_task(owner, id, live, TaskStateDto::Queued).await?;
    let queued = wait_task(owner, id, old, TaskStateDto::Queued).await?;
    let pause = ChangeWorkflowRequest {
        request_id: "hold".into(),
        expected_generation: owner.workflow(id).await?.generation,
        changes: vec![TaskChangeDto::Wait {
            question: "Which brief should we use?".into(),
        }],
    };
    let stop = ChangeWorkflowRequest {
        request_id: queued.stop_request_id,
        expected_generation: owner.change_workflow(id, &pause).await?.generation,
        changes: vec![TaskChangeDto::Stop { task: old.clone() }],
    };
    let stopped = owner.change_workflow(id, &stop).await?;
    let ended = owner.task(id, old).await?.ended_at.ok_or("no settlement")?;
    let before = owner.workflow(id).await?;
    assert!(before.pause.is_some());
    assert_eq!((before.task_count, before.expired_tasks), (2, 0));
    assert_eq!(owner.workflows(marker, None, 10).await?.items.len(), 1);
    let sample = timeout(Duration::from_secs(15), async {
        loop {
            let sample = manager
                .preview_workflow_retention(&proposal(Some(1)))
                .await?;
            if sample.cutoff.is_some_and(|at| at >= ended) {
                return Ok::<_, ClientError>(sample);
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await??;
    assert_eq!(sample.current_seconds, None);
    assert_eq!(sample.generation, disabled.generation);
    assert_eq!(sample.cutoff, sample.observed_at.checked_sub(1_000));
    assert_eq!((sample.eligible_tasks, sample.protected_tasks), (1, 1));
    assert!(sample.eligible_bytes > 0 && sample.protected_bytes > 0 && !sample.more);
    assert_eq!(
        sample.eligible_bytes + sample.protected_bytes,
        before.capacity.task_bytes
    );
    assert_eq!(owner.workflow(id).await?, before);

    let activate = decision("activate", &sample);
    let receipt = manager.set_workflow_retention(&activate).await?;
    assert_eq!(receipt.previous_seconds, None);
    assert_eq!(receipt.period_seconds, Some(1));
    let after = timeout(Duration::from_secs(15), async {
        loop {
            let current = owner.workflow(id).await?;
            if current.expired_tasks != 0 {
                return Ok::<_, ClientError>(current);
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await??;
    assert_eq!((after.task_count, after.expired_tasks), (1, 1));
    assert_eq!(after.capacity.task_bytes, sample.protected_bytes);
    assert_eq!(after.generation, before.generation + 1);
    assert_eq!(after.updated_at, before.updated_at);
    assert_eq!(after.account, before.account);
    assert_eq!(after.admitted_tasks, 2);
    assert_eq!(after.pause, before.pause);
    assert!(
        matches!(after.tasks.as_slice(), [task] if &task.id == live && task.state == TaskStateDto::Queued)
    );
    daemon.stop().await?;

    let daemon = start(plan, CONTROLLER_TOKEN).await?;
    let owner = &daemon.client;
    let manager = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    assert_eq!(capacity(&manager).await?.retention_seconds, Some(1));
    assert_eq!(manager.set_workflow_retention(&activate).await?, receipt);
    let hidden = owner.workflows(marker, None, 10).await?;
    assert!(hidden.items.is_empty() && !hidden.truncated);
    let found = owner.workflows(&create.title, None, 10).await?;
    assert!(
        matches!(found.items.as_slice(), [workflow] if &workflow.id == id
        && workflow.task_count == 1 && workflow.expired_tasks == 1)
    );
    // Missing detail alone cannot tell a reader whether a specific ID ever existed.
    let expired = refused(owner.task(id, old).await, ErrorCode::NotFound)?;
    let missing = refused(owner.task(id, "never-admitted").await, ErrorCode::NotFound)?;
    assert_eq!(expired.message, missing.message);
    assert_eq!(expired.details, missing.details);
    refused(owner.task_result(id, old).await, ErrorCode::NotFound)?;
    assert_eq!(owner.workflow_receipt(&stop.request_id).await?, stopped);
    assert_eq!(owner.change_workflow(id, &stop).await?, stopped);
    assert_eq!(owner.create_workflow(&create).await?, created);
    let query = WorkflowReceiptQuery {
        major: ProtocolVersion::CURRENT.major,
        minor: ProtocolVersion::CURRENT.minor,
        workflow: None,
    };
    assert_eq!(
        owner
            .verify_workflow_receipt(&query, &serde_json::to_value(&create)?)
            .await?,
        created
    );
    create
        .tasks
        .last_mut()
        .ok_or("missing notes")?
        .definition
        .title = "Different notes".into();
    refused(owner.create_workflow(&create).await, ErrorCode::Conflict)?;
    assert_eq!(owner.workflow(id).await?, after);
    daemon.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approvals_outlive_their_preview_but_unused_proofs_expire_on_rotation_or_restart()
-> TestResult {
    let directory = TempDir::new()?;
    let mut config = configuration_with_manager(&directory)?;
    let scope = config
        .actors
        .get(1)
        .ok_or("manager missing")?
        .authority
        .clone();
    let other = config.actors.first_mut().ok_or("other manager missing")?;
    other.preset = AuthorityPresetConfig::RetentionManager;
    other.authority = scope;
    let plan = config.validate(directory.path())?;
    let daemon = start(plan.clone(), CONTROLLER_TOKEN).await?;
    let manager = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let other = &daemon.client;
    let first = manager.preview_workflow_retention(&proposal(None)).await?;
    let stale = manager
        .preview_workflow_retention(&proposal(Some(60)))
        .await?;
    let key = "retention 雪 / %? #";
    let off = decision(key, &first);
    refused(
        other.set_workflow_retention(&off).await,
        ErrorCode::InvalidInput,
    )?;
    let saved = manager.set_workflow_retention(&off).await?;
    assert_eq!(saved.actor, "human:integration-observer");
    assert_eq!(saved.previous_seconds, Some(MONTH));
    assert_eq!(saved.reason, off.reason);
    assert_eq!(saved.generation, 2);
    refused(
        other.workflow_retention_receipt(DAEMON, key).await,
        ErrorCode::NotFound,
    )?;
    refused(
        manager
            .set_workflow_retention(&decision("later", &stale))
            .await,
        ErrorCode::Conflict,
    )?;
    refused(
        manager.workflow_retention_receipt(DAEMON, "later").await,
        ErrorCode::NotFound,
    )?;

    let sample = manager
        .preview_workflow_retention(&proposal(Some(60)))
        .await?;
    let next = decision("later", &sample);
    let rotated = "rotated-retention-fixture";
    write_secret(&directory.path().join("observer.token"), rotated)?;
    refused(
        manager.set_workflow_retention(&off).await,
        ErrorCode::Unauthenticated,
    )?;
    let manager = client(&daemon.endpoint, rotated)?;
    refused(
        manager.set_workflow_retention(&next).await,
        ErrorCode::InvalidInput,
    )?;
    assert_eq!(manager.set_workflow_retention(&off).await?, saved);
    let sample = manager
        .preview_workflow_retention(&proposal(Some(60)))
        .await?;
    let before_restart = decision("later", &sample);
    daemon.stop().await?;

    let daemon = start(plan, CONTROLLER_TOKEN).await?;
    let manager = client(&daemon.endpoint, rotated)?;
    refused(
        manager.set_workflow_retention(&before_restart).await,
        ErrorCode::InvalidInput,
    )?;
    refused(
        manager.workflow_retention_receipt(DAEMON, "later").await,
        ErrorCode::NotFound,
    )?;
    let other = &daemon.client;
    let current = other
        .preview_workflow_retention(&proposal(Some(60)))
        .await?;
    assert_eq!(current.generation, saved.generation);
    assert_eq!(current.current_seconds, None);
    let changed = other
        .set_workflow_retention(&decision(key, &current))
        .await?;
    assert_ne!(changed.actor, saved.actor);
    assert_eq!(
        other.workflow_retention_receipt(DAEMON, key).await?,
        changed
    );
    assert_eq!(
        manager.workflow_retention_receipt(DAEMON, key).await?,
        saved
    );
    assert_eq!(manager.set_workflow_retention(&off).await?, saved);
    for different in [
        SetRetentionRequest {
            reason: off.reason.trim().to_owned(),
            ..off.clone()
        },
        SetRetentionRequest {
            preview: String::new(),
            ..off.clone()
        },
        SetRetentionRequest {
            period_seconds: Some(60),
            ..off
        },
    ] {
        refused(
            manager.set_workflow_retention(&different).await,
            ErrorCode::Conflict,
        )?;
    }
    let after = capacity(&manager).await?;
    assert_eq!(after.retention_seconds, Some(60));
    assert_eq!(after.generation, 1, "storage limits changed");
    assert_eq!(
        after.receipt_entries.charged,
        after.receipt_entries.protected + 2
    );
    daemon.stop().await
}

async fn denied_retention(
    api: &ControlClient,
    exact: &SetRetentionRequest,
    code: ErrorCode,
) -> TestResult {
    refused(api.preview_workflow_retention(&proposal(None)).await, code)?;
    refused(api.set_workflow_retention(exact).await, code)?;
    refused(
        api.workflow_retention_receipt(DAEMON, &exact.request_id)
            .await,
        code,
    )?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn preview_approval_and_recovery_require_both_current_scopes_and_the_workflow_role()
-> TestResult {
    let directory = TempDir::new()?;
    let mut config = configuration_with_manager(&directory)?;
    let daemon = start(config.clone().validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let manager = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let session = manager.task_session().await?;
    assert!(!session.can_inspect_workflows && !session.can_create && !session.can_rename_daemon);
    assert!(session.capabilities.is_empty() && session.authoring.is_empty());
    let visible = session.host_capacity.ok_or("capacity hidden")?;
    assert!(visible.can_manage_retention && !visible.can_increase);
    assert_eq!(visible.retention_seconds, Some(MONTH));
    refused(
        manager.workflows("", None, 10).await,
        ErrorCode::Unauthorized,
    )?;
    let increase = IncreaseStorageRequest {
        daemon_id: DAEMON.into(),
        request_id: "increase".into(),
        expected_generation: visible.generation,
        delta: StorageAmountsDto {
            history_bytes: 4096,
            receipt_bytes: 0,
            receipt_entries: 0,
        },
        reason: "Increase history".into(),
    };
    refused(
        manager.increase_workflow_storage(&increase).await,
        ErrorCode::Unauthorized,
    )?;
    let sample = manager
        .preview_workflow_retention(&proposal(Some(60)))
        .await?;
    let exact = decision("approval", &sample);
    manager.set_workflow_retention(&exact).await?;
    let controller = capacity(&daemon.client).await?;
    assert!(!controller.can_manage_retention && controller.retention_seconds.is_none());
    denied_retention(&daemon.client, &exact, ErrorCode::Unauthorized).await?;
    daemon.stop().await?;

    use AuthorityPresetConfig::{RetentionManager, StorageManager};
    use HostRole::{ExecutionOnly, WorkflowEnabled};
    for (preset, configuration, health, role) in [
        (RetentionManager, false, true, WorkflowEnabled),
        (RetentionManager, true, false, WorkflowEnabled),
        (StorageManager, true, true, WorkflowEnabled),
        (RetentionManager, true, true, ExecutionOnly),
    ] {
        let binding = config.actors.get_mut(1).ok_or("manager missing")?;
        binding.grant_revision += 1;
        binding.preset = preset;
        binding.authority.resources.daemon.configuration = configuration;
        binding.authority.resources.daemon.detailed_health = health;
        config.role = role;
        let daemon = start(config.clone().validate(directory.path())?, CONTROLLER_TOKEN).await?;
        let manager = client(&daemon.endpoint, OBSERVER_TOKEN)?;
        let disclosed = manager.task_session().await?.host_capacity;
        assert_eq!(disclosed.is_some(), health && role == WorkflowEnabled);
        if let Some(disclosed) = disclosed {
            assert!(!disclosed.can_manage_retention && disclosed.retention_seconds.is_none());
        }
        let code = if role == ExecutionOnly {
            ErrorCode::Unavailable
        } else {
            ErrorCode::Unauthorized
        };
        denied_retention(&manager, &exact, code).await?;
        daemon.stop().await?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_requires_an_explicit_period_destination_and_matching_preview() -> TestResult {
    const PIN: &str = "x-milkdrift-daemon";
    const ROUTE: &str = "v1/daemon/workflow-retention";
    let directory = TempDir::new()?;
    let config = configuration_with_manager(&directory)?;
    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let manager = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()?;
    let url = daemon.endpoint.join(ROUTE)?;
    let preview_url = daemon.endpoint.join(&format!("{ROUTE}/preview"))?;
    let receipt_url = daemon.endpoint.join(&format!("{ROUTE}/requests/probe"))?;
    let preview = || http.post(preview_url.clone()).bearer_auth(OBSERVER_TOKEN);
    let post = || http.post(url.clone()).bearer_auth(OBSERVER_TOKEN);
    let get = || http.get(receipt_url.clone()).bearer_auth(OBSERVER_TOKEN);
    let off = proposal(None);
    let sample = manager.preview_workflow_retention(&off).await?;
    let exact = decision("probe", &sample);
    for request in [
        http.post(preview_url.clone()).json(&off),
        http.post(url.clone()).json(&exact),
        http.get(receipt_url.clone()).header(PIN, DAEMON),
    ] {
        assert_eq!(request.send().await?.status(), StatusCode::UNAUTHORIZED);
    }
    let mut elsewhere = exact.clone();
    elsewhere.daemon_id = "host:other".into();
    for request in [
        preview().json(&json!({"daemon_id":"host:other","period_seconds":null})),
        post().header(PIN, DAEMON).json(&elsewhere),
        post().header(PIN, "host:other").json(&exact),
        get().header(PIN, "host:other"),
    ] {
        let response = request.send().await?;
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert_eq!(
            response.json::<Value>().await?.get("code"),
            Some(&json!("daemon_identity_mismatch"))
        );
    }
    let mut omitted = serde_json::to_value(&exact)?;
    omitted
        .as_object_mut()
        .ok_or("approval object missing")?
        .remove("period_seconds");
    for request in [
        get(),
        get().header(PIN, DAEMON).header(PIN, DAEMON),
        post().json(&omitted),
        post().json(&json!([
            "probe",
            DAEMON,
            1,
            null,
            exact.reason,
            exact.preview
        ])),
        preview().json(&json!([DAEMON, null])),
        preview().json(&json!({"daemon_id":DAEMON})),
        preview().json(&json!({"period_seconds":null})),
        preview().json(&json!({"daemon_id":DAEMON,"period_seconds":1.5})),
        preview().json(&json!({"daemon_id":DAEMON,"period_seconds":0})),
        preview().json(&json!({"daemon_id":DAEMON,"period_seconds":315_360_001})),
        preview().json(&json!({"daemon_id":DAEMON,"period_seconds":null,"actor":"someone"})),
        preview().body(r#"{"daemon_id":"host:local","period_seconds":1,"period_seconds":null}"#),
    ] {
        let response = request.send().await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            response.json::<Value>().await?.get("code"),
            Some(&json!("invalid_input"))
        );
    }
    for (field, invalid) in [
        ("actor", json!("human:someone-else")),
        ("reason", json!("   ")),
        ("reason", json!("雪".repeat(171))),
        ("request_id", json!("..")),
        ("preview", json!("")),
        ("period_seconds", json!(1)),
        ("expected_generation", json!(2)),
    ] {
        let mut body = serde_json::to_value(&exact)?;
        body.as_object_mut()
            .ok_or("approval object missing")?
            .insert(field.into(), invalid);
        let response = post().json(&body).send().await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{field}");
    }
    let same = manager
        .preview_workflow_retention(&proposal(Some(MONTH)))
        .await?;
    refused(
        manager
            .set_workflow_retention(&decision("probe", &same))
            .await,
        ErrorCode::InvalidInput,
    )?;
    assert_eq!(
        get().header(PIN, DAEMON).send().await?.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(capacity(&manager).await?.retention_seconds, Some(MONTH));
    let approved: Value = post()
        .body(serde_json::to_string_pretty(&exact)?)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let saved: Value = get()
        .header(PIN, DAEMON)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let expected = json!({
        "request_id":"probe", "daemon_id":DAEMON, "actor":"human:integration-observer",
        "generation":2, "previous_seconds":MONTH, "period_seconds":null, "reason":exact.reason
    });
    assert_eq!(approved.get("value"), Some(&expected));
    assert_eq!(saved.get("value"), Some(&expected));
    assert_eq!(
        serde_json::to_value(manager.set_workflow_retention(&exact).await?)?,
        expected
    );
    daemon.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_preview_reports_partial_totals_without_disclosing_task_details() -> TestResult {
    let directory = TempDir::new()?;
    let mut config = configuration_with_manager(&directory)?;
    config
        .adapters
        .process_profiles
        .push(configured_process_profile(&directory)?);
    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let owner = &daemon.client;
    let manager = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let created = owner
        .create_workflow(&create_request("private", false))
        .await?;
    let id = &created.workflow_id;
    let task = created.aliases.get("inspect").ok_or("missing task")?;
    wait_task(owner, id, task, TaskStateDto::Queued).await?;
    let hold = ChangeWorkflowRequest {
        request_id: "hold".into(),
        expected_generation: owner.workflow(id).await?.generation,
        changes: vec![TaskChangeDto::Wait {
            question: "Waiting for review".into(),
        }],
    };
    let mut generation = owner.change_workflow(id, &hold).await?.generation;
    for batch in 0..2 {
        let add = ChangeWorkflowRequest {
            request_id: format!("extend-{batch}"),
            expected_generation: generation,
            changes: (0..32)
                .map(|index| TaskChangeDto::Add {
                    alias: format!("batch-{batch}-{index}"),
                    definition: task_definition("golden-local-process", "process.execute"),
                })
                .collect(),
        };
        generation = owner.change_workflow(id, &add).await?.generation;
    }
    let before = owner.workflow(id).await?;
    assert_eq!(before.task_count, 65);
    let sample = manager
        .preview_workflow_retention(&proposal(Some(1)))
        .await?;
    assert!(sample.more);
    assert_eq!((sample.eligible_tasks, sample.eligible_bytes), (0, 0));
    assert_eq!(sample.protected_tasks, 64);
    assert!((1..before.capacity.task_bytes).contains(&sample.protected_bytes));
    let serialized = serde_json::to_string(&sample)?;
    for private in [
        id.as_str(),
        task.as_str(),
        before.title.as_str(),
        "Inspect supplied project",
    ] {
        assert!(!serialized.contains(private));
    }
    assert_eq!(owner.workflow(id).await?, before);
    daemon.stop().await
}
