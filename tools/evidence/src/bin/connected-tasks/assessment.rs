//! Start two independent investigations on production daemons. After the owner
//! leaves, only the loopback provider can signal that a review actually entered.
mod manual;
mod provider;
pub(super) use provider::respond;

use super::comparison::{CALIBRATE, CHECK_CLOCK, client, completed, definition, observe};
use milkdrift_control_client::ControlClient;
use milkdrift_control_protocol::tasks::{
    AssessmentDto, ChangeWorkflowRequest, CreateWorkflowRequest, DirectionPreviewRequest,
    InputValue, ProtectedCheckDto, TaskChangeDto, TaskStateDto, WorkflowDecisionDto,
    WorkflowOperationDto, WorkflowReadDto, WorkflowReceipt,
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
const CLOCK: &str = "Check how the clock was calibrated";
const VERIFIER: &str = "Identify the clock report";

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
    key: &str,
    title: &str,
) -> EvidenceResult<(WorkflowReceipt, String)> {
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
        "request_id":format!("{key}-open"),"title":title,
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
        &format!("{key}-enroll"),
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
        &format!("{key}-authorize"),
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
    Ok((authorized, source))
}

async fn supply(
    api: &ControlClient,
    current: &WorkflowReceipt,
    key: &str,
    observations: &[Value; 2],
) -> EvidenceResult<WorkflowReceipt> {
    Ok(api
        .change_workflow(
            &current.workflow_id,
            &ChangeWorkflowRequest {
                expected_generation: current.generation,
                request_id: format!("{key}-supply"),
                changes: vec![TaskChangeDto::BindInput {
                    name: "observations".into(),
                    value: InputValue::Text {
                        text: serde_json::to_string(observations)?,
                    },
                }],
            },
        )
        .await?)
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

async fn run_case(root: &Path, browser: &Value, name: &str) -> EvidenceResult<[Value; 2]> {
    let directory = root.join(format!("assessment-{name}"));
    fs::create_dir(&directory)?;
    let pair = observe(browser, name, "assessment", 0).await?;
    let (workflow, source) = {
        let api = client(browser, name)?;
        let (authorized, source) = authorize(&api, "review", TITLE).await?;
        supply(&api, &authorized, "review", &pair).await?;
        (authorized.workflow_id, source)
    };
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
    run?;
    Ok(pair)
}

// Keep the unattended investigations intact. A separate pair shares a
// verifier and output so that only the required verdict distinguishes them.
async fn exchange_labels(api: &ControlClient) -> EvidenceResult<WorkflowReceipt> {
    let session = api.task_session().await?;
    let clock = definition(&session, CALIBRATE, "Reference clock", json!({}), &[])?;
    let verify = definition(
        &session,
        CHECK_CLOCK,
        VERIFIER,
        json!({"source":{"kind":"task_output","task":"clock","output":"report","optional":false}}),
        &["clock"],
    )?;
    let created = api
        .create_workflow(&serde_json::from_value(json!({
            "request_id":"clock-open","title":CLOCK,"description":"Review the clock report.",
            "tasks":[{"alias":"clock","definition":clock},{"alias":"verify","definition":verify}],
            "inputs":{},"finish_when_settled":false,"limits":null
        }))?)
        .await?;
    let view = completed(api, &created, 2).await?;
    let verifier = created
        .aliases
        .get("verify")
        .ok_or("missing clock verifier")?;
    let check = |name: &str, positive: &str| ProtectedCheckDto {
        name: name.into(),
        positive: positive.into(),
        verifier: verifier.clone(),
        output: "report".into(),
        owner_approval: true,
    };
    let operations = session
        .authoring
        .iter()
        .filter(|entry| {
            matches!(
                entry.capability.id.as_str(),
                CALIBRATE | CHECK_CLOCK | REVIEWER
            )
        })
        .map(|entry| WorkflowOperationDto {
            capability: entry.capability.id.clone(),
            operation: entry.capability.operation.clone(),
            generation: entry.generation,
            allow_tools: false,
            allow_writes: entry.capability.id == REVIEWER,
        })
        .collect();
    let enrolled = decide(
        api,
        &view.id,
        view.generation,
        "clock-enroll",
        WorkflowDecisionDto::Enroll {
            objective: CLOCK.into(),
            reason: "Distinguish local and paired calibration.".into(),
            operations,
            checks: vec![check("First", "local"), check("Second", "paired")],
            carry: created.aliases.values().cloned().collect(),
        },
    )
    .await?;
    decide(
        api,
        &view.id,
        enrolled.generation,
        "clock-assess",
        WorkflowDecisionDto::Assess {
            check: "First".into(),
            reviewer: REVIEWER.into(),
            sources: Vec::new(),
            round_limit: 2,
            stall_limit: 2,
            reason: "Review local calibration.".into(),
        },
    )
    .await?;
    let reviewed = settled(api, &view.id).await?;
    let grant = assessment(&reviewed)?;
    ensure(
        grant.check == "First"
            && grant.rounds == 1
            && grant
                .decisions
                .first()
                .is_some_and(|d| d.disposition == "ask")
            && reviewed.admitted_tasks == 3,
        "clock review did not spend one round on the local verdict",
    )?;
    decide(
        api,
        &view.id,
        reviewed.generation,
        "clock-exchange",
        WorkflowDecisionDto::Amend {
            checks: vec![check("Second", "local"), check("First", "paired")],
            reason: "Exchange only the names.".into(),
        },
    )
    .await
}

pub(super) async fn run(
    root: &Path,
    browser: &Value,
    model: &super::model::Model,
    daemon: &Path,
    owner: &mut super::Daemon,
) -> EvidenceResult {
    let observations = run_case(root, browser, "a").await?;
    // R, its assessment, a single trace and the follow-up question.
    ensure(
        model.call_count() == 4,
        "unattended case did not make exactly four calls",
    )?;
    run_case(root, browser, "b").await?;
    ensure(
        model.call_count() == 9,
        "redirect should add just one fresh assessment to the same sequence",
    )?;
    let receipt = exchange_labels(&client(browser, "a")?).await?;
    ensure(
        model.call_count() == 10,
        "unexpected clock assessment count",
    )?;
    let directory = root.join("assessment-a");
    let first = manual::measure(&directory, browser, &observations, false).await?;
    let second = manual::measure(&directory, browser, &observations, true).await?;
    ensure(
        model.call_count() == 14,
        "expected two challenges and two manual measurements",
    )?;
    owner.child.shutdown()?;
    owner.relaunch(daemon)?;
    super::ready(owner).await?;
    let fresh = client(browser, "a")?;
    let view = fresh.workflow(&receipt.workflow_id).await?;
    let grant = assessment(&view)?;
    ensure(
        receipt == fresh.workflow_receipt(&receipt.request_id).await?
            && grant.check == "First"
            && grant.rounds == 1
            && grant.status == "disabled"
            && view.admitted_tasks == 3
            && model.call_count() == 14,
        "the old clock review survived its changed requirement or lost its spending",
    )?;
    write_private(
        &root.join("clock-exchange.json"),
        &serde_json::to_vec(&receipt)?,
    )?;
    for (index, case) in [first, second].iter().enumerate() {
        manual::challenge(&directory, &fresh, case).await?;
        ensure(
            model.call_count() == 15 + index,
            "repeated a manual measurement after redirect",
        )?;
    }
    Ok(())
}
