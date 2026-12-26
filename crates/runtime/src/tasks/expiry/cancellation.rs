//! A stop can still be queued or awaiting its adapter reply when a terminal
//! report wins the race and the task's detail later expires.
use super::{
    CompactTask, MAX_EXPIRED_TASK_BYTES, RuntimeError, TaskRuntime, WorkIndex, WorkflowId,
    WorkflowLayout, WorkflowRecord, WorkflowTasks, invalid,
};
use crate::CancellationDispatch;

impl TaskRuntime {
    // The caller holds the transition guard and found no detail row. Only
    // settlement of this exact start can retire the outstanding request.
    pub(in crate::tasks) fn verify_expired_cancellation(
        &self,
        workflow: &WorkflowId,
        dispatch: &CancellationDispatch,
    ) -> Result<(), RuntimeError> {
        self.guarded_read(workflow, |mut snapshot| {
            let id = dispatch.task();
            if snapshot.activity.expired_tasks == 0 || WorkIndex::read(&snapshot)?.protects(id) {
                return Err(invalid());
            }
            let record = WorkflowRecord::read_document(
                snapshot.document.take(),
                WorkflowLayout::Current(WorkflowTasks::default()),
            )?;
            record.check_envelope(&snapshot)?;
            let value = self
                .store
                .workflow_expired_task(workflow, record.generation, id)?
                .ok_or_else(invalid)?;
            if serde_json::to_vec(&value)?.len() > MAX_EXPIRED_TASK_BYTES {
                return Err(invalid());
            }
            let compact: CompactTask = serde_json::from_value(value)?;
            compact.check(&record)?;
            let start = compact.start.ok_or_else(invalid)?;
            if record.id.as_str() != dispatch.run().as_str()
                || &compact.id != id
                || &start.attempt != dispatch.attempt()
                || &start.invocation != dispatch.request().invocation()
                || record.admissions.contains_key(id)
            {
                return Err(invalid());
            }
            Ok(())
        })?
        .ok_or_else(invalid)
    }
}
