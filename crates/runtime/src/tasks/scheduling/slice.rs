//! A turn shares one allowance across workflows. A saved prefix has no
//! execution authority. Reopening its generation either completes the
//! selection or discards it in favor of the newer durable wake.
use super::{SCHEDULING_ROWS, invalid};
use crate::tasks::{
    SchedulingCursor, TaskId, TaskRuntime, TaskState, WorkflowId, WorkflowLayout, WorkflowRecord,
    WorkflowTasks, selection::PartialSelection,
};
use crate::{ExecutionDispatch, RuntimeError};
use milkdrift_persistence::{
    MAX_WORKFLOW_DOCUMENT_BYTES, SchedulingBudget, SchedulingRead, StoredTaskPage, TimestampMillis,
    WorkflowWake, WorkflowWakeReason,
};
use std::collections::BTreeSet;

pub(super) fn with_budget<T>(deadline: bool, select: impl FnOnce(&mut SchedulingBudget) -> T) -> T {
    // A guarded task projection can repeat the current definition in the
    // frozen start. Allow the workflow envelope and restored field names
    // alongside the two copies, even for the first row after conversion.
    let max_rows = usize::from(SCHEDULING_ROWS);
    let max_bytes = 2 * MAX_WORKFLOW_DOCUMENT_BYTES as u64 + 4 * 1024 * 1024;
    let mut budget = SchedulingBudget::new(max_rows, max_bytes);
    let result = select(&mut budget);
    // Measure the actual debits, including work discarded on a stale read.
    // The selection has released the runtime locks before tracing runs.
    tracing::debug!(
        target: "milkdrift::workflow_cost",
        kind = "selection",
        deadline,
        rows = (max_rows - budget.rows()) as u64,
        bytes = max_bytes - budget.bytes(),
        max_rows = max_rows as u64,
        max_bytes,
    );
    result
}

impl TaskRuntime {
    pub(super) fn deliver_pending(
        &self,
        pending: &mut Vec<ExecutionDispatch>,
        maximum: u16,
        budget: &mut SchedulingBudget,
    ) -> Result<Vec<ExecutionDispatch>, RuntimeError> {
        let mut dispatches = Vec::new();
        let mut checked = 0_usize;
        // A prior tick can fail after committing an earlier start or lose
        // a commit reply. Drain only the checked prefix, and only after all
        // of its reads succeed. A storage error retains even that prefix.
        for dispatch in pending.iter().take(usize::from(maximum)) {
            let id = WorkflowId::new(dispatch.run().as_str()).map_err(invalid)?;
            let task = TaskId::new(dispatch.node().as_str()).map_err(invalid)?;
            let SchedulingRead::Ready(snapshot) = self.store.scheduling_snapshot(&id, budget)?
            else {
                break;
            };
            let mut snapshot = snapshot
                .filter(|value| value.workflow == id)
                .ok_or_else(|| invalid("missing workflow for a pending start"))?;
            let SchedulingRead::Ready(value) =
                self.store
                    .scheduling_task(&id, snapshot.generation, &task, budget)?
            else {
                break;
            };
            let mut rows = WorkflowTasks::default();
            rows.append_page(
                StoredTaskPage {
                    items: value.map(|row| (task.clone(), row)).into_iter().collect(),
                    next: None,
                },
                snapshot.activity.task_count,
            )?;
            rows.check_starts(snapshot.updated_at, false)?;
            let record = WorkflowRecord::read_document(
                snapshot.document.take(),
                WorkflowLayout::Current(rows),
            )?;
            record.check_envelope(&snapshot)?;
            if let Some(task) = record.tasks.get(&task) {
                record.check_worker(task)?;
                if task.state == TaskState::Running
                    && task.frozen.as_ref().is_some_and(|frozen| {
                        frozen.dispatch == *dispatch
                            && !frozen.entered
                            && frozen.execution_duration.is_none()
                    })
                {
                    dispatches.push(dispatch.clone());
                }
            }
            checked = checked
                .checked_add(1)
                .ok_or_else(|| invalid("pending start count overflow"))?;
        }
        pending.drain(..checked);
        Ok(dispatches)
    }

    pub(super) fn wake_page(
        &self,
        reason: WorkflowWakeReason,
        through: TimestampMillis,
        after: Option<&(TimestampMillis, WorkflowId)>,
        partial: Option<&PartialSelection>,
        maximum: u16,
    ) -> Result<Vec<WorkflowWake>, RuntimeError> {
        let mut wakes = Vec::new();
        if let Some(progress) = partial {
            wakes.push(progress.wake.clone());
        }
        let limit = maximum
            .checked_sub(u16::from(partial.is_some()))
            .ok_or_else(|| invalid("scheduler exceeded its wake bound"))?;
        if limit != 0 {
            let mut page = self.store.workflow_wakes(reason, through, after, limit)?;
            if page.items.is_empty() && after.is_some() {
                page = self.store.workflow_wakes(reason, through, None, limit)?;
            }
            wakes.extend(
                page.items.into_iter().filter(|wake| {
                    partial.is_none_or(|saved| saved.wake.workflow != wake.workflow)
                }),
            );
        }
        Ok(wakes)
    }

    pub(super) fn deadlines(
        &self,
        maximum: u16,
        partial: &mut Option<PartialSelection>,
        budget: &mut SchedulingBudget,
    ) -> Result<(), RuntimeError> {
        let now = self.clock.now()?;
        let due = self.wake_page(
            WorkflowWakeReason::Deadline,
            now,
            None,
            partial.as_ref(),
            maximum,
        )?;
        for wake in due {
            let selected = match self.scheduling_selection(&wake, now, 0, 0, budget, partial)? {
                SchedulingRead::Ready(Some(selected)) => selected,
                SchedulingRead::Ready(None) => continue,
                SchedulingRead::Exhausted => break,
            };
            let mut workflow = selected.record;
            self.observe_duration(&mut workflow, self.clock.now()?)?;
            if workflow.generation == wake.generation {
                // Conservative converted deadlines need an exact projection
                // even if there is no entered clock or elapsed time.
                let expected = self.advance(&mut workflow)?;
                self.save(&workflow, Some(expected), None)?;
            }
        }
        Ok(())
    }

    pub(super) fn observe_open(
        &self,
        open: &[WorkflowWake],
        scheduled: &BTreeSet<&WorkflowId>,
        cursor: &mut SchedulingCursor,
        budget: &mut SchedulingBudget,
    ) -> Result<(), RuntimeError> {
        for wake in open {
            cursor.recovery_after = Some((wake.due, wake.workflow.clone()));
            if scheduled.contains(&wake.workflow) {
                cursor.recovery_partial = None;
                continue;
            }
            match self.scheduling_selection(
                wake,
                wake.due,
                0,
                0,
                budget,
                &mut cursor.recovery_partial,
            )? {
                SchedulingRead::Ready(Some(mut selected)) => {
                    self.observe_duration(&mut selected.record, self.clock.now()?)?;
                }
                SchedulingRead::Ready(None) => {}
                SchedulingRead::Exhausted => break,
            }
        }
        Ok(())
    }
}
