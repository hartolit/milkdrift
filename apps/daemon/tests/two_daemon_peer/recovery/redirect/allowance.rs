//! The same failed refresh can trigger review only while both the execution
//! grant and the cumulative workflow allowance cover a new admission.
use super::{
    super::RESTRICTED_TOKEN, BROWSER, CLIENT, CORRECTION, ChangeWorkflowRequest, ClientError,
    ControlClient, CreateWorkflowRequest, DirectionPreviewRequest, ErrorCode, Ipv4Addr, NewTaskDto,
    OWNER_TOKEN, Ordering, PLANNER, Provider, Recovery, TaskChangeDto, TaskStateDto, TcpListener,
    TempDir, TestResult, Url, WorkflowDecisionDto, WorkflowOperationDto, WorkflowReceipt, alias,
    assessment, change, control_client, decide, model, origin_configuration, provider, start_plan,
    wait,
};
use milkdrift_control_protocol::tasks::{WorkflowLimitsDto, WorkflowRenewalDto};
use milkdrift_daemon::{AuthorityPresetConfig, PeerHostConfig};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failed_refresh_requires_remaining_authority_and_a_separate_spending_approval() -> TestResult
{
    let root = TempDir::new()?;
    let mut config = origin_configuration(
        &root,
        &Url::parse("http://127.0.0.1:0/")?,
        Recovery::Redirect,
    )?;
    config.peers = PeerHostConfig::Disabled;
    let provider = Provider::start(root.path(), &mut config, false, false).await?;
    let reviewer = config
        .actors
        .iter_mut()
        .find(|a| a.actor == "human:measurement-restricted")
        .ok_or("no reviewer")?;
    reviewer.preset = AuthorityPresetConfig::WorkflowRenewer;
    let daemon = start_plan(
        config.clone().validate(root.path())?,
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?,
    )
    .await?;
    let owner = control_client(&daemon.endpoint, OWNER_TOKEN)?;
    let approver = control_client(&daemon.endpoint, RESTRICTED_TOKEN)?;
    exhausted(&owner, &approver, &provider).await?;

    let second = failed(&owner, "withdraw", None).await?;
    let id = &second.workflow_id;
    let assess = permission(alias(&second, "trace")?);
    let hold = change(
        &owner,
        id,
        "hold",
        vec![TaskChangeDto::Wait {
            question: "Is the original grant still valid for a correction?".into(),
        }],
    )
    .await?;
    decide(&owner, id, "authorize-review", assess.clone()).await?;
    let pending = owner.workflow(id).await?;
    assert_eq!(assessment(&pending)?.status, "pending");
    assert_eq!(pending.admitted_tasks, 1);
    daemon.stop().await?;

    let binding = config
        .actors
        .iter_mut()
        .find(|a| a.actor == "human:measurement-owner")
        .ok_or("no owner")?;
    binding.preset = AuthorityPresetConfig::WorkflowOwner;
    binding.grant_revision = 3;
    binding.revocation_generation = 1;
    let restarted = start_plan(
        config.validate(root.path())?,
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?,
    )
    .await?;
    let owner = control_client(&restarted.endpoint, OWNER_TOKEN)?;
    change(
        &owner,
        id,
        "resume-after-withdrawal",
        vec![TaskChangeDto::Resume {
            pause_generation: hold.generation,
        }],
    )
    .await?;
    let blocked = wait(&owner, id, |v| {
        assessment(v).is_ok_and(|a| a.status == "waiting")
    })
    .await?;
    let policy = assessment(&blocked)?;
    assert_eq!(policy.rounds, 0);
    assert!(policy.reason.contains("authority denied"), "{policy:?}");
    assert!(
        blocked
            .review
            .as_ref()
            .is_some_and(|r| !r.can_assess && !r.can_withdraw_assessment)
    );
    let denied = owner
        .preview_direction(
            id,
            &DirectionPreviewRequest {
                expected_generation: blocked.generation,
                decision: assess,
            },
        )
        .await;
    assert!(
        matches!(denied,Err(ClientError::Api(ref error)) if error.code==ErrorCode::Unauthorized),
        "{denied:?}"
    );
    assert_eq!(owner.workflow(id).await?.tasks, pending.tasks);
    assert_eq!(blocked.admitted_tasks, 1);
    assert_eq!(provider.replies.measurement.load(Ordering::SeqCst), 2);
    assert_eq!(provider.replies.repairs.load(Ordering::SeqCst), 1);
    restarted.stop().await?;
    provider.finish().await
}

fn permission(trace: &str) -> WorkflowDecisionDto {
    WorkflowDecisionDto::Assess {
        check: "objective".into(),
        reviewer: PLANNER.into(),
        sources: vec![trace.into()],
        round_limit: 4,
        stall_limit: 4,
        reason: "Review the failed refresh before trying a correction.".into(),
    }
}

