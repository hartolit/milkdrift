//! Test the daemon's refusal, separately from the browser hiding an action.
use super::{load, lookup, save, value};
use crate::comparison::{ADD_TRACES, alias};
use milkdrift_control_client::{ClientError, ControlClient};
use milkdrift_control_protocol::{
    ErrorCode,
    tasks::{
        ChangeWorkflowRequest, DirectionPreviewRequest, InputBinding, TaskChangeDto,
        WorkflowDecisionDto, WorkflowReadDto, WorkflowReceipt,
    },
};
use milkdrift_evidence::{
    EvidenceResult,
    application::{CliRunner, ensure},
};
use serde_json::json;
use std::path::Path;

async fn refuse(
    owner: &ControlClient,
    view: &WorkflowReadDto,
    key: &str,
    changes: Vec<TaskChangeDto>,
    reason: &str,
) -> EvidenceResult {
    let request = ChangeWorkflowRequest {
        request_id: key.into(),
        expected_generation: view.generation,
        changes,
    };
    let reply = owner.change_workflow(&view.id, &request).await;
    ensure(
        matches!(reply, Err(ClientError::Api(ref failure)) if failure.code==ErrorCode::Conflict && failure.message.contains(reason)),
        &format!("expected protected edit refusal for {key}"),
    )?;
    ensure(
        matches!(owner.workflow_receipt(key).await,Err(ClientError::Api(failure)) if failure.code==ErrorCode::NotFound)
            && view == &owner.workflow(&view.id).await?,
        "refused change consumed a receipt or altered the workflow",
    )
}

pub(super) async fn verdict(root: &Path, owner: &ControlClient, workflow: &str) -> EvidenceResult {
    let view = owner.workflow(workflow).await?;
    let mut decision: WorkflowDecisionDto = load(root, "amend.json")?;
    let reviewed = owner
        .preview_direction(
            workflow,
            &DirectionPreviewRequest {
                expected_generation: view.generation,
                decision: decision.clone(),
            },
        )
        .await?;
    let WorkflowDecisionDto::Amend { checks, .. } = &mut decision else {
        return Err("missing proposed amendment".into());
    };
    let [check] = checks.as_mut_slice() else {
        return Err("expected one comparison".into());
    };
    ensure(
        check.positive == "pass",
        "expected an exact positive verdict",
    )?;
    check.positive = "fail".into();
    refuse(
        owner,
        &view,
        "substitute-verdict",
        vec![TaskChangeDto::Guide {
            decision,
            preview: reviewed.proof,
        }],
        "review this decision again",
    )
    .await
}

pub(super) async fn protected(owner: &ControlClient) -> EvidenceResult {
    let receipt = owner.workflow_receipt(ADD_TRACES).await?;
    let workflow = &receipt.workflow_id;
    let view = owner.workflow(workflow).await?;
    let review = view.review.as_ref().ok_or("review missing")?;
    let verifier = owner.task(workflow, alias(&receipt, "verifier")?).await?;
    let second = owner.task(workflow, alias(&receipt, "second")?).await?;
    ensure(
        view.pause.is_some()
            && receipt.aliases.len() == 3
            && receipt
                .aliases
                .values()
                .all(|task| review.protected.contains(task)),
        "the protected closure does not include both traces and their verifier",
    )?;
    let mut substitute = verifier.definition;
    // Keep a valid known producer while replacing the second client with
    // another use of the first. Even an owner must amend the check first.
    substitute.inputs.insert(
        "second".into(),
        InputBinding::TaskOutput {
            task: alias(&receipt, "first")?.into(),
            output: "trace".into(),
            optional: false,
        },
    );
    let revised = TaskChangeDto::Revise {
        task: verifier.id,
        expected_version: verifier.version,
        definition: substitute,
    };
    refuse(
        owner,
        &view,
        "substitute-verifier",
        vec![revised],
        "reviewed requirement",
    )
    .await?;
    let remove = TaskChangeDto::Remove {
        task: second.id,
        expected_version: second.version,
    };
    refuse(
        owner,
        &view,
        "omit-trace",
        vec![remove, TaskChangeDto::Finish],
        "reviewed requirement",
    )
    .await
}

pub(super) async fn closed(
    root: &Path,
    runner: &CliRunner,
    owner: &ControlClient,
) -> EvidenceResult {
    let finish: WorkflowReceipt = load(root, "finished.json")?;
    let view: WorkflowReadDto =
        value(runner.success(&["workflow", "show", &finish.workflow_id])?)?;
    ensure(
        view.generation == finish.generation
            && view.state == "completed"
            && lookup(runner, &finish.request_id)? == finish,
        "finished workflow did not survive return by CLI",
    )?;
    refuse(
        owner,
        &view,
        "unreviewed-reopen",
        vec![TaskChangeDto::Wait {
            question: "Reopen without a decision".into(),
        }],
        "review a new direction",
    )
    .await
}

pub(super) async fn reopened(
    root: &Path,
    runner: &CliRunner,
    owner: &ControlClient,
) -> EvidenceResult {
    let finish: WorkflowReceipt = load(root, "finished.json")?;
    let change: WorkflowReceipt = load(root, "reopened.json")?;
    let view = owner.workflow(&finish.workflow_id).await?;
    let direction = view
        .review
        .as_ref()
        .and_then(|r| r.direction.as_ref())
        .ok_or("direction missing")?;
    let old = direction
        .changes
        .iter()
        .find(|row| row.generation == change.generation)
        .and_then(|row| row.superseded.get("Paired client delivery"))
        .ok_or("prior attestation was lost")?;
    ensure(
        change.workflow_id == finish.workflow_id
            && change.generation > finish.generation
            && direction.version == change.generation
            && direction.approvals.is_empty()
            && old.generation < finish.generation
            && view.state != "completed"
            && direction.checks.len() == 1
            && lookup(runner, &finish.request_id)? == finish
            && lookup(runner, &change.request_id)? == change,
        "prospective redirect reused approval or changed a prior receipt",
    )?;
    save(
        root,
        "return-summary.json",
        &json!({"workflow":view.id,"tasks":view.tasks.len(),"prior_approval_generation":old.generation,
        "finish_generation":finish.generation,"new_direction_generation":change.generation,"next":view.review.as_ref().map(|r|&r.next_decision)}),
    )
}
