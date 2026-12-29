//! A successful process can publish an unacceptable verdict. Only the
//! reviewed command checks that publication and its exact sources.
use super::support::*;
use milkdrift_control_protocol::tasks::{
    DependencyPredicateDto, DirectionPreviewRequest, ProtectedCheckDto, TaskOutputDeclarationDto,
    WorkflowDecisionDto, WorkflowOperationDto, WorkflowReceipt, WorkflowReviewDto,
};
use serde_json::{Value, json};

const INSPECT: &str = "Review the open checks. Inspect each verifier’s inputs and result.";
const OWNER_ONLY: &str =
    "Review the open checks. Only the original owner can approve these checks.";
const READ_ONLY: &str = "Review the open checks. Your current grant does not allow approval.";
const COPY: &str = "golden-local-process";
const PAIR: &str = "paired-publications";
const TWO_OUTPUTS: &str = "two-verdicts";
const FAIL: &str = "failed-verifier";

fn setup(directory: &TempDir) -> TestResult<DaemonConfig> {
    let profile = captured_file_profile(directory)?;
    let source = fs::read(&profile)?;
    let mut profiles = vec![profile];
    for capability in [PAIR, FAIL, TWO_OUTPUTS] {
        let mut document: Value = serde_json::from_slice(&source)?;
        let body = document
            .get_mut("profile")
            .and_then(Value::as_object_mut)
            .ok_or("process profile")?;
        body.insert("capability".into(), json!(capability));
        body.insert("profile_id".into(), json!(capability));
        if capability == PAIR {
            // Both inputs are materialized. Keep the verdict identical even
            // when the second source aliases the first publication.
            body.insert(
                "inputs".into(),
                json!([
                    {"input":"file","relative_path":"source.txt"},
                    {"input":"second","relative_path":"other.txt"}
                ]),
            );
        } else if capability == TWO_OUTPUTS {
            body.insert("arguments".into(), json!(["text-output-pair", "4"]));
            body.insert("outputs".into(), json!([
                {"name":"final_text","relative_path":"stdout.txt","media_type":"text/plain","required":true},
                {"name":"report","relative_path":"stderr.txt","media_type":"text/plain","required":true}
            ]));
            body.get_mut("limits")
                .and_then(Value::as_object_mut)
                .ok_or("limits")?
                .insert("max_output_files".into(), json!(2));
        } else {
            body.insert("arguments".into(), json!(["exit", "42"]));
        }
        let path = directory.path().join(format!("{capability}.json"));
        fs::write(&path, serde_json::to_vec(&document)?)?;
        profiles.push(path);
    }
    let mut config = configuration_document_with_process_profiles(directory, 32, profiles)?;
    config.actors.first_mut().ok_or("owner")?.preset = AuthorityPresetConfig::WorkflowOwner;
    let delegate = config.actors.get_mut(1).ok_or("delegate")?;
    delegate.preset = AuthorityPresetConfig::EvidenceApprover;
    delegate.authority = ActorGrantConfig::dangerous_administrator();
    Ok(config)
}

fn copy(alias: &str, input: InputBinding) -> NewTaskDto {
    let mut definition = task_definition(COPY, "process.execute");
    definition.title = alias.into();
    if let InputBinding::TaskOutput { task, .. } = &input {
        definition.dependencies.push(task.clone());
        definition
            .dependency_predicates
            .insert(task.clone(), DependencyPredicateDto::Success);
    }
    definition.inputs = BTreeMap::from([("file".into(), input)]);
    definition.outputs.insert(
        "report".into(),
        TaskOutputDeclarationDto {
            required: true,
            media_type: Some("text/plain".into()),
            max_bytes: 1024,
        },
    );
    NewTaskDto {
        alias: alias.into(),
        definition,
    }
}

