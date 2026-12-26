//! Run authenticated peer I/O outside the owner queue and recheck both
//! scopes before committing a decision. A network timeout is not an outcome.
use super::{
    ActorSession, Owner, PublicFailure, commands::public_receipt, failure, runtime_failure,
};
use crate::host::{DaemonHost, read_model::public_control};
use milkdrift_authority::AuthorityOperation;
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_capability::{PeerId, TerminalStatus};
use milkdrift_control_protocol::{ErrorCode, tasks::PeerRecoveryDto};
use milkdrift_peer_http::PeerRegistry;
use milkdrift_runtime::{PeerLookup, PeerObservationProof, TaskRecord, TaskState};
use std::sync::Arc;
use tokio::sync::OwnedSemaphorePermit;

pub(in crate::host) struct Lookup {
    target: PeerLookup,
    registry: Arc<PeerRegistry>,
    _permit: OwnedSemaphorePermit,
}

impl Lookup {
    pub(in crate::host) fn observe(self) -> (PeerLookup, PeerObservationProof) {
        let proof = self
            .registry
            .lookup_operation(self.target.binding())
            .unwrap_or(PeerObservationProof::Pending);
        (self.target, proof)
    }
}

impl Owner {
    pub(in crate::host) fn observation_registry(
        &self,
        target: &PeerLookup,
    ) -> Option<Arc<PeerRegistry>> {
        let peer = PeerId::new(&target.binding().peer).ok()?;
        let service = self.peer_service.as_ref()?.upgrade()?;
        if !service.observation_permitted(&peer) {
            return None;
        }
        self.peer_registries.get(&peer).cloned()
    }

    pub(in crate::host) fn begin_observation(
        &self,
        target: PeerLookup,
        registry: Arc<PeerRegistry>,
    ) -> Result<Lookup, PublicFailure> {
        let permit = self
            .workflow()?
            .observation_slot
            .clone()
            .try_acquire_owned()
            .map_err(|_| {
                PublicFailure::new(
                    ErrorCode::Unavailable,
                    "another peer observation is active",
                    true,
                )
            })?;
        Ok(Lookup {
            target,
            registry,
            _permit: permit,
        })
    }

    fn authorize_observation(
        &self,
        session: &ActorSession,
        workflow: &WorkflowId,
        peer: &str,
    ) -> Result<(), PublicFailure> {
        self.authorize_task_workflow(session, workflow, AuthorityOperation::InspectRun)?;
        self.authorize_task_workflow(session, workflow, AuthorityOperation::ReconcileWorkflowPeer)?;
        self.authorize_peer(
            session,
            peer,
            AuthorityOperation::InspectPeer,
            "observe:workflow-peer",
        )?;
        Ok(())
    }

    pub(super) fn peer_recovery(
        &self,
        session: &ActorSession,
        workflow: &WorkflowId,
        task: &TaskRecord,
    ) -> Option<PeerRecoveryDto> {
        let start = task.frozen.as_ref()?;
        let peer = start.dispatch.resolution().peer()?;
        let recovery = start.peer.as_ref();
        let resolved = recovery.and_then(|p| p.resolution.as_ref());
        if task.state != TaskState::Uncertain && resolved.is_none() {
            return None;
        }
        self.authorize_peer(
            session,
            peer.as_str(),
            AuthorityOperation::InspectPeer,
            "read:workflow-peer",
        )
        .ok()?;
        let binding = recovery.map(|p| &p.binding);
        let status = match recovery {
            None => "unbound",
            Some(p) if p.dispute.is_some() => "disputed",
            Some(_) if resolved.is_some() => "resolved",
            Some(p) if p.retry_at.is_some() => "pending",
            Some(_) => "waiting",
        };
        let can_reconcile = recovery.is_some_and(|p| p.dispute.is_none())
            && self
                .authorize_observation(session, workflow, peer.as_str())
                .is_ok()
            && self
                .peer_service
                .as_ref()
                .and_then(|service| service.upgrade())
                .is_some_and(|service| service.observation_permitted(peer));
        Some(PeerRecoveryDto {
            peer: peer.to_string(),
            invocation: start.dispatch.request().invocation().to_string(),
            request: binding.map(|b| b.request.clone()).unwrap_or_default(),
            request_digest: binding
                .map(|b| b.request_digest.clone())
                .unwrap_or_default(),
            generation: start
                .dispatch
                .resolution()
                .descriptor_revision()
                .to_string(),
            deadline_unix_ms: binding.map(|b| b.deadline_unix_ms),
            attempts: recovery.map_or(0, |p| p.attempts),
            status: status.into(),
            execution: resolved.map(|r| r.execution.clone()),
            terminal: resolved.map(|r| {
                match r.status {
                    TerminalStatus::Success => "success",
                    TerminalStatus::Failure => "failure",
                    TerminalStatus::Rejected => "rejected",
                    TerminalStatus::Cancelled => "cancelled",
                    TerminalStatus::Uncertain => "uncertain",
                }
                .to_owned()
            }),
            missing_content: resolved.is_some_and(|r| r.result.is_none()),
            dispute: recovery.and_then(|p| p.dispute.clone()),
            can_reconcile,
        })
    }
}

