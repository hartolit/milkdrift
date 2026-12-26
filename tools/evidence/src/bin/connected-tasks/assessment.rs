//! Start two independent investigations on production daemons. After the owner
//! leaves, only the loopback provider can signal that a review actually entered.
mod provider;
pub(super) use provider::respond;

use super::comparison::{client, observe};
use milkdrift_control_client::ControlClient;
use milkdrift_control_protocol::tasks::{
    AssessmentDto, ChangeWorkflowRequest, CreateWorkflowRequest, DirectionPreviewRequest,
    InputValue, TaskChangeDto, TaskStateDto, WorkflowDecisionDto, WorkflowOperationDto,
    WorkflowReadDto, WorkflowReceipt,
};
use milkdrift_evidence::{
    EvidenceResult,
    application::{ensure, write_private},
};
use serde_json::{Value, json};
use std::{fs, path::Path, time::Duration};

pub(super) const REVIEWER: &str = "controlled-planner";
const TITLE: &str = "What delayed the second client?";
const REVIEW: &str = "R · Challenge the daemon explanation";
const DIRECT: &str = "Separate session setup from a direct read";
const CLIENT: &str = "C · Trace invalidation and client refresh";
const INITIAL: &str = "Test whether slow daemon reads explain the delay.";
const REDIRECT: &str = "Measure browser refresh separately from notification delivery.";
const QUESTION: &str = "Browser paint timing is missing. Capture the first visible frame for the same edit in a browser before assigning a cause.";

pub(super) async fn decide(
    api: &ControlClient,
    workflow: &str,
    expected_generation: u64,
    request: &str,
    decision: WorkflowDecisionDto,
) -> EvidenceResult<WorkflowReceipt> {
    let preview = api
        .preview_direction(
            workflow,
            &DirectionPreviewRequest {
                expected_generation,
                decision: decision.clone(),
            },
        )
        .await?;
    let receipt = api
        .change_workflow(
            workflow,
            &ChangeWorkflowRequest {
                expected_generation,
                request_id: request.into(),
                changes: vec![TaskChangeDto::Guide {
                    decision,
                    preview: preview.proof,
                }],
            },
        )
        .await?;
    ensure(
        receipt == api.workflow_receipt(request).await? && receipt.workflow_id == workflow,
        "could not confirm the owner's decision",
    )?;
    Ok(receipt)
}

