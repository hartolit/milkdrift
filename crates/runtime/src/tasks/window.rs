//! An authorized read can project a single task or a bounded page. Keep partial
//! results distinct from the complete records consumed by execution and edits.
use super::{
    ModelAdmission, TaskId, TaskInputValue, TaskRuntime, WorkflowId, WorkflowLimits, WorkflowPause,
    WorkflowRecord, WorkflowSnapshot, WorkflowTasks,
};
use crate::RuntimeError;
use milkdrift_persistence::{StoredTaskPage, WorkflowHeader};
use std::collections::BTreeMap;

/// Select a single task or an identity-ordered window within one workflow.
#[derive(Clone, Copy)]
pub enum TaskSelection<'a> {
    /// An absent task yields an empty window.
    One(&'a TaskId),
    /// Read up to 200 rows after an optional exclusive identity.
    Page {
        /// Exclusive identity from the previous page.
        after: Option<&'a TaskId>,
        /// Maximum number of rows before the byte bound.
        limit: u16,
    },
}

/// Read-only projection. Callers must check scope before reading and independently
/// authorize the artifacts referenced by tasks, inputs and model responses.
pub struct TaskWindow {
    /// Workflow identity, totals and current public state.
    pub header: WorkflowHeader,
    /// Only the tasks selected at this generation.
    pub tasks: WorkflowTasks,
    /// Last returned identity when the requested page has a continuation.
    pub next: Option<TaskId>,
    /// Current inputs available to queued tasks.
    pub inputs: BTreeMap<String, TaskInputValue>,
    /// Current policy limits.
    pub limits: WorkflowLimits,
    /// User pause, independent of policy waits.
    pub pause: Option<WorkflowPause>,
    /// Cumulative admissions including removed tasks.
    pub admitted_tasks: u32,
    /// Cumulative accepted model batches.
    pub admitted_model_batches: u32,
    /// Current rejection count.
    pub rejected_responses: u32,
    /// Cumulative elapsed execution.
    pub active_execution_ms: u64,
    /// Decisions for the selected sources or their origin.
    pub admissions: BTreeMap<TaskId, ModelAdmission>,
}

impl TaskRuntime {
    pub(super) fn guarded_read<T>(
        &self,
        id: &WorkflowId,
        read: impl Fn(WorkflowSnapshot) -> Result<T, RuntimeError>,
    ) -> Result<Option<T>, RuntimeError> {
        // A writer may advance between the header and a task page. Discard
        // the partial read in that case. Commands keep their original guard.
        let mut retries = 2;
        loop {
            let Some(snapshot) = self.store.workflow(id)? else {
                return Ok(None);
            };
            if &snapshot.workflow != id {
                return Err(RuntimeError::InvalidHistory(
                    "workflow identity mismatch".into(),
                ));
            }
            match read(snapshot) {
                Err(RuntimeError::Persistence(
                    milkdrift_persistence::PersistenceError::WorkflowGenerationConflict { .. },
                )) if retries > 0 => {
                    retries -= 1;
                }
                result => return result.map(Some),
            }
        }
    }

    /// Read a task or page and the workflow facts needed to present it.
    ///
    /// # Errors
    /// Refuses inconsistent metadata, invalid selected tasks and persistent races.
    pub fn task_window(
        &self,
        id: &WorkflowId,
        selection: TaskSelection<'_>,
    ) -> Result<Option<TaskWindow>, RuntimeError> {
        self.guarded_read(id, |snapshot| self.window(snapshot, selection))
    }

    fn window(
        &self,
        mut snapshot: WorkflowSnapshot,
        selection: TaskSelection<'_>,
    ) -> Result<TaskWindow, RuntimeError> {
        let id = &snapshot.workflow;
        let generation = snapshot.generation;
        let page = match selection {
            TaskSelection::One(task) => StoredTaskPage {
                items: self
                    .store
                    .workflow_task(id, generation, task)?
                    .map(|value| (task.clone(), value))
                    .into_iter()
                    .collect(),
                next: None,
            },
            TaskSelection::Page { after, limit } => {
                self.store.workflow_tasks(id, generation, after, limit)?
            }
        };
        let mut tasks = WorkflowTasks::default();
        let next = tasks.append_page(page, snapshot.activity.task_count)?;
        if let TaskSelection::Page { after, limit } = selection
            && (tasks.len() > usize::from(limit)
                || tasks
                    .keys()
                    .next()
                    .is_some_and(|first| after.is_some_and(|prev| first <= prev))
                || after.is_none()
                    && next.is_none()
                    && u32::try_from(tasks.len()).ok() != Some(snapshot.activity.task_count))
        {
            return Err(RuntimeError::InvalidHistory("invalid task window".into()));
        }
        let mut record = WorkflowRecord::read_envelope(self.store.as_ref(), &mut snapshot, tasks)?;
        record.admissions.retain(|source, admission| {
            record.tasks.contains_key(source)
                || matches!(selection, TaskSelection::One(task) if admission.aliases.values().any(|id| id == task))
        });
        Ok(TaskWindow {
            header: WorkflowHeader {
                workflow: record.id,
                generation,
                title: record.title,
                description: record.description,
                document_version: Some(u64::from(record.schema_version)),
                updated_at: record.updated_at,
                activity: snapshot.activity,
            },
            tasks: record.tasks,
            next,
            limits: record.limits,
            inputs: record.inputs,
            pause: record.pause,
            admitted_tasks: record.admitted_tasks,
            admitted_model_batches: record.admitted_model_batches,
            rejected_responses: record.rejected_responses,
            active_execution_ms: record.active_execution_ms,
            admissions: record.admissions,
        })
    }
}
