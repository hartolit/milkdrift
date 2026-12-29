use milkdrift_authority::{BoundaryTimeMillis, DecisionId};
use milkdrift_blueprint::{TaskDefinition, TaskId, WorkflowId};
use milkdrift_capability::{InvocationEvent, TerminalStatus};

use super::{TaskResult, TaskRuntime, TaskState, WorkflowRecord};
use crate::{
    ExecutionDispatch, ExecutionReporter, ExecutorError, ObservationDisposition, RuntimeError,
};

pub(super) enum Deferral<'a> {
    Retry(&'a str),
    Busy(&'a str),
}

impl<'a> From<&'a str> for Deferral<'a> {
    fn from(reason: &'a str) -> Self {
        Self::Retry(reason)
    }
}

impl TaskRuntime {
    /// Prepares local resources, rechecks the grant, commits entry intent, then enters once.
    ///
    /// # Errors
    /// Returns mismatched ownership, authority, storage, or reporting failures. A failure after
    /// durable entry leaves uncertainty and never authorizes automatic re-entry.
    pub fn execute(&self, dispatch: ExecutionDispatch) -> Result<(), RuntimeError> {
        let mut execution = self.claim_execution(dispatch.request().invocation())?;
        let mut non_entry_proven = true;
        let mut recovery_required = true;
        let outcome = self.execute_owned(
            dispatch.clone(),
            &mut execution,
            &mut non_entry_proven,
            &mut recovery_required,
        );
        if outcome.is_err()
            && recovery_required
            && self
                .reconcile_execution_failure(&dispatch, &mut execution, &mut non_entry_proven)
                .is_err()
        {
            self.retain_failed_execution(dispatch, non_entry_proven, &mut execution)?;
        }
        outcome
    }