async fn authorize(
    api: &ControlClient,
    observations: &[Value; 2],
) -> EvidenceResult<(String, String)> {
    let session = api.task_session().await?;
    let selected = session
        .authoring
        .iter()
        .find(|entry| {
            entry.capability.id == REVIEWER
                && entry.capability.operation == "model.generate"
                && entry.supports_actions
        })
        .ok_or("controlled reviewer unavailable")?;
    // Keep R queued until assessment is authorized. Its result is the wake
    // under test, and no client should need to submit the follow-up.
    let create: CreateWorkflowRequest = serde_json::from_value(json!({
        "request_id":"review-open","title":TITLE,
        "description":"A redacted report of 40.7 seconds includes setup. Two terminal clients observed one edit.",
        "tasks":[{"alias":"review","definition":{
            "title":REVIEW,"description":"Separate the reported total from the observed intervals.",
            "instructions":provider::CHALLENGE,"authoring_generation":selected.generation,
            "capability":selected.capability,
            "inputs":{"observations":{"kind":"supplied","name":"observations","optional":false}},
            "outputs":{"final_text":{"required":true,"media_type":"text/plain","max_bytes":16384}},
            "dependencies":[],"required":true,"corrective_of":null,"paths":[]
        }}],"inputs":{},"finish_when_settled":false,"limits":null
    }))?;
    let opened = api.create_workflow(&create).await?;
    let workflow = opened.workflow_id;
    let source = opened
        .aliases
        .get("review")
        .ok_or("missing review identity")?
        .clone();
    // Recording a missing input advances the generation after creation.
    // Preview the state the owner can actually review once that wait is visible.
    let waiting = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let current = api.workflow(&workflow).await?;
            if current.tasks.iter().any(|task| {
                task.id == source
                    && task.state == TaskStateDto::Queued
                    && !task.entered
                    && task.reason.as_deref() == Some("missing supplied input observations")
            }) {
                return EvidenceResult::Ok(current.generation);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .map_err(|_| "the pending challenge did not show its missing input")??;
    let enrolled = decide(
        api,
        &workflow,
        waiting,
        "review-enroll",
        WorkflowDecisionDto::Enroll {
            objective: INITIAL.into(),
            reason:
                "Keep the review and restrict new work to this controlled endpoint without tools."
                    .into(),
            operations: vec![WorkflowOperationDto {
                capability: REVIEWER.into(),
                operation: "model.generate".into(),
                generation: selected.generation,
                allow_tools: false,
                // External model calls have unknown effects. This grant names
                // only the loopback model, with no tool or file selection.
                allow_writes: true,
            }],
            carry: vec![source.clone()],
            checks: vec![],
        },
    )
    .await?;
    let authorized = decide(
        api,
        &workflow,
        enrolled.generation,
        "review-authorize",
        WorkflowDecisionDto::Assess {
            check: "objective".into(),
            reviewer: REVIEWER.into(),
            sources: vec![source.clone()],
            round_limit: 5,
            stall_limit: 4,
            reason: "Test a competing explanation while I am away.".into(),
        },
    )
    .await?;
    let pending = api.workflow(&workflow).await?;
    ensure(
        assessment(&pending)?.rounds == 0 && pending.admitted_tasks == 1,
        "a reviewer started before the selected evidence arrived",
    )?;
    api.change_workflow(
        &workflow,
        &ChangeWorkflowRequest {
            expected_generation: authorized.generation,
            request_id: "review-supply".into(),
            changes: vec![TaskChangeDto::BindInput {
                name: "observations".into(),
                value: InputValue::Text {
                    text: serde_json::to_string(observations)?,
                },
            }],
        },
    )
    .await?;
    Ok((workflow, source))
}

fn assessment(view: &WorkflowReadDto) -> EvidenceResult<&AssessmentDto> {
    let Some([item]) = view.review.as_ref().and_then(|r| r.assessments.as_deref()) else {
        return Err("expected one assessment".into());
    };
    Ok(item)
}

async fn redirect(
    api: &ControlClient,
    workflow: &str,
    challenge: &str,
) -> EvidenceResult<(String, u64)> {
    let before = api.workflow(workflow).await?;
    let old = assessment(&before)?
        .source
        .as_ref()
        .ok_or("no outstanding pre-redirect assessment")?;
    ensure(
        before
            .tasks
            .iter()
            .any(|t| t.id == *old && t.entered && t.state == TaskStateDto::Running),
        "redirect did not race an entered assessment",
    )?;
    let decision = WorkflowDecisionDto::Redirect {
        objective: REDIRECT.into(),
        reason:
            "The slow test included setup. A direct read cannot tell us when the browser refreshed."
                .into(),
        dissent: Some(challenge.into()),
        carry: vec![],
    };
    let changed = decide(
        api,
        workflow,
        before.generation,
        "review-redirect",
        decision,
    )
    .await?;
    Ok((old.clone(), changed.generation))
}

async fn await_provider(directory: &Path, event: &str) -> EvidenceResult {
    let signal = directory.join(event);
    tokio::time::timeout(Duration::from_secs(30), async {
        while !signal.try_exists()? {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        std::io::Result::Ok(())
    })
    .await
    .map_err(|_| format!("provider did not observe {event} while disconnected"))??;
    Ok(())
}

async fn settled(api: &ControlClient, workflow: &str) -> EvidenceResult<WorkflowReadDto> {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let view = api.workflow(workflow).await?;
            if assessment(&view)?.status == "waiting" {
                return EvidenceResult::Ok(view);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await?
}

async fn verify(
    api: &ControlClient,
    view: &WorkflowReadDto,
    source: &str,
    race: Option<(String, u64)>,
) -> EvidenceResult {
    let item = assessment(view)?;
    let redirected = race.is_some();
    let rounds = if redirected { 3_u16 } else { 2 };
    let expected = if redirected { CLIENT } else { DIRECT };
    let direction = view
        .review
        .as_ref()
        .and_then(|r| r.direction.as_ref())
        .ok_or("direction missing")?;
    ensure(
        item.rounds == rounds
            && item.decisions.len() == usize::from(rounds)
            && item.source.is_none()
            && item.reason == QUESTION
            && item.version == direction.version
            && item.gap == direction.objective
            && item.sources == [source]
            && item.status == "waiting"
            && view.admitted_tasks == u64::from(rounds) + 2
            && view.tasks.len() == usize::from(rounds) + 2
            && view
                .tasks
                .iter()
                .all(|t| t.entered && t.state == TaskStateDto::Completed && t.has_result)
            && view
                .tasks
                .iter()
                .any(|t| t.id == source && t.title == REVIEW)
            && view.admitted_model_batches == 2,
        "unexpected assessment spending, task or wait state",
    )?;
    let mut decisions = item.decisions.iter();
    let ask = decisions.next().ok_or("missing owner question")?;
    let act = decisions.next().ok_or("missing trace decision")?;
    ensure(
        ask.disposition == "ask"
            && ask.tasks.is_empty()
            && ask.reason == QUESTION
            && act.disposition == "investigate"
            && act.generation < ask.generation,
        "expected one investigation followed by a question",
    )?;
    if let Some((old, generation)) = race {
        let conflict = decisions.next().ok_or("missing conflict")?;
        ensure(
            direction.version == generation
                && direction.objective == REDIRECT
                && direction.dissent.as_deref() == Some(source)
                && conflict.source == old
                && act.source != old
                && conflict.generation > generation
                && conflict.generation < act.generation
                && conflict.disposition == "conflict"
                && conflict.tasks.is_empty()
                && view.tasks.iter().all(|t| t.title != DIRECT),
            "late proposal was not fenced before reassessment",
        )?;
    } else {
        ensure(
            direction.objective == INITIAL && direction.dissent.is_none(),
            "an unexpected redirect changed the unattended case",
        )?;
    }
    let [id] = act.tasks.as_slice() else {
        return Err("expected a single admitted trace".into());
    };
    let admission = view
        .admissions
        .iter()
        .find(|a| a.task_id == act.source)
        .ok_or("missing trace proposal")?;
    let key = admission
        .receipt_key
        .as_deref()
        .ok_or("missing trace receipt key")?;
    let receipt = api.workflow_receipt(key).await?;
    ensure(
        view.tasks
            .iter()
            .any(|t| t.id == *id && t.title == expected)
            && admission.status == "accepted"
            && admission.aliases.get("trace") == Some(id)
            && receipt.request_id == key
            && receipt.generation == act.generation
            && receipt.workflow_id == view.id
            && receipt.aliases == admission.aliases,
        "trace does not match the proposal's accepted receipt",
    )?;
    let result = api.task_result(&view.id, id).await?;
    ensure(
        result.text.contains(if redirected {
            "Invalidation to refresh"
        } else {
            "Session setup"
        }) && result.text.contains("µs"),
        "missing discriminating trace output",
    )?;
    Ok(())
}

async fn run_case(root: &Path, browser: &Value, name: &str) -> EvidenceResult {
    let directory = root.join(format!("assessment-{name}"));
    fs::create_dir(&directory)?;
    let pair = observe(browser, name, "assessment", 0).await?;
    let (workflow, source) = authorize(&client(browser, name)?, &pair).await?;
    // The short-lived Control client above has dropped. These markers
    // release only external HTTP responses, never a daemon task or command.
    write_private(&directory.join("away"), b"")?;
    let run = async {
        let race = if name == "b" {
            await_provider(&directory, "direct.json").await?;
            let redirect = redirect(&client(browser, name)?, &workflow, &source).await?;
            write_private(&directory.join("redirected"), b"")?;
            Some(redirect)
        } else {
            None
        };
        await_provider(&directory, "ask.json").await?;
        let returned = client(browser, name)?;
        let view = settled(&returned, &workflow).await?;
        verify(&returned, &view, &source, race).await?;
        write_private(
            &directory.join("workflow.json"),
            &serde_json::to_vec_pretty(&view)?,
        )?;
        EvidenceResult::Ok(())
    }
    .await;
    if run.is_err() {
        let view = client(browser, name)?.workflow(&workflow).await?;
        write_private(
            &directory.join("incomplete.json"),
            &serde_json::to_vec_pretty(&view)?,
        )?;
    }
    run
}

pub(super) async fn run(
    root: &Path,
    browser: &Value,
    model: &super::model::Model,
) -> EvidenceResult {
    run_case(root, browser, "a").await?;
    // R, its assessment, a single trace and the follow-up question.
    ensure(
        model.call_count() == 4,
        "unattended case did not make exactly four calls",
    )?;
    run_case(root, browser, "b").await?;
    ensure(
        model.call_count() == 9,
        "redirect should add just one fresh assessment to the same sequence",
    )
}
