//! A worker normally acknowledges its own settlement. The owner also
//! retries a bounded slice after a lost reply or an interrupted handoff.

use super::{TaskRuntime, TimestampMillis, WorkflowWakeReason, invalid};
use crate::RuntimeError;
use milkdrift_persistence::{PersistenceError, WorkflowWake};

impl TaskRuntime {
    /// Whether a local worker yielded responsibility for an execution.
    ///
    /// # Errors
    /// Refuses a poisoned worker handoff queue.
    pub fn has_failed_executions(&self) -> Result<bool, RuntimeError> {
        Ok(!self
            .failed_executions
            .lock()
            .map_err(|_| invalid("task recovery ownership unavailable"))?
            .is_empty())
    }

    /// Retry an outstanding worker handoff or a bounded page of terminal
    /// releases. A live worker retains exclusive ownership of its invocation.
    ///
    /// # Errors
    /// Returns storage or cleanup errors, and refuses inconsistent dispatches.
    pub fn retry_releases(&self, maximum: u16) -> Result<(), RuntimeError> {
        if !(1..=200).contains(&maximum) {
            return Err(invalid("release page must contain 1..=200 records"));
        }
        let now = self.clock.now()?;
        let wake = {
            let mut cursor = self
                .release_cursor
                .lock()
                .map_err(|_| invalid("release cursor unavailable"))?;
            let page =
                self.store
                    .workflow_wakes(WorkflowWakeReason::Release, now, cursor.as_ref(), 1)?;
            *cursor = page.next;
            page.items.into_iter().next()
        };
        // A failing executor must not prevent other workflows from cleaning
        // up. Rotate the worker queue independently of the durable cursor.
        let local = self.reconcile_failed_executions(1);
        if let Some(wake) = wake {
            let result = self.release_page(&wake, maximum);
            if !matches!(result, Ok(true)) {
                let retry = TimestampMillis::new(now.get().saturating_add(1000));
                if retry > wake.due {
                    self.store.reschedule_workflow_wake(&wake, Some(retry))?;
                }
            }
            result?;
        }
        local
    }

    fn release_page(&self, wake: &WorkflowWake, maximum: u16) -> Result<bool, RuntimeError> {
        let read = || {
            self.store
                .workflow_settlements(&wake.workflow, wake.generation, None, maximum)
        };
        let page = match read() {
            Err(PersistenceError::WorkflowGenerationConflict { .. }) => return Ok(true),
            result => result?,
        };
        if page.len() > usize::from(maximum)
            || !page.is_sorted_by(|left, right| left.task < right.task)
            || page.iter().any(|pending| pending.workflow != wake.workflow)
        {
            return Err(invalid("release queue is not in workflow task order"));
        }
        let mut claimed = Vec::new();
        for pending in page {
            if let Some(execution) = self.try_claim_execution(&pending.invocation)? {
                claimed.push((pending, execution));
            }
        }
        if claimed.is_empty() {
            return Ok(false);
        }
        // A worker can acknowledge and free its claim after the first page
        // was read. Acknowledgments can only shrink this generation's queue.
        // Confirm the entire slice once with our invocation claims held.
        let confirmed = match read() {
            Err(PersistenceError::WorkflowGenerationConflict { .. }) => return Ok(true),
            result => result?,
        };
        let mut progress = false;
        for (pending, _execution) in claimed {
            if !confirmed.contains(&pending) {
                continue;
            }
            let start = self
                .worker_start(&wake.workflow, &pending.task)?
                .filter(|start| {
                    start.state.is_settled()
                        && start.dispatch.attempt() == &pending.attempt
                        && start.dispatch.request().invocation() == &pending.invocation
                })
                .ok_or_else(|| invalid("release does not match the settled dispatch"))?;
            self.settle_dispatch(&start.dispatch)?;
            progress = true;
        }
        Ok(progress)
    }
}