    fn execute_owned(
        &self,
        dispatch: ExecutionDispatch,
        execution: &mut ExecutionClaim<'_>,
        non_entry_proven: &mut bool,
        recovery_required: &mut bool,
    ) -> Result<(), RuntimeError> {
        let workflow_id = WorkflowId::new(dispatch.run().as_str()).map_err(invalid)?;
        let task_id = TaskId::new(dispatch.node().as_str()).map_err(invalid)?;
        {
            let _guard = self
                .gate
                .lock()
                .map_err(|_| invalid("task execution lock unavailable"))?;
            let start = self
                .worker_start(&workflow_id, &task_id)?
                .ok_or_else(|| invalid("dispatch has no frozen start"))?;
            if start.dispatch != dispatch
                || start.entered
                || start.has_clock
                || start.state != TaskState::Running
            {
                // An already entered, settled or superseded dispatch is a caller refusal, not
                // an interrupted worker. It acquired no preparation resources to reconcile.
                *recovery_required = false;
                return Err(invalid("dispatch no longer owns the exact unentered task"));
            }
            if start.stop_requested && start.permitted {
                drop(_guard);
                return self.finish_without_entry(
                    &workflow_id,
                    &task_id,
                    TaskState::Stopped,
                    "stopped before external entry",
                );
            }
            if start.held || !start.permitted {
                drop(_guard);
                return self.defer_before_entry(
                    &workflow_id,
                    &task_id,
                    &dispatch,
                    if start.held {
                        "Workflow is paused"
                    } else {
                        "Direction changed before preparation"
                    },
                    execution,
                    non_entry_proven,
                );
            }
        }
        *non_entry_proven = false;
        let prepared = match self.executor.prepare_exact_entry(&dispatch) {
            Ok(prepared) => {
                *non_entry_proven = true;
                prepared
            }
            Err(ExecutorError::CapacityUnavailable(reason)) => {
                *non_entry_proven = true;
                return self.defer_before_entry(
                    &workflow_id,
                    &task_id,
                    &dispatch,
                    Deferral::Busy(&format!("waiting for capability capacity: {reason}")),
                    execution,
                    non_entry_proven,
                );
            }
            Err(ExecutorError::NativePathBusy) => {
                *non_entry_proven = true;
                return self.defer_before_entry(
                    &workflow_id,
                    &task_id,
                    &dispatch,
                    Deferral::Busy("Project is in use"),
                    execution,
                    non_entry_proven,
                );
            }
            Err(
                error @ (ExecutorError::BoundaryBeforeEntry(_)
                | ExecutorError::UnavailableGeneration { .. }
                | ExecutorError::Unavailable(_)
                | ExecutorError::AdmissionClosed
                | ExecutorError::InvalidDispatch(_)
                | ExecutorError::Contract(_)
                | ExecutorError::AdapterPanicked { after_entry: false }),
            ) => {
                *non_entry_proven = true;
                return self.finish_without_entry(
                    &workflow_id,
                    &task_id,
                    TaskState::Failed,
                    &format!("local preparation refused before entry: {error}"),
                );
            }
            Err(error) => {
                return self.mark_uncertain(
                    &workflow_id,
                    &task_id,
                    &format!("preparation could not establish exclusive non-entry: {error}"),
                );
            }
        };
        let final_dispatch = {
            let _guard = self
                .gate
                .lock()
                .map_err(|_| invalid("task entry lock unavailable"))?;
            let mut workflow = self.attempt_workflow(&workflow_id, &task_id)?;
            let now = self.clock.now()?;
            self.observe_duration(&mut workflow, now)?;
            let task = workflow
                .tasks
                .get(&task_id)
                .ok_or_else(|| invalid("dispatch task is absent"))?;
            if task.frozen.as_ref().is_none_or(|start| {
                start.dispatch != dispatch || start.entered || start.execution_duration.is_some()
            }) {
                return Err(invalid("task changed during preparation"));
            }
            if task.state.is_settled() {
                // Stop may settle while local preparation is acquiring host resources. Repeat
                // release after that preparation returns, using the retained terminal proof.
                drop(_guard);
                drop(prepared);
                return self.settle_dispatch(&dispatch);
            }
            // A retry can spend the end of its wait in the worker queue or
            // acquiring a prepared handle. Check it again before entry.
            let permitted = workflow.permits_descriptor(&task_id, dispatch.resolution());
            let expired = permitted
                && !workflow.held()
                && !task.stop_requested
                && workflow.hold_expired_retry(&task_id, now)?;
            if expired {
                let expected = self.advance(&mut workflow)?;
                self.save(&workflow, Some(expected), None)?;
            }
            if workflow.held() || !permitted {
                drop(_guard);
                drop(prepared);
                return self.defer_before_entry(
                    &workflow_id,
                    &task_id,
                    &dispatch,
                    if !permitted {
                        "Direction changed during preparation"
                    } else if expired {
                        "Awaiting confirmation to retry the busy resource"
                    } else {
                        "Workflow is paused"
                    },
                    execution,
                    non_entry_proven,
                );
            }
            let reservation = super::duration::reserve(&workflow, prepared.admission_envelope())
                .and_then(|maximum| {
                    super::account::reserve(
                        &workflow,
                        &dispatch,
                        prepared.admission_envelope(),
                        maximum,
                    )
                    .map(|(allowance, currency)| (allowance, currency, maximum))
                });
            let (allowance, spending_currency, maximum_ms) = match reservation {
                Ok(value) => value,
                Err(error) => {
                    drop(_guard);
                    drop(prepared);
                    return self.finish_without_entry_policy(
                        &workflow_id,
                        &task_id,
                        TaskState::Failed,
                        &error.to_string(),
                        true,
                    );
                }
            };
            let task = workflow
                .tasks
                .get_mut(&task_id)
                .ok_or_else(|| invalid("dispatch task is absent"))?;
            let frozen = task
                .frozen
                .as_mut()
                .ok_or_else(|| invalid("dispatch has no frozen start"))?;
            if task.state != TaskState::Running {
                return Err(invalid("task changed during preparation"));
            }
            if task.stop_requested {
                drop(_guard);
                drop(prepared);
                return self.finish_without_entry(
                    &workflow_id,
                    &task_id,
                    TaskState::Stopped,
                    "stopped during local preparation",
                );
            }
            let mut request = dispatch.entry_authorization().request().clone();
            request.decision = DecisionId::new(format!(
                "entry_{}",
                blake3::hash(dispatch.request().invocation().as_str().as_bytes())
            ))
            .map_err(invalid)?;
            request.evaluated_at = BoundaryTimeMillis::new(now.get());
            let decision = self.authority.evaluate(&request)?;
            if !decision.is_allowed() || decision.request() != &request {
                drop(_guard);
                drop(prepared);
                return self.finish_without_entry(
                    &workflow_id,
                    &task_id,
                    TaskState::Failed,
                    "authority was revoked before external entry",
                );
            }
            // Ordinary tasks charge duration at entry. The frozen dispatch's legacy lease
            // deadline cannot consume that allowance while this start is paused or busy.
            let exact = dispatch.with_entry_authorization(decision)?;
            task.reason = None;
            frozen.dispatch = exact.clone();
            frozen.entered = true;
            if !dispatch.task_tools().is_empty() {
                frozen.steps = Some(super::steps::StepAccount::new(
                    prepared.admission_envelope(),
                ));
            }
            frozen.execution_duration = Some(super::TaskExecutionDuration {
                started_at: now,
                accounted_at: now,
                maximum_ms,
            });
            if let Err(reason) = workflow.enter_operation(&task_id) {
                // Discard the whole proposed entry, including its charge.
                // Release preparation before committing proof of non-entry.
                drop(_guard);
                drop(prepared);
                return self.finish_without_entry(
                    &workflow_id,
                    &task_id,
                    TaskState::Failed,
                    &reason.to_string(),
                );
            }
            workflow.committed_allowance = allowance;
            workflow.spending_currency = spending_currency;
            let expected = self.advance(&mut workflow)?;
            self.save(&workflow, Some(expected), None)?;
            exact
        };
        let reporter = TaskReporter {
            runtime: self,
            workflow: workflow_id.clone(),
            task: task_id.clone(),
            dispatch: final_dispatch.clone(),
        };
        *non_entry_proven = false;
        let outcome = prepared.enter(&final_dispatch, &reporter);
        let start = self
            .worker_start(&workflow_id, &task_id)?
            .ok_or_else(|| invalid("entered task disappeared"))?;
        if !start.entered || start.dispatch != final_dispatch {
            return Err(invalid("entered task no longer matches the worker"));
        }
        if start.state.is_settled() {
            return self.settle_dispatch(&final_dispatch);
        }
        if start.state == TaskState::Uncertain {
            return Ok(());
        }
        let reason = match outcome {
            Ok(()) => "adapter returned without durable terminal evidence".to_owned(),
            Err(error) => format!("external outcome remains uncertain: {error}"),
        };
        self.mark_uncertain(&workflow_id, &task_id, &reason)
    }

