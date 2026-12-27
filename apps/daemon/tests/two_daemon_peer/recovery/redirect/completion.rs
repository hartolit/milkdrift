//! Close the interrupted investigation through the public workflow owner.
//! A positive comparison establishes that the traces can be compared. The
//! owner's judgment and the decision to finish are separate commands.
use super::{
    CHECK, CLIENT, ChangeWorkflowRequest, ClientError, ControlClient, DirectionPreviewRequest,
    ErrorCode, InputBinding, OPERATOR_TOKEN, REVIEW_TOKEN, TaskChangeDto, TaskReadDto,
    TaskStateDto, TempDir, TestResult, Traces, Url, WorkflowDecisionDto, WorkflowReadDto,
    WorkflowReceipt, alias, assessment, change, control_client, decide, fs, investigation, pair,
    provider, wait,
};
use milkdrift_control_protocol::tasks::{DirectionDto, DirectionEvidenceDto};

fn direction(view: &WorkflowReadDto) -> TestResult<&DirectionDto> {
    view.review
        .as_ref()
        .and_then(|r| r.direction.as_ref())
        .ok_or_else(|| "missing reviewed direction".into())
}

async fn publication(
    owner: &ControlClient,
    receipt: &WorkflowReceipt,
    key: &str,
    output: &str,
    expected: &[u8],
) -> TestResult<(TaskReadDto, DirectionEvidenceDto)> {
    let task = alias(receipt, key)?;
    let (row, bytes) = investigation::result(owner, &receipt.workflow_id, task, output).await?;
    assert_eq!(bytes, expected, "different publication for {key}");
    assert_eq!(row.id, task);
    assert!(row.definition.corrective_of.is_none());
    let result = row.result.as_ref().ok_or("missing publication")?;
    let artifact = result
        .outputs
        .get(output)
        .and_then(|o| o.artifact_id.as_deref())
        .ok_or("publication not visible")?;
    let metadata = owner.artifact_metadata(artifact).await?;
    assert_eq!(metadata.size, u64::try_from(expected.len())?);
    assert_eq!(metadata.artifact_id, artifact);
    assert_eq!(metadata.content_type, "text/plain");
    assert_eq!(metadata.digest, blake3::hash(expected).to_string());
    assert_eq!(result.digest, format!("b3_{}", metadata.digest));
    Ok((
        row,
        DirectionEvidenceDto {
            task: task.into(),
            output: output.into(),
            artifact_id: metadata.artifact_id,
            digest: metadata.digest,
        },
    ))
}

async fn evidence(
    owner: &ControlClient,
    comparison: &WorkflowReceipt,
    traces: &Traces,
) -> TestResult<Vec<DirectionEvidenceDto>> {
    let (verifier, verdict) =
        publication(owner, comparison, "verifier", "verdict", b"pass").await?;
    assert_eq!(verifier.definition.capability.id, pair::COMPARE);
    let start = verifier
        .frozen
        .as_ref()
        .filter(|s| s.entered)
        .ok_or("verifier never entered")?;
    assert_eq!(start.inputs.len(), 2);
    let mut publications = vec![verdict];
    for (slot, text) in [("first", &traces.first), ("second", &traces.second)] {
        let (source, report) =
            publication(owner, comparison, slot, "report", text.as_bytes()).await?;
        assert_eq!(source.definition.capability.id, pair::PUBLISH);
        let captured = source
            .frozen
            .as_ref()
            .filter(|s| s.entered)
            .and_then(|s| s.inputs.get("first"))
            .ok_or("missing captured publication input")?;
        assert_eq!(captured.text.as_ref(), Some(text));
        assert_eq!(captured.digest, Some(format!("b3_{}", report.digest)));
        assert_eq!(
            verifier.definition.inputs.get(slot),
            Some(&InputBinding::TaskOutput {
                task: source.id,
                output: "report".into(),
                optional: false,
            })
        );
        // The frozen artifact identifies the bytes selected at entry. The
        // verifier result's input_digests hash encoded references instead.
        let input = start.inputs.get(slot).ok_or("missing verifier input")?;
        assert_eq!(input.kind, "artifact");
        assert_eq!(input.artifact_id.as_ref(), Some(&report.artifact_id));
        assert_eq!(input.digest.as_ref(), Some(&report.digest));
        assert!(
            !publications
                .iter()
                .any(|e| e.artifact_id == report.artifact_id)
        );
        publications.push(report);
    }
    Ok(publications)
}

