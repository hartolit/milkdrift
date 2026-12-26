//! A stop can race with preparation or terminal evidence. Discovery supplies
//! coordinates only. The cancellation worker rechecks them before acting.

use super::{
    FrozenTaskStart, TaskId, TaskRecord, TaskRuntime, TaskSelection, TaskState, WorkflowId,
    WorkflowLayout, WorkflowRecord, WorkflowTasks, index::WorkIndex,
};
use crate::{CancellationDispatch, EffectAction, RuntimeError};
use milkdrift_capability::{CancellationRequest, InvocationId};
use milkdrift_persistence::{TimestampMillis, WorkflowWakeReason};
use std::cell::Cell;

const SCAN_LIMIT: u16 = 200;

#[derive(Default)]
pub(super) struct CancellationCursor {
    // Continue here once the partially scanned workflow, if any, is complete.
    after_workflow: Option<(TimestampMillis, WorkflowId)>,
    // First unexamined identity. A failed last lookup can leave the entire
    // workflow for the next poll, even when there was no previous task.
    resume: Option<(WorkflowId, TaskId)>,
}

pub(super) fn pending_cancellation(task: &TaskRecord) -> Option<&FrozenTaskStart> {
    task.frozen
        .as_ref()
        .filter(|_| task.stop_requested && !task.cancellation_sent && !task.state.is_settled())
}

fn matches_dispatch(frozen: &FrozenTaskStart, dispatch: &CancellationDispatch) -> bool {
    let execution = &frozen.dispatch;
    execution.run() == dispatch.run()
        && execution.node().as_str() == dispatch.task().as_str()
        && execution.attempt() == dispatch.attempt()
        && execution.request().invocation() == dispatch.request().invocation()
}

fn cancellation_action(
    record: &WorkflowRecord,
    task: &TaskRecord,
    invocation: &InvocationId,
) -> Result<Option<EffectAction>, RuntimeError> {
    record.check_worker(task)?;
    let Some(frozen) = pending_cancellation(task) else {
        return Ok(None);
    };
    let execution = &frozen.dispatch;
    if execution.request().invocation() != invocation {
        return Err(RuntimeError::InvalidHistory(
            "indexed stop names a different invocation from its frozen start".into(),
        ));
    }
    let request = CancellationRequest::new(invocation.clone(), 1, "authorized task stop request")
        .map_err(invalid)?;
    Ok(Some(EffectAction::Cancel(CancellationDispatch::new(
        execution.run().clone(),
        task.id.clone(),
        execution.attempt().clone(),
        request,
    ))))
}

impl TaskRuntime {
    /// Selects up to `maximum` requests for the separate cancellation worker.
    /// One poll checks up to 200 stop keys and reads at most 200 task rows,
    /// including retries. Only open starts with an indexed stop need a row
    /// read to check whether the adapter has already acknowledged the request.
    /// Keep polling after an empty result. A stop can lie beyond this page.
    ///
    /// # Errors
    /// Refuses a zero maximum, malformed stop coordinates and failed storage reads.
    pub fn cancellation_actions(&self, maximum: u16) -> Result<Vec<EffectAction>, RuntimeError> {
        if maximum == 0 {
            return Err(invalid("cancellation action bound must be positive"));
        }
        let mut cursor = self
            .cancellation_cursor
            .lock()
            .map_err(|_| invalid("cancellation discovery lock unavailable"))?;
        let mut actions = Vec::new();
        let mut remaining = SCAN_LIMIT;
        if let Some((workflow, task)) = &cursor.resume {
            let next = self.scan_cancellations(
                workflow,
                Some(task),
                maximum,
                &mut remaining,
                &mut actions,
            )?;
            cursor.resume = next.map(|id| (workflow.clone(), id));
            if cursor.resume.is_some()
                || cursor.after_workflow.is_none()
                || remaining == 0
                || actions.len() == usize::from(maximum)
            {
                return Ok(actions);
            }
        }

        let page = self.store.workflow_wakes(
            WorkflowWakeReason::Cancel,
            self.clock.now()?,
            cursor.after_workflow.as_ref(),
            SCAN_LIMIT,
        )?;
        let mut headers = page.items.into_iter().peekable();
        while let Some(header) = headers.next() {
            let next = self.scan_cancellations(
                &header.workflow,
                None,
                maximum,
                &mut remaining,
                &mut actions,
            )?;
            if next.is_some() || remaining == 0 || actions.len() == usize::from(maximum) {
                cursor.after_workflow = (headers.peek().is_some() || page.next.is_some())
                    .then(|| (header.due, header.workflow.clone()));
                cursor.resume = next.map(|id| (header.workflow, id));
                return Ok(actions);
            }
        }
        cursor.after_workflow = page.next;
        Ok(actions)
    }

