//! Recover open attempts and retry outstanding releases. Live failures retain
//! exact worker ownership until the durable handoff succeeds.

use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_persistence::{TimestampMillis, WorkflowSettlement, WorkflowWakeReason};

mod releases;

use super::{FailedExecution, TaskRuntime, TaskState, WorkflowRecord, effects::ExecutionClaim};
use crate::{ExecutionDispatch, RuntimeError};

const RECOVERY_PAGE: u16 = 200;

impl TaskRuntime {
    /// Recover outstanding resources and frozen starts before starting workers.
    /// Only a proven unentered start can return to the queue with its identity intact.
    ///
    /// # Errors
    /// Refuses inconsistent evidence, conflicting worker ownership and failed cleanup
    /// or storage operations. Uncertain effects remain unresolved.
    pub fn recover(&self) -> Result<(), RuntimeError> {
        // Recovery keys sort by stable identity, even when the observation
        // itself advances the workflow. Count the original occupied starts
        // before any redispatch can take a newly available slot.
        let occupied = self.active_task_count()?;
        let mut counted = 0_u64;
        let mut cursor = None;
        loop {
            let page = self.store.workflow_wakes(
                WorkflowWakeReason::Recovery,
                TimestampMillis::new(u64::MAX),
                cursor.as_ref(),
                RECOVERY_PAGE,
            )?;
            if page.items.len() > usize::from(RECOVERY_PAGE)
                || page
                    .items
                    .iter()
                    .any(|wake| wake.due.get() != 0 || wake.reason != WorkflowWakeReason::Recovery)
                || !page
                    .items
                    .is_sorted_by(|left, right| left.workflow < right.workflow)
                || page.items.first().is_some_and(|first| {
                    cursor
                        .as_ref()
                        .is_some_and(|(_, after)| first.workflow <= *after)
                })
                || page.next.as_ref().is_some_and(|(due, id)| {
                    page.items
                        .last()
                        .is_none_or(|last| &last.due != due || &last.workflow != id)
                })
            {
                return Err(RuntimeError::InvalidHistory(
                    "invalid recovery wake page".into(),
                ));
            }
            for wake in page.items {
                counted = counted
                    .checked_add(self.recover_workflow(&wake.workflow)?)
                    .ok_or_else(|| invalid("recovery slot count overflow"))?;
            }
            cursor = page.next;
            if cursor.is_none() {
                if counted != occupied
                    || self
                        .store
                        .next_workflow_wake(WorkflowWakeReason::Release)?
                        .is_some()
                {
                    return Err(RuntimeError::InvalidHistory(
                        "recovered starts or releases differ from the storage account".into(),
                    ));
                }
                return Ok(());
            }
        }
    }

    fn recover_workflow(&self, id: &WorkflowId) -> Result<u64, RuntimeError> {
        let workflow = {
            let _guard = self
                .gate
                .lock()
                .map_err(|_| invalid("task recovery lock unavailable"))?;
            let mut workflow = self.control_workflow(id, None)?;
            self.observe_duration(&mut workflow, self.clock.now()?)?;
            workflow
        };
        // Acknowledgments leave this generation intact. Finish paging before
        // requeueing or marking attempts uncertain, which can advance it.
        self.recover_settlements(&workflow)?;
        for (task_id, task) in &workflow.tasks {
            if task.state != TaskState::Running {
                continue;
            }
            let frozen = task
                .frozen
                .as_ref()
                .ok_or_else(|| invalid("running task lost its frozen start"))?;
            let mut execution = self.claim_execution(frozen.dispatch.request().invocation())?;
            if frozen.entered || frozen.execution_duration.is_some() {
                self.mark_uncertain(
                    id,
                    task_id,
                    "daemon restarted after durable external entry; no terminal evidence is available",
                )?;
            } else {
                let mut non_entry_proven = true;
                self.defer_before_entry(
                    id,
                    task_id,
                    &frozen.dispatch,
                    "Accepted start is awaiting redispatch after restart",
                    &mut execution,
                    &mut non_entry_proven,
                )?;
            }
        }
        super::active_starts(&workflow)
    }

    fn recover_settlements(&self, workflow: &WorkflowRecord) -> Result<(), RuntimeError> {
        let inconsistent = || {
            RuntimeError::InvalidHistory(
                "outstanding settlement differs from the terminal task or its workflow".into(),
            )
        };
        // A release occupies its live slot until the host acknowledges it.
        // A larger retained inventory must not widen recovery's read bound.
        let mut remaining = usize::try_from(
            workflow
                .indexed_task_count()?
                .min(milkdrift_blueprint::MAX_LIVE_WORKFLOW_TASKS),
        )
        .ok()
        .and_then(|total| total.checked_sub(workflow.tasks.len()))
        .ok_or_else(inconsistent)?;
        let mut after = None;
        loop {
            let page = self.store.workflow_settlements(
                &workflow.id,
                workflow.generation,
                after.as_ref(),
                RECOVERY_PAGE,
            )?;
            if page.is_empty() {
                return Ok(());
            }
            remaining = remaining.checked_sub(page.len()).ok_or_else(inconsistent)?;
            if page.len() > usize::from(RECOVERY_PAGE) {
                return Err(inconsistent());
            }
            let mut previous = after.as_ref();
            for pending in &page {
                if pending.workflow != workflow.id
                    || previous.is_some_and(|id| id >= &pending.task)
                    || workflow.tasks.contains_key(&pending.task)
                    || workflow.tasks.values().any(|task| {
                        task.frozen.as_ref().is_some_and(|start| {
                            start.dispatch.attempt() == &pending.attempt
                                || start.dispatch.request().invocation() == &pending.invocation
                        })
                    })
                {
                    return Err(inconsistent());
                }
                previous = Some(&pending.task);
            }
            for pending in page {
                // A terminal report can commit before the worker drops its prepared
                // resources. Never take that worker's cleanup out from under it.
                let _execution = self.claim_execution(&pending.invocation)?;
                let start = self
                    .worker_start(&workflow.id, &pending.task)?
                    .ok_or_else(inconsistent)?;
                if !start.state.is_settled()
                    || start.dispatch.attempt() != &pending.attempt
                    || start.dispatch.request().invocation() != &pending.invocation
                {
                    return Err(inconsistent());
                }
                self.settle_dispatch(&start.dispatch)?;
                after = Some(pending.task);
            }
        }
    }

