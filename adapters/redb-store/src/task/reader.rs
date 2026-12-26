//! One read transaction pins all rows for offline projection. Online
//! callers instead guard each page and point read with a generation.
use super::{
    PersistenceError, RedbStore, StoredTaskPage, TASK_HEADERS, TASK_RECEIPTS, TaskId,
    TaskInputValue, WorkflowCommandReceipt, WorkflowId, checked_receipt, decisions, error, inputs,
    read_inputs, receipt_key, references, retention, rows,
};
use milkdrift_persistence::{WorkflowAdmissionSelection, WorkflowReader};

impl WorkflowReader for RedbStore {
    fn workflow_expired_task(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        task: &TaskId,
    ) -> Result<Option<serde_json::Value>, PersistenceError> {
        if let Some(traffic) = &self.traffic {
            traffic.tasks(1);
        }
        TaskRead::new(self.database())?.workflow_expired_task(workflow, generation, task)
    }

    fn workflow_expired_tasks(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        after: Option<&TaskId>,
        limit: u16,
    ) -> Result<StoredTaskPage, PersistenceError> {
        let page = TaskRead::new(self.database())?
            .workflow_expired_tasks(workflow, generation, after, limit)?;
        if let Some(traffic) = &self.traffic {
            traffic.tasks(page.items.len());
        }
        Ok(page)
    }

    fn workflow_closed_lineage(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        root: &TaskId,
    ) -> Result<u32, PersistenceError> {
        TaskRead::new(self.database())?.workflow_closed_lineage(workflow, generation, root)
    }

    fn workflow_admissions(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        selection: WorkflowAdmissionSelection<'_>,
    ) -> Result<std::collections::BTreeMap<TaskId, serde_json::Value>, PersistenceError> {
        TaskRead::new(self.database())?.workflow_admissions(workflow, generation, selection)
    }

    fn workflow_inputs(
        &self,
        workflow: &WorkflowId,
        generation: u64,
    ) -> Result<std::collections::BTreeMap<String, TaskInputValue>, PersistenceError> {
        TaskRead::new(self.database())?.workflow_inputs(workflow, generation)
    }

    fn workflow_tasks(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        after: Option<&TaskId>,
        limit: u16,
    ) -> Result<StoredTaskPage, PersistenceError> {
        let page =
            TaskRead::new(self.database())?.workflow_tasks(workflow, generation, after, limit)?;
        if let Some(traffic) = &self.traffic {
            traffic.tasks(page.items.len());
        }
        Ok(page)
    }

    fn workflow_receipt(
        &self,
        actor: &str,
        key: &str,
    ) -> Result<Option<WorkflowCommandReceipt>, PersistenceError> {
        TaskRead::new(self.database())?.workflow_receipt(actor, key)
    }
}

// Offline indexing pins the staged rows for the entire projection. Use the same
// guarded reads as online operations without giving the projector a write handle.
pub(super) struct TaskRead(pub(super) redb::ReadTransaction);

impl TaskRead {
    pub(super) fn new(db: &redb::Database) -> Result<Self, PersistenceError> {
        Ok(Self(db.begin_read().map_err(error::redb)?))
    }
}

impl WorkflowReader for TaskRead {
    fn workflow_expired_task(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        task: &TaskId,
    ) -> Result<Option<serde_json::Value>, PersistenceError> {
        retention::get(&self.0, workflow, generation, task)
    }

    fn workflow_expired_tasks(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        after: Option<&TaskId>,
        limit: u16,
    ) -> Result<StoredTaskPage, PersistenceError> {
        retention::page(&self.0, workflow, generation, after, limit)
    }

    fn workflow_closed_lineage(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        root: &TaskId,
    ) -> Result<u32, PersistenceError> {
        references::lineages::read(&self.0, workflow, generation, root)
    }

    fn workflow_admissions(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        selection: WorkflowAdmissionSelection<'_>,
    ) -> Result<std::collections::BTreeMap<TaskId, serde_json::Value>, PersistenceError> {
        decisions::read(&self.0, workflow, generation, selection)
    }

    fn workflow_inputs(
        &self,
        workflow: &WorkflowId,
        generation: u64,
    ) -> Result<std::collections::BTreeMap<String, TaskInputValue>, PersistenceError> {
        rows::guard(&self.0, workflow, generation)?;
        let snapshot = inputs::snapshot(&self.0, workflow)?;
        if snapshot.generation != generation {
            return Err(error::corruption(
                "workflow input generation differs from header",
            ));
        }
        read_inputs(&self.0, &snapshot)
    }

    fn workflow_tasks(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        after: Option<&TaskId>,
        limit: u16,
    ) -> Result<StoredTaskPage, PersistenceError> {
        rows::page(&self.0, workflow, generation, after, limit)
    }

    fn workflow_receipt(
        &self,
        actor: &str,
        key: &str,
    ) -> Result<Option<WorkflowCommandReceipt>, PersistenceError> {
        let key = receipt_key(actor, key)?;
        let table = self.0.open_table(TASK_RECEIPTS).map_err(error::redb)?;
        table
            .get(key.as_str())
            .map_err(error::redb)?
            .map(|bytes| {
                let headers = self.0.open_table(TASK_HEADERS).map_err(error::redb)?;
                checked_receipt(&headers, &key, bytes.value())
            })
            .transpose()
    }
}