    fn scan_cancellations(
        &self,
        workflow: &WorkflowId,
        from: Option<&TaskId>,
        maximum: u16,
        remaining: &mut u16,
        actions: &mut Vec<EffectAction>,
    ) -> Result<Option<TaskId>, RuntimeError> {
        // A report can advance the generation between point reads. Retry from
        // the same identity, discarding the partial actions but charging every
        // lookup, including the one that found the generation conflict.
        let remaining = Cell::from_mut(remaining);
        let slots = usize::from(maximum)
            .checked_sub(actions.len())
            .ok_or_else(|| invalid("cancellation scan exceeded its action bound"))?;
        let Some((selected, next)) = self.guarded_read(workflow, |mut snapshot| {
            let index = WorkIndex::read(&snapshot)?;
            let record = WorkflowRecord::read_document(
                snapshot.document.take(),
                WorkflowLayout::Current(WorkflowTasks::default()),
            )?;
            record.check_envelope(&snapshot)?;
            let mut selected = Vec::new();
            if !snapshot.activity.cancel {
                return Ok((selected, None));
            }
            for (id, invocation) in index.requested_stops(from) {
                if remaining.get() == 0 || selected.len() == slots {
                    return Ok((selected, Some(id.clone())));
                }
                remaining.set(remaining.get() - 1);
                let (rows, _) = self.select_tasks(
                    workflow,
                    snapshot.generation,
                    snapshot.activity.task_count,
                    TaskSelection::One(id),
                )?;
                rows.check_starts(record.updated_at, false)?;
                let task = rows.get(id).ok_or_else(|| {
                    RuntimeError::InvalidHistory("indexed stop has no task row".into())
                })?;
                if let Some(action) = cancellation_action(&record, task, invocation)? {
                    selected.push(action);
                }
            }
            Ok((selected, None))
        })?
        else {
            return Ok(None);
        };
        actions.extend(selected);
        Ok(next)
    }

    /// Dispatches a pending stop for the exact task and invocation selected by
    /// [`Self::cancellation_actions`]. Settled and obsolete requests have no effect.
    /// If task detail has expired, compact settlement evidence must still
    /// identify this attempt and invocation.
    ///
    /// # Errors
    /// Returns storage, ownership or cleanup failures. An adapter failure leaves
    /// an unsettled task uncertain and retains its execution allowance.
    pub fn execute_cancellation(
        &self,
        dispatch: &CancellationDispatch,
    ) -> Result<(), RuntimeError> {
        let workflow = WorkflowId::new(dispatch.run().as_str()).map_err(invalid)?;
        let id = dispatch.task();
        let guard = self
            .gate
            .lock()
            .map_err(|_| invalid("task cancellation lock unavailable"))?;
        let rows = self
            .task_rows(&workflow, None, TaskSelection::One(id))?
            .ok_or_else(|| RuntimeError::InvalidCommand("workflow does not exist".into()))?;
        let Some(task) = rows.tasks.get(id) else {
            return self.verify_expired_cancellation(&workflow, dispatch);
        };
        let Some(frozen) =
            pending_cancellation(task).filter(|frozen| matches_dispatch(frozen, dispatch))
        else {
            return Ok(());
        };
        let request = dispatch.request();
        if !frozen.entered && frozen.execution_duration.is_none() {
            // A preparing worker may own native claims or a prepared handle. It observes
            // stop before entry and settles only after dropping that handle itself.
            let Some(_execution) = self.try_claim_execution(request.invocation())? else {
                return Ok(());
            };
            drop(guard);
            return self.finish_without_entry(
                &workflow,
                id,
                TaskState::Stopped,
                "stop won before external entry",
            );
        }
        drop(guard);
        drop(rows);
        let reply = self.executor.cancel(request);
        let _guard = self
            .gate
            .lock()
            .map_err(|_| invalid("task cancellation lock unavailable"))?;
        // The adapter may return well after terminal proof and cleanup. Select
        // all open clocks for a possible write, allowing just this row to be
        // absent if we can verify its compact settlement.
        let mut current = self.control_workflow(&workflow, Some(id))?;
        let Some(task) = current.tasks.get_mut(id) else {
            return self.verify_expired_cancellation(&workflow, dispatch);
        };
        if !task.stop_requested
            || task.cancellation_sent
            || task
                .frozen
                .as_ref()
                .is_none_or(|start| !matches_dispatch(start, dispatch))
        {
            return Ok(());
        }
        match reply {
            Ok(acknowledgement)
                if acknowledgement.invocation() == request.invocation()
                    && acknowledgement.request_sequence() == request.request_sequence() =>
            {
                task.cancellation_sent = true;
                if !task.state.is_settled() {
                    task.reason = Some("stop requested; awaiting terminal stop evidence".into());
                }
                let expected = self.advance(&mut current)?;
                self.save(&current, Some(expected), None)?;
                Ok(())
            }
            Ok(_) => self.record_uncertainty(
                current,
                id,
                "cancellation acknowledgement named a different invocation or request",
            ),
            Err(error) => self.record_uncertainty(
                current,
                id,
                &format!("stop request outcome is unresolved: {error}"),
            ),
        }
    }
}

fn invalid(error: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::InvalidTransition(error.to_string())
}
