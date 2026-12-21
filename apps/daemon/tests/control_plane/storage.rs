//! A storage manager can fund retained work without workflow permissions.
use super::support::*;
use milkdrift_control_protocol::{
    HostRole,
    tasks::{HostCapacityDto, IncreaseStorageRequest, StorageAmountsDto},
};
use reqwest::StatusCode;
use serde_json::{Value, json};

const CAPACITY: &str = "v1/daemon/workflow-capacity";
const PIN: &str = "x-milkdrift-daemon";

fn configuration_with_manager(directory: &TempDir) -> TestResult<DaemonConfig> {
    let mut config = configuration_document_with_process_profiles(directory, 32, vec![])?;
    let manager = config.actors.get_mut(1).ok_or("manager missing")?;
    manager.preset = AuthorityPresetConfig::StorageManager;
    manager.authority.resources.daemon.configuration = true;
    manager.authority.resources.daemon.detailed_health = true;
    Ok(config)
}

fn increase(key: &str, generation: u64) -> IncreaseStorageRequest {
    IncreaseStorageRequest {
        daemon_id: "host:local".into(),
        request_id: key.into(),
        expected_generation: generation,
        delta: StorageAmountsDto {
            history_bytes: 512 * 1024 * 1024,
            receipt_bytes: 8192,
            receipt_entries: 1,
        },
        reason: "  Retain the pending measurements  ".into(),
    }
}