    // Both operations are idempotent. A crash or lost reply between them
    // leaves enough information to release this same attempt again.
    pub(super) fn settle_dispatch(&self, dispatch: &ExecutionDispatch) -> Result<(), RuntimeError> {
        let settlement = WorkflowSettlement {
            workflow: WorkflowId::new(dispatch.run().as_str()).map_err(invalid)?,
            task: TaskId::new(dispatch.node().as_str()).map_err(invalid)?,
            attempt: dispatch.attempt().clone(),
            invocation: dispatch.request().invocation().clone(),
        };
        self.executor.settle(dispatch)?;
        self.store.acknowledge_workflow_settlement(&settlement)?;
        self.resources_released
            .store(true, std::sync::atomic::Ordering::Release);
        self.notify_wake();
        Ok(())
    }

    pub(super) fn reconcile_execution_failure(
        &self,
        dispatch: &ExecutionDispatch,
        execution: &mut ExecutionClaim<'_>,
        non_entry_proven: &mut bool,
    ) -> Result<(), RuntimeError> {
        let workflow_id = WorkflowId::new(dispatch.run().as_str()).map_err(invalid)?;
        let task_id = TaskId::new(dispatch.node().as_str()).map_err(invalid)?;
        let guard = self
            .gate
            .lock()
            .map_err(|_| invalid("task recovery lock unavailable"))?;
        let Some(start) = self.worker_start(&workflow_id, &task_id)? else {
            return Ok(());
        };
        // A lost final-entry commit reply may have advanced only the authorization. All other
        // accepted dispatch facts must still belong to this worker before it may repair anything.
        let exact =
            dispatch.with_entry_authorization(start.dispatch.entry_authorization().clone())?;
        if exact != start.dispatch {
            return Ok(());
        }
        if start.state.is_settled() {
            drop(guard);
            return self.settle_dispatch(&start.dispatch);
        }
        if start.state == TaskState::Queued {
            // A deferral commit can succeed while its reply is lost. Release the former worker
            // before the scheduler can select that already queued start.
            execution.release()?;
            return Ok(());
        }
        if start.state == TaskState::Uncertain {
            return Ok(());
        }
        if start.entered || start.has_clock || !*non_entry_proven {
            *non_entry_proven = false;
            drop(guard);
            return self.mark_uncertain(
                &workflow_id,
                &task_id,
                "local execution recovery cannot establish safe non-entry",
            );
        }
        drop(guard);
        self.defer_before_entry(
            &workflow_id,
            &task_id,
            dispatch,
            "Local execution is awaiting retry",
            execution,
            non_entry_proven,
        )
    }

    pub(super) fn retain_failed_execution(
        &self,
        dispatch: ExecutionDispatch,
        non_entry_proven: bool,
        execution: &mut ExecutionClaim<'_>,
    ) -> Result<(), RuntimeError> {
        let mut pending = self
            .failed_executions
            .lock()
            .map_err(|_| invalid("task recovery ownership unavailable"))?;
        // Every element retains one invocation in `executing`. Its 65,536-owner admission bound
        // therefore reserves this slot before any preparation starts, without a second quota.
        pending.push_back(FailedExecution {
            dispatch,
            non_entry_proven,
        });
        execution.active = false;
        drop(pending);
        self.notify_wake();
        Ok(())
    }

    pub(super) fn reconcile_failed_executions(&self, maximum: u16) -> Result<(), RuntimeError> {
        for _ in 0..maximum {
            let pending = self
                .failed_executions
                .lock()
                .map_err(|_| invalid("task recovery ownership unavailable"))?
                .pop_front();
            let Some(mut pending) = pending else {
                break;
            };
            let mut execution = ExecutionClaim {
                runtime: self,
                invocation: pending.dispatch.request().invocation().clone(),
                active: true,
            };
            if let Err(error) = self.reconcile_execution_failure(
                &pending.dispatch,
                &mut execution,
                &mut pending.non_entry_proven,
            ) {
                self.retain_failed_execution(
                    pending.dispatch,
                    pending.non_entry_proven,
                    &mut execution,
                )?;
                return Err(error);
            }
        }
        Ok(())
    }
}

fn invalid(message: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::InvalidTransition(message.to_string())
}