async fn withdraw(owner: &ControlClient, receipt: &WorkflowReceipt) -> TestResult {
    let id = &receipt.workflow_id;
    decide(
        owner,
        id,
        "end-assessment",
        WorkflowDecisionDto::DisableAssessment {
            check: CHECK.into(),
            reason: "The correction has a reader. Review the paired evidence directly.".into(),
        },
    )
    .await?;
    let before = owner.workflow(id).await?;
    assert_eq!(assessment(&before)?.status, "disabled");
    let review = before.review.as_ref().ok_or("missing review")?;
    let mut removals = Vec::new();
    let held = [alias(receipt, "old-report")?, alias(receipt, "writer")?];
    for task in held {
        let row = owner.task(id, task).await?;
        assert!(review.held.contains(&row.id));
        assert_eq!(row.state, TaskStateDto::Queued);
        assert!(row.frozen.is_none() && row.started_at.is_none());
        removals.push(TaskChangeDto::Remove {
            task: row.id,
            expected_version: row.version,
        });
    }
    change(owner, id, "withdraw-old-premise", removals).await?;
    for task in held {
        let row = owner.task(id, task).await?;
        assert_eq!(row.state, TaskStateDto::Stopped);
        assert!(row.frozen.is_none() && row.started_at.is_none());
    }
    Ok(())
}

fn finish_decision() -> WorkflowDecisionDto {
    WorkflowDecisionDto::Finish {
        reason: "The approved observations cover both stores. Leave the cause of the delay open."
            .into(),
    }
}

async fn refuse_shortcut(
    owner: &ControlClient,
    view: &WorkflowReadDto,
    change: TaskChangeDto,
    reason: &str,
) -> TestResult {
    let denied = owner
        .change_workflow(
            &view.id,
            &ChangeWorkflowRequest {
                request_id: "without-review".into(),
                expected_generation: view.generation,
                changes: vec![change],
            },
        )
        .await;
    assert!(
        matches!(denied, Err(ClientError::Api(ref error)) if error.code == ErrorCode::Conflict && error.message.contains(reason)),
        "{denied:?}"
    );
    assert_eq!(owner.workflow(&view.id).await?.generation, view.generation);
    Ok(())
}

async fn approval(
    owner: &ControlClient,
    view: &WorkflowReadDto,
    evidence: &[DirectionEvidenceDto],
    request_id: &str,
    reason: &str,
) -> TestResult<ChangeWorkflowRequest> {
    let review = view.review.as_ref().ok_or("missing review")?;
    assert!(review.is_owner && review.can_attest);
    assert!(direction(view)?.approvals.is_empty());
    let denied = owner
        .preview_direction(
            &view.id,
            &DirectionPreviewRequest {
                expected_generation: view.generation,
                decision: finish_decision(),
            },
        )
        .await;
    assert!(
        matches!(denied, Err(ClientError::Api(ref error)) if error.code == ErrorCode::Conflict && error.message.contains("close every protected check")),
        "{denied:?}"
    );
    let decision = WorkflowDecisionDto::Attest {
        check: CHECK.into(),
        reason: reason.into(),
    };
    let preview = owner
        .preview_direction(
            &view.id,
            &DirectionPreviewRequest {
                expected_generation: view.generation,
                decision: decision.clone(),
            },
        )
        .await?;
    assert_eq!(preview.generation, view.generation);
    assert_eq!(preview.checks, direction(view)?.checks);
    let [check] = preview.checks.as_slice() else {
        return Err("expected only the protected comparison".into());
    };
    assert!(check.owner_approval);
    assert_eq!(check.name, CHECK);
    assert_eq!(check.output, "verdict");
    assert_eq!(check.positive, "pass");
    for publication in evidence {
        assert!(review.protected.contains(&publication.task));
        assert!(preview.evidence.contains(publication));
        if publication.output == "verdict" {
            assert_eq!(check.verifier, publication.task);
        }
    }
    Ok(ChangeWorkflowRequest {
        request_id: request_id.into(),
        expected_generation: view.generation,
        changes: vec![TaskChangeDto::Guide {
            decision,
            preview: preview.proof,
        }],
    })
}

