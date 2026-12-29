//! A preview is a read. A later submission reuses that review, even if a
//! lost reply means the workflow has already moved on to another generation.
mod display;

use crate::{
    error::CliError,
    output::{PendingFile, line},
    session::CliSession,
};
use milkdrift_control_client::ClientError;
use milkdrift_control_protocol::{
    ErrorCode, MAX_DOCUMENT_BYTES, decode_json, encode_json,
    tasks::{
        ChangeWorkflowRequest, DirectionPreviewDto, DirectionPreviewRequest, TaskChangeDto,
        WorkflowDecisionDto,
    },
};
use serde::{Deserialize, Serialize};
use std::{io::Write as _, path::Path};

pub(super) use display::{review, task};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    daemon_id: String,
    actor_id: String,
    workflow_id: String,
    decision: WorkflowDecisionDto,
    preview: DirectionPreviewDto,
}

pub(super) async fn preview(
    session: &CliSession,
    workflow: &str,
    decision: &Path,
    generation: u64,
    output: Option<&Path>,
) -> Result<(), CliError> {
    let document = session
        .read_json(decision, MAX_DOCUMENT_BYTES, "direction decision")
        .await?;
    let decision = serde_json::from_value(document)
        .map_err(|_| CliError::Guidance("Supply a decision object with kind enroll, redirect, amend, assess, disable_assessment, attest, stop or finish and its required fields. See workflow preview-direction --help for enrollment and ongoing review."))?;
    let request = DirectionPreviewRequest {
        expected_generation: generation,
        decision,
    };
    let identity = session.client().task_session().await?;
    let client = session
        .client()
        .clone()
        .with_daemon_identity(&identity.daemon_id)?;
    let preview = client
        .preview_direction(workflow, &request)
        .await
        .map_err(|error| {
            if let ClientError::Api(api) = &error
                && api.code == ErrorCode::Conflict
            {
                return CliError::DirectionConflict {
                    guidance: conflict(&request.decision, api),
                    retryable: error.retryable(),
                };
            }
            CliError::from(error)
        })?;
    if preview.generation != generation || preview.proof.trim().is_empty() {
        return Err(CliError::Guidance(
            "The daemon did not confirm the requested generation and proof. Check workflow show before reviewing again.",
        ));
    }
    let review = Review {
        daemon_id: identity.daemon_id,
        actor_id: identity.actor_id,
        workflow_id: workflow.to_owned(),
        decision: request.decision,
        preview,
    };
    if let Some(path) = output {
        let bytes = encode_json(&review).map_err(|_| {
            CliError::Internal("the review exceeds the saved document bounds".into())
        })?;
        let mut file = PendingFile::create(path)?;
        let outcome = file.write_all(&bytes).and_then(|()| file.commit());
        file.finish(outcome.map_err(CliError::from))?;
    }
    if session.cli().json {
        let mut public = serde_json::to_value(&review)
            .map_err(|_| CliError::Internal("cannot present this review".into()))?;
        public
            .get_mut("preview")
            .and_then(serde_json::Value::as_object_mut)
            .and_then(|fields| fields.remove("proof"))
            .ok_or_else(|| CliError::Internal("invalid review shape".into()))?;
        return session.output("workflow.preview-direction", &public);
    }
    display::proposal(&review)?;
    if output.is_some() {
        line(format_args!(
            "No change submitted. After review, use milkdrift workflow guide REVIEW.json --request NEW_ID. Keep the saved file private."
        ))
    } else {
        line(format_args!(
            "No change submitted. To save a review for submission, repeat with --output REVIEW.json in a private directory."
        ))
    }
}