    pub(super) fn claim_execution(
        &self,
        invocation: &milkdrift_capability::InvocationId,
    ) -> Result<ExecutionClaim<'_>, RuntimeError> {
        self.try_claim_execution(invocation)?
            .ok_or_else(|| invalid("exact task invocation is already owned by an active worker"))
    }

    pub(super) fn try_claim_execution(
        &self,
        invocation: &milkdrift_capability::InvocationId,
    ) -> Result<Option<ExecutionClaim<'_>>, RuntimeError> {
        let mut executing = self
            .executing
            .lock()
            .map_err(|_| invalid("task worker ownership unavailable"))?;
        if executing.contains(invocation) {
            return Ok(None);
        }
        if executing.len() >= 65_536 {
            return Err(invalid("task worker ownership capacity exhausted"));
        }
        executing.insert(invocation.clone());
        Ok(Some(ExecutionClaim {
            runtime: self,
            invocation: invocation.clone(),
            active: true,
        }))
    }

    pub(super) fn defer_before_entry<'a>(
        &self,
        workflow_id: &WorkflowId,
        task_id: &TaskId,
        dispatch: &ExecutionDispatch,
        reason: impl Into<Deferral<'a>>,
        execution: &mut ExecutionClaim<'_>,
        non_entry_proven: &mut bool,
    ) -> Result<(), RuntimeError> {
        let guard = self
            .gate
            .lock()
            .map_err(|_| invalid("task deferral lock unavailable"))?;
        let mut workflow = self.attempt_workflow(workflow_id, task_id)?;
        super::duration::accrue(&mut workflow, self.clock.now()?)?;
        let task = workflow
            .tasks
            .get(task_id)
            .ok_or_else(|| invalid("deferred task is absent"))?;
        let frozen = task
            .frozen
            .as_ref()
            .ok_or_else(|| invalid("deferral lost its accepted start"))?;
        if frozen.dispatch != *dispatch || frozen.entered || frozen.execution_duration.is_some() {
            return Err(invalid("deferral does not own the exact unentered task"));
        }
        if task.state.is_settled() {
            drop(guard);
            return self.settle_dispatch(dispatch);
        }
        if task.state != TaskState::Running {
            return Err(invalid("deferral does not own the exact unentered task"));
        }
        // The caller has dropped any prepared token. Keep scheduling and this exact worker
        // excluded until the host has released only this proven-unentered attempt's claims.
        if let Err(error) = self.executor.defer_before_entry(dispatch) {
            *non_entry_proven = false;
            drop(guard);
            return self.mark_uncertain(
                workflow_id,
                task_id,
                &format!("pre-entry cleanup remains unresolved: {error}"),
            );
        }
        // This path also runs after restart or a failed worker handoff. A
        // redirect that won during preparation must survive either recovery.
        if task.stop_requested || !workflow.permits_descriptor(task_id, dispatch.resolution()) {
            let (state, reason) = if task.stop_requested {
                (TaskState::Stopped, "stopped before deferred external entry")
            } else {
                (
                    TaskState::Failed,
                    "Current direction excludes the frozen executor generation",
                )
            };
            drop(guard);
            return self.finish_without_entry(workflow_id, task_id, state, reason);
        }
        let reason = match reason.into() {
            Deferral::Retry(reason) => reason,
            Deferral::Busy(reason) => {
                workflow.note_contention(task_id, self.clock.now()?)?;
                reason
            }
        };
        let task = workflow
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| invalid("deferred task is absent"))?;
        task.state = TaskState::Queued;
        task.reason = Some(milkdrift_contracts::truncate_utf8(reason, 4096).to_owned());
        // A different attempt may have consumed the last millisecond
        // while this worker was preparing. Keep its stop and the charged
        // clock in the same commit, even if a pause suppresses scheduling.
        super::duration::request_limit_stop(&mut workflow);
        let expected = self.advance(&mut workflow)?;
        self.save(&workflow, Some(expected), None)?;
        // Release the old worker while scheduling is still excluded. Otherwise a new exact
        // dispatch could be queued before this guard drops and lose its only worker to conflict.
        execution.release()?;
        Ok(())
    }

    pub(super) fn finish_without_entry(
        &self,
        workflow_id: &WorkflowId,
        task_id: &TaskId,
        state: TaskState,
        reason: &str,
    ) -> Result<(), RuntimeError> {
        self.finish_without_entry_policy(workflow_id, task_id, state, reason, false)
    }

    fn finish_without_entry_policy(
        &self,
        workflow_id: &WorkflowId,
        task_id: &TaskId,
        state: TaskState,
        reason: &str,
        pause: bool,
    ) -> Result<(), RuntimeError> {
        let _guard = self
            .gate
            .lock()
            .map_err(|_| invalid("task settlement lock unavailable"))?;
        let mut workflow = self.attempt_workflow(workflow_id, task_id)?;
        let task = workflow
            .tasks
            .get(task_id)
            .ok_or_else(|| invalid("task is absent"))?;
        if task.state.is_settled() {
            let dispatch = task.frozen.as_ref().map(|start| start.dispatch.clone());
            drop(_guard);
            if let Some(dispatch) = dispatch {
                self.settle_dispatch(&dispatch)?;
            }
            return Ok(());
        }
        if task
            .frozen
            .as_ref()
            .is_some_and(|start| start.entered || start.execution_duration.is_some())
        {
            return Err(invalid(
                "entered or unresolved task cannot be settled using non-entry evidence",
            ));
        }
        // A redirect can commit between a preparation refusal and settlement.
        // Its old reservation failure must not pause the replacement work.
        let (state, reason) = if task.stop_requested && !workflow.permits_task(task_id) {
            (
                TaskState::Stopped,
                "Direction changed before external entry",
            )
        } else {
            if pause {
                workflow.wait_question =
                    Some(milkdrift_contracts::truncate_utf8(reason, 4096).to_owned());
                workflow.model_admission_wait = None;
            }
            (state, reason)
        };
        let task = workflow
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| invalid("task is absent"))?;
        task.state = state;
        task.reason = Some(milkdrift_contracts::truncate_utf8(reason, 4096).to_owned());
        task.ended_at = Some(self.clock.now()?);
        let dispatch = task.frozen.as_ref().map(|start| start.dispatch.clone());
        let expected = self.advance(&mut workflow)?;
        self.save(&workflow, Some(expected), None)?;
        drop(_guard);
        if let Some(dispatch) = dispatch {
            self.settle_dispatch(&dispatch)?;
        }
        Ok(())
    }

    pub(super) fn mark_uncertain(
        &self,
        workflow_id: &WorkflowId,
        task_id: &TaskId,
        reason: &str,
    ) -> Result<(), RuntimeError> {
        let _guard = self
            .gate
            .lock()
            .map_err(|_| invalid("task uncertainty lock unavailable"))?;
        let workflow = self.attempt_workflow(workflow_id, task_id)?;
        self.record_uncertainty(workflow, task_id, reason)
    }

    // Keep the transition guard from selection through the write. A delayed
    // cancellation reply may already have checked for a collected target.
    pub(super) fn record_uncertainty(
        &self,
        mut workflow: WorkflowRecord,
        task_id: &TaskId,
        reason: &str,
    ) -> Result<(), RuntimeError> {
        let task = workflow
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| invalid("task is absent"))?;
        if task.state.is_settled() {
            return Ok(());
        }
        let frozen = task
            .frozen
            .as_mut()
            .ok_or_else(|| invalid("uncertain task lost its accepted start"))?;
        let reason = milkdrift_contracts::truncate_utf8(reason, 4096);
        // Retrying an unanswered stop can produce the same failure on every
        // poll. Keep the stop pending without invalidating every open review.
        // The outstanding clock still accrues at deadlines and transitions.
        if task.state == TaskState::Uncertain
            && task.stop_requested
            && frozen.execution_duration.is_some()
            && task.reason.as_deref() == Some(reason)
        {
            return Ok(());
        }
        task.state = TaskState::Uncertain;
        if frozen.execution_duration.is_none() {
            let started_at = task
                .started_at
                .ok_or_else(|| invalid("uncertain task lost its accepted start time"))?;
            frozen.execution_duration = Some(super::TaskExecutionDuration {
                started_at,
                accounted_at: started_at,
                maximum_ms: workflow.limits.active_execution_ms,
            });
        }
        task.reason = Some(reason.to_owned());
        workflow.uncertain_operation(task_id)?;
        super::duration::accrue(&mut workflow, self.clock.now()?)?;
        super::duration::request_limit_stop(&mut workflow);
        let expected = self.advance(&mut workflow)?;
        self.save(&workflow, Some(expected), None)?;
        Ok(())
    }
}

