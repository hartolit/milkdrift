//! A second actor can approve more work without acquiring execution or resume rights.
use super::support::*;
use milkdrift_control_protocol::tasks::{
    WorkflowGrantDto, WorkflowLimitsDto, WorkflowReadDto, WorkflowReceipt,
};
use milkdrift_runtime::WorkflowRecord;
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

fn scope_reviewer(config: &mut DaemonConfig, workflow: &str) -> TestResult {
    let binding = config.actors.get_mut(1).ok_or("reviewer absent")?;
    binding.grant_revision = 2;
    binding.preset = AuthorityPresetConfig::WorkflowRenewer;
    binding.authority.resources.workflow_run = WorkflowRunScope::Workflow {
        workflow: WorkflowId::new(workflow)?,
    };
    Ok(())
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
    assert_eq!(before.capacity.exhausted, ["admissions"]);
    assert_eq!(before.capacity.live_tasks, 1);
    assert_eq!(before.capacity.waits.missing_input, 0);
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

    scope_reviewer(&mut config, workflow)?;
    let daemon = start(config.clone().validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let reviewer = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let session = reviewer.task_session().await?;
    assert!(session.host_capacity.is_none());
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
    assert_eq!(reviewed.capacity.exhausted, before.capacity.exhausted);
    assert_eq!(reviewed.capacity.active, before.capacity.active);
    assert_eq!(reviewed.execution_grant, before.execution_grant);
    assert!(reviewed.offered_grant.is_none());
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
    assert!(renewed.capacity.exhausted.is_empty());
    assert_eq!(renewed.capacity.active, before.capacity.active);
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
    let restricted = reviewer.workflow(workflow).await?;
    assert!(!restricted.can_renew);
    assert!(restricted.execution_grant.is_none() && restricted.offered_grant.is_none());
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

async fn current_grant(owner: &ControlClient) -> TestResult<WorkflowGrantDto> {
    let claim = owner.authority().await?;
    Ok(WorkflowGrantDto {
        grant_id: claim.grant_id,
        grant_revision: claim.grant_revision.to_string(),
        grant_digest: claim.grant_digest,
        revocation_generation: claim.revocation_generation.to_string(),
    })
}

const REASON: &str = "Use the separately issued allowance for the second measurement";

fn binding_request(key: &str, view: &WorkflowReadDto, offered: &WorkflowGrantDto) -> Value {
    json!({
        "request_id": key, "expected_generation": view.generation,
        "changes": [{"kind": "renew", "renewal": {
            "expected_account": view.account.revision, "tasks": 0, "model_batches": 0,
            "active_execution_ms": 0, "currency": null, "reason": REASON, "grant": offered
        }}]
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn grant_only_cli_renewal_preserves_spending_and_changes_only_future_starts() -> TestResult {
    let directory = TempDir::new()?;
    let profile = configured_process_profile(&directory)?;
    let mut config = configuration_document_with_process_profiles(&directory, 32, vec![profile])?;
    let owner = config.actors.first_mut().ok_or("owner absent")?;
    owner.authority.budget.invocations = Some(1);
    let daemon = start(config.clone().validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let original = current_grant(&daemon.client).await?;
    let paused = pause_ready_follow_up(&daemon.client).await?;
    let workflow = &paused.workflow_id;
    let follow_up = paused.aliases.get("compare").ok_or("follow-up absent")?;
    let created = daemon.client.workflow_receipt("first-measurement").await?;
    let first = created.aliases.get("inspect").ok_or("first task absent")?;
    let completed = daemon.client.task(workflow, first).await?;
    let before = daemon.client.workflow(workflow).await?;
    assert_eq!(before.execution_grant.as_ref(), Some(&original));
    assert!(before.offered_grant.is_none());
    daemon.stop().await?;

    scope_reviewer(&mut config, workflow)?;
    let owner = config.actors.first_mut().ok_or("owner absent")?;
    // Exercise a revision above the browser's exact integer range.
    owner.grant_revision = 9_007_199_254_740_993;
    owner.revocation_generation = 1;
    owner.authority.budget.invocations = Some(2);
    let daemon = start(config.clone().validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let reviewer = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let issued = current_grant(&daemon.client).await?;
    assert_eq!(issued.grant_revision, "9007199254740993");
    assert_eq!(daemon.client.workflow(workflow).await?, before);
    let cli_home = TempDir::new()?;
    write_secret(&cli_home.path().join("controller.token"), OBSERVER_TOKEN)?;
    let reviewed: WorkflowReadDto = serde_json::from_value(cli_ok(
        &daemon,
        &cli_home,
        "review",
        &["workflow", "show", workflow],
    )?)?;
    assert_eq!(reviewed.execution_grant.as_ref(), Some(&original));
    let offer = reviewed
        .offered_grant
        .as_ref()
        .ok_or("no owner grant offered")?;
    assert_eq!(offer, &issued);
    let request = binding_request("rotate", &reviewed, offer);
    assert_eq!(
        post_change(&daemon, workflow, CONTROLLER_TOKEN, &request)
            .await?
            .status(),
        StatusCode::FORBIDDEN
    );
    let accepted = cli_ok(
        &daemon,
        &cli_home,
        "approve",
        &[
            "workflow",
            "renew",
            workflow,
            "--request",
            "rotate",
            "--generation",
            &reviewed.generation.to_string(),
            "--account",
            &reviewed.account.revision.to_string(),
            "--grant-id",
            &offer.grant_id,
            "--grant-revision",
            &offer.grant_revision,
            "--grant-digest",
            &offer.grant_digest,
            "--revocation-generation",
            &offer.revocation_generation,
            "--reason",
            REASON,
        ],
    )?;
    let renewed = reviewer.workflow(workflow).await?;
    assert_eq!(renewed.execution_grant.as_ref(), Some(&issued));
    assert!(renewed.offered_grant.is_none());
    assert_eq!(renewed.pause, before.pause);
    assert_eq!(renewed.tasks, before.tasks);
    assert_eq!(renewed.limits, before.limits);
    assert_eq!(renewed.active_execution_ms, before.active_execution_ms);
    assert_eq!(renewed.admitted_tasks, 2);
    let mut expected = before.account;
    expected.revision = 2;
    assert_eq!(renewed.account, expected);
    assert_eq!(
        accepted,
        json!({
            "request_id": "rotate", "workflow_id": workflow, "generation": renewed.generation, "aliases": {},
            "renewal": {
                "actor": reviewer.task_session().await?.actor_id,
                "before": before.account, "after": expected,
                "previous_grant": original,
                "request": request.pointer("/changes/0/renewal").ok_or("renewal absent")?
            }
        })
    );
    daemon.stop().await?;

    let daemon = start(config.clone().validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let reviewer = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let replay = post_change(&daemon, workflow, OBSERVER_TOKEN, &request).await?;
    assert_eq!(replay.status(), StatusCode::OK);
    assert_eq!(replay.json::<Value>().await?.get("value"), Some(&accepted));
    let mut changed = request;
    *changed
        .pointer_mut("/changes/0/renewal/grant/grant_digest")
        .ok_or("digest absent")? = json!(original.grant_digest);
    assert_eq!(
        post_change(&daemon, workflow, OBSERVER_TOKEN, &changed)
            .await?
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(reviewer.workflow(workflow).await?, renewed);
    let resume = ChangeWorkflowRequest {
        request_id: "resume-measurement".into(),
        expected_generation: renewed.generation,
        changes: vec![TaskChangeDto::Resume {
            pause_generation: paused.generation,
        }],
    };
    daemon.client.change_workflow(workflow, &resume).await?;
    let second = wait_task(&daemon.client, workflow, follow_up, TaskStateDto::Completed).await?;
    assert_eq!(daemon.client.task(workflow, first).await?, completed);
    let start = second.frozen.as_ref().ok_or("missing second selection")?;
    assert_eq!(start.grant_revision.to_string(), issued.grant_revision);
    assert!(start.entered);
    daemon.stop().await?;

    reject_insufficient_grant(&directory, config, workflow).await?;
    let store = RedbStore::open(directory.path().join("data"))?;
    let snapshot = store
        .workflow(&WorkflowId::new(workflow)?)?
        .ok_or("workflow absent")?;
    WorkflowRecord::verify_import(&store, snapshot.clone())?;
    let saved = WorkflowRecord::from_snapshot(&store, snapshot)?;
    assert_eq!(saved.allowance.invocations, Some(2));
    assert_eq!(saved.committed_allowance.invocations, Some(2));
    for (task, grant) in [(first, &original), (follow_up, &issued)] {
        let start = saved
            .tasks
            .get(&milkdrift_blueprint::TaskId::new(task)?)
            .and_then(|task| task.frozen.as_ref())
            .ok_or("lost frozen task")?;
        assert_eq!(
            start.dispatch.execution_authority().grant_digest().as_str(),
            grant.grant_digest
        );
    }
    Ok(())
}

async fn reject_insufficient_grant(
    directory: &TempDir,
    mut config: DaemonConfig,
    workflow: &str,
) -> TestResult {
    let owner = config.actors.first_mut().ok_or("owner absent")?;
    owner.grant_revision = 9_007_199_254_740_994;
    owner.authority.budget.invocations = Some(1);
    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let reviewer = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let issued = current_grant(&daemon.client).await?;
    let view = reviewer.workflow(workflow).await?;
    assert!(view.offered_grant.is_none());
    let request = binding_request("insufficient", &view, &issued);
    let refusal = post_change(&daemon, workflow, OBSERVER_TOKEN, &request).await?;
    assert_eq!(refusal.status(), StatusCode::FORBIDDEN);
    assert_eq!(reviewer.workflow(workflow).await?, view);
    assert!(matches!(
        reviewer.workflow_receipt("insufficient").await,
        Err(ClientError::Api(error)) if error.code == ErrorCode::NotFound
    ));
    daemon.stop().await
}
