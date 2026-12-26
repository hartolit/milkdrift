//! Authorization follows the intention, including a separate check on the
//! original approver before a later actor can close the workflow.
use super::{
    ActorAuthorityContext, AuthorityOperation, ControlError, TaskControlService, WorkflowId,
};
use milkdrift_blueprint::WorkflowDecision;
use milkdrift_persistence::ArtifactReadRequest;
use milkdrift_runtime::DirectionPreview;

impl TaskControlService {
    /// Authorizes the complete manual decision and its evidence. A review
    /// spends no key and grants no right to execute the proposed work.
    ///
    /// # Errors
    /// Refuses stale actors, changed generations, incompatible survivors,
    /// unreadable evidence and checks that are still open.
    pub fn preview_direction(
        &self,
        context: &ActorAuthorityContext,
        workflow: &WorkflowId,
        expected_generation: u64,
        decision: &WorkflowDecision,
    ) -> Result<DirectionPreview, ControlError> {
        let authorize = |operation| {
            self.authorize(context, workflow, operation, "review-direction")
                .map(|_| ())
        };
        authorize(AuthorityOperation::InspectRun)?;
        match decision {
            WorkflowDecision::Attest { .. } => {
                authorize(AuthorityOperation::ApproveWorkflowEvidence)?
            }
            WorkflowDecision::Amend { .. } => authorize(AuthorityOperation::AmendWorkflowCriteria)?,
            _ => {
                authorize(AuthorityOperation::SteerWorkflow)?;
                if matches!(decision,WorkflowDecision::Enroll{checks,..} if !checks.is_empty()) {
                    authorize(AuthorityOperation::AmendWorkflowCriteria)?;
                }
                if matches!(decision, WorkflowDecision::Stop { .. }) {
                    authorize(AuthorityOperation::Cancel)?;
                }
            }
        }
        let mut review = self.runtime.preview_direction(
            context.actor().as_str(),
            workflow,
            expected_generation,
            decision,
        )?;
        review.bind_grant(context.authority())?;
        for approval in &review.approvals {
            let claim = approval
                .authority
                .as_ref()
                .ok_or_else(|| invalid("missing approval grant"))?;
            let actor = milkdrift_authority::ActorRef::new(approval.actor.clone())?;
            self.authorize(
                &ActorAuthorityContext::new(actor, claim.clone()),
                workflow,
                AuthorityOperation::ApproveWorkflowEvidence,
                "confirm-approval",
            )?;
        }
        if matches!(decision, WorkflowDecision::Stop { .. }) {
            // Withdrawing permission neither consumes nor discloses results.
            review.evidence.clear();
            return Ok(review);
        }
        let mut remaining = 16 * 1024 * 1024_u64;
        for (task, output, reference) in &review.evidence {
            let read =
                self.authorize_published_output(context, workflow, task, output, reference)?;
            remaining = remaining
                .checked_sub(read.reference().size_bytes())
                .ok_or_else(|| invalid("review evidence exceeds 16 MiB"))?;
            self.check_publication(read, reference.digest())?;
        }
        Ok(review)
    }

    fn check_publication(
        &self,
        mut read: ArtifactReadRequest,
        digest: &str,
    ) -> Result<(), ControlError> {
        let mut hash = blake3::Hasher::new();
        loop {
            let chunk = self.artifacts.read_chunk(&read)?;
            let offset = read
                .offset()
                .checked_add(
                    u64::try_from(chunk.bytes.len()).map_err(|_| invalid("evidence too large"))?,
                )
                .ok_or_else(|| invalid("evidence overflow"))?;
            hash.update(&chunk.bytes);
            if chunk.end_of_artifact {
                if offset != read.reference().size_bytes()
                    || hash.finalize().to_hex().as_str() != digest
                {
                    return Err(invalid(
                        "publication no longer matches the reviewed evidence",
                    ));
                }
                return Ok(());
            }
            if chunk.bytes.is_empty() {
                return Err(invalid("evidence read made no progress"));
            }
            read = ArtifactReadRequest::new(
                read.reference().clone(),
                offset,
                read.maximum_bytes(),
                read.authority().clone(),
            )?;
        }
    }
}

fn invalid(message: &str) -> ControlError {
    ControlError::InvalidContract(message.into())
}
