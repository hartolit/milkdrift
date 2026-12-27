//! A second session resumes the retained start. Only explicit adoption may
//! change where the waiting consumer gets its measurement.
use super::{
    Accepted, BROWSER, CLIENT, ChangeWorkflowRequest, ClientError, ControlClient, ErrorCode,
    InputValue, Ordering, Paused, REVIEW_TOKEN, Responses, TaskChangeDto, TaskReadDto,
    TaskStateDto, TempDir, TestResult, Url, WorkflowReceipt, alias, assessment, change,
    control_client, provider, wait, wait_after,
};
use milkdrift_control_protocol::tasks::{InputBinding, TaskBindingRedirectDto, WorkflowReadDto};
use milkdrift_persistence::WorkflowStore;
use serde_json::Value;
use std::collections::BTreeSet;

async fn verify_readers(owner: &ControlClient, view: &WorkflowReadDto) -> TestResult {
    let decision = assessment(view)?
        .decisions
        .iter()
        .find(|d| d.disposition == "investigate" && d.tasks.len() == 2)
        .ok_or("both outcome readers must be admitted together")?;
    let key = view
        .admissions
        .iter()
        .find(|entry| entry.task_id == decision.source)
        .and_then(|entry| entry.receipt_key.as_deref())
        .ok_or("missing reader admission receipt")?;
    let receipt = owner.workflow_receipt(key).await?;
    assert_eq!(receipt.workflow_id, view.id);
    assert_eq!(receipt.generation, decision.generation);
    assert_eq!(receipt.aliases.len(), 2);
    let mut digests = BTreeSet::new();
    for (name, title) in provider::READERS {
        let reader = owner.task(&view.id, alias(&receipt, name)?).await?;
        assert!(decision.tasks.contains(&reader.id));
        assert_eq!(reader.state, TaskStateDto::Completed);
        assert_eq!(reader.definition.title, provider::READER);
        let producer = view
            .tasks
            .iter()
            .find(|t| t.title == title)
            .ok_or("missing report task")?;
        assert_eq!(producer.state, TaskStateDto::Completed);
        assert_eq!(
            reader.definition.inputs.get("report"),
            Some(&InputBinding::SettledOutcome {
                task: producer.id.clone(),
            })
        );
        let start = reader.frozen.ok_or("reader never started")?;
        assert!(start.entered);
        assert_eq!(start.inputs.len(), 1);
        let frozen = start.inputs.get("report").ok_or("missing reader input")?;
        assert_eq!(frozen.kind, "json");
        assert!(!frozen.text_truncated);
        let outcome: Value =
            serde_json::from_str(frozen.text.as_deref().ok_or("missing outcome")?)?;
        assert_eq!(
            outcome.get("task").and_then(Value::as_str),
            Some(producer.id.as_str())
        );
        assert_eq!(
            outcome.get("state").and_then(Value::as_str),
            Some("completed")
        );

        let publication = owner
            .task(&view.id, &producer.id)
            .await?
            .result
            .ok_or("missing report publication")?;
        let report = publication
            .outputs
            .get("report")
            .ok_or("missing report output")?;
        let artifact = report.artifact_id.as_deref().ok_or("report hidden")?;
        let bytes = owner
            .artifact_range(
                artifact,
                0,
                report.bytes.checked_sub(1).ok_or("empty report")?,
            )
            .await?
            .bytes;
        let digest = blake3::hash(&bytes).to_hex().to_string();
        assert_eq!(
            outcome
                .pointer("/result/outputs/report/identity")
                .and_then(Value::as_str),
            Some(artifact)
        );
        assert_eq!(
            outcome
                .pointer("/result/outputs/report/digest")
                .and_then(Value::as_str),
            Some(digest.as_str())
        );
        let answer = reader.result.ok_or("missing reader result")?;
        assert_eq!(answer.text.lines().next(), Some(digest.as_str()));
        assert!(
            digests.insert(digest),
            "the two readers received the same report"
        );
    }
    Ok(())
}

