//! Method activation is an ordinary add-only edit with one extra transactional guard.
use super::{
    EditOrigin, TaskBatch, TaskChange, TaskId, TaskRuntime, WorkflowRecord,
    canonical_transport_value, invalid,
};
use crate::RuntimeError;
use milkdrift_persistence::{
    WorkflowCommandAcceptance, WorkflowCommandReceipt, method::MethodActivation,
};
use std::collections::BTreeMap;

impl TaskRuntime {
    /// Accept a fully authorized expansion and consume its queued use with the task commit.
    ///
    /// # Errors
    /// Refuses a stale workflow, changed use, invalid edits or insufficient capacity.
    pub fn activate_method(
        &self,
        activation: &MethodActivation,
        batch: TaskBatch,
        canonical: &[u8],
    ) -> Result<WorkflowCommandReceipt, RuntimeError> {
        let selection = &activation.selection;
        self.edit_request(
            selection.actor.as_str(),
            &selection.id,
            &selection.workflow,
            batch,
            Some(canonical_transport_value(canonical)?),
            EditOrigin::Method(activation),
        )
    }
}

pub(super) fn check(
    record: &WorkflowRecord,
    activation: &MethodActivation,
    batch: &TaskBatch,
) -> Result<(), RuntimeError> {
    let selection = &activation.selection;
    if record.pause.is_some()
        || record.steering.as_ref().is_some_and(|s| s.stopped)
        || selection.direction != record.steering.as_ref().map_or(0, |s| s.version)
        || selection.workflow != record.id
        || activation.receipt_key != selection.id
        || batch
            .changes
            .iter()
            .any(|change| !matches!(change, TaskChange::Add { .. }))
    {
        return Err(invalid(
            "Method activation requires the current direction, an unpaused workflow and only new tasks",
        ));
    }
    Ok(())
}

impl<'a> EditOrigin<'a> {
    pub(super) fn method(self) -> Option<&'a MethodActivation> {
        match self {
            Self::Method(activation) | Self::Assessment(_, _, Some(activation)) => Some(activation),
            _ => None,
        }
    }

    pub(super) fn bind_method(
        self,
        aliases: &BTreeMap<TaskId, TaskId>,
        generation: u64,
        acceptance: &mut WorkflowCommandAcceptance,
    ) -> Result<Option<MethodActivation>, RuntimeError> {
        let Some(source) = self.method() else {
            return Ok(None);
        };
        let mut origin = source.clone();
        origin.generation = generation;
        origin.aliases.clone_from(aliases);
        for export in origin.exports.values_mut() {
            export.task = aliases
                .get(&export.task)
                .ok_or_else(|| invalid("method export has no accepted producer"))?
                .clone();
        }
        let result = acceptance
            .result
            .as_object_mut()
            .ok_or_else(|| invalid("missing method receipt"))?;
        if let Self::Assessment(review, ..) = self {
            result.insert("review_source".into(), serde_json::to_value(review)?);
        }
        result.insert("method".into(),
        serde_json::json!({"use_id":origin.selection.id,"version":origin.selection.version,"exports":origin.exports}));
        Ok(Some(origin))
    }
}
