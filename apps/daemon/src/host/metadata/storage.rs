//! Both an approval and its receipt disclose the installation's earlier
//! limits. A manager who loses health or configuration access must lose
//! access to the saved decision too.
use super::{ActorSession, AuthorityOperation, Owner, PublicFailure, read_model};
use crate::host::authorization::detailed_health_resources;
use milkdrift_authority::AuthorityDecisionSnapshot;
use milkdrift_control_protocol::tasks::{
    IncreaseStorageRequest, StorageAmountsDto, StorageIncreaseReceipt,
};
use milkdrift_persistence::{
    WorkflowStorageIncrease, WorkflowStorageLimits, WorkflowStorageManagement,
    WorkflowStorageReceipt,
};

impl Owner {
    // A missing decision hides the whole capacity sample. Readers who can
    // inspect the balances may still lack permission to change them.
    pub(in crate::host) fn management_decision(
        &self,
        session: &ActorSession,
        operation: AuthorityOperation,
        target: &'static str,
    ) -> Result<Option<AuthorityDecisionSnapshot>, PublicFailure> {
        if self.workflow.is_none()
            || !session
                .grant
                .operations()
                .contains(&AuthorityOperation::InspectDaemonHealth)
            || !session.grant.resources().daemon.detailed_health
            || !self
                .evaluate_authority(
                    session,
                    AuthorityOperation::InspectDaemonHealth,
                    detailed_health_resources(),
                    "daemon:workflow-capacity",
                )?
                .is_allowed()
        {
            return Ok(None);
        }
        let mut resources = detailed_health_resources();
        resources.daemon_configuration = true;
        self.evaluate_authority(session, operation, resources, target)
            .map(Some)
    }

    fn authorize_storage_management(&self, session: &ActorSession) -> Result<(), PublicFailure> {
        self.workflow()?;
        let decision = self
            .management_decision(
                session,
                AuthorityOperation::IncreaseWorkflowStorage,
                "daemon:increase-workflow-storage",
            )?
            .ok_or_else(read_model::unauthorized)?;
        if !decision.is_allowed() {
            return Err(read_model::unauthorized_decision(&decision));
        }
        Ok(())
    }

    pub(super) fn increase_workflow_storage(
        &self,
        session: &ActorSession,
        request: IncreaseStorageRequest,
        canonical_request: Vec<u8>,
    ) -> Result<StorageIncreaseReceipt, PublicFailure> {
        self.authorize_storage_management(session)?;
        self.check_daemon_identity(Some(&request.daemon_id))?;
        let increase = WorkflowStorageIncrease {
            installation: self.host_id.clone(),
            actor: session.actor.clone(),
            key: request.request_id,
            expected_generation: request.expected_generation,
            delta: WorkflowStorageLimits {
                history_bytes: request.delta.history_bytes,
                receipt_bytes: request.delta.receipt_bytes,
                receipt_entries: request.delta.receipt_entries,
            },
            reason: request.reason,
            canonical_request,
        };
        // The store compares the exact request before checking the proposed
        // amounts and reason. Changed reuse cannot become a fresh approval.
        self.store
            .increase_workflow_storage(increase)
            .map(receipt)
            .map_err(read_model::public_persistence)
    }

    pub(super) fn workflow_storage_receipt(
        &self,
        session: &ActorSession,
        key: &str,
    ) -> Result<StorageIncreaseReceipt, PublicFailure> {
        self.authorize_storage_management(session)?;
        self.store
            .workflow_storage_receipt(&self.host_id, &session.actor, key)
            .map_err(read_model::public_persistence)?
            .map(receipt)
            .ok_or_else(read_model::not_found)
    }
}

pub(in crate::host) fn amounts(limits: WorkflowStorageLimits) -> StorageAmountsDto {
    StorageAmountsDto {
        history_bytes: limits.history_bytes,
        receipt_bytes: limits.receipt_bytes,
        receipt_entries: limits.receipt_entries,
    }
}

fn receipt(saved: WorkflowStorageReceipt) -> StorageIncreaseReceipt {
    StorageIncreaseReceipt {
        request_id: saved.key,
        daemon_id: saved.installation.to_string(),
        actor: saved.actor.to_string(),
        generation: saved.generation,
        previous: amounts(saved.previous),
        delta: amounts(saved.delta),
        limits: amounts(saved.limits),
        reason: saved.reason,
    }
}
