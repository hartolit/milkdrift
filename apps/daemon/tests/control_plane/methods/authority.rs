//! Method activation must fit both grants and the workflow's current decisions.
use super::*;
use milkdrift_control_protocol::tasks::{
    DirectionPreviewRequest, PathAccess, WorkflowDecisionDto, WorkflowOperationDto,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn method_user_cannot_borrow_the_workflow_owners_executor_grant() -> TestResult {
    let mut fixture = Fixture::new().await?;
    fixture
        .config
        .actors
        .get_mut(1)
        .ok_or("missing consumer")?
        .authority
        .resources
        .capability = CapabilityAuthorityScope::deny_all();
    let daemon = fixture.start().await?;
    let owner = &daemon.client;
    let case = Comparison::create(owner, owner).await?;
    let selection = &case.selection;
    let workflow = &selection.workflow_id;
    let user = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    assert!(user.task_session().await?.can_use_methods);
    assert!(user.workflow(workflow).await?.can_edit);
    assert_eq!(
        user.method(&case.comparison.id).await?.template,
        case.comparison.template
    );

    let privileged = owner.preview_method(selection).await?;
    refused(
        user.preview_method(selection).await,
        ErrorCode::Unauthorized,
    );
    refused(
        user.method_command(&queue("borrow", None, selection, privileged))
            .await,
        ErrorCode::Unauthorized,
    );
    assert!(
        user.method_uses(Some(workflow), None)
            .await?
            .items
            .is_empty()
    );
    assert_eq!(user.workflow(workflow).await?.admitted_tasks, 1);
    fixture.stop(daemon).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pause_and_insufficient_task_capacity_leave_the_entire_use_unspent() -> TestResult {
    let fixture = Fixture::new().await?;
    let daemon = fixture.start().await?;
    let user = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let case = Comparison::create(&daemon.client, &user).await?;
    let workflow = &case.selection.workflow_id;
    let queued = case.queue(&user, "four-tasks").await?;
    let request = activate(&queued);
    change(
        &user,
        workflow,
        "hold",
        TaskChangeDto::Wait {
            question: "Check the clock allowance.".into(),
        },
    )
    .await?;
    let paused = user.workflow(workflow).await?;
    let pause = paused.pause.ok_or("pause missing")?;
    let pending = user.method_uses(Some(workflow), None).await?;
    assert!(
        pending
            .items
            .first()
            .and_then(|row| row.blocked.as_deref())
            .is_some_and(|reason| reason.contains("Resume"))
    );
    refused(user.method_command(&request).await, ErrorCode::InvalidInput);
    assert_eq!(user.workflow(workflow).await?.generation, paused.generation);
    change(
        &user,
        workflow,
        "resume",
        TaskChangeDto::Resume {
            pause_generation: pause.generation,
        },
    )
    .await?;

    // Three free positions cannot fit the four-task comparison.
    let mut reduced = paused.limits.clone();
    reduced.tasks = 4;
    change(
        &user,
        workflow,
        "reduce",
        TaskChangeDto::SetLimits { limits: reduced },
    )
    .await?;
    let before = user.workflow(workflow).await?;
    let refused_use = user.method_command(&request).await;
    assert!(
        matches!(&refused_use, Err(ClientError::Api(error)) if error.code == ErrorCode::InvalidInput && error.message.contains("capacity")),
        "expected the cumulative task limit, observed {refused_use:?}"
    );
    let after = user.workflow(workflow).await?;
    assert_eq!(after.generation, before.generation);
    assert_eq!(after.admitted_tasks, 1);
    assert_eq!(after.tasks, before.tasks);
    assert_eq!(after.account, before.account);
    refused(user.method_receipt(&queued.id).await, ErrorCode::NotFound);
    change(
        &user,
        workflow,
        "restore",
        TaskChangeDto::SetLimits {
            limits: paused.limits,
        },
    )
    .await?;
    let expanded = user.method_command(&request).await?;
    assert_eq!(expanded.aliases.len(), 4);
    assert_eq!(user.method_command(&request).await?, expanded);
    assert_eq!(user.workflow(workflow).await?.admitted_tasks, 5);
    fixture.stop(daemon).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changed_direction_requires_a_fresh_review_even_when_the_same_executor_is_allowed()
-> TestResult {
    let fixture = Fixture::new().await?;
    let daemon = fixture.start().await?;
    let owner = &daemon.client;
    let user = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let case = Comparison::create(owner, owner).await?;
    let selection = &case.selection;
    let workflow = &selection.workflow_id;
    let queued = case.queue(&user, "before-direction").await?;
    let model = model_definition(owner, "writing-model").await?;
    let enrollment = DirectionPreviewRequest {
        expected_generation: owner.workflow(workflow).await?.generation,
        decision: WorkflowDecisionDto::Enroll {
            objective: "Investigate browser refresh.".into(),
            reason: "Separate delivery from redraw delay.".into(),
            operations: vec![WorkflowOperationDto {
                capability: model.capability.id,
                operation: model.capability.operation,
                generation: model.authoring_generation.ok_or("model generation")?,
                allow_tools: false,
                // The controlled endpoint is still an external call with unknown effects.
                allow_writes: true,
            }],
            checks: vec![],
            carry: vec![],
        },
    };
    let preview = owner.preview_direction(workflow, &enrollment).await?;
    change(
        owner,
        workflow,
        "enroll",
        TaskChangeDto::Guide {
            decision: enrollment.decision,
            preview: preview.proof,
        },
    )
    .await?;
    refused(
        user.method_command(&activate(&queued)).await,
        ErrorCode::InvalidInput,
    );
    assert_eq!(user.workflow(workflow).await?.admitted_tasks, 1);
    let pending = user.method_uses(Some(workflow), None).await?;
    let stale = pending.items.first().ok_or("selection lost")?;
    assert!(
        stale
            .blocked
            .as_deref()
            .is_some_and(|reason| reason.contains("direction"))
    );
    let refreshed = user.preview_method(selection).await?;
    assert_eq!(refreshed.interface, stale.interface);
    assert_ne!(refreshed.envelope, stale.envelope);
    let repaired = user
        .method_command(&queue(
            "review-direction",
            Some(&queued),
            selection,
            refreshed,
        ))
        .await?;
    let accepted = user.method_command(&activate(&repaired)).await?;
    assert_eq!(accepted.aliases.len(), 4);
    assert_eq!(user.workflow(workflow).await?.admitted_tasks, 5);
    fixture.stop(daemon).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_nested_write_claim_cannot_expand_a_consumers_reviewed_effects() -> TestResult {
    let fixture = Fixture::new().await?;
    let folder = TempDir::new()?;
    let daemon = fixture.start().await?;
    let owner = &daemon.client;
    let user = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let case = Comparison::create(owner, &user).await?;
    let selection = &case.selection;
    let preview = user.preview_method(selection).await?;
    let queued = case.queue(&user, "read-only-use").await?;
    let mut nested = case.calibration.template.clone();
    nested
        .tasks
        .first_mut()
        .ok_or("missing clock")?
        .definition
        .paths
        .push(PathAccess {
            path: folder
                .path()
                .canonicalize()?
                .to_str()
                .ok_or("fixture path")?
                .into(),
            write: true,
        });
    let updated = publish(
        owner,
        &save("add-hidden-writer", Some(&case.calibration), nested),
    )
    .await?;
    let replacement = user.preview_method(selection).await?;
    assert_eq!(preview.interface, replacement.interface);
    assert_ne!(preview.envelope, replacement.envelope);
    refused(
        user.method_command(&queue("stale-preview", None, selection, preview))
            .await,
        ErrorCode::Conflict,
    );
    refused(
        user.method_command(&activate(&queued)).await,
        ErrorCode::InvalidInput,
    );
    let uses = user.method_uses(Some(&selection.workflow_id), None).await?;
    assert_eq!(uses.items.len(), 1);
    assert!(
        uses.items
            .first()
            .and_then(|row| row.blocked.as_deref())
            .is_some_and(|reason| reason.contains("effects"))
    );
    assert_eq!(
        user.workflow(&selection.workflow_id).await?.admitted_tasks,
        1
    );
    refused(user.method_receipt(&queued.id).await, ErrorCode::NotFound);
    publish(
        owner,
        &save("restore", Some(&updated), case.calibration.template),
    )
    .await?;
    let accepted = user.method_command(&activate(&queued)).await?;
    assert!(
        user.task(&selection.workflow_id, alias(&accepted, "clock:read")?)
            .await?
            .definition
            .paths
            .is_empty()
    );
    fixture.stop(daemon).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restart_revokes_the_queued_consumers_use_even_when_the_workflow_owner_can_still_run()
-> TestResult {
    let mut fixture = Fixture::new().await?;
    let daemon = fixture.start().await?;
    let user = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let mut case = Comparison::create(&daemon.client, &daemon.client).await?;
    case.selection.automatic = true;
    case.selection
        .bindings
        .insert("report".into(), supplied("incident-text"));
    case.selection
        .bindings
        .insert("fixture".into(), text("fixture-17"));
    let denied = case.queue(&user, "consumer").await?;
    let allowed = case.queue(&daemon.client, "still-authorized").await?;
    drop(user);
    daemon.stop().await?;

    let actor = fixture.config.actors.get_mut(1).ok_or("missing consumer")?;
    actor.grant_revision += 1;
    actor.preset = AuthorityPresetConfig::ProjectUser;
    let daemon = fixture.start().await?;
    let revoked = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    refused(revoked.methods().await, ErrorCode::Unauthorized);
    refused(
        revoked.method_command(&activate(&denied)).await,
        ErrorCode::Unauthorized,
    );
    refused(
        revoked
            .method_command(&capacity::withdraw("revoked", &denied))
            .await,
        ErrorCode::Unauthorized,
    );
    let workflow = &case.selection.workflow_id;
    change(
        &daemon.client,
        workflow,
        "report",
        bind("incident-text", "Delayed refresh"),
    )
    .await?;
    fixture.unattended_review().await?;
    let permitted = daemon.client.method_receipt(&allowed.id).await?;
    wait_task(
        &daemon.client,
        workflow,
        alias(&permitted, "review")?,
        TaskStateDto::Completed,
    )
    .await?;
    let remaining = daemon
        .client
        .method_uses(None, Some(&case.comparison.id))
        .await?;
    assert_eq!(remaining.items.len(), 1);
    assert_eq!(
        remaining.items.first().ok_or("missing revoked use")?.id,
        denied.id
    );
    assert_eq!(daemon.client.workflow(workflow).await?.admitted_tasks, 5);
    fixture.stop(daemon).await
}