struct TaskReporter<'a> {
    runtime: &'a TaskRuntime,
    workflow: WorkflowId,
    task: TaskId,
    dispatch: ExecutionDispatch,
}

pub(super) struct ExecutionClaim<'a> {
    pub(super) runtime: &'a TaskRuntime,
    pub(super) invocation: milkdrift_capability::InvocationId,
    pub(super) active: bool,
}

impl ExecutionClaim<'_> {
    pub(super) fn release(&mut self) -> Result<(), RuntimeError> {
        let mut executing = self
            .runtime
            .executing
            .lock()
            .map_err(|_| invalid("task worker ownership unavailable"))?;
        executing.remove(&self.invocation);
        self.active = false;
        Ok(())
    }
}

impl Drop for ExecutionClaim<'_> {
    fn drop(&mut self) {
        if self.active
            && let Ok(mut executing) = self.runtime.executing.lock()
        {
            executing.remove(&self.invocation);
        }
    }
}

impl ExecutionReporter for TaskReporter<'_> {
    fn bind_peer(&self, binding: crate::PeerBinding) -> Result<(), ExecutorError> {
        self.runtime
            .bind_peer(&self.workflow, &self.task, &self.dispatch, binding)
            .map_err(|error| ExecutorError::BoundaryAfterEntry(error.to_string()))
    }

    fn enter_step(&self, step: &crate::StepRequest<'_>) -> Result<bool, ExecutorError> {
        self.runtime
            .enter_step(&self.workflow, &self.task, &self.dispatch, step)
            .map_err(|error| ExecutorError::BoundaryAfterEntry(error.to_string()))
    }

    fn invocation(&self, report: InvocationEvent) -> Result<ObservationDisposition, ExecutorError> {
        self.record(report).map_err(report_error)
    }

    fn heartbeat(&self) -> Result<ObservationDisposition, ExecutorError> {
        self.check_continuation().map_err(report_error)
    }
}