// A conflict can mean a stale generation or an unmet requirement. Give
// checks for the requested action without trusting free-form diagnostics.
fn conflict(
    decision: &WorkflowDecisionDto,
    api: &milkdrift_control_protocol::ErrorEnvelope,
) -> String {
    if let WorkflowDecisionDto::Enroll { operations, .. } = decision
        && let Some(index) = api
            .details
            .get("requires_allow_writes_index")
            .and_then(|value| value.parse::<usize>().ok())
        && operations.get(index).is_some_and(|op| !op.allow_writes)
    {
        return format!(
            "Operation {} requires allow_writes even without tools. Review its external effects in workflow capabilities before allowing writes or choose a read-only executor. File access and tools require separate permission.",
            index + 1
        );
    }
    if matches!(decision, WorkflowDecisionDto::Assess { .. })
        && api
            .details
            .get("reviewer_unsupported")
            .is_some_and(|value| value == "true")
    {
        return "This model cannot return structured proposals for ongoing review. Use workflow capabilities to find an eligible model in the current direction or use workflow follow-up for one more answer.".into();
    }
    if let WorkflowDecisionDto::Assess { round_limit, .. } = decision
        && let Some(spent) = api
            .details
            .get("assessment_rounds_spent")
            .and_then(|value| value.parse::<u16>().ok())
        && (1..=32).contains(&spent)
        && spent >= *round_limit
    {
        let next = if spent == 32 {
            "No more rounds are available. Direct further work manually."
        } else {
            "If you intend to authorize further reviews, preview a higher total limit. Renaming a check keeps its spending."
        };
        let unit = if spent == 1 { "round" } else { "rounds" };
        return format!("This requirement has spent {spent} {unit}. {next}");
    }
    let guidance = match decision {
        WorkflowDecisionDto::Assess { .. } => {
            "Assessment change refused. Check the direction, owner grant, reviewer and evidence in workflow show WORKFLOW. Earlier rounds count toward the total even when earlier grants are no longer listed."
        }
        WorkflowDecisionDto::DisableAssessment { .. } => {
            "Check the current generation, owner grant and active assessment name in workflow show WORKFLOW."
        }
        WorkflowDecisionDto::Attest { .. } => {
            "Approval preview refused. Check the generation, open check and owner requirement in workflow show WORKFLOW. Inspect the frozen sources with workflow task WORKFLOW VERIFIER. Use --json workflow result WORKFLOW VERIFIER to find the artifact ID under outputs for the check’s named publication. Fetch it with milkdrift artifact get ID --output NEW_FILE and compare its bytes to the exact required verdict, including whitespace. The combined preview can include other outputs. Preview again after resolving the conflict."
        }
        WorkflowDecisionDto::Finish { .. } => {
            "Finish was refused. Use workflow show WORKFLOW to check the generation, open checks, unsettled tasks, proposals and holds. Each current check needs a valid approval on readable evidence. A superseded approval cannot close a check."
        }
        WorkflowDecisionDto::Redirect { .. } => {
            "Redirect was refused. Check the generation with workflow show WORKFLOW. Review each task in carry and its prerequisites. Writers and tasks with tools must stay held. Select a completed result for dissent."
        }
        WorkflowDecisionDto::Enroll { .. } => {
            "Enrollment was refused. Check the generation in workflow show WORKFLOW. Match each operation and generation in workflow capabilities and check its requires_allow_writes flag even when tools are off. Review the initial tasks, prerequisites and protected verifier definitions."
        }
        WorkflowDecisionDto::Amend { .. } => {
            "Amendment was refused. Use workflow show WORKFLOW to check the generation and existing checks. Review the full replacement and each verifier's required named inputs and text verdict with workflow task."
        }
        WorkflowDecisionDto::Stop { .. } => {
            "Stop was refused. Check workflow show WORKFLOW for the current generation, any existing stop and unsettled effects before reviewing again."
        }
    };
    guidance.to_owned()
}

pub(super) async fn guide(session: &CliSession, path: &Path, key: &str) -> Result<(), CliError> {
    if key.trim().is_empty() {
        return Err(CliError::Guidance(
            "Supply a stable --request ID for this decision.",
        ));
    }
    if !session.cli().yes && path == Path::new("-") {
        return Err(CliError::Guidance("A review from stdin requires --yes."));
    }
    let bytes = session
        .read_bounded(path, MAX_DOCUMENT_BYTES, "direction review")
        .await?;
    let invalid = CliError::Guidance(
        "Use the unchanged file saved by workflow preview-direction --output REVIEW.json.",
    );
    let Ok(review) = decode_json::<Review>(&bytes) else {
        return Err(invalid);
    };
    // Keep the exact saved shape. Serde also accepts positional arrays for
    // named records and can supply missing fields while decoding a file.
    if review.preview.proof.trim().is_empty()
        || review.workflow_id.trim().is_empty()
        || review.actor_id.trim().is_empty()
        || !encode_json(&review).is_ok_and(|canonical| canonical == bytes)
    {
        return Err(invalid);
    }
    let client = session
        .client()
        .clone()
        .with_daemon_identity(&review.daemon_id)?;
    if !session.cli().yes && !session.cli().json {
        display::proposal(&review)?;
        line(format_args!("Request ID  {}", key.escape_debug()))?;
    }
    session
        .confirm("submit this reviewed workflow decision")
        .await?;
    let request = ChangeWorkflowRequest {
        request_id: key.to_owned(),
        expected_generation: review.preview.generation,
        changes: vec![TaskChangeDto::Guide {
            decision: review.decision,
            preview: review.preview.proof,
        }],
    };
    let receipt = client
        .change_workflow(&review.workflow_id, &request)
        .await?;
    if receipt.request_id != key
        || receipt.workflow_id != review.workflow_id
        || Some(receipt.generation) != request.expected_generation.checked_add(1)
        || !receipt.aliases.is_empty()
        || receipt.renewal.is_some()
    {
        return Err(CliError::Guidance(
            "The reply did not confirm this decision. Check workflow receipt with the original --request ID before trying again.",
        ));
    }
    super::display::receipt(session, "workflow.guide", &receipt)
}
