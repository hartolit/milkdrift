//! An observation runs outside the workflow lock. Commit against the same
//! invocation even if the person redirected other work in the meantime.
use super::{
    PeerBinding, PeerObservationProof, TaskId, TaskRuntime, TaskState, WorkflowId, duration,
    invalid, proof,
};
use crate::{RuntimeError, TaskRecord, tasks::admission};
use milkdrift_persistence::{
    WorkflowCommandAcceptance, WorkflowCommandReceipt, WorkflowWakeReason,
};

/// An exact observation target read from the workflow. Only the authenticated
/// peer adapter may supply evidence for it.
#[derive(Clone, Debug)]
pub struct PeerLookup {
    workflow: WorkflowId,
    task: TaskId,
    binding: PeerBinding,
    generation: Option<u64>,
    attempts: u8,
}

impl PeerLookup {
    /// Scope to recheck after the peer call.
    #[must_use]
    pub const fn workflow(&self) -> &WorkflowId {
        &self.workflow
    }
    /// Original request to query, including the saved digest and deadline.
    #[must_use]
    pub const fn binding(&self) -> &PeerBinding {
        &self.binding
    }

    fn new(
        workflow: &WorkflowId,
        task: &TaskRecord,
        generation: Option<u64>,
    ) -> Result<Self, RuntimeError> {
        let recovery = task
            .frozen
            .as_ref()
            .and_then(|s| s.peer.as_ref())
            .ok_or_else(|| {
                invalid("no verifiable peer binding; preserve the hold for independent review")
            })?;
        if recovery.dispute.is_some()
            || task.state != TaskState::Uncertain && recovery.resolution.is_none()
        {
            return Err(invalid(
                "peer observation requires uncertainty or an existing resolution",
            ));
        }
        Ok(Self {
            workflow: workflow.clone(),
            task: task.id.clone(),
            binding: recovery.binding.clone(),
            generation,
            attempts: recovery.attempts,
        })
    }
}

struct Command<'a> {
    actor: &'a str,
    key: &'a str,
    bytes: &'a [u8],
}

impl TaskRuntime {
    /// Select at most one due uncertain operation. This does not authorize submission.
    ///
    /// # Errors
    /// Refuses inconsistent recovery hints or a failed guarded read.
    pub fn next_peer_lookup(&self) -> Result<Option<PeerLookup>, RuntimeError> {
        let _guard = self
            .gate
            .lock()
            .map_err(|_| invalid("peer recovery gate unavailable"))?;
        let now = self.clock.now()?;
        let due = self
            .store
            .workflow_wakes(WorkflowWakeReason::Peer, now, None, 1)?;
        let Some(wake) = due.items.first() else {
            return Ok(None);
        };
        let workflow = self.control_workflow(&wake.workflow, None)?;
        let Some(task) = workflow
            .tasks
            .values()
            .find(|t| t.peer_due().is_some_and(|at| at <= now))
        else {
            return Err(invalid("peer wake differs from the original task"));
        };
        PeerLookup::new(&wake.workflow, task, None).map(Some)
    }

    /// Verify the generation and load the original target for a scoped lookup.
    ///
    /// # Errors
    /// Refuses stale, disputed, local and pre-binding operations.
    pub fn peer_lookup(
        &self,
        workflow: &WorkflowId,
        task: &TaskId,
        generation: u64,
    ) -> Result<PeerLookup, RuntimeError> {
        let row = self.attempt_workflow(workflow, task)?;
        if row.generation != generation {
            return Err(invalid("workflow changed before peer observation"));
        }
        PeerLookup::new(
            workflow,
            row.tasks
                .get(task)
                .ok_or_else(|| invalid("missing peer task"))?,
            Some(generation),
        )
    }

    /// Admit a scheduled observation without authorizing any new execution.
    ///
    /// # Errors
    /// Refuses a foreign dispatch or invalid terminal evidence.
    pub fn observe_peer(
        &self,
        target: &PeerLookup,
        proof: PeerObservationProof,
    ) -> Result<(), RuntimeError> {
        if target.generation.is_some() {
            return Err(invalid("manual lookup requires an authorized command"));
        }
        self.admit_peer(target, proof, None).map(|_| ())
    }