pub(super) struct ObservationRequest {
    pub(super) session: ActorSession,
    pub(super) host: Option<String>,
    pub(super) workflow: WorkflowId,
    pub(super) generation: u64,
    pub(super) task: TaskId,
    pub(super) key: String,
    pub(super) bytes: Vec<u8>,
}

enum Prepared {
    Replay(serde_json::Value),
    Lookup(Box<(Lookup, ObservationRequest)>),
}

fn unavailable() -> PublicFailure {
    PublicFailure::new(
        ErrorCode::Unavailable,
        "the original peer relationship is unavailable",
        false,
    )
}

impl DaemonHost {
    pub(super) async fn reconcile(
        &self,
        request: ObservationRequest,
    ) -> Result<serde_json::Value, PublicFailure> {
        let prepared = self
            .dispatch(false, move |owner| {
                let req = &request;
                owner.check_daemon_identity(req.host.as_deref())?;
                let workflow = owner.workflow()?;
                let replay = workflow
                    .task_control
                    .replay_exact(
                        &req.session.context,
                        &req.key,
                        Some(&req.workflow),
                        &req.bytes,
                    )
                    .map_err(public_control)?;
                if let Some(receipt) = replay {
                    let public = public_receipt(receipt)?;
                    return Ok(Prepared::Replay(
                        serde_json::to_value(public).map_err(failure)?,
                    ));
                }
                owner.authorize_task_workflow(
                    &req.session,
                    &req.workflow,
                    AuthorityOperation::InspectRun,
                )?;
                owner.authorize_task_workflow(
                    &req.session,
                    &req.workflow,
                    AuthorityOperation::ReconcileWorkflowPeer,
                )?;
                let target = workflow
                    .tasks
                    .peer_lookup(&req.workflow, &req.task, req.generation)
                    .map_err(runtime_failure)?;
                owner.authorize_observation(&req.session, &req.workflow, &target.binding().peer)?;
                let registry = owner
                    .observation_registry(&target)
                    .ok_or_else(unavailable)?;
                Ok(Prepared::Lookup(Box::new((
                    owner.begin_observation(target, registry)?,
                    request,
                ))))
            })
            .await?;
        let (lookup, request) = match prepared {
            Prepared::Replay(receipt) => return Ok(receipt),
            Prepared::Lookup(lookup) => *lookup,
        };
        let (target, proof) = tokio::task::spawn_blocking(move || lookup.observe())
            .await
            .map_err(|_| unavailable())?;
        self.dispatch(false, move |owner| {
            owner.check_daemon_identity(request.host.as_deref())?;
            owner.authorize_observation(
                &request.session,
                target.workflow(),
                &target.binding().peer,
            )?;
            owner
                .observation_registry(&target)
                .ok_or_else(unavailable)?;
            let receipt = owner
                .workflow()?
                .tasks
                .reconcile_peer(
                    &target,
                    proof,
                    request.session.actor.as_str(),
                    &request.key,
                    &request.bytes,
                )
                .map_err(runtime_failure)?;
            serde_json::to_value(public_receipt(receipt)?).map_err(failure)
        })
        .await
    }
}