async fn approve_then_finish(
    owner: &ControlClient,
    view: &WorkflowReadDto,
    request: &ChangeWorkflowRequest,
    finish_key: &str,
) -> TestResult<WorkflowReadDto> {
    let id = &view.id;
    let approved = owner.change_workflow(id, request).await?;
    assert_eq!(owner.workflow_receipt(&request.request_id).await?, approved);
    let after = owner.workflow(id).await?;
    assert_eq!(after.generation, approved.generation);
    assert_eq!(after.state, "waiting");
    let approval = direction(&after)?
        .approvals
        .get(CHECK)
        .ok_or("missing approval")?;
    assert_eq!(approval.actor, "human:measurement-owner");
    assert_eq!(approval.generation, approved.generation);
    assert!(!approval.evidence.is_empty());
    let closed = decide(owner, id, finish_key, finish_decision()).await?;
    assert!(closed.generation > approved.generation);
    let done = wait(owner, id, |v| v.capacity.pending_releases == 0).await?;
    assert_eq!(done.generation, closed.generation);
    assert_eq!(done.state, "completed");
    assert_eq!(done.tasks, view.tasks);
    assert_eq!(done.admitted_tasks, view.admitted_tasks);
    assert_eq!(done.active_execution_ms, view.active_execution_ms);
    assert_eq!(direction(&done)?.approvals.get(CHECK), Some(approval));
    assert_eq!(assessment(&done)?.status, "disabled");
    assert!(done.pause.is_none() && done.wait_question.is_none());
    assert!(
        done.review
            .as_ref()
            .is_some_and(|r| r.outstanding.is_empty())
    );
    assert_eq!(done.capacity.active_starts, 0);
    assert_eq!(done.capacity.active.reservations, 0);
    assert_eq!(done.capacity.live_tasks, 0);
    assert_eq!(done.capacity.open_proposals, 0);
    assert_eq!(done.capacity.waits.uncertain, 0);
    assert_eq!(done.capacity.waits.unmet, 0);
    assert_eq!(done.capacity.promised_output_bytes, 0);
    Ok(done)
}

async fn reopen(
    owner: &ControlClient,
    completed: &WorkflowReadDto,
    previous: &ChangeWorkflowRequest,
    comparison: &WorkflowReceipt,
) -> TestResult<WorkflowReadDto> {
    let id = &completed.id;
    refuse_shortcut(
        owner,
        completed,
        TaskChangeDto::Continue,
        "review a new direction",
    )
    .await?;
    let prior = direction(completed)?;
    let reopened = decide(
        owner,
        id,
        "review-comparability",
        WorkflowDecisionDto::Redirect {
            objective: "Check that the two store conditions use different accepted edits.".into(),
            reason:
                "Reuse the original observations and reconsider which comparisons they support."
                    .into(),
            dissent: prior.dissent.clone(),
            carry: comparison.aliases.values().cloned().collect(),
        },
    )
    .await?;
    let now = owner.workflow(id).await?;
    let current = direction(&now)?;
    assert_eq!(current.version, reopened.generation);
    assert!(current.version > prior.version);
    assert_eq!(current.dissent, prior.dissent);
    assert_eq!(current.checks, prior.checks);
    assert!(current.approvals.is_empty());
    let change = current.changes.last().ok_or("redirect missing")?;
    assert_eq!(change.action, "redirect");
    assert_eq!(change.superseded, prior.approvals);
    assert_eq!(now.state, "waiting");
    assert_eq!(now.tasks, completed.tasks);
    // Replaying the exact old approval recovers only its existing receipt.
    let original = owner.workflow_receipt(&previous.request_id).await?;
    assert_eq!(owner.change_workflow(id, previous).await?, original);
    let mut stale = previous.clone();
    stale.expected_generation = reopened.generation;
    let conflict = owner.change_workflow(id, &stale).await;
    assert!(
        matches!(conflict, Err(ClientError::Api(ref error)) if error.code == ErrorCode::Conflict),
        "{conflict:?}"
    );
    stale.request_id = "reuse-old-approval".into();
    let denied = owner.change_workflow(id, &stale).await;
    assert!(
        matches!(denied, Err(ClientError::Api(ref error)) if error.code == ErrorCode::Conflict && error.message.contains("review this decision again")),
        "{denied:?}"
    );
    assert_eq!(owner.workflow(id).await?, now);
    Ok(now)
}