async fn sample(api: &ControlClient) -> TestResult<HostCapacityDto> {
    api.task_session()
        .await?
        .host_capacity
        .ok_or_else(|| "expected visible capacity".into())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_and_json_recover_the_original_approval_after_a_lost_reply_and_restart() -> TestResult {
    use std::{io::Write, net::TcpStream};
    let directory = TempDir::new()?;
    let config = configuration_with_manager(&directory)?;
    let plan = config.validate(directory.path())?;
    let daemon = start(plan.clone(), CONTROLLER_TOKEN).await?;
    let manager = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let session = manager.task_session().await?;
    assert!(!session.can_inspect_workflows && !session.can_create && !session.can_rename_daemon);
    assert!(session.authoring.is_empty() && session.capabilities.is_empty());
    assert!(matches!(
        manager.workflows("", None, 10).await,
        Err(ClientError::Api(error)) if error.code == ErrorCode::Unauthorized
    ));
    let initial = session.host_capacity.ok_or("manager cannot read limits")?;
    assert!(initial.can_increase);
    assert_eq!(initial.generation, 1);
    assert_eq!(initial.receipt_entries.protected, 1);
    assert_eq!(initial.receipt_entries.charged, 1);
    assert_eq!(initial.receipt_bytes.protected, 8192);
    assert_eq!(initial.receipt_bytes.charged, 8192);
    let key = "retention 雪 / %? #";
    let request = json!({
        "request_id":key, "daemon_id":"host:local", "expected_generation":1,
        "delta":{"history_bytes":0,"receipt_bytes":8192,"receipt_entries":2},
        "reason":"  Keep the original reply  "
    });
    // Let the daemon begin its reply, then close the connection without
    // consuming even the status line. Recovery must use a different session.
    {
        let body = serde_json::to_string_pretty(&request)?;
        let address = *daemon
            .endpoint
            .socket_addrs(|| None)?
            .first()
            .ok_or("address missing")?;
        let deadline = Duration::from_secs(15);
        let mut socket = TcpStream::connect_timeout(&address, deadline)?;
        socket.set_read_timeout(Some(deadline))?;
        socket.set_write_timeout(Some(deadline))?;
        write!(
            socket,
            "POST /{CAPACITY} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {OBSERVER_TOKEN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )?;
        assert_eq!(socket.peek(&mut [0_u8])?, 1);
    }
    daemon
        .client
        .rename_daemon(&milkdrift_control_protocol::RenameDaemonRequest {
            request_id: key.into(),
            expected_generation: session.daemon_name_generation,
            name: "Renamed during recovery".into(),
        })
        .await?;
    daemon.stop().await?;

    let daemon = start(plan, CONTROLLER_TOKEN).await?;
    let manager = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    assert_eq!(
        manager.daemon_metadata().await?.name,
        "Renamed during recovery"
    );
    let cli_home = TempDir::new()?;
    write_secret(&cli_home.path().join("controller.token"), OBSERVER_TOKEN)?;
    let saved = cli_ok(
        &daemon,
        &cli_home,
        "storage-recover",
        &["workflow", "capacity-receipt", "host:local", key],
    )?;
    assert_eq!(
        saved,
        json!({
            "request_id":key, "daemon_id":"host:local", "actor":"human:integration-observer",
            "generation":2, "reason":"  Keep the original reply  ",
            "previous":{"history_bytes":1073741824,"receipt_bytes":268435456,"receipt_entries":100000},
            "delta":{"history_bytes":0,"receipt_bytes":8192,"receipt_entries":2},
            "limits":{"history_bytes":1073741824,"receipt_bytes":268443648,"receipt_entries":100002}
        })
    );
    let next = increase("next", 2);
    fs::write(
        cli_home.path().join("increase.json"),
        serde_json::to_vec(&next)?,
    )?;
    let approved = cli_ok(
        &daemon,
        &cli_home,
        "storage-approve",
        &["workflow", "increase-capacity", "increase.json"],
    )?;
    assert_eq!(approved.get("previous"), saved.get("limits"));
    assert_eq!(approved.get("generation"), Some(&json!(3)));
    let current = sample(&manager).await?;
    assert_eq!(current.receipt_entries.charged, 3);
    assert_eq!(current.receipt_entries.protected, 1);
    assert_eq!(current.receipt_bytes.protected, 8192);
    assert_eq!(current.history_bytes.limit, 1610612736);
    assert_eq!(current.receipt_entries.limit, 100003);
    assert_eq!(current.receipt_bytes.limit, 268451840);
    assert_eq!(current.generation, 3);
    let original: IncreaseStorageRequest = serde_json::from_value(request)?;
    let recovered = manager.workflow_storage_receipt("host:local", key).await?;
    assert_eq!(serde_json::to_value(&recovered)?, saved);
    assert_eq!(
        manager.increase_workflow_storage(&original).await?,
        recovered
    );
    let mut changed = original;
    for reason in [changed.reason.trim().to_owned(), String::new()] {
        changed.reason = reason;
        assert!(matches!(
            manager.increase_workflow_storage(&changed).await,
            Err(ClientError::Api(error)) if error.code == ErrorCode::Conflict
                && !error.details.contains_key("actual_generation")
        ));
    }
    let stale = increase("stale", 1);
    assert!(matches!(
        manager.increase_workflow_storage(&stale).await,
        Err(ClientError::Api(error)) if error.code == ErrorCode::Conflict
            && error.details.get("actual_generation").map(String::as_str) == Some("3")
    ));
    assert!(matches!(
        manager.workflow_storage_receipt("host:local", "stale").await,
        Err(ClientError::Api(error)) if error.code == ErrorCode::NotFound
    ));
    assert_eq!(sample(&manager).await?, current);
    daemon.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approvals_and_receipts_follow_the_current_manager_and_daemon_role() -> TestResult {
    let directory = TempDir::new()?;
    let mut config = configuration_with_manager(&directory)?;
    let exact = increase("manager-local", 1);
    let daemon = start(config.clone().validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let manager = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let first = manager.increase_workflow_storage(&exact).await?;
    let controller = &daemon.client;
    assert!(controller.task_session().await?.can_inspect_workflows);
    assert!(!sample(controller).await?.can_increase);
    for denied in [
        controller.increase_workflow_storage(&exact).await,
        controller
            .workflow_storage_receipt(&exact.daemon_id, &exact.request_id)
            .await,
    ] {
        assert!(
            matches!(denied, Err(ClientError::Api(error)) if error.code == ErrorCode::Unauthorized)
        );
    }
    daemon.stop().await?;

    let second = config.actors.first_mut().ok_or("controller missing")?;
    second.preset = AuthorityPresetConfig::StorageManager;
    second.grant_revision += 1;
    let daemon = start(config.clone().validate(directory.path())?, CONTROLLER_TOKEN).await?;
    assert!(matches!(
        daemon.client.workflow_storage_receipt(&exact.daemon_id, &exact.request_id).await,
        Err(ClientError::Api(error)) if error.code == ErrorCode::NotFound
    ));
    let another = increase(&exact.request_id, 2);
    let accepted = daemon.client.increase_workflow_storage(&another).await?;
    assert_ne!(first.actor, accepted.actor);
    let manager = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    assert_eq!(
        manager
            .workflow_storage_receipt(&exact.daemon_id, &exact.request_id)
            .await?,
        first
    );
    daemon.stop().await?;

    for (preset, configuration, health, role) in [
        (
            AuthorityPresetConfig::StorageManager,
            false,
            true,
            HostRole::WorkflowEnabled,
        ),
        (
            AuthorityPresetConfig::StorageManager,
            true,
            false,
            HostRole::WorkflowEnabled,
        ),
        (
            AuthorityPresetConfig::WorkflowRenewer,
            true,
            true,
            HostRole::WorkflowEnabled,
        ),
        (
            AuthorityPresetConfig::StorageManager,
            true,
            true,
            HostRole::ExecutionOnly,
        ),
    ] {
        let binding = config.actors.get_mut(1).ok_or("manager missing")?;
        binding.grant_revision += 1;
        binding.preset = preset;
        binding.authority.resources.daemon.configuration = configuration;
        binding.authority.resources.daemon.detailed_health = health;
        config.role = role;
        let daemon = start(config.clone().validate(directory.path())?, CONTROLLER_TOKEN).await?;
        let manager = client(&daemon.endpoint, OBSERVER_TOKEN)?;
        let capacity = manager.task_session().await?.host_capacity;
        assert_eq!(
            capacity.is_some(),
            health && role == HostRole::WorkflowEnabled
        );
        if let Some(capacity) = capacity {
            assert!(!capacity.can_increase);
            assert_eq!(capacity.generation, 3);
        }
        let code = if role == HostRole::ExecutionOnly {
            ErrorCode::Unavailable
        } else {
            ErrorCode::Unauthorized
        };
        for result in [
            manager.increase_workflow_storage(&exact).await,
            manager
                .workflow_storage_receipt(&exact.daemon_id, &exact.request_id)
                .await,
            manager
                .increase_workflow_storage(&increase("third", 3))
                .await,
        ] {
            assert!(matches!(result, Err(ClientError::Api(error))
                if error.code == code && !error.retryable));
        }
        daemon.stop().await?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn storage_requires_an_explicit_destination_and_a_closed_recoverable_request() -> TestResult {
    let directory = TempDir::new()?;
    let config = configuration_with_manager(&directory)?;
    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let api = reqwest::Client::new();
    let url = daemon.endpoint.join(CAPACITY)?;
    let post = || api.post(url.clone()).bearer_auth(OBSERVER_TOKEN);
    let lookup = daemon
        .endpoint
        .join(&format!("{CAPACITY}/requests/probe"))?;
    let get = || api.get(lookup.clone()).bearer_auth(OBSERVER_TOKEN);
    let probe = increase("probe", 1);
    assert_eq!(
        api.post(url.clone()).json(&probe).send().await?.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(get().send().await?.status(), StatusCode::BAD_REQUEST);
    for request in [post().json(&probe), get()] {
        let response = request
            .header(PIN, "host:local")
            .header(PIN, "host:other")
            .send()
            .await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let refusal: Value = response.json().await?;
        assert_eq!(refusal.get("code"), Some(&json!("invalid_input")));
        assert_eq!(refusal.get("retryable"), Some(&json!(false)));
    }
    let mut elsewhere = probe.clone();
    elsewhere.daemon_id = "host:other".into();
    for request in [
        post().json(&elsewhere),
        post().header(PIN, "host:local").json(&elsewhere),
        post().header(PIN, "host:other").json(&probe),
        get().header(PIN, "host:other"),
    ] {
        let response = request.send().await?;
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert_eq!(
            response.json::<Value>().await?.get("code"),
            Some(&json!("daemon_identity_mismatch"))
        );
    }

    let valid = serde_json::to_value(&probe)?;
    for (field, invalid) in [
        ("request_id", json!(".")),
        ("request_id", json!("..")),
        ("request_id", json!(" ")),
        ("request_id", json!("unsafe\n")),
        ("request_id", json!("a".repeat(129))),
        ("reason", json!("   ")),
        ("reason", json!("雪".repeat(171))),
        ("reason", json!("\u{0001}".repeat(512))),
        ("expected_generation", json!(0)),
        ("actor", json!("human:someone-else")),
        ("delta", json!({"history_bytes":10,"receipt_bytes":0})),
        (
            "delta",
            json!({"history_bytes":0,"receipt_bytes":0,"receipt_entries":0}),
        ),
        (
            "delta",
            json!({"history_bytes":1,"receipt_bytes":0,"receipt_entries":-1}),
        ),
        (
            "delta",
            json!({"history_bytes":1,"receipt_bytes":0,"receipt_entries":0,"tasks":1}),
        ),
        (
            "delta",
            json!({"history_bytes":u64::MAX,"receipt_bytes":0,"receipt_entries":0}),
        ),
        ("delta", json!([1, 0, 0])),
    ] {
        let mut body = valid.clone();
        body.as_object_mut()
            .ok_or("invalid request")?
            .insert(field.into(), invalid);
        let response = post().json(&body).send().await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(
            response.json::<Value>().await?.get("code"),
            Some(&json!("invalid_input"))
        );
    }
    let duplicate = valid
        .to_string()
        .replacen('{', r#"{"daemon_id":"host:local","#, 1);
    let mut absent = valid;
    absent
        .as_object_mut()
        .ok_or("invalid request")?
        .remove("daemon_id");
    for request in [post().json(&absent), post().body(duplicate)] {
        assert_eq!(request.send().await?.status(), StatusCode::BAD_REQUEST);
    }
    assert_eq!(
        get().header(PIN, "host:local").send().await?.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(sample(&daemon.client).await?.generation, 1);
    let approved: Value = post()
        .json(&probe)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let fetched: Value = get()
        .header(PIN, "host:local")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(approved.get("value"), fetched.get("value"));
    assert_eq!(approved.pointer("/value/request_id"), Some(&json!("probe")));
    assert_eq!(fetched.pointer("/value/generation"), Some(&json!(2)));
    assert_eq!(
        get().header(PIN, "host:other").send().await?.status(),
        StatusCode::CONFLICT
    );
    let mut longest = probe;
    longest.expected_generation = 2;
    longest.request_id = "é".repeat(64);
    longest.reason = "é".repeat(256);
    let manager = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let receipt = manager.increase_workflow_storage(&longest).await?;
    assert_eq!(
        manager
            .workflow_storage_receipt("host:local", &longest.request_id)
            .await?,
        receipt
    );
    daemon.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_authorized_increase_unblocks_the_refused_batch_without_resuming_or_renewing()
-> TestResult {
    let directory = TempDir::new()?;
    let mut config = configuration_with_manager(&directory)?;
    config
        .adapters
        .process_profiles
        .push(configured_process_profile(&directory)?);
    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let owner = &daemon.client;
    let manager = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    // Keep each workflow below its own document limit. At 2 MiB of
    // promised output per task, 16 batches plus the initial tasks must
    // exceed the installation's 1 GiB. Pause all targets before filling it.
    let mut paused = Vec::new();
    for batch in 0..16 {
        let create = create_request(&format!("queued-{batch}"), false);
        let accepted = owner.create_workflow(&create).await?;
        let id = &accepted.workflow_id;
        let queued = accepted.aliases.get("inspect").ok_or("missing task")?;
        wait_task(owner, id, queued, TaskStateDto::Queued).await?;
        let pause = ChangeWorkflowRequest {
            request_id: format!("hold-{batch}"),
            expected_generation: owner.workflow(id).await?.generation,
            changes: vec![TaskChangeDto::Wait {
                question: "Keep on hold?".into(),
            }],
        };
        let generation = owner.change_workflow(id, &pause).await?.generation;
        paused.push((create, accepted, generation));
    }
    let mut refused = None;
    for (batch, (create, accepted, generation)) in paused.into_iter().enumerate() {
        let edit = ChangeWorkflowRequest {
            request_id: format!("extend-{batch}"),
            expected_generation: generation,
            changes: (0..32)
                .map(|index| TaskChangeDto::Add {
                    alias: format!("queued-{index}"),
                    definition: task_definition("golden-local-process", "process.execute"),
                })
                .collect(),
        };
        match owner.change_workflow(&accepted.workflow_id, &edit).await {
            Ok(receipt) => assert_eq!(receipt.aliases.len(), 32),
            Err(ClientError::Api(error)) if error.code == ErrorCode::Overload => {
                assert!(!error.retryable);
                assert_eq!(
                    error.details.get("limit").map(String::as_str),
                    Some("workflow.storage.history_bytes")
                );
                refused = Some((create, accepted, edit));
                break;
            }
            Err(error) => return Err(error.into()),
        }
    }
    let (create, accepted, refused) = refused.ok_or("storage limit was bypassed")?;
    let id = &accepted.workflow_id;
    assert!(matches!(
        owner.workflow_receipt(&refused.request_id).await,
        Err(ClientError::Api(error)) if error.code == ErrorCode::NotFound
    ));
    let before = owner.workflow(id).await?;
    assert_eq!(before.generation, refused.expected_generation);
    assert!(before.pause.is_some());
    assert_eq!(owner.create_workflow(&create).await?, accepted);
    let full = sample(&manager).await?;
    let mut approval = increase("fund-history", full.generation);
    approval.delta.receipt_entries = 0;
    approval.delta.receipt_bytes = 0;
    let receipt = manager.increase_workflow_storage(&approval).await?;
    assert_eq!(manager.increase_workflow_storage(&approval).await?, receipt);
    let funded = sample(&manager).await?;
    assert_eq!(funded.active_limits, full.active_limits);
    assert_eq!(funded.active, full.active);
    assert_eq!(funded.receipt_entries.limit, full.receipt_entries.limit);
    assert_eq!(
        funded.receipt_entries.charged,
        full.receipt_entries.charged + 1
    );
    assert_eq!(
        funded.history_bytes.limit,
        full.history_bytes.limit + approval.delta.history_bytes
    );
    assert_eq!(owner.workflow(id).await?, before);
    let admitted = owner.change_workflow(id, &refused).await?;
    assert_eq!(owner.change_workflow(id, &refused).await?, admitted);
    let after = owner.workflow(id).await?;
    assert_eq!(after.pause, before.pause);
    assert_eq!(after.account, before.account);
    assert_eq!(after.admitted_tasks, before.admitted_tasks + 32);
    daemon.stop().await
}
