//! Report an altered decision at the read boundary without changing the
//! original task, receipt or source response used to verify it.
use super::{TaskId, WorkflowId};
use milkdrift_blueprint::TaskInputValue;
use milkdrift_persistence::{
    PersistenceError, StoredTaskPage, WorkflowAdmissionSelection, WorkflowCommandReceipt,
    WorkflowReader,
};
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) struct Admission<'a> {
    pub(super) store: &'a dyn WorkflowReader,
    pub(super) source: &'a TaskId,
    pub(super) name: &'a str,
    pub(super) value: Value,
}

impl WorkflowReader for Admission<'_> {
    fn workflow_closed_lineage(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        root: &TaskId,
    ) -> Result<u32, PersistenceError> {
        self.store
            .workflow_closed_lineage(workflow, generation, root)
    }

    fn workflow_expired_task(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        task: &TaskId,
    ) -> Result<Option<serde_json::Value>, PersistenceError> {
        self.store.workflow_expired_task(workflow, generation, task)
    }

    fn workflow_expired_tasks(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        after: Option<&TaskId>,
        limit: u16,
    ) -> Result<StoredTaskPage, PersistenceError> {
        self.store
            .workflow_expired_tasks(workflow, generation, after, limit)
    }

    fn workflow_admissions(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        selection: WorkflowAdmissionSelection<'_>,
    ) -> Result<BTreeMap<TaskId, Value>, PersistenceError> {
        let mut rows = self
            .store
            .workflow_admissions(workflow, generation, selection)?;
        if let Some(fields) = rows.get_mut(self.source).and_then(Value::as_object_mut) {
            fields.insert(self.name.into(), self.value.clone());
        }
        Ok(rows)
    }

    fn workflow_inputs(
        &self,
        workflow: &WorkflowId,
        generation: u64,
    ) -> Result<BTreeMap<String, TaskInputValue>, PersistenceError> {
        self.store.workflow_inputs(workflow, generation)
    }

    fn workflow_tasks(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        after: Option<&TaskId>,
        limit: u16,
    ) -> Result<StoredTaskPage, PersistenceError> {
        self.store
            .workflow_tasks(workflow, generation, after, limit)
    }

    fn workflow_receipt(
        &self,
        actor: &str,
        key: &str,
    ) -> Result<Option<WorkflowCommandReceipt>, PersistenceError> {
        self.store.workflow_receipt(actor, key)
    }
}
