//! A second actor can approve more work without acquiring execution or resume rights.
use super::support::*;
use milkdrift_control_protocol::tasks::{WorkflowLimitsDto, WorkflowReceipt};
use reqwest::StatusCode;
use serde_json::{Value, json};

async fn pause_ready_follow_up(owner: &ControlClient) -> TestResult<WorkflowReceipt> {
    let mut request = create_request("first-measurement", true);
    request.finish_when_settled = false;
    request.limits = Some(WorkflowLimitsDto {
        tasks: 2,
        concurrent_tasks: 1,
        model_batches: 1,
        rejected_responses: 1,
        corrective_failures: 1,
        active_execution_ms: 60_000,
        tool_calls_per_task: 1,
    });
    let initial = owner.create_workflow(&request).await?;
    let workflow = &initial.workflow_id;
    let first = initial.aliases.get("inspect").ok_or("first task absent")?;
    wait_task(owner, workflow, first, TaskStateDto::Completed).await?;
    // The follow-up has all its inputs. Only the pause prevents a second entry.
    let pause = ChangeWorkflowRequest {
        request_id: "hold-comparison".into(),
        expected_generation: owner.workflow(workflow).await?.generation,
        changes: vec![
            TaskChangeDto::Add {
                alias: "compare".into(),
                definition: task_definition("golden-local-process", "process.execute"),
            },
            TaskChangeDto::Wait {
                question: "Which client should we measure next?".into(),
            },
        ],
    };
    Ok(owner.change_workflow(workflow, &pause).await?)
}