async fn failed(
    owner: &ControlClient,
    key: &str,
    limits: Option<WorkflowLimitsDto>,
) -> TestResult<WorkflowReceipt> {
    let receipt = owner
        .create_workflow(&CreateWorkflowRequest {
            request_id: key.into(),
            project_id: None,
            title: "Refresh measurement".into(),
            description: BROWSER.into(),
            tasks: vec![NewTaskDto {
                alias: "trace".into(),
                definition: model(CLIENT)?,
            }],
            inputs: Default::default(),
            limits,
            finish_when_settled: false,
        })
        .await?;
    let id = &receipt.workflow_id;
    let trace = alias(&receipt, "trace")?;
    wait(owner, id, |v| {
        v.tasks
            .iter()
            .any(|t| t.id == trace && t.entered && t.state == TaskStateDto::Failed)
    })
    .await?;
    let generation = owner
        .capabilities()
        .await?
        .into_iter()
        .find(|c| c.current && c.capability_id == PLANNER)
        .ok_or("missing planner")?
        .generation;
    decide(
        owner,
        id,
        &format!("enroll-{key}"),
        WorkflowDecisionDto::Enroll {
            objective: BROWSER.into(),
            reason: "Require a current grant before repairing the failure.".into(),
            operations: vec![WorkflowOperationDto {
                capability: PLANNER.into(),
                operation: "model.generate".into(),
                generation,
                allow_tools: false,
                allow_writes: true,
            }],
            carry: vec![trace.into()],
            checks: vec![],
        },
    )
    .await?;
    Ok(receipt)
}

async fn exhausted(
    owner: &ControlClient,
    approver: &ControlClient,
    provider: &Provider,
) -> TestResult {
    let receipt = failed(
        owner,
        "exhaust",
        Some(WorkflowLimitsDto {
            tasks: 1,
            concurrent_tasks: 1,
            model_batches: 3,
            rejected_responses: 2,
            corrective_failures: 3,
            active_execution_ms: 600_000,
            tool_calls_per_task: 1,
        }),
    )
    .await?;
    let id = &receipt.workflow_id;
    let trace = alias(&receipt, "trace")?;
    decide(owner, id, "permit", permission(trace)).await?;
    let spent = wait(owner, id, |v| {
        assessment(v).is_ok_and(|a| a.status == "waiting")
    })
    .await?;
    let policy = assessment(&spent)?;
    assert_eq!(spent.capacity.exhausted, ["admissions"]);
    assert_eq!(spent.admitted_tasks, 1);
    assert_eq!(policy.rounds, 0);
    assert!(
        policy
            .reason
            .contains("Review spending before another assessment"),
        "{policy:?}"
    );
    assert_eq!(provider.replies.repairs.load(Ordering::SeqCst), 0);
    let hold = change(
        owner,
        id,
        "await-spending",
        vec![TaskChangeDto::Wait {
            question: "Approve two reviews and one repair of the failed refresh?".into(),
        }],
    )
    .await?;
    let request = ChangeWorkflowRequest {
        request_id: "extend".into(),
        expected_generation: hold.generation,
        changes: vec![TaskChangeDto::Renew {
            renewal: WorkflowRenewalDto {
                grant: None,
                expected_account: spent.account.revision,
                tasks: 3,
                model_batches: 0,
                active_execution_ms: 0,
                currency: spent.spending_currency.clone(),
                reason: "Allow two reviews and one correction.".into(),
            },
        }],
    };
    assert!(
        matches!(owner.change_workflow(id,&request).await,Err(ClientError::Api(error)) if error.code==ErrorCode::Unauthorized)
    );
    let accepted = approver.change_workflow(id, &request).await?;
    assert_eq!(approver.change_workflow(id, &request).await?, accepted);
    let after = owner.workflow(id).await?;
    assert_eq!(
        after.pause.as_ref().map(|p| p.generation),
        Some(hold.generation)
    );
    assert_eq!(after.account.tasks, 4);
    assert_eq!(after.tasks, spent.tasks);
    assert_eq!(after.active_execution_ms, spent.active_execution_ms);
    assert_eq!(after.admitted_tasks, 1);
    let resume = ChangeWorkflowRequest {
        request_id: "resume-after-approval".into(),
        expected_generation: accepted.generation,
        changes: vec![TaskChangeDto::Resume {
            pause_generation: hold.generation,
        }],
    };
    assert!(
        matches!(approver.change_workflow(id,&resume).await,Err(ClientError::Api(error)) if error.code==ErrorCode::Unauthorized)
    );
    owner.change_workflow(id, &resume).await?;
    let done = wait(owner, id, |v| {
        assessment(v).is_ok_and(|a| a.status == "waiting")
    })
    .await?;
    let policy = assessment(&done)?;
    assert_eq!(policy.reason, provider::QUESTION, "{policy:?}");
    assert_eq!(done.admitted_tasks, 4);
    // Both accepted decisions spend a batch. Only the repair admits a task.
    let [ask, repair] = policy.decisions.as_slice() else {
        return Err(format!("expected repair then a question: {policy:?}").into());
    };
    assert_eq!(done.admitted_model_batches, 2);
    assert_eq!(ask.disposition, "ask");
    assert!(ask.tasks.is_empty());
    assert_eq!(repair.disposition, "repair");
    let [replacement] = repair.tasks.as_slice() else {
        return Err("expected one replacement".into());
    };
    assert_eq!(owner.task(id, trace).await?.state, TaskStateDto::Failed);
    assert!(done.tasks.iter().any(|t| &t.id == replacement
        && t.title == CORRECTION
        && t.state == TaskStateDto::Completed));
    assert_eq!(provider.replies.measurement.load(Ordering::SeqCst), 1);
    assert_eq!(provider.replies.repairs.load(Ordering::SeqCst), 1);
    Ok(())
}