pub(super) async fn finish(
    root: &TempDir,
    endpoint: &Url,
    owner: &ControlClient,
    receipt: &WorkflowReceipt,
    traces: &Traces,
) -> TestResult {
    let id = &receipt.workflow_id;
    let comparison = owner.workflow_receipt(pair::PAIRED).await?;
    assert_eq!(&comparison.workflow_id, id);
    let publications = evidence(owner, &comparison, traces).await?;
    let before = owner.workflow(id).await?;
    let review = alias(receipt, "review")?;
    assert_eq!(direction(&before)?.dissent.as_deref(), Some(review));
    let (dissent, bytes) = investigation::result(owner, id, review, "final_text").await?;
    assert_eq!(bytes, provider::DISSENT.as_bytes());
    let failed = before
        .tasks
        .iter()
        .find(|t| t.title == CLIENT)
        .ok_or("missing failed trace")?;
    let failure = owner.task(id, &failed.id).await?;
    assert_eq!(failure.state, TaskStateDto::Failed);
    assert!(failure.frozen.as_ref().is_some_and(|s| s.entered));

    // The restarted daemon needs the operator to reconnect the same live
    // peer catalog before the owner can review the selected generation.
    let operator = control_client(endpoint, OPERATOR_TOKEN)?;
    assert!(operator.peer_action("peer-a", "connect").await?.connected);
    withdraw(owner, receipt).await?;
    let ready = owner.workflow(id).await?;
    refuse_shortcut(
        owner,
        &ready,
        TaskChangeDto::Finish,
        "review the protected evidence",
    )
    .await?;
    let first = approval(owner, &ready, &publications, "approve-traces",
        "Both retained reports match the two browser observations and the independent verifier passed.").await?;
    let reviewer = control_client(endpoint, REVIEW_TOKEN)?;
    let denied = reviewer.change_workflow(id, &first).await;
    assert!(
        matches!(denied, Err(ClientError::Api(ref error)) if error.code == ErrorCode::Unauthorized),
        "{denied:?}"
    );
    assert_eq!(owner.workflow(id).await?.generation, ready.generation);
    let completed = approve_then_finish(owner, &ready, &first, "finish-comparison").await?;
    fs::write(
        root.path().join("completion.json"),
        serde_json::to_vec_pretty(&completed)?,
    )?;
    let reopened = reopen(owner, &completed, &first, &comparison).await?;
    fs::write(
        root.path().join("reopened.json"),
        serde_json::to_vec_pretty(&reopened)?,
    )?;
    assert_eq!(evidence(owner, &comparison, traces).await?, publications);
    let fresh = approval(owner, &reopened, &publications, "approve-distinct-edits",
        "I reviewed the same two reports for this direction. Each store has its own identifiable edit.").await?;
    let done = approve_then_finish(owner, &reopened, &fresh, "finish-distinct-edits").await?;
    assert_ne!(
        direction(&completed)?
            .approvals
            .get(CHECK)
            .map(|a| &a.evidence),
        direction(&done)?.approvals.get(CHECK).map(|a| &a.evidence)
    );
    assert_eq!(direction(&done)?.dissent.as_deref(), Some(review));
    assert_eq!(owner.task(id, review).await?, dissent);
    assert_eq!(owner.task(id, &failure.id).await?, failure);
    assert_eq!(assessment(&done)?.decisions, assessment(&before)?.decisions);
    fs::write(
        root.path().join("paired-evidence.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "comparison":comparison, "publications":publications, "dissent": dissent, "failure": failure,
            "prior_approval":owner.workflow_receipt(&first.request_id).await?,
            "approval":owner.workflow_receipt(&fresh.request_id).await?,
            "finish":owner.workflow_receipt("finish-distinct-edits").await?
        }))?,
    )?;
    Ok(())
}