    /// Bind an operator's authenticated observation to an exact command receipt.
    ///
    /// # Errors
    /// Refuses stale decisions, conflicting keys and mismatched proof.
    pub fn reconcile_peer(
        &self,
        target: &PeerLookup,
        proof: PeerObservationProof,
        actor: &str,
        key: &str,
        transport: &[u8],
    ) -> Result<WorkflowCommandReceipt, RuntimeError> {
        if target.generation.is_none() {
            return Err(invalid("review the workflow before reconciliation"));
        }
        self.admit_peer(
            target,
            proof,
            Some(Command {
                actor,
                key,
                bytes: transport,
            }),
        )?
        .ok_or_else(|| invalid("peer reconciliation lost its receipt"))
    }

    fn admit_peer(
        &self,
        target: &PeerLookup,
        proof: PeerObservationProof,
        command: Option<Command<'_>>,
    ) -> Result<Option<WorkflowCommandReceipt>, RuntimeError> {
        let guard = self
            .gate
            .lock()
            .map_err(|_| invalid("peer recovery lock unavailable"))?;
        let mut acceptance = None;
        if let Some(command) = command {
            let canonical_request = admission::canonical_request(
                Some(&target.workflow),
                admission::canonical_transport_value(command.bytes)?,
            )?;
            if let Some(receipt) = self.replay(command.actor, command.key, &canonical_request)? {
                return Ok(Some(receipt));
            }
            acceptance = Some(WorkflowCommandAcceptance {
                actor: command.actor.into(),
                key: command.key.into(),
                canonical_request,
                reserved_action: None,
                result: serde_json::Value::Null,
            });
        }
        let mut workflow = self.attempt_workflow(&target.workflow, &target.task)?;
        if target.generation.is_some_and(|g| g != workflow.generation) {
            return Err(invalid("workflow changed during peer observation"));
        }
        let task = workflow
            .tasks
            .get(&target.task)
            .ok_or_else(|| invalid("missing peer task"))?;
        let now = self.clock.now()?;
        let actual = task
            .frozen
            .as_ref()
            .and_then(|s| s.peer.as_ref())
            .filter(|p| p.binding == target.binding)
            .ok_or_else(|| invalid("peer observation targets another operation"))?;
        if acceptance.is_none()
            && (actual.attempts != target.attempts || task.peer_due().is_none_or(|due| due > now))
        {
            return Ok(None);
        }
        duration::accrue(&mut workflow, now)?;
        let task = workflow
            .tasks
            .get_mut(&target.task)
            .ok_or_else(|| invalid("missing peer task"))?;
        let settled = proof::observe(task, proof, now, acceptance.is_none())?;
        let release = if settled {
            // A late planner response must never be enacted automatically.
            if task.definition.actions.is_some() {
                task.legacy_planner = true;
                let response = task
                    .effective_result()
                    .and_then(|result| result.outputs.get("model_response"))
                    .cloned();
                if task.state == TaskState::Completed || response.is_some() {
                    let start = task
                        .frozen
                        .as_ref()
                        .ok_or_else(|| invalid("missing planner start"))?;
                    workflow
                        .admissions
                        .entry(target.task.clone())
                        .or_insert_with(|| {
                            crate::ModelAdmission::pending(start.accepted_generation, response)
                        });
                }
                if let Some(proposal) = workflow.admissions.get_mut(&target.task) {
                    proposal.repair_allowed = false;
                }
            }
            task.frozen.as_ref().map(|s| s.dispatch.clone())
        } else {
            None
        };
        let expected = self.advance(&mut workflow)?;
        if let Some(acceptance) = &mut acceptance {
            workflow.decision_generation = workflow.generation;
            workflow.remember(&acceptance.actor, &acceptance.key);
            acceptance.result = admission::command_result(
                &workflow.id,
                workflow.generation,
                &std::collections::BTreeMap::new(),
            );
        }
        let manual = acceptance.is_some();
        let outcome = self.save(
            &workflow,
            Some(expected),
            acceptance.map(|a| (a, Vec::new())),
        )?;
        drop(guard);
        if let Some(dispatch) = release {
            // A release failure leaves the existing settlement wake armed.
            self.settle_dispatch(&dispatch)?;
        }
        if manual {
            admission::receipt(outcome).map(Some)
        } else {
            Ok(None)
        }
    }
}
