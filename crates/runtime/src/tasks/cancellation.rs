//! A stop can race with preparation or terminal evidence. Discovery supplies
//! coordinates only. The cancellation worker rechecks them before acting.

use super::{
    FrozenTaskStart, TaskId, TaskRecord, TaskRuntime, TaskSelection, TaskState, WorkflowId,
};
use crate::{CancellationDispatch, EffectAction, RuntimeError};
use milkdrift_capability::CancellationRequest;

const SCAN_LIMIT: u16 = 200;

#[derive(Default)]
pub(super) struct CancellationCursor {
    // Continue here once the partially scanned workflow, if any, is complete.
    after_workflow: Option<String>,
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

impl TaskRuntime {
    /// Selects up to `maximum` requests for the separate cancellation worker.
    /// One poll reads one discovery page of up to 200 headers and selects at
    /// most 200 task rows. Each selection rechecks its workflow generation.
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

        let page = self
            .store
            .workflow_headers(cursor.after_workflow.as_deref(), SCAN_LIMIT)?;
        let mut headers = page.items.into_iter().peekable();
        while let Some(header) = headers.next() {
            // Only a supported header can rule out a stop. The guarded row
            // reader refuses an unknown version before it can dispatch work.
            if !header.activity.cancel
                && header.document_version == Some(u64::from(super::duration::SCHEMA_VERSION))
            {
                continue;
            }
            let next = self.scan_cancellations(
                &header.workflow,
                None,
                maximum,
                &mut remaining,
                &mut actions,
            )?;
            if next.is_some() || remaining == 0 || actions.len() == usize::from(maximum) {
                cursor.after_workflow = (headers.peek().is_some() || page.next.is_some())
                    .then(|| header.workflow.to_string());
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
        after: Option<&TaskId>,
        maximum: u16,
        remaining: &mut u16,
        actions: &mut Vec<EffectAction>,
    ) -> Result<Option<TaskId>, RuntimeError> {
        // A report can advance the generation on every poll. Keep the position
        // in identity order but read the next rows at a fresh guarded generation.
        let selection = TaskSelection::Page {
            after,
            limit: *remaining,
        };
        let Some(rows) = self.task_rows(workflow, None, selection)? else {
            return Ok(None);
        };
        *remaining = remaining
            .checked_sub(u16::try_from(rows.tasks.len()).map_err(invalid)?)
            .ok_or_else(|| invalid("cancellation scan exceeded its task bound"))?;
        let mut tasks = rows.tasks.values().peekable();
        while let Some(task) = tasks.next() {
            let Some(frozen) = pending_cancellation(task) else {
                continue;
            };
            let execution = &frozen.dispatch;
            if execution.run().as_str() != workflow.as_str()
                || execution.node().as_str() != task.id.as_str()
            {
                return Err(RuntimeError::InvalidHistory(
                    "cancellation target differs from its frozen start".into(),
                ));
            }
            let request = CancellationRequest::new(
                execution.request().invocation().clone(),
                1,
                "authorized task stop request",
            )
            .map_err(invalid)?;
            actions.push(EffectAction::Cancel(CancellationDispatch::new(
                execution.run().clone(),
                task.id.clone(),
                execution.attempt().clone(),
                request,
            )));
            if actions.len() == usize::from(maximum) && tasks.peek().is_some() {
                return Ok(Some(task.id.clone()));
            }
        }
        Ok(rows.next)
    }

    /// Dispatches a pending stop for the exact task and invocation selected by
    /// [`Self::cancellation_actions`]. Settled and obsolete requests have no effect.
    ///
    /// # Errors
    /// Returns storage, ownership or cleanup failures. An adapter failure leaves
    /// the task uncertain and retains its execution allowance.
    pub fn execute_cancellation(
        &self,
        dispatch: &CancellationDispatch,
    ) -> Result<(), RuntimeError> {
        let workflow = WorkflowId::new(dispatch.run().as_str()).map_err(invalid)?;
        let id = dispatch.task();
        let rows = self
            .task_rows(&workflow, None, TaskSelection::One(id))?
            .ok_or_else(|| RuntimeError::InvalidCommand("workflow does not exist".into()))?;
        let task = rows
            .tasks
            .get(id)
            .ok_or_else(|| invalid("cancelled task disappeared"))?;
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
            return self.finish_without_entry(
                &workflow,
                id,
                TaskState::Stopped,
                "stop won before external entry",
            );
        }
        match self.executor.cancel(request) {
            Ok(acknowledgement)
                if acknowledgement.invocation() == request.invocation()
                    && acknowledgement.request_sequence() == request.request_sequence() =>
            {
                let _guard = self
                    .gate
                    .lock()
                    .map_err(|_| invalid("task cancellation lock unavailable"))?;
                let mut current = self.attempt_workflow(&workflow, id)?;
                let task = current
                    .tasks
                    .get_mut(id)
                    .ok_or_else(|| invalid("cancelled task disappeared"))?;
                if !task.stop_requested
                    || task.cancellation_sent
                    || task
                        .frozen
                        .as_ref()
                        .is_none_or(|start| !matches_dispatch(start, dispatch))
                {
                    return Ok(());
                }
                task.cancellation_sent = true;
                if !task.state.is_settled() {
                    task.reason = Some("stop requested; awaiting terminal stop evidence".into());
                }
                let expected = self.advance(&mut current)?;
                self.save(&current, Some(expected), None)?;
                Ok(())
            }
            Ok(_) => self.mark_uncertain(
                &workflow,
                id,
                "cancellation acknowledgement named a different invocation or request",
            ),
            Err(error) => self.mark_uncertain(
                &workflow,
                id,
                &format!("stop request outcome is unresolved: {error}"),
            ),
        }
    }
}

fn invalid(error: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::InvalidTransition(error.to_string())
}