fn report_error(error: RuntimeError) -> ExecutorError {
    match error {
        RuntimeError::Executor(stop @ ExecutorError::StopRequested { .. }) => stop,
        other => ExecutorError::BoundaryAfterEntry(other.to_string()),
    }
}

fn continuation(
    workflow: &WorkflowRecord,
    task: &super::TaskRecord,
) -> Result<ObservationDisposition, RuntimeError> {
    let exhausted = super::duration::remaining(workflow) == 0;
    if task.stop_requested || exhausted {
        return Err(ExecutorError::StopRequested {
            duration_exhausted: exhausted || super::duration::attempt_exhausted(task),
        }
        .into());
    }
    Ok(ObservationDisposition::Applied)
}

impl TaskReporter<'_> {
    fn check_continuation(&self) -> Result<ObservationDisposition, RuntimeError> {
        let _guard = self
            .runtime
            .gate
            .lock()
            .map_err(|_| invalid("task continuation lock unavailable"))?;
        let mut workflow = self.runtime.attempt_workflow(&self.workflow, &self.task)?;
        let now = self.runtime.clock.now()?;
        self.runtime.observe_duration(&mut workflow, now)?;
        let task = workflow
            .tasks
            .get(&self.task)
            .ok_or_else(|| invalid("heartbeat task disappeared"))?;
        if task
            .frozen
            .as_ref()
            .is_none_or(|start| !start.entered || start.dispatch != self.dispatch)
            || task.state.is_settled()
        {
            return Err(invalid(
                "heartbeat differs from an unsettled entered execution",
            ));
        }
        continuation(&workflow, task)
    }

    fn record(&self, report: InvocationEvent) -> Result<ObservationDisposition, RuntimeError> {
        let _guard = self
            .runtime
            .gate
            .lock()
            .map_err(|_| invalid("task report lock unavailable"))?;
        if report.invocation() != self.dispatch.request().invocation() {
            return Err(invalid("report names another invocation"));
        }
        let mut workflow = self.runtime.attempt_workflow(&self.workflow, &self.task)?;
        let now = self.runtime.clock.now()?;
        // Terminal proof must remain writable even after exhaustion. Charge every open
        // execution before closing this task's clock, without rejecting its final evidence.
        super::duration::accrue(&mut workflow, now)?;
        let task = workflow
            .tasks
            .get_mut(&self.task)
            .ok_or_else(|| invalid("report task disappeared"))?;
        let frozen = task
            .frozen
            .as_mut()
            .ok_or_else(|| invalid("report task lost its start"))?;
        if !frozen.entered || frozen.dispatch != self.dispatch {
            return Err(invalid("report differs from exact entered dispatch"));
        }
        if let Some(existing) = frozen
            .reports
            .iter()
            .find(|existing| existing.sequence() == report.sequence())
        {
            return if existing == &report {
                Ok(ObservationDisposition::Replayed)
            } else {
                Err(invalid("report sequence reused with different content"))
            };
        }
        if task.state.is_settled()
            || (task.state == TaskState::Uncertain && frozen.peer.is_some())
            || task.result.is_some()
            || frozen.reports.len() >= crate::MAX_REPORTS_PER_DISPATCH
            || report.sequence()
                != u64::try_from(frozen.reports.len())
                    .map_err(invalid)?
                    .checked_add(1)
                    .ok_or_else(|| invalid("report sequence exhausted"))?
        {
            return Err(invalid("report sequence or task state is invalid"));
        }
        super::capacity::validate_report(&frozen.reports, &report)?;
        if let Some((message, _, _)) = report.kind().progress() {
            task.reason = Some(message.to_owned());
        }
        if let Some((name, _)) = report.kind().output()
            && frozen.reports.iter().any(|prior| {
                prior
                    .kind()
                    .output()
                    .is_some_and(|(prior_name, _)| prior_name == name)
            })
        {
            return Err(invalid(
                "an immutable named output cannot be published twice",
            ));
        }
        frozen.reports.push(report.clone());
        if let Some(("model_response", reference)) = report.kind().output()
            && frozen.definition.actions.is_some()
        {
            workflow.admissions.insert(
                self.task.clone(),
                super::ModelAdmission::pending(frozen.accepted_generation, Some(reference.clone())),
            );
        }
        if let Some(terminal) = report.kind().terminal() {
            let outputs = frozen
                .reports
                .iter()
                .filter_map(|report| {
                    report
                        .kind()
                        .output()
                        .map(|(name, reference)| (name.to_owned(), reference.clone()))
                })
                .collect::<std::collections::BTreeMap<_, _>>();
            let result = TaskResult {
                terminal: terminal.clone(),
                outputs,
                recorded_at: now,
            };
            (task.state, task.reason) = terminal_outcome(&frozen.definition, &result);
            task.ended_at = task.state.is_settled().then_some(now);
            task.result = Some(result);
            if task.state == TaskState::Completed && frozen.definition.actions.is_some() {
                workflow
                    .admissions
                    .entry(self.task.clone())
                    .or_insert_with(|| {
                        super::ModelAdmission::pending(
                            frozen.accepted_generation,
                            task.result
                                .as_ref()
                                .and_then(|result| result.outputs.get("model_response"))
                                .cloned(),
                        )
                    });
            }
        }
        super::duration::request_limit_stop(&mut workflow);
        let expected = self.runtime.advance(&mut workflow)?;
        self.runtime.save(&workflow, Some(expected), None)?;
        if report.kind().terminal().is_none() {
            let task = workflow
                .tasks
                .get(&self.task)
                .ok_or_else(|| invalid("reported task disappeared"))?;
            if report.kind().progress().is_some() {
                return continuation(&workflow, task);
            }
            if task.stop_requested {
                return Err(invalid("further publication refused after a task stop"));
            }
        }
        Ok(ObservationDisposition::Applied)
    }
}

// A provider can report success without satisfying the task's required outputs.
// Keep its original terminal evidence even when the task itself fails.
pub(super) fn terminal_outcome(
    definition: &TaskDefinition,
    result: &TaskResult,
) -> (TaskState, Option<String>) {
    let state = match result.terminal.status() {
        TerminalStatus::Success => {
            if let Some(reason) = super::output_contract_failure(definition, &result.outputs) {
                return (TaskState::Failed, Some(reason));
            }
            TaskState::Completed
        }
        TerminalStatus::Failure | TerminalStatus::Rejected => TaskState::Failed,
        TerminalStatus::Cancelled => TaskState::Stopped,
        TerminalStatus::Uncertain => TaskState::Uncertain,
    };
    (
        state,
        result
            .terminal
            .failure()
            .map(|failure| format!("{failure:?}")),
    )
}

fn invalid(error: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::InvalidTransition(error.to_string())
}
