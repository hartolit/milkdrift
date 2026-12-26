//! Independent JSON and executable CLI consumers use the same public task operations.
use super::support::*;
use serde_json::{Value, json};

fn protocol() -> Value {
    json!({"major":3,"minor":17})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn raw_actor_can_return_review_and_fence_a_task_without_exposing_receipt_keys() -> TestResult
{
    let directory = TempDir::new()?;
    let profile = captured_file_profile(&directory)?;
    let mut config = configuration_document_with_process_profiles(&directory, 32, vec![profile])?;
    config.actors.first_mut().ok_or("missing actor")?.preset = AuthorityPresetConfig::WorkflowOwner;
    config
        .actors
        .get_mut(1)
        .ok_or("missing observer")?
        .authority
        .resources
        .workflow_run = WorkflowRunScope::Workflow {
        workflow: milkdrift_runtime::TaskRuntime::workflow_identity(
            "human:integration-controller",
            "initial",
        )?,
    };
    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let session = raw(&daemon, reqwest::Method::GET, "v1/session", None).await?;
    let operation = session
        .pointer("/authoring/0")
        .ok_or("missing authoring choices")?;
    let capability = operation.get("capability").ok_or("missing capability")?;
    let definition = json!({"title":"K","description":"Calibration","instructions":"Read the supplied file",
        "capability":capability,"inputs":{"file":{"kind":"supplied","name":"file","optional":false}},
        "dependencies":[],"required":true,"corrective_of":null,"paths":[]});
    for predicates in [json!({}), json!({"k":"success","unrelated":"settled"})] {
        let mut malformed = definition.clone();
        let fields = malformed.as_object_mut().ok_or("expected definition")?;
        fields.insert("dependencies".into(), json!(["k", "k"]));
        fields.insert("dependency_predicates".into(), predicates);
        let refusal = reqwest::Client::new()
            .post(daemon.endpoint.join("v1/workflows")?)
            .bearer_auth(CONTROLLER_TOKEN)
            .json(&json!({
                "request_id":"initial","title":"Delayed delivery","description":"Check the clock",
                "tasks":[{"alias":"k","definition":definition},{"alias":"next","definition":malformed}],
                "inputs":{},"finish_when_settled":false,"limits":null,
            }))
            .send().await?;
        assert!(refusal.status().is_client_error());
        assert!(refusal.text().await?.contains("choose success or settled"));
    }
    let accepted=raw(&daemon,reqwest::Method::POST,"v1/workflows",Some(json!({
        "request_id":"initial","title":"Delayed delivery","description":"Check the clock",
        "tasks":[{"alias":"k","definition":definition}],"inputs":{},"finish_when_settled":false,"limits":null,
    }))).await?;
    let path = format!(
        "v1/workflows/{}",
        accepted
            .get("workflow_id")
            .and_then(Value::as_str)
            .ok_or("missing workflow")?
    );
    let before = raw(&daemon, reqwest::Method::GET, &path, None).await?;
    assert_eq!(before.pointer("/review/direction"), Some(&Value::Null));
    assert_eq!(
        before.pointer("/review/recent/0/request_id"),
        Some(&json!("initial"))
    );
    let id = capability.get("id").ok_or("missing capability id")?;
    let name = capability.get("operation").ok_or("missing operation")?;
    let revision = operation
        .get("generation")
        .ok_or("missing capability generation")?;
    let generation = before
        .get("generation")
        .ok_or("missing workflow generation")?;
    let decision = json!({"kind":"enroll","objective":"Compare client clocks","reason":"Challenge a server-only explanation",
        "operations":[{"capability":id,"operation":name,
        "generation":revision,"allow_tools":false,"allow_writes":false}],"checks":[],"carry":[]});
    let proposed = json!({"decision":decision,"expected_generation":generation});
    let preview_path = format!("{path}/direction-preview");
    let mut drift = proposed.clone();
    *drift
        .pointer_mut("/decision/operations/0/generation")
        .ok_or("missing revision")? = json!(999999);
    let client = reqwest::Client::new();
    let refused = client
        .post(daemon.endpoint.join(&preview_path)?)
        .bearer_auth(CONTROLLER_TOKEN)
        .json(&drift)
        .send()
        .await?;
    assert_eq!(refused.status(), reqwest::StatusCode::CONFLICT);
    let preview = raw(
        &daemon,
        reqwest::Method::POST,
        &preview_path,
        Some(proposed.clone()),
    )
    .await?;
    assert_eq!(preview.pointer("/tasks/0/permitted"), Some(&json!(false)));
    assert_eq!(
        preview.pointer("/tasks/0/currently_permitted"),
        Some(&json!(true))
    );
    let proof = preview.get("proof").ok_or("missing preview proof")?;
    let commit = json!({"request_id":"guide","expected_generation":generation,
        "changes":[{"kind":"guide","decision":decision,"preview":proof}]});
    let changes = format!("{path}/changes");
    let receipt = raw(
        &daemon,
        reqwest::Method::POST,
        &changes,
        Some(commit.clone()),
    )
    .await?;
    assert_eq!(
        raw(&daemon, reqwest::Method::POST, &changes, Some(commit)).await?,
        receipt
    );
    let after = raw(&daemon, reqwest::Method::GET, &path, None).await?;
    assert_eq!(
        after.pointer("/review/held/0"),
        accepted.pointer("/aliases/k")
    );
    assert_eq!(
        after.pointer("/review/recent/0/request_id"),
        Some(&json!("guide"))
    );
    let observer: Value = client
        .get(daemon.endpoint.join(&path)?)
        .bearer_auth(OBSERVER_TOKEN)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(observer.pointer("/value/review/recent"), Some(&json!([])));
    assert_eq!(
        observer.pointer("/value/review/can_steer"),
        Some(&json!(false))
    );
    let refusal = client
        .post(daemon.endpoint.join(&preview_path)?)
        .bearer_auth(OBSERVER_TOKEN)
        .json(&proposed)
        .send()
        .await?;
    assert_eq!(refusal.status(), reqwest::StatusCode::FORBIDDEN);
    daemon.stop().await
}

async fn raw(
    daemon: &RunningDaemon,
    method: reqwest::Method,
    path: &str,
    body: Option<Value>,
) -> TestResult<Value> {
    let mut request = reqwest::Client::new()
        .request(method, daemon.endpoint.join(path)?)
        .bearer_auth(CONTROLLER_TOKEN);
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request.send().await?;
    let status = response.status();
    let envelope: Value = response.json().await?;
    assert!(status.is_success(), "{status}: {envelope}");
    assert_eq!(envelope.get("protocol"), Some(&protocol()));
    Ok(envelope.get("value").ok_or("value absent")?.clone())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn independent_client_negotiates_capacity_and_observes_scoped_disclosure() -> TestResult {
    let directory = TempDir::new()?;
    let daemon = start(configuration(&directory, 16)?, CONTROLLER_TOKEN).await?;
    let client = reqwest::Client::new();
    let old = client
        .post(daemon.endpoint.join("v1/version")?)
        .bearer_auth(CONTROLLER_TOKEN)
        .json(&json!({"protocol":{"major":3,"minor":16}}))
        .send()
        .await?;
    assert_eq!(old.status(), reqwest::StatusCode::UPGRADE_REQUIRED);
    let refusal: Value = old.json().await?;
    assert_eq!(refusal.get("code"), Some(&json!("unsupported_version")));
    assert_eq!(refusal.get("retryable"), Some(&json!(false)));
    let negotiated = raw(
        &daemon,
        reqwest::Method::POST,
        "v1/version",
        Some(json!({"protocol":protocol()})),
    )
    .await?;
    assert_eq!(negotiated.get("protocol"), Some(&protocol()));
    let session = raw(&daemon, reqwest::Method::GET, "v1/session", None).await?;
    let host = session.get("host_capacity").ok_or("missing host sample")?;
    assert_eq!(session.get("can_inspect_workflows"), Some(&json!(true)));
    assert_eq!(host.get("can_increase"), Some(&json!(false)));
    assert_eq!(host.get("generation"), Some(&json!(1)));
    assert_eq!(
        host.get("maximums"),
        Some(&json!({
            "history_bytes":17_179_869_184_u64, "receipt_bytes":2_147_483_648_u64, "receipt_entries":1_000_000
        }))
    );
    assert_eq!(host.pointer("/receipt_entries/protected"), Some(&json!(1)));
    assert_eq!(host.pointer("/receipt_bytes/protected"), Some(&json!(8192)));
    assert_eq!(host.pointer("/active/reservations"), Some(&json!(0)));
    let observer: Value = client
        .get(daemon.endpoint.join("v1/session")?)
        .bearer_auth(OBSERVER_TOKEN)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let value = observer.get("value").ok_or("missing observer session")?;
    assert!(value.get("host_capacity").is_none());
    let observer_home = TempDir::new()?;
    write_secret(
        &observer_home.path().join("controller.token"),
        OBSERVER_TOKEN,
    )?;
    let hidden = cli_ok(
        &daemon,
        &observer_home,
        "observer-capacity",
        &["workflow", "capacity"],
    )?;
    assert_eq!(hidden, Value::Null);
    daemon.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn independent_json_client_submits_edits_discovers_and_downloads_captured_output()
-> TestResult {
    let directory = TempDir::new()?;
    let profile = captured_file_profile(&directory)?;
    let plan = configuration_with_process_profiles(&directory, 32, vec![profile])?;
    let daemon = start(plan.clone(), CONTROLLER_TOKEN).await?;
    let upload = raw(&daemon, reqwest::Method::POST, "v1/task-inputs", Some(json!({"request_id":"raw-upload","name":"notes.txt","media_type":"text/plain","text":"Independent captured content\n"}))).await?;
    let input_id = upload.get("input_id").ok_or("input id absent")?;
    let mut body = json!({"request_id":"raw-create","title":"Independent project notes","description":"No native client types construct this request","tasks":[{"alias":"notes","definition":{"title":"Copy the captured evidence","description":"Ordinary temporary-file work","instructions":"Preserve the captured file bytes","capability":{"id":"golden-local-process","operation":"process.execute"},"inputs":{"file":{"kind":"supplied","name":"file","optional":false},"brief":{"kind":"supplied","name":"brief","optional":false}},"dependencies":[],"required":true,"corrective_of":null,"paths":[]}}],"inputs":{"file":{"kind":"uploaded","input_id":input_id}},"finish_when_settled":true,"limits":null});
    let accepted = raw(
        &daemon,
        reqwest::Method::POST,
        "v1/workflows",
        Some(body.clone()),
    )
    .await?;
    assert_eq!(
        raw(
            &daemon,
            reqwest::Method::POST,
            "v1/workflows",
            Some(body.clone())
        )
        .await?,
        accepted
    );
    let workflow = accepted
        .get("workflow_id")
        .and_then(Value::as_str)
        .ok_or("workflow id absent")?;
    let task = accepted
        .get("aliases")
        .and_then(|aliases| aliases.get("notes"))
        .and_then(Value::as_str)
        .ok_or("task id absent")?;
    wait_task(&daemon.client, workflow, task, TaskStateDto::Queued).await?;
    let shown = raw(
        &daemon,
        reqwest::Method::GET,
        &format!("v1/workflows/{workflow}"),
        None,
    )
    .await?;
    let generation = shown.get("generation").ok_or("generation absent")?;
    assert_eq!(
        shown.pointer("/capacity/waits/missing_input"),
        Some(&json!(1))
    );
    assert_eq!(
        shown.pointer("/capacity/active/reservations"),
        Some(&json!(1))
    );
    assert!(shown.get("host_capacity").is_none());
    let session = raw(&daemon, reqwest::Method::GET, "v1/session", None).await?;
    let host = session.get("host_capacity").ok_or("missing host sample")?;
    assert_eq!(host.get("active"), shown.pointer("/capacity/active"));
    for account in ["history_bytes", "receipt_bytes", "receipt_entries"] {
        let usage = host.get(account).ok_or("missing capacity account")?;
        let count = |field: &str| {
            usage
                .get(field)
                .and_then(Value::as_u64)
                .ok_or("missing count")
        };
        let protected = count("protected")?;
        let charged = count("charged")?;
        assert!(protected > 0 && protected <= charged && charged <= count("limit")?);
    }
    let changed = raw(&daemon, reqwest::Method::POST, &format!("v1/workflows/{workflow}/changes"), Some(json!({"request_id":"raw-edit","expected_generation":generation,"changes":[{"kind":"bind_input","name":"brief","value":{"kind":"text","text":"Start the captured file work"}}]}))).await?;
    assert_eq!(
        changed.get("workflow_id").and_then(Value::as_str),
        Some(workflow)
    );
    wait_task(&daemon.client, workflow, task, TaskStateDto::Completed).await?;
    let result = raw(
        &daemon,
        reqwest::Method::GET,
        &format!("v1/workflows/{workflow}/tasks/{task}/result"),
        None,
    )
    .await?;
    let result_text = result
        .get("text")
        .and_then(Value::as_str)
        .ok_or("result text absent")?;
    assert!(result_text.contains("Independent captured content"));
    assert_eq!(result.get("follow_up_output"), Some(&json!("report")));
    let download = reqwest::Client::new()
        .get(daemon.endpoint.join(&format!(
            "v1/workflows/{workflow}/tasks/{task}/result/content"
        ))?)
        .bearer_auth(CONTROLLER_TOKEN)
        .send()
        .await?;
    assert_eq!(download.status(), reqwest::StatusCode::OK);
    assert_eq!(download.text().await?, result_text);
    // After dropping all prior client state, search and receipt discovery need no local ID file.
    daemon.stop().await?;
    let restarted = start(plan, CONTROLLER_TOKEN).await?;
    let discovered = raw(
        &restarted,
        reqwest::Method::GET,
        "v1/workflows?search=Independent&limit=10",
        None,
    )
    .await?;
    assert!(
        discovered
            .get("items")
            .and_then(Value::as_array)
            .is_some_and(|items| items
                .iter()
                .any(|item| item.get("id").and_then(Value::as_str) == Some(workflow)))
    );
    assert_eq!(
        raw(
            &restarted,
            reqwest::Method::GET,
            "v1/workflow-requests/raw-create",
            None
        )
        .await?,
        accepted
    );
    let settled = raw(
        &restarted,
        reqwest::Method::GET,
        &format!("v1/workflows/{workflow}"),
        None,
    )
    .await?;
    assert_eq!(settled.get("admitted_tasks"), Some(&json!(1)));
    assert_eq!(settled.pointer("/capacity/live_tasks"), Some(&json!(0)));
    assert_eq!(
        settled.pointer("/capacity/waits/missing_input"),
        Some(&json!(0))
    );
    let verify_path = "v1/workflow-requests/raw-create/verify?major=3&minor=3";
    for path in [
        verify_path,
        "v1/workflow-requests/raw-create/verify?major=3&minor=11",
        "v1/workflow-requests/raw-create/verify?major=3&minor=12",
        "v1/workflow-requests/raw-create/verify?major=3&minor=13",
    ] {
        assert_eq!(
            raw(&restarted, reqwest::Method::POST, path, Some(body.clone())).await?,
            accepted
        );
    }
    let lookup = |path: &str, value: &Value| -> TestResult<reqwest::RequestBuilder> {
        Ok(reqwest::Client::new()
            .post(restarted.endpoint.join(path)?)
            .bearer_auth(CONTROLLER_TOKEN)
            .json(value))
    };
    let mut omitted = body.clone();
    omitted
        .as_object_mut()
        .ok_or("original request")?
        .remove("limits");
    assert_eq!(
        lookup(verify_path, &omitted)?.send().await?.status(),
        reqwest::StatusCode::CONFLICT
    );
    assert_eq!(
        lookup(&format!("{verify_path}&workflow={workflow}"), &body)?
            .send()
            .await?
            .status(),
        reqwest::StatusCode::CONFLICT
    );
    assert_eq!(
        lookup(
            "v1/workflow-requests/raw-create/verify?major=3&minor=4",
            &body
        )?
        .send()
        .await?
        .status(),
        reqwest::StatusCode::BAD_REQUEST
    );
    let mut absent = body.clone();
    *absent.get_mut("request_id").ok_or("missing request id")? = json!("never-created");
    assert_eq!(
        lookup(verify_path, &absent)?.send().await?.status(),
        reqwest::StatusCode::BAD_REQUEST
    );
    assert_eq!(
        lookup(
            "v1/workflow-requests/never-created/verify?major=3&minor=7",
            &absent
        )?
        .send()
        .await?
        .status(),
        reqwest::StatusCode::NOT_FOUND
    );
    assert!(
        restarted
            .client
            .workflow_receipt("never-created")
            .await
            .is_err()
    );
    let after = restarted
        .client
        .workflows("Independent project notes", None, 10)
        .await?;
    assert_eq!(after.items.len(), 1);
    *body.get_mut("title").ok_or("request title absent")? = json!("Conflicting changed reuse");
    let refused = reqwest::Client::new()
        .post(restarted.endpoint.join("v1/workflows")?)
        .bearer_auth(CONTROLLER_TOKEN)
        .json(&body)
        .send()
        .await?;
    assert_eq!(refused.status(), reqwest::StatusCode::CONFLICT);
    restarted.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn executable_cli_upload_create_discovery_edit_and_stop_need_no_recovery_file() -> TestResult
{
    let directory = TempDir::new()?;
    let profile = captured_file_profile(&directory)?;
    let daemon = start(
        configuration_with_process_profiles(&directory, 32, vec![profile])?,
        CONTROLLER_TOKEN,
    )
    .await?;
    fs::write(directory.path().join("notes.txt"), "CLI captured file\n")?;
    let upload = cli_ok(
        &daemon,
        &directory,
        "cli-upload",
        &["workflow", "upload", "notes.txt", "--request", "cli-file"],
    )?;
    let mut request = create_request("cli-task", false);
    request
        .tasks
        .first_mut()
        .ok_or("request task absent")?
        .definition
        .inputs
        .insert(
            "file".into(),
            InputBinding::Supplied {
                name: "file".into(),
                optional: false,
            },
        );
    request.inputs.insert(
        "file".into(),
        InputValue::Uploaded {
            input_id: upload
                .get("input_id")
                .and_then(Value::as_str)
                .ok_or("input absent")?
                .into(),
        },
    );
    fs::write(
        directory.path().join("task.json"),
        serde_json::to_vec(&request)?,
    )?;
    let accepted = cli_ok(
        &daemon,
        &directory,
        "cli-create",
        &["workflow", "create", "task.json"],
    )?;
    let workflow = accepted
        .get("workflow_id")
        .and_then(Value::as_str)
        .ok_or("workflow absent")?;
    let task = accepted
        .get("aliases")
        .and_then(|aliases| aliases.get("inspect"))
        .and_then(Value::as_str)
        .ok_or("task absent")?;
    let discovery = cli_ok(
        &daemon,
        &directory,
        "cli-list",
        &["workflow", "list", "--search", "cli-task"],
    )?;
    assert!(
        discovery
            .get("items")
            .and_then(Value::as_array)
            .is_some_and(|items| items
                .iter()
                .any(|item| item.get("id").and_then(Value::as_str) == Some(workflow)))
    );
    assert_eq!(
        cli_ok(
            &daemon,
            &directory,
            "cli-receipt",
            &["workflow", "receipt", "cli-task"]
        )?,
        accepted
    );
    assert_eq!(
        cli_ok(
            &daemon,
            &directory,
            "verify-create",
            &[
                "workflow",
                "verify-receipt",
                "task.json",
                "--protocol",
                "3.7"
            ]
        )?,
        accepted
    );
    let snapshot = cli_ok(
        &daemon,
        &directory,
        "cli-show",
        &["workflow", "show", workflow],
    )?;
    let generation = snapshot.get("generation").ok_or("generation absent")?;
    assert_eq!(
        snapshot.pointer("/capacity/waits/missing_input"),
        Some(&json!(1))
    );
    let host = cli_ok(
        &daemon,
        &directory,
        "cli-capacity",
        &["workflow", "capacity"],
    )?;
    assert_eq!(host.get("active"), snapshot.pointer("/capacity/active"));
    let edit = json!({"request_id":"cli-edit","expected_generation":generation,"changes":[{"kind":"wait","question":"Waiting for the person to provide the brief"}]});
    fs::write(
        directory.path().join("edit.json"),
        serde_json::to_vec(&edit)?,
    )?;
    let edited = cli_ok(
        &daemon,
        &directory,
        "cli-edit",
        &["workflow", "edit", workflow, "edit.json"],
    )?;
    let (ok, inspection) = cli(
        &daemon,
        &directory,
        "cli-show-paused",
        &["workflow", "show", workflow],
        false,
    )?;
    assert!(ok, "{inspection}");
    assert!(inspection.contains("Tasks missing input  1"));
    assert!(inspection.contains("Waiting for the person to provide the brief"));
    assert_eq!(
        cli_ok(
            &daemon,
            &directory,
            "verify-edit",
            &[
                "workflow",
                "verify-receipt",
                "edit.json",
                "--protocol",
                "3.3",
                "--workflow",
                workflow
            ]
        )?,
        edited
    );
    let (ok, _) = cli(
        &daemon,
        &directory,
        "wrong-route",
        &[
            "workflow",
            "verify-receipt",
            "edit.json",
            "--protocol",
            "3.3",
        ],
        true,
    )?;
    assert!(!ok);
    cli_ok(
        &daemon,
        &directory,
        "cli-stop",
        &["workflow", "stop", workflow, task],
    )?;
    let stopped = cli_ok(
        &daemon,
        &directory,
        "cli-task-read",
        &["workflow", "task", workflow, task],
    )?;
    assert_eq!(
        stopped.get("state").and_then(Value::as_str),
        Some("stopped")
    );
    assert!(stopped.get("started_at").is_some_and(Value::is_null));
    daemon.stop().await
}