fn pair(alias: &str, second: &str) -> NewTaskDto {
    let mut task = copy(alias, publication("first"));
    let definition = &mut task.definition;
    definition.capability.id = PAIR.into();
    if second != "first" {
        definition.dependencies.push(second.into());
        definition
            .dependency_predicates
            .insert(second.into(), DependencyPredicateDto::Success);
    }
    definition
        .inputs
        .insert("second".into(), publication(second));
    task
}

fn text(value: &str) -> InputBinding {
    InputBinding::Inline {
        value: InputValue::Text { text: value.into() },
    }
}

fn publication(producer: &str) -> InputBinding {
    InputBinding::TaskOutput {
        task: producer.into(),
        output: "report".into(),
        optional: false,
    }
}

fn enroll(receipt: &WorkflowReceipt, checks: Vec<ProtectedCheckDto>) -> WorkflowDecisionDto {
    WorkflowDecisionDto::Enroll {
        objective: "Check the reported verdict.".into(),
        reason: "Require a positive report before closing.".into(),
        operations: [COPY, PAIR, FAIL, TWO_OUTPUTS]
            .map(|capability| WorkflowOperationDto {
                capability: capability.into(),
                operation: "process.execute".into(),
                generation: 2,
                allow_tools: false,
                allow_writes: false,
            })
            .into(),
        carry: receipt.aliases.values().cloned().collect(),
        checks,
    }
}

fn check(name: &str, verifier: &str, owner_approval: bool) -> ProtectedCheckDto {
    ProtectedCheckDto {
        name: name.into(),
        verifier: verifier.into(),
        output: "report".into(),
        positive: "pass".into(),
        owner_approval,
    }
}

fn attest(check: &str) -> WorkflowDecisionDto {
    WorkflowDecisionDto::Attest {
        check: check.into(),
        reason: "Reviewed the report and its sources.".into(),
    }
}

async fn decide(
    actor: &ControlClient,
    workflow: &str,
    key: &str,
    decision: WorkflowDecisionDto,
) -> TestResult {
    let request = DirectionPreviewRequest {
        expected_generation: actor.workflow(workflow).await?.generation,
        decision,
    };
    let preview = actor.preview_direction(workflow, &request).await?;
    let change = ChangeWorkflowRequest {
        request_id: key.into(),
        expected_generation: preview.generation,
        changes: vec![TaskChangeDto::Guide {
            decision: request.decision,
            preview: preview.proof,
        }],
    };
    let accepted = actor.change_workflow(workflow, &change).await?;
    assert_eq!(actor.workflow_receipt(key).await?, accepted);
    Ok(())
}

async fn review(actor: &ControlClient, workflow: &str) -> TestResult<WorkflowReviewDto> {
    actor
        .workflow(workflow)
        .await?
        .review
        .ok_or_else(|| "missing review".into())
}

