//! Preserve the exact public request so retries can return the original decision even after defaults change.
use super::{
    BTreeMap, RuntimeError, TaskBatch, TaskId, TaskRuntime, WorkflowCommandReceipt, WorkflowCreate,
    WorkflowId, invalid,
};
use milkdrift_persistence::WorkflowCommitOutcome;
pub(in crate::tasks) fn command_result(
    workflow: &WorkflowId,
    generation: u64,
    aliases: &BTreeMap<TaskId, TaskId>,
) -> serde_json::Value {
    serde_json::json!({"workflow_id":workflow,"generation":generation,"aliases":aliases})
}

impl TaskRuntime {
    /// Fetch the original acceptance so control can authorize the recorded workflow
    /// before exposing either a result or a conflict.
    ///
    /// # Errors
    /// Returns malformed identity and receipt storage failures.
    pub fn workflow_receipt(
        &self,
        actor: &str,
        key: &str,
    ) -> Result<Option<WorkflowCommandReceipt>, RuntimeError> {
        Ok(self.store.workflow_receipt(actor, key)?)
    }

    /// Validate the original public request before applying defaults. If control
    /// found a readable receipt, compare the exact envelope and destination.
    ///
    /// # Errors
    /// Refuses noncanonical envelopes and conflicting reuse.
    pub fn verify_exact(
        receipt: Option<&WorkflowCommandReceipt>,
        workflow: Option<&WorkflowId>,
        canonical_transport: &[u8],
    ) -> Result<(), RuntimeError> {
        let identity = canonical_transport_value(canonical_transport)?;
        if let Some(saved) = receipt {
            compare_receipt(saved, &canonical_request(workflow, identity)?)?;
        }
        Ok(())
    }

    /// Compare a typed edit without applying the public transport envelope's byte bound.
    ///
    /// # Errors
    /// Returns canonical encoding or conflicting request reuse failures.
    pub fn verify_edit(
        receipt: &WorkflowCommandReceipt,
        workflow: &WorkflowId,
        batch: &TaskBatch,
    ) -> Result<(), RuntimeError> {
        compare_receipt(
            receipt,
            &canonical_request(Some(workflow), serde_json::to_value(batch)?)?,
        )
    }

    /// Compare a typed creation before resolving its current project defaults.
    ///
    /// # Errors
    /// Returns canonical encoding or conflicting request reuse failures.
    pub fn verify_create(
        receipt: &WorkflowCommandReceipt,
        request: &WorkflowCreate,
    ) -> Result<(), RuntimeError> {
        compare_receipt(
            receipt,
            &canonical_request(None, serde_json::to_value(request)?)?,
        )
    }

    pub(in crate::tasks) fn replay(
        &self,
        actor: &str,
        key: &str,
        request: &[u8],
    ) -> Result<Option<WorkflowCommandReceipt>, RuntimeError> {
        let receipt = self.workflow_receipt(actor, key)?;
        if let Some(saved) = &receipt {
            compare_receipt(saved, request)?;
        }
        Ok(receipt)
    }
}
fn compare_receipt(receipt: &WorkflowCommandReceipt, request: &[u8]) -> Result<(), RuntimeError> {
    if receipt.acceptance.canonical_request != request {
        return Err(
            milkdrift_persistence::PersistenceError::WorkflowIdempotencyConflict {
                actor: receipt.acceptance.actor.clone(),
                key: receipt.acceptance.key.clone(),
            }
            .into(),
        );
    }
    Ok(())
}

pub(in crate::tasks) fn canonical_transport_value(
    bytes: &[u8],
) -> Result<serde_json::Value, RuntimeError> {
    if bytes.is_empty() || bytes.len() > 1_000_000 {
        return Err(invalid(
            "canonical public request exceeds its bounded receipt allowance",
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(bytes)?;
    if !value.is_object() || serde_json::to_vec(&value)? != bytes {
        return Err(invalid("public request must be a canonical JSON object"));
    }
    Ok(value)
}

pub(in crate::tasks) fn canonical_request(
    workflow: Option<&WorkflowId>,
    request: serde_json::Value,
) -> Result<Vec<u8>, RuntimeError> {
    match workflow {
        Some(workflow) => canonical_edit(workflow, &request),
        None => Ok(serde_json::to_vec(
            &serde_json::json!({"operation":"create_workflow","request":request}),
        )?),
    }
}

pub(super) fn canonical_edit(
    workflow: &WorkflowId,
    request: &serde_json::Value,
) -> Result<Vec<u8>, RuntimeError> {
    Ok(serde_json::to_vec(
        &serde_json::json!({"operation":"edit_workflow","workflow":workflow,"batch":request}),
    )?)
}

pub(in crate::tasks) fn receipt(
    outcome: WorkflowCommitOutcome,
) -> Result<WorkflowCommandReceipt, RuntimeError> {
    match outcome {
        WorkflowCommitOutcome::Applied(Some(receipt)) | WorkflowCommitOutcome::Replay(receipt) => {
            Ok(receipt)
        }
        WorkflowCommitOutcome::Applied(None) => Err(RuntimeError::InvalidHistory(
            "external task acceptance omitted its receipt".into(),
        )),
    }
}
