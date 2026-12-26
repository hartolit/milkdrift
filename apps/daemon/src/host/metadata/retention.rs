//! An operator sees only aggregate detail charges. Proof of a preview
//! authorizes no change on its own. Recheck both scopes on every request.
use super::{ActorSession, AuthorityOperation, Owner, PublicFailure, read_model};
use milkdrift_authority::AuthorityDecisionSnapshot;
use milkdrift_control_protocol::tasks::{
    RetentionPreviewDto, RetentionPreviewRequest, RetentionReceipt, SetRetentionRequest,
};
use milkdrift_persistence::{
    PersistenceError, WorkflowRetentionChange, WorkflowRetentionManagement,
    WorkflowRetentionReceipt,
};

impl Owner {
    pub(in crate::host) fn retention_decision(
        &self,
        session: &ActorSession,
    ) -> Result<Option<AuthorityDecisionSnapshot>, PublicFailure> {
        self.management_decision(
            session,
            AuthorityOperation::ManageWorkflowRetention,
            "daemon:manage-workflow-retention",
        )
    }

    fn authorize_retention(&self, session: &ActorSession) -> Result<(), PublicFailure> {
        self.workflow()?;
        let decision = self
            .retention_decision(session)?
            .ok_or_else(read_model::unauthorized)?;
        if !decision.is_allowed() {
            return Err(read_model::unauthorized_decision(&decision));
        }
        Ok(())
    }

    // Workflows keep changing independently of the policy. Bind the
    // operator's choice to the policy generation, not a frozen task set.
    fn preview_proof(
        &self,
        session: &ActorSession,
        generation: u64,
        period: Option<u32>,
    ) -> Result<blake3::Hash, PublicFailure> {
        let binding = serde_json::to_vec(&(
            "milkdrift.workflow-retention.v1",
            &self.host_id,
            &session.actor,
            generation,
            period,
        ))
        .map_err(|_| read_model::internal())?;
        // A bearer credential is known to the client. Include a private
        // daemon key so an unreviewed choice cannot supply its own proof.
        let key = blake3::keyed_hash(&self.workflow()?.retention_key, session.cursor_key());
        Ok(blake3::keyed_hash(key.as_bytes(), &binding))
    }

    pub(super) fn preview_retention(
        &self,
        session: &ActorSession,
        request: RetentionPreviewRequest,
    ) -> Result<RetentionPreviewDto, PublicFailure> {
        self.authorize_retention(session)?;
        self.check_daemon_identity(Some(&request.daemon_id))?;
        let period_seconds = request.period_seconds;
        let sample = self
            .workflow()?
            .tasks
            .preview_workflow_retention(period_seconds)
            .map_err(read_model::public_persistence)?;
        Ok(RetentionPreviewDto {
            daemon_id: request.daemon_id,
            generation: sample.generation,
            current_seconds: sample.current_seconds,
            period_seconds,
            observed_at: sample.observed_at.get(),
            cutoff: sample.cutoff.map(|at| at.get()),
            eligible_tasks: sample.eligible_tasks,
            eligible_bytes: sample.eligible_bytes,
            protected_tasks: sample.protected_tasks,
            protected_bytes: sample.protected_bytes,
            more: sample.more,
            preview: self
                .preview_proof(session, sample.generation, period_seconds)?
                .to_string(),
        })
    }

    pub(super) fn set_retention(
        &self,
        session: &ActorSession,
        request: SetRetentionRequest,
        canonical_request: Vec<u8>,
    ) -> Result<RetentionReceipt, PublicFailure> {
        self.authorize_retention(session)?;
        self.check_daemon_identity(Some(&request.daemon_id))?;
        // A rotated credential can still recover an earlier approval. No
        // earlier proof can authorize a different change after rotation.
        if let Some(saved) = self
            .store
            .workflow_retention_receipt(&self.host_id, &session.actor, &request.request_id)
            .map_err(read_model::public_persistence)?
        {
            if saved.canonical_request != canonical_request {
                return Err(conflict());
            }
            return Ok(receipt(saved));
        }
        let expected =
            self.preview_proof(session, request.expected_generation, request.period_seconds)?;
        if blake3::Hash::from_hex(&request.preview).ok() != Some(expected) {
            return Err(read_model::invalid(
                "Preview the proposed period again after a restart or credential change. Use the same operator and installation to approve it.",
            ));
        }
        let change = WorkflowRetentionChange {
            installation: self.host_id.clone(),
            actor: session.actor.clone(),
            key: request.request_id,
            expected_generation: request.expected_generation,
            period_seconds: request.period_seconds,
            reason: request.reason,
            canonical_request,
        };
        self.store
            .set_workflow_retention(change)
            .map(receipt)
            .map_err(|error| match error {
                PersistenceError::StorageGenerationConflict { .. } => read_model::conflict(
                    "Retention changed since this preview. Review the current policy before approving a change.",
                ),
                PersistenceError::StorageIdempotencyConflict { .. } => conflict(),
                other => read_model::public_persistence(other),
            })
    }

    pub(super) fn retention_receipt(
        &self,
        session: &ActorSession,
        key: &str,
    ) -> Result<RetentionReceipt, PublicFailure> {
        self.authorize_retention(session)?;
        self.store
            .workflow_retention_receipt(&self.host_id, &session.actor, key)
            .map_err(read_model::public_persistence)?
            .map(receipt)
            .ok_or_else(read_model::not_found)
    }
}

fn conflict() -> PublicFailure {
    read_model::conflict(
        "This request ID already names a different retention decision. Check its original receipt.",
    )
}

fn receipt(saved: WorkflowRetentionReceipt) -> RetentionReceipt {
    RetentionReceipt {
        request_id: saved.key,
        daemon_id: saved.installation.to_string(),
        actor: saved.actor.to_string(),
        generation: saved.generation,
        previous_seconds: saved.previous_seconds,
        period_seconds: saved.period_seconds,
        reason: saved.reason,
    }
}