async fn refuse(
    actor: &ControlClient,
    workflow: &str,
    decision: WorkflowDecisionDto,
    code: ErrorCode,
    reason: &str,
) -> TestResult {
    let expected_generation = actor.workflow(workflow).await?.generation;
    let rejected = actor
        .preview_direction(
            workflow,
            &DirectionPreviewRequest {
                expected_generation,
                decision,
            },
        )
        .await;
    assert!(
        matches!(&rejected, Err(ClientError::Api(error)) if error.code == code && error.message.contains(reason)),
        "{rejected:?}"
    );
    assert_eq!(
        actor.workflow(workflow).await?.generation,
        expected_generation
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn answer_only_model_explains_effects_and_refuses_ongoing_review() -> TestResult {
    let directory = TempDir::new()?;
    let endpoint = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    endpoint.set_nonblocking(true)?;
    let mut config = super::model::configuration_with_model(&directory, endpoint.local_addr()?, 1)?;
    config.actors.first_mut().ok_or("owner")?.preset = AuthorityPresetConfig::WorkflowAssessor;
    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let owner = &daemon.client;
    let model = owner
        .task_session()
        .await?
        .authoring
        .into_iter()
        .find(|item| item.capability.id == "writing-model")
        .ok_or("model")?;
    assert_eq!(model.side_effect, "unknown");
    assert!(model.requires_allow_writes);
    assert!(!model.supports_assessment && !model.supports_actions);
    let mut create = create_request("review", false);
    create.finish_when_settled = false;
    create.tasks.first_mut().ok_or("task")?.definition =
        task_definition(&model.capability.id, &model.capability.operation);
    let receipt = owner.create_workflow(&create).await?;
    let id = &receipt.workflow_id;
    let source = receipt.aliases.get("inspect").ok_or("source")?;
    wait_task(owner, id, source, TaskStateDto::Queued).await?;
    let enroll = |generation, allow_writes| WorkflowDecisionDto::Enroll {
        objective: "Check the supplied brief.".into(),
        reason: "Keep manual control of each step.".into(),
        operations: vec![WorkflowOperationDto {
            capability: model.capability.id.clone(),
            operation: model.capability.operation.clone(),
            generation,
            allow_tools: false,
            allow_writes,
        }],
        checks: vec![],
        carry: vec![source.clone()],
    };
    for (generation, reason, index) in [
        (model.generation, "unknown effects", Some("0")),
        (model.generation + 1, "generation has changed", None),
    ] {
        let response = owner
            .preview_direction(
                id,
                &DirectionPreviewRequest {
                    expected_generation: owner.workflow(id).await?.generation,
                    decision: enroll(generation, false),
                },
            )
            .await;
        assert!(
            matches!(&response, Err(ClientError::Api(error)) if
                error.code == ErrorCode::Conflict && error.message.contains(reason)
                    && error.details.get("requires_allow_writes_index").map(String::as_str) == index
            ),
            "{response:?}"
        );
    }
    decide(owner, id, "enroll", enroll(model.generation, true)).await?;
    let generation = owner.workflow(id).await?.generation;
    let response = owner
        .preview_direction(
            id,
            &DirectionPreviewRequest {
                expected_generation: generation,
                decision: WorkflowDecisionDto::Assess {
                    check: "objective".into(),
                    reviewer: model.capability.id,
                    sources: vec![source.clone()],
                    round_limit: 2,
                    stall_limit: 1,
                    reason: "Review when the brief arrives.".into(),
                },
            },
        )
        .await;
    assert!(
        matches!(&response, Err(ClientError::Api(error)) if
            error.code == ErrorCode::Conflict && error.message.contains("structured proposals")
                && error.details.get("reviewer_unsupported").map(String::as_str) == Some("true")
        ),
        "{response:?}"
    );
    assert_eq!(owner.workflow(id).await?.generation, generation);
    daemon.stop().await?;
    assert!(
        matches!(endpoint.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_can_withdraw_assessment_after_an_unused_executor_disappears() -> TestResult {
    let directory = TempDir::new()?;
    let endpoint = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    endpoint.set_nonblocking(true)?;
    let mut config = super::model::configuration_with_model(&directory, endpoint.local_addr()?, 1)?;
    config.actors.first_mut().ok_or("owner")?.preset = AuthorityPresetConfig::WorkflowAssessor;
    let profile = &config
        .adapters
        .model_profiles
        .first()
        .ok_or("model")?
        .profile;
    let mut model: Value = serde_json::from_slice(&fs::read(profile)?)?;
    *model.get_mut("features").ok_or("features")? = json!(["system_role", "structured_output"]);
    fs::write(profile, serde_json::to_vec(&model)?)?;
    config.adapters.process_profiles = vec![configured_process_profile(&directory)?];
    let daemon = start(config.clone().validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let owner = &daemon.client;
    let mut create = create_request("review", false);
    create.finish_when_settled = false;
    create.tasks.first_mut().ok_or("task")?.definition =
        task_definition("writing-model", "model.generate");
    let receipt = owner.create_workflow(&create).await?;
    let id = &receipt.workflow_id;
    let source = receipt.aliases.get("inspect").ok_or("source")?;
    wait_task(owner, id, source, TaskStateDto::Queued).await?;
    // Keep the source waiting for input and the review paused across restart.
    // Neither the process nor the model needs to run to withdraw permission.
    owner
        .change_workflow(
            id,
            &ChangeWorkflowRequest {
                request_id: "pause".into(),
                expected_generation: owner.workflow(id).await?.generation,
                changes: vec![TaskChangeDto::Wait {
                    question: "Keep the review running?".into(),
                }],
            },
        )
        .await?;
    let authoring = owner.task_session().await?.authoring;
    assert!(
        authoring
            .iter()
            .any(|item| item.capability.id == "writing-model"
                && item.supports_assessment
                && item.requires_allow_writes)
    );
    assert!(authoring.iter().any(|item| item.capability.id == COPY
        && !item.supports_assessment
        && !item.requires_allow_writes));
    let operations = authoring
        .into_iter()
        .map(|item| WorkflowOperationDto {
            capability: item.capability.id,
            operation: item.capability.operation,
            generation: item.generation,
            allow_tools: false,
            allow_writes: item.requires_allow_writes,
        })
        .collect::<Vec<_>>();
    assert!(operations.iter().any(|op| op.capability == COPY));
    let enroll = WorkflowDecisionDto::Enroll {
        objective: "Check the supplied brief.".into(),
        reason: "Allow an independent process check if needed.".into(),
        operations,
        checks: vec![],
        carry: vec![source.clone()],
    };
    decide(owner, id, "enroll", enroll).await?;
    let assess = WorkflowDecisionDto::Assess {
        check: "objective".into(),
        reviewer: "writing-model".into(),
        sources: vec![source.clone()],
        round_limit: 2,
        stall_limit: 1,
        reason: "Review the brief when it arrives.".into(),
    };
    decide(owner, id, "authorize", assess.clone()).await?;
    let before = owner.workflow(id).await?;
    assert!(before.pause.is_some());
    let view = review(owner, id).await?;
    assert!(view.can_assess && view.can_withdraw_assessment);
    daemon.stop().await?;

    config.adapters.process_profiles.clear();
    let daemon = start(config.clone().validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let owner = &daemon.client;
    let view = review(owner, id).await?;
    assert!(view.can_assess && view.can_withdraw_assessment);
    refuse(owner, id, assess.clone(), ErrorCode::Conflict, "executor").await?;
    daemon.stop().await?;

    // The owner retains permission to withdraw under a new actor grant.
    // Funding another review would require changing the workflow grant too.
    let binding = config.actors.first_mut().ok_or("owner")?;
    binding.grant_revision += 1;
    binding.revocation_generation += 1;
    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let owner = &daemon.client;
    let view = review(owner, id).await?;
    assert!(!view.can_assess && view.can_withdraw_assessment);
    refuse(
        owner,
        id,
        assess.clone(),
        ErrorCode::Conflict,
        "execution grant",
    )
    .await?;

    let active = view.assessments.ok_or("grant")?;
    assert_eq!(active.first().ok_or("review")?.status, "waiting");
    let withdraw = WorkflowDecisionDto::DisableAssessment {
        check: "objective".into(),
        reason: "Continue the investigation manually.".into(),
    };
    let observer = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    refuse(&observer, id, withdraw.clone(), ErrorCode::Unauthorized, "").await?;
    decide(owner, id, "withdraw", withdraw).await?;
    let after = owner.workflow(id).await?;
    assert_eq!(after.pause, before.pause);
    assert_eq!(after.admitted_tasks, 1);
    let grants = after.review.ok_or("review")?.assessments.ok_or("grant")?;
    let grant = grants.first().ok_or("withdrawn grant")?;
    assert_eq!(grant.status, "disabled");
    assert_eq!(grant.rounds, 0);
    daemon.stop().await?;
    assert!(
        matches!(endpoint.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
    Ok(())
}

// Keep two pages of old work without launching any additional processes.
// Enrollment will carry only the original publication and verifier.
async fn pause_and_extend(owner: &ControlClient, id: &str) -> TestResult<u64> {
    let mut generation = owner.workflow(id).await?.generation;
    for batch in 0..2 {
        let mut changes = Vec::new();
        if batch == 0 {
            changes.push(TaskChangeDto::Wait {
                question: "Which checks should remain active?".into(),
            });
        }
        for index in 0..25 {
            let task = copy(&format!("later-{batch}-{index}"), text("old work"));
            changes.push(TaskChangeDto::Add {
                alias: task.alias,
                definition: task.definition,
            });
        }
        let edit = ChangeWorkflowRequest {
            request_id: format!("extend-{batch}"),
            expected_generation: generation,
            changes,
        };
        generation = owner.change_workflow(id, &edit).await?.generation;
    }
    Ok(owner.workflow(id).await?.pause.ok_or("pause")?.generation)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_completed_negative_verdict_is_an_open_check() -> TestResult {
    let directory = TempDir::new()?;
    let config = setup(&directory)?;
    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let owner = &daemon.client;
    let mut request = create_request("negative", false);
    request.finish_when_settled = false;
    request.tasks = vec![
        copy("source", text("fail")),
        copy("verify", publication("source")),
    ];
    let receipt = owner.create_workflow(&request).await?;
    let id = &receipt.workflow_id;
    let verifier = receipt.aliases.get("verify").ok_or("verifier")?;
    let task = wait_task(owner, id, verifier, TaskStateDto::Completed).await?;
    assert_eq!(task.result.ok_or("verdict")?.text, "fail");
    let pause_generation = pause_and_extend(owner, id).await?;
    decide(
        owner,
        id,
        "enroll",
        enroll(&receipt, vec![check("verdict", verifier, true)]),
    )
    .await?;
    let resume = ChangeWorkflowRequest {
        request_id: "resume".into(),
        expected_generation: owner.workflow(id).await?.generation,
        changes: vec![TaskChangeDto::Resume { pause_generation }],
    };
    owner.change_workflow(id, &resume).await?;
    refuse(
        owner,
        id,
        attest("verdict"),
        ErrorCode::Conflict,
        "positive verdict",
    )
    .await?;
    let first = owner.workflow(id).await?;
    let cursor = first.next_task_cursor.as_deref().ok_or("second page")?;
    let second = owner.workflow_page(id, Some(cursor)).await?;
    assert_eq!((first.tasks.len(), second.tasks.len()), (50, 2));
    let mut seen = 0;
    for (page, more) in [(&first, &[][..]), (&second, &["--cursor", cursor][..])] {
        assert_eq!(page.review.as_ref().ok_or("review")?.next_decision, INSPECT);
        let expected = if page.tasks.iter().any(|task| task.id == *verifier) {
            seen += 1;
            "Verifier  Completed"
        } else {
            "Verifier outside this page"
        };
        let mut args = vec!["workflow", "show", id];
        args.extend_from_slice(more);
        let (ok, output) = cli(&daemon, &directory, "check", &args, false)?;
        assert!(
            ok && output.contains(INSPECT) && output.contains(expected),
            "{output}"
        );
        for operation in ["task", "result"] {
            assert!(
                output.contains(&format!("workflow {operation} {id} {verifier}")),
                "{output}"
            );
        }
    }
    assert_eq!(seen, 1);
    let generation = first.generation.to_string();
    fs::write(
        directory.path().join("decision.json"),
        serde_json::to_vec(&attest("verdict"))?,
    )?;
    let (ok, message) = cli(
        &daemon,
        &directory,
        "preview",
        &[
            "workflow",
            "preview-direction",
            id,
            "decision.json",
            "--generation",
            &generation,
            "--output",
            "review.json",
        ],
        false,
    )?;
    assert!(
        !ok && message.contains("exact required verdict")
            && message.contains("artifact get")
            && message.contains("combined"),
        "{message}"
    );
    assert!(!directory.path().join("review.json").try_exists()?);
    let result = cli_ok(
        &daemon,
        &directory,
        "inspect",
        &["workflow", "result", id, verifier],
    )?;
    assert_eq!(result.get("text"), Some(&json!("fail")));
    daemon.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn open_checks_survive_failed_and_duplicate_evidence_and_recheck_the_viewers_grant()
-> TestResult {
    let directory = TempDir::new()?;
    let mut config = setup(&directory)?;
    let daemon = start(config.clone().validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let owner = &daemon.client;
    let delegate = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let mut failed = copy("failed", publication("first"));
    failed.definition.capability.id = FAIL.into();
    let mut request = create_request("checks", false);
    request.finish_when_settled = false;
    request.tasks = vec![
        copy("first", text("pass")),
        copy("second", text("second report")),
        pair("valid", "second"),
        pair("duplicate", "first"),
        failed,
        copy("waiting", publication("failed")),
    ];
    let receipt = owner.create_workflow(&request).await?;
    let id = &receipt.workflow_id;
    let task = |key: &str| receipt.aliases.get(key).ok_or("missing alias");
    for key in ["valid", "duplicate"] {
        let verifier = wait_task(owner, id, task(key)?, TaskStateDto::Completed).await?;
        assert_eq!(verifier.result.ok_or("verdict")?.text, "pass");
    }
    wait_task(owner, id, task("failed")?, TaskStateDto::Failed).await?;
    wait_task(owner, id, task("waiting")?, TaskStateDto::Queued).await?;
    refuse(
        owner,
        id,
        enroll(&receipt, vec![check("absent", "missing", true)]),
        ErrorCode::InvalidInput,
        "unavailable",
    )
    .await?;
    let mut checks = vec![check("valid", task("valid")?, false)];
    for name in ["duplicate", "failed", "waiting"] {
        checks.push(check(name, task(name)?, true));
    }
    decide(owner, id, "enroll", enroll(&receipt, checks)).await?;
    assert_eq!(review(owner, id).await?.next_decision, INSPECT);
    let view = review(&delegate, id).await?;
    assert!(view.can_attest && !view.is_owner && !view.can_steer);
    assert_eq!(view.next_decision, INSPECT);
    refuse(
        owner,
        id,
        attest("duplicate"),
        ErrorCode::Conflict,
        "distinct",
    )
    .await?;
    for name in ["failed", "waiting"] {
        refuse(
            owner,
            id,
            attest(name),
            ErrorCode::Conflict,
            "successful verifier",
        )
        .await?;
    }
    decide(&delegate, id, "approve-pair", attest("valid")).await?;
    let view = review(&delegate, id).await?;
    assert_eq!(view.next_decision, OWNER_ONLY);
    let approvals = view.direction.ok_or("direction")?.approvals;
    assert_eq!(approvals.len(), 1);
    assert_eq!(
        approvals.get("valid").ok_or("approval")?.actor,
        "human:integration-observer"
    );
    refuse(
        &delegate,
        id,
        attest("valid"),
        ErrorCode::Conflict,
        "already been closed",
    )
    .await?;
    refuse(
        &delegate,
        id,
        attest("duplicate"),
        ErrorCode::Conflict,
        "original owner",
    )
    .await?;
    decide(
        owner,
        id,
        "redirect",
        WorkflowDecisionDto::Redirect {
            objective: "Recheck the original pair.".into(),
            reason: "Reconsider the decision under a new objective.".into(),
            dissent: None,
            carry: receipt.aliases.values().cloned().collect(),
        },
    )
    .await?;
    let reopened = review(&delegate, id).await?;
    assert_eq!(reopened.next_decision, INSPECT);
    let direction = reopened.direction.ok_or("new direction")?;
    assert!(direction.approvals.is_empty());
    assert_eq!(
        direction.changes.last().ok_or("redirect")?.superseded,
        approvals
    );
    let proposal = DirectionPreviewRequest {
        expected_generation: delegate.workflow(id).await?.generation,
        decision: attest("valid"),
    };
    let preview = delegate.preview_direction(id, &proposal).await?;
    daemon.stop().await?;

    let binding = config.actors.get_mut(1).ok_or("reviewer")?;
    binding.grant_revision += 1;
    binding.revocation_generation += 1;
    binding.preset = AuthorityPresetConfig::Observer;
    binding.authority.resources.artifacts = ArtifactAuthorityScope::none();
    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let inspector = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let read = review(&inspector, id).await?;
    assert!(!read.can_attest && !read.is_owner);
    assert_eq!(read.next_decision, READ_ONLY);
    assert!(inspector.task(id, task("valid")?).await?.result_restricted);
    refuse(&inspector, id, attest("valid"), ErrorCode::Unauthorized, "").await?;
    let stale = ChangeWorkflowRequest {
        request_id: "stale".into(),
        expected_generation: preview.generation,
        changes: vec![TaskChangeDto::Guide {
            decision: proposal.decision,
            preview: preview.proof,
        }],
    };
    assert!(matches!(inspector.change_workflow(id, &stale).await,
        Err(ClientError::Api(error)) if error.code == ErrorCode::Unauthorized));
    decide(&daemon.client, id, "fresh-approval", attest("valid")).await?;
    assert_eq!(review(&daemon.client, id).await?.next_decision, INSPECT);
    daemon.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_named_verdict_can_disagree_with_the_visible_answer() -> TestResult {
    let directory = TempDir::new()?;
    let daemon = start(
        setup(&directory)?.validate(directory.path())?,
        CONTROLLER_TOKEN,
    )
    .await?;
    let owner = &daemon.client;
    let mut request = create_request("two-reports", false);
    request.finish_when_settled = false;
    let mut verify = copy("verify", publication("source"));
    verify.definition.capability.id = TWO_OUTPUTS.into();
    let declaration = verify
        .definition
        .outputs
        .get("report")
        .ok_or("report")?
        .clone();
    verify
        .definition
        .outputs
        .insert("final_text".into(), declaration);
    request.tasks = vec![copy("source", text("reading")), verify];
    let receipt = owner.create_workflow(&request).await?;
    let id = &receipt.workflow_id;
    let verifier = receipt.aliases.get("verify").ok_or("verifier")?;
    wait_task(owner, id, verifier, TaskStateDto::Completed).await?;
    let mut wrong = check("answer", verifier, true);
    wrong.positive = "oooo".into();
    let mut right = check("publication", verifier, true);
    right.positive = "eeee".into();
    decide(owner, id, "enroll", enroll(&receipt, vec![wrong, right])).await?;

    let args = ["workflow", "result", id, verifier];
    let result = cli_ok(&daemon, &directory, "combined", &args)?;
    assert_eq!(result.get("text"), Some(&json!("oooo\neeee")));
    let artifact = result
        .pointer("/outputs/report/artifact_id")
        .and_then(Value::as_str)
        .ok_or("report artifact")?;
    let (ok, output) = cli(&daemon, &directory, "inspect", &args, false)?;
    assert!(ok && output.starts_with("oooo\n"), "{output}");
    assert!(
        output.contains(&format!(
            "Output report (4 bytes)  milkdrift artifact get {artifact} --output NEW_FILE"
        )),
        "{output}"
    );
    cli_ok(
        &daemon,
        &directory,
        "download",
        &["artifact", "get", artifact, "--output", "verdict.txt"],
    )?;
    assert_eq!(fs::read(directory.path().join("verdict.txt"))?, b"eeee");
    refuse(
        owner,
        id,
        attest("answer"),
        ErrorCode::Conflict,
        "positive verdict",
    )
    .await?;
    decide(owner, id, "approve-report", attest("publication")).await?;
    assert_eq!(
        review(owner, id)
            .await?
            .direction
            .ok_or("direction")?
            .approvals
            .len(),
        1
    );
    daemon.stop().await
}