async fn post_change(
    daemon: &RunningDaemon,
    workflow: &str,
    credential: &str,
    body: &Value,
) -> TestResult<reqwest::Response> {
    let url = daemon
        .endpoint
        .join(&format!("v1/workflows/{workflow}/changes"))?;
    Ok(reqwest::Client::new()
        .post(url)
        .bearer_auth(credential)
        .timeout(Duration::from_secs(20))
        .json(body)
        .send()
        .await?)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scoped_cli_renewal_survives_json_replay_restart_and_withdrawal_of_approval_rights()
-> TestResult {
    let directory = TempDir::new()?;
    let profile = configured_process_profile(&directory)?;
    let mut config = configuration_document_with_process_profiles(&directory, 32, vec![profile])?;
    let daemon = start(config.clone().validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let paused = pause_ready_follow_up(&daemon.client).await?;
    let workflow = &paused.workflow_id;
    let follow_up = paused.aliases.get("compare").ok_or("follow-up absent")?;
    let other = daemon
        .client
        .create_workflow(&create_request("unrelated", false))
        .await?;
    let before = daemon.client.workflow(workflow).await?;
    assert!(!before.can_renew);
    let pause = before.pause.as_ref().ok_or("missing pause")?;
    assert_eq!(pause.generation, paused.generation);
    let reason = "Compare both clients under the same load";
    let increase = json!({
        "expected_account": 1, "tasks": 4096, "model_batches": 3,
        "active_execution_ms": 17000, "currency": null, "reason": reason
    });
    let original = json!({
        "request_id": "extend", "expected_generation": before.generation,
        "changes": [{"kind": "renew", "renewal": increase}]
    });
    assert_eq!(
        post_change(&daemon, workflow, CONTROLLER_TOKEN, &original)
            .await?
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(daemon.client.workflow(workflow).await?, before);
    daemon.stop().await?;

    let binding = config.actors.get_mut(1).ok_or("reviewer absent")?;
    binding.grant_revision = 2;
    binding.preset = AuthorityPresetConfig::WorkflowRenewer;
    binding.authority.resources.workflow_run = WorkflowRunScope::Workflow {
        workflow: WorkflowId::new(workflow)?,
    };
    let daemon = start(config.clone().validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let reviewer = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let session = reviewer.task_session().await?;
    assert!(session.capabilities.is_empty() && session.authoring.is_empty());
    assert!(matches!(
        reviewer.capabilities().await,
        Err(ClientError::Api(error)) if error.code == ErrorCode::Unauthorized
    ));
    let visible = reviewer.workflows("", None, 10).await?;
    assert!(matches!(visible.items.as_slice(), [item] if &item.id == workflow));
    assert_eq!(
        post_change(&daemon, &other.workflow_id, OBSERVER_TOKEN, &original)
            .await?
            .status(),
        StatusCode::FORBIDDEN
    );
    let reviewed = reviewer.workflow(workflow).await?;
    assert!(reviewed.can_renew);
    assert_eq!(reviewed.generation, before.generation);
    assert_eq!(reviewed.account.revision, 1);
    // Give the CLI its own credential directory, leaving the daemon's files untouched.
    let cli_home = TempDir::new()?;
    write_secret(&cli_home.path().join("controller.token"), OBSERVER_TOKEN)?;
    let accepted = cli_ok(
        &daemon,
        &cli_home,
        "approve",
        &[
            "workflow",
            "renew",
            workflow,
            "--request",
            "extend",
            "--generation",
            &reviewed.generation.to_string(),
            "--account",
            &reviewed.account.revision.to_string(),
            "--tasks",
            "4096",
            "--model-batches",
            "3",
            "--active-execution-ms",
            "17000",
            "--reason",
            reason,
        ],
    )?;
    let renewed = daemon.client.workflow(workflow).await?;
    assert_eq!(
        renewed.generation,
        before
            .generation
            .checked_add(1)
            .ok_or("generation overflow")?
    );
    assert_eq!(
        accepted,
        json!({
            "request_id": "extend", "workflow_id": workflow, "generation": renewed.generation, "aliases": {},
            "renewal": {
                "actor": session.actor_id, "request": increase,
                "before": {"revision": 1, "tasks": 2, "model_batches": 1, "active_execution_ms": 60000},
                "after": {"revision": 2, "tasks": 4098, "model_batches": 4, "active_execution_ms": 77000}
            }
        })
    );
    assert_eq!(renewed.pause, before.pause);
    assert_eq!(renewed.tasks, before.tasks);
    assert_eq!(renewed.admitted_tasks, 2);
    assert_eq!(renewed.admitted_model_batches, 0);
    assert_eq!(renewed.active_execution_ms, before.active_execution_ms);
    assert_eq!(renewed.limits.tasks, 4098);
    assert_eq!(renewed.limits.model_batches, 4);
    assert_eq!(renewed.limits.active_execution_ms, 77_000);
    assert_eq!(
        serde_json::to_value(renewed.account)?,
        *accepted.pointer("/renewal/after").ok_or("account absent")?
    );
    assert!(matches!(
        daemon.client.workflow_receipt("extend").await,
        Err(ClientError::Api(error)) if error.code == ErrorCode::NotFound
    ));
    let resume = json!({
        "request_id": "release", "expected_generation": renewed.generation,
        "changes": [{"kind": "resume", "pause_generation": pause.generation}]
    });
    assert_eq!(
        post_change(&daemon, workflow, OBSERVER_TOKEN, &resume)
            .await?
            .status(),
        StatusCode::FORBIDDEN
    );
    daemon.stop().await?;

    // A replacement grant keeps inspection. Replaying a receipt is still a read.
    let binding = config.actors.get_mut(1).ok_or("reviewer absent")?;
    binding.grant_revision = 3;
    binding.revocation_generation = 1;
    binding.preset = AuthorityPresetConfig::Observer;
    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let reviewer = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    assert!(!reviewer.workflow(workflow).await?.can_renew);
    let replay = post_change(&daemon, workflow, OBSERVER_TOKEN, &original).await?;
    assert_eq!(replay.status(), StatusCode::OK);
    assert_eq!(replay.json::<Value>().await?.get("value"), Some(&accepted));
    let mut changed = original;
    *changed
        .pointer_mut("/changes/0/renewal/reason")
        .ok_or("reason absent")? = json!("Measure just one client");
    assert_eq!(
        post_change(&daemon, workflow, OBSERVER_TOKEN, &changed)
            .await?
            .status(),
        StatusCode::CONFLICT
    );
    let next = json!({
        "request_id": "further", "expected_generation": renewed.generation,
        "changes": [{"kind": "renew", "renewal": {
            "expected_account": 2, "tasks": 1, "model_batches": 0,
            "active_execution_ms": 0, "currency": null, "reason": "Add a final check"
        }}]
    });
    assert_eq!(
        post_change(&daemon, workflow, OBSERVER_TOKEN, &next)
            .await?
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        cli_ok(
            &daemon,
            &cli_home,
            "recover",
            &["workflow", "receipt", "extend"]
        )?,
        accepted
    );
    assert_eq!(daemon.client.workflow(workflow).await?, renewed);
    let queued = daemon.client.task(workflow, follow_up).await?;
    assert_eq!(queued.state, TaskStateDto::Queued);
    assert!(queued.started_at.is_none());
    assert_eq!(
        post_change(&daemon, workflow, CONTROLLER_TOKEN, &resume)
            .await?
            .status(),
        StatusCode::OK
    );
    wait_task(&daemon.client, workflow, follow_up, TaskStateDto::Completed).await?;
    daemon.stop().await
}
