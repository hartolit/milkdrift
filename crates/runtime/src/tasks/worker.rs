//! Verify a worker's own start at one generation. A partial selection never
//! crosses this boundary as a workflow that could be saved.
use super::{
    TaskId, TaskRecord, TaskRuntime, TaskSelection, TaskState, WorkflowId, WorkflowLayout,
    WorkflowRecord, WorkflowSnapshot, activity, dispatch, entered_invocations, managed_executions,
    output_reservations, reports,
};
use crate::{ExecutionDispatch, RuntimeError};

pub(super) struct WorkerStart {
    pub(super) dispatch: ExecutionDispatch,
    pub(super) entered: bool,
    pub(super) has_clock: bool,
    pub(super) state: TaskState,
    pub(super) stop_requested: bool,
    pub(super) held: bool,
}

impl WorkflowRecord {
    pub(super) fn check_worker(&self, task: &TaskRecord) -> Result<(), RuntimeError> {
        reports::check_task(self, task)?;
        if let Some(start) = &task.frozen {
            dispatch::check(self, task, start)?;
        }
        Ok(())
    }
}

impl TaskRuntime {
    pub(super) fn worker_start(
        &self,
        id: &WorkflowId,
        task_id: &TaskId,
    ) -> Result<Option<WorkerStart>, RuntimeError> {
        self.guarded_read(id, |mut snapshot| {
            let (tasks, _) = self.select_tasks(
                id,
                snapshot.generation,
                snapshot.activity.task_count,
                TaskSelection::One(task_id),
            )?;
            let record = WorkflowRecord::read_document(
                snapshot.document.take(),
                WorkflowLayout::Current(tasks),
            )?;
            record.check_envelope(&snapshot)?;
            let Some(task) = record.tasks.get(task_id) else {
                return Ok(None);
            };
            record.check_worker(task)?;
            let Some(start) = &task.frozen else {
                return Ok(None);
            };
            check_proofs(&record, &snapshot, task_id, &start.dispatch)?;
            Ok(Some(WorkerStart {
                dispatch: start.dispatch.clone(),
                entered: start.entered,
                has_clock: start.execution_duration.is_some(),
                state: task.state,
                stop_requested: task.stop_requested,
                held: record.held(),
            }))
        })
        .map(Option::flatten)
    }
}

// Check the same projections as a complete read, restricted to this task
// and invocation. A sibling may contribute to totals but cannot own any
// part of this invocation's entry, output or managed execution proof.
fn check_proofs(
    record: &WorkflowRecord,
    snapshot: &WorkflowSnapshot,
    task: &TaskId,
    dispatch: &ExecutionDispatch,
) -> Result<(), RuntimeError> {
    let invocation = dispatch.request().invocation();
    let selected = activity(record)?;
    let total = &snapshot.activity;
    let (unentered, outputs) = output_reservations(record)?;
    if selected.active_starts > total.active_starts
        || selected.schedule && !total.schedule
        || selected.cancel && !total.cancel
        || selected.assess && !total.assess
        || unentered > snapshot.unentered_output_bytes
        || outputs.get(invocation) != snapshot.open_outputs.get(invocation)
        || snapshot
            .entered_invocations
            .iter()
            .filter(|id| *id == invocation)
            .ne(entered_invocations(record).iter())
        || snapshot
            .managed_executions
            .iter()
            .filter(|entry| &entry.task == task || &entry.invocation == invocation)
            .ne(managed_executions(record).iter())
    {
        return Err(RuntimeError::InvalidHistory(
            "worker start differs from its workflow proofs".into(),
        ));
    }
    Ok(())
}
