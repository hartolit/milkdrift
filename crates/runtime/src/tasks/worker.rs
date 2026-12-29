//! Verify a worker's own start at one generation. A partial selection never
//! crosses this boundary as a workflow that could be saved.
use super::{
    ProofScope, TaskId, TaskRecord, TaskRuntime, TaskSelection, TaskState, WorkflowId,
    WorkflowLayout, WorkflowRecord, WorkflowSnapshot, activity, dispatch, reports,
};
use crate::{ExecutionDispatch, RuntimeError};
use milkdrift_capability::ResolvedCapabilitySnapshot;

pub(super) struct WorkerStart {
    pub(super) dispatch: ExecutionDispatch,
    pub(super) entered: bool,
    pub(super) has_clock: bool,
    pub(super) state: TaskState,
    pub(super) stop_requested: bool,
    pub(super) held: bool,
    pub(super) permitted: bool,
}

impl WorkflowRecord {
    pub(super) fn permits_descriptor(
        &self,
        id: &TaskId,
        selected: &ResolvedCapabilitySnapshot,
    ) -> bool {
        self.check_descriptor(id, selected).is_ok()
    }

    pub(super) fn check_descriptor(
        &self,
        id: &TaskId,
        selected: &ResolvedCapabilitySnapshot,
    ) -> Result<(), &'static str> {
        if self
            .reviewing(id)
            .is_some_and(|(check, p)| !p.may_enter() || !p.proven(self.steering.as_ref(), check))
        {
            return Err("the ongoing assessment no longer permits this review");
        }
        if let Some(direction) = &self.steering {
            if !self.permits_task(id) {
                return Err("the current direction excludes this task");
            }
            direction.check_executor(selected)?;
        }
        Ok(())
    }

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
                permitted: record.permits_descriptor(task_id, start.dispatch.resolution()),
            }))
        })
        .map(Option::flatten)
    }
}

// The guarded row read checks the durable invocation proof even after
// settlement. Only this task can contribute its open entry, output credit
// or managed selection to the workflow totals.
fn check_proofs(
    record: &WorkflowRecord,
    snapshot: &WorkflowSnapshot,
    task: &TaskId,
    dispatch: &ExecutionDispatch,
) -> Result<(), RuntimeError> {
    let invocation = dispatch.request().invocation();
    let selected = activity(record)?;
    let total = &snapshot.activity;
    let proofs = ProofScope::Open.project(record)?;
    if selected.active_starts > total.active_starts
        || selected.schedule && !total.schedule
        || selected.cancel && !total.cancel
        || selected.assess && !total.assess
        || proofs.unentered_bytes > snapshot.unentered_output_bytes
        || proofs.open_outputs.get(invocation) != snapshot.open_outputs.get(invocation)
        || snapshot
            .entered_invocations
            .iter()
            .filter(|id| *id == invocation)
            .ne(proofs.entered.iter())
        || snapshot
            .managed_executions
            .iter()
            .filter(|entry| &entry.task == task || &entry.invocation == invocation)
            .ne(proofs.managed.iter())
    {
        return Err(RuntimeError::InvalidHistory(
            "worker start differs from its workflow proofs".into(),
        ));
    }
    Ok(())
}
