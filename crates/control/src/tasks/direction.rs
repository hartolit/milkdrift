//! Authorization follows the intention, including a separate check on the
//! original approver before a later actor can close the workflow.
use super::{
    ActorAuthorityContext, AuthorityOperation, ControlError, TaskControlService, WorkflowId,
};
use milkdrift_blueprint::WorkflowDecision;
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
            WorkflowDecision::Assess { .. } | WorkflowDecision::DisableAssessment { .. } => {
                authorize(AuthorityOperation::SteerWorkflow)?;
                authorize(AuthorityOperation::Apply)?;
                authorize(AuthorityOperation::AssessWorkflow)?;
            }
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
        if matches!(
            decision,
            WorkflowDecision::Stop { .. } | WorkflowDecision::DisableAssessment { .. }
        ) {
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
            self.read_publication(read, |_| {})?;
        }
        Ok(review)
    }
}

fn invalid(message: &str) -> ControlError {
    ControlError::InvalidContract(message.into())
}