pub(super) async fn repair(
    owner: &ControlClient,
    id: &str,
    paused: Paused,
    replies: &Responses,
) -> TestResult {
    let before = owner.workflow(id).await?;
    assert_eq!(
        before.pause.as_ref().map(|p| p.generation),
        Some(paused.generation)
    );
    assert_eq!(
        owner.task(id, &paused.trace.id).await?.frozen,
        paused.trace.frozen
    );
    assert_eq!(replies.measurement.load(Ordering::SeqCst), 0);
    let stale = owner
        .change_workflow(
            id,
            &ChangeWorkflowRequest {
                request_id: "resume".into(),
                expected_generation: before.generation,
                changes: vec![TaskChangeDto::Resume {
                    pause_generation: before.generation,
                }],
            },
        )
        .await;
    assert!(
        matches!(stale,Err(ClientError::Api(ref error)) if error.message.contains("pause")),
        "{stale:?}"
    );
    let resume = ChangeWorkflowRequest {
        request_id: "resume".into(),
        expected_generation: before.generation,
        changes: vec![TaskChangeDto::Resume {
            pause_generation: paused.generation,
        }],
    };
    replies
        .resume
        .set(tokio::time::Instant::now())
        .map_err(|_| "second resume")?;
    let resumed = owner.change_workflow(id, &resume).await?;
    assert_eq!(owner.change_workflow(id, &resume).await?, resumed);
    let view = wait_after(
        owner,
        id,
        replies.question_ready.notified(),
        super::WAIT,
        |v| {
            let mut readers = v.tasks.iter().filter(|t| t.title == provider::READER);
            assessment(v).is_ok_and(|p| p.status == "waiting")
                && readers.clone().count() == provider::READERS.len()
                && readers.all(|t| t.state == TaskStateDto::Completed)
                && v.tasks.iter().any(|t| {
                    t.title == super::pair::RECHECK
                        && t.state == TaskStateDto::Completed
                        && t.has_result
                })
        },
    )
    .await?;
    assert_eq!(view.capacity.waits.uncertain, 1);
    let policy = assessment(&view)?;
    assert_eq!(policy.reason, replies.question(), "{policy:?}");
    verify_readers(owner, &view).await?;
    let correction = policy
        .decisions
        .iter()
        .find(|d| d.disposition == "repair")
        .ok_or("missing automatic repair")?;
    let [corrected] = correction.tasks.as_slice() else {
        return Err("expected one repair".into());
    };
    let reviewer = owner.task(id, &correction.source).await?;
    let outcome = reviewer.frozen.as_ref().is_some_and(|start| {
        start.inputs.iter().any(|(slot, input)| {
            slot.starts_with("outcome_")
                && input
                    .text
                    .as_deref()
                    .is_some_and(|s| s.contains(&paused.trace.id))
        })
    });
    assert!(outcome, "{reviewer:?}");
    let failed = owner.task(id, &paused.trace.id).await?;
    assert_eq!(failed.state, TaskStateDto::Failed);
    assert_eq!(failed.started_at, paused.trace.started_at);
    let mut start = paused.trace.frozen.ok_or("trace never froze")?;
    start.entered = true;
    assert_eq!(failed.frozen, Some(start));
    assert_eq!(replies.measurement.load(Ordering::SeqCst), 1);
    assert_eq!(replies.repairs.load(Ordering::SeqCst), 1);
    let replacement = owner.task(id, corrected).await?;
    assert_eq!(
        replacement.definition.corrective_of.as_ref(),
        Some(&failed.id)
    );
    assert_eq!(replacement.state, TaskStateDto::Completed);
    assert_eq!(view.account, paused.account);
    let consumer = owner.task(id, &paused.reader).await?;
    assert_eq!(consumer.state, TaskStateDto::Queued);
    assert!(consumer.frozen.is_none());
    assert_eq!(replies.reports.load(Ordering::SeqCst), 0);
    change(
        owner,
        id,
        "adopt",
        vec![TaskChangeDto::AdoptCorrection {
            task: failed.id.clone(),
            correction: corrected.clone(),
            redirects: vec![TaskBindingRedirectDto {
                consumer: consumer.id.clone(),
                expected_version: consumer.version,
                input: "report".into(),
            }],
        }],
    )
    .await?;
    let after = wait(owner, id, |v| {
        v.tasks
            .iter()
            .any(|t| t.id == consumer.id && t.state == TaskStateDto::Completed)
            && assessment(v).is_ok_and(|p| p.status == "waiting")
    })
    .await?;
    assert_eq!(after.tasks.iter().filter(|t| t.title == CLIENT).count(), 1);
    let read = owner.task(id, &consumer.id).await?;
    let actual = read
        .frozen
        .as_ref()
        .and_then(|start| start.inputs.get("report"))
        .and_then(|input| input.artifact_id.as_ref())
        .ok_or("binding missing")?;
    let expected = replacement
        .result
        .as_ref()
        .and_then(|r| r.outputs.get("final_text"))
        .and_then(|output| output.artifact_id.as_ref())
        .ok_or("correction not published")?;
    assert_eq!(actual, expected);
    assert_eq!(replies.reports.load(Ordering::SeqCst), 1);
    assert_eq!(owner.task(id, &failed.id).await?, failed);
    Ok(())
}
pub(super) async fn resolve(
    owner: &ControlClient,
    origin: &Url,
    server: &Url,
    receipt: &WorkflowReceipt,
    accepted: &Accepted,
    held: &TaskReadDto,
    physical: bool,
) -> TestResult {
    use milkdrift_peer_protocol::{
        CancellationDisposition, DecodeLimits, PeerCancellationAcknowledgement,
        PeerCancellationRequest, PeerRequestId, ProtocolEnvelope, decode_envelope,
    };
    let id = &receipt.workflow_id;
    let local = if physical {
        None
    } else {
        Some(super::super::independent_work(owner, held).await?)
    };
    let cancel = PeerCancellationRequest {
        request_id: PeerRequestId::new("cancel-old")?,
        execution: accepted.execution.clone(),
        sequence: 1,
        reason: "The investigation changed direction.".into(),
    };
    let response = reqwest::Client::new()
        .post(server.join(&format!(
            "peer/v1/executions/{}/cancel",
            accepted.execution.as_str()
        ))?)
        .bearer_auth(crate::PEER_TOKEN)
        .timeout(super::WAIT)
        .json(&ProtocolEnvelope::v1(cancel.clone()))
        .send()
        .await?
        .error_for_status()?;
    let reply: ProtocolEnvelope<PeerCancellationAcknowledgement> =
        decode_envelope(&response.bytes().await?, DecodeLimits::default())?;
    reply.message.validate_for(&cancel)?;
    assert_eq!(reply.message.disposition, CancellationDisposition::TooLate);
    assert!(reply.message.terminal_boundary);
    assert!(reply.message.terminal_evidence.is_some());
    // The operator reports only the acknowledgement. The origin must still
    // obtain the evidence for its own accepted invocation over the peer link.
    let before = owner.workflow(id).await?;
    change(
        owner,
        id,
        "untrusted",
        vec![TaskChangeDto::BindInput {
            name: "reported".into(),
            value: InputValue::Text {
                text: format!(
                    "Unverified 11 ms. Cancel acknowledgement {:?}.",
                    reply.message.disposition
                ),
            },
        }],
    )
    .await?;
    let pending = owner.workflow(id).await?;
    let unresolved = super::super::verify_proof(held, accepted, 3)?;
    assert!(unresolved.execution.is_none() && unresolved.terminal.is_none());
    assert_eq!(pending.capacity.waits.uncertain, 1);
    // Both fenced old tasks still own their output allowances alongside M.
    assert_eq!(pending.capacity.active_starts, 1);
    assert_eq!(pending.capacity.active.reservations, 3);
    assert_eq!(owner.task(id, &held.id).await?, *held);
    assert!(pending.active_execution_ms >= before.active_execution_ms);
    let reviewer = control_client(origin, REVIEW_TOKEN)?;
    let mut request = ChangeWorkflowRequest {
        request_id: "observe-old".into(),
        expected_generation: pending.generation,
        changes: vec![TaskChangeDto::Reconcile {
            task: held.id.clone(),
        }],
    };
    assert!(
        matches!(owner.change_workflow(id,&request).await,Err(ClientError::Api(error)) if error.code==ErrorCode::Unauthorized)
    );
    let observed = reviewer.change_workflow(id, &request).await?;
    assert_eq!(reviewer.change_workflow(id, &request).await?, observed);
    request.expected_generation = observed.generation;
    assert!(
        matches!(reviewer.change_workflow(id,&request).await,Err(ClientError::Api(error)) if error.code==ErrorCode::Conflict)
    );
    let settled = owner.task(id, &held.id).await?;
    let proof = super::super::verify_proof(&settled, accepted, 3)?;
    assert_eq!(proof.status, "resolved");
    assert_eq!(proof.terminal.as_deref(), Some("success"));
    assert!(!proof.missing_content);
    assert_eq!(
        proof.execution.as_deref(),
        Some(accepted.execution.as_str())
    );
    assert_eq!(settled.state, TaskStateDto::Completed);
    if !physical {
        super::super::verify_measurement(owner, &settled).await?;
    }
    assert_eq!(settled.frozen, held.frozen);
    let view = owner.workflow(id).await?;
    assert_eq!(view.capacity.active_starts, 0);
    assert_eq!(view.capacity.active.reservations, 2);
    assert_eq!(view.capacity.waits.uncertain, 0);
    assert!(view.active_execution_ms >= pending.active_execution_ms);
    assert_eq!(assessment(&view)?, assessment(&pending)?);
    let direction = view
        .review
        .as_ref()
        .and_then(|r| r.direction.as_ref())
        .ok_or("missing direction")?;
    assert_eq!(direction.objective, BROWSER);
    assert!(direction.approvals.is_empty());
    assert_eq!(direction.checks.len(), 1);
    let old_report = owner.task(id, alias(receipt, "old-report")?).await?;
    assert_eq!(old_report.state, TaskStateDto::Queued);
    assert!(old_report.frozen.is_none());
    assert!(
        view.review
            .as_ref()
            .is_some_and(|r| r.held.contains(&old_report.id))
    );
    if let Some(local) = local {
        crate::completed_tasks(owner, &local.workflow_id).await?;
    }
    Ok(())
}

pub(super) fn verify_steps(origin: &TempDir, id: &str) -> TestResult {
    // This workflow includes live assessments, which were never legal in a
    // legacy import. Read the current snapshot after the daemon has exited.
    let store = milkdrift_redb_store::RedbStore::open(origin.path().join("data"))?;
    let snapshot = store
        .workflow(&milkdrift_blueprint::WorkflowId::new(id)?)?
        .ok_or("durable workflow absent")?;
    let record = milkdrift_runtime::WorkflowRecord::from_snapshot(&store, snapshot)?;
    let start = record
        .tasks
        .values()
        .find(|t| t.definition.title == provider::TOOL)
        .and_then(|t| t.frozen.as_ref())
        .ok_or("missing model start")?;
    assert!(start.entered);
    let steps = start.steps.as_ref().ok_or("missing model step records")?;
    let [turn] = steps.entries.as_slice() else {
        return Err("expected only the provider call entered before the pause".into());
    };
    assert_eq!(turn.kind, milkdrift_runtime::StepKind::Provider);
    assert_eq!(turn.capability.as_str(), super::PLANNER);
    Ok(())
}
