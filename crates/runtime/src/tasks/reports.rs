//! Workers and offline conversion both need evidence for a task's claimed state.
//! After entry only a matching terminal report can establish settlement.
#![deny(clippy::arithmetic_side_effects)]

use super::{
    FrozenTaskStart, TaskExecutionDuration, TaskRecord, TaskState, WorkflowRecord, capacity,
    effects,
};
use crate::RuntimeError;
use std::collections::BTreeSet;

pub(super) fn check_task(record: &WorkflowRecord, task: &TaskRecord) -> Result<(), RuntimeError> {
    if task.created_at < record.created_at
        || task.created_at > record.updated_at
        || task.started_at.is_some() != task.frozen.is_some()
        || task
            .started_at
            .is_some_and(|at| at < task.created_at || at > record.updated_at)
        || task.ended_at.is_some() != task.state.is_settled()
        || task.ended_at.is_some_and(|at| {
            at < task.started_at.unwrap_or(task.created_at) || at > record.updated_at
        })
    {
        return Err(invalid("task times contradict its start or settlement"));
    }
    if task.cancellation_sent
        && (!task.stop_requested
            || task
                .frozen
                .as_ref()
                .is_none_or(|start| start.execution_duration.is_none()))
    {
        return Err(invalid("cancellation has no matching stop or execution"));
    }
    let Some(start) = &task.frozen else {
        let valid = match task.state {
            TaskState::Queued | TaskState::Failed => !task.removed && !task.stop_requested,
            TaskState::Stopped => task.removed != task.stop_requested,
            TaskState::Running | TaskState::Completed | TaskState::Uncertain => false,
        };
        if !valid || task.result.is_some() {
            return Err(invalid("task has execution evidence without a start"));
        }
        return Ok(());
    };
    if let Some(peer) = &start.peer {
        peer.check(task, start)
            .map_err(|e| invalid(&e.to_string()))?;
    }
    if task.removed {
        return Err(invalid("removed task has a frozen start"));
    }
    if start.entered {
        let clock = start
            .execution_duration
            .as_ref()
            .ok_or_else(|| invalid("entered task has no execution clock"))?;
        return check_reports(task, start, clock);
    }
    // A deferred start can be queued again. Only unresolved preparation
    // starts a conservative clock without a durable entry.
    if task.result.is_some()
        || !start.reports.is_empty()
        || task.state == TaskState::Completed
        || task.state == TaskState::Stopped && !task.stop_requested
        || start.execution_duration.is_some() != (task.state == TaskState::Uncertain)
        || start
            .execution_duration
            .as_ref()
            .is_some_and(|clock| Some(clock.started_at) != task.started_at || clock.maximum_ms == 0)
    {
        return Err(invalid("unentered task contradicts its execution evidence"));
    }
    Ok(())
}

fn check_reports(
    task: &TaskRecord,
    start: &FrozenTaskStart,
    clock: &TaskExecutionDuration,
) -> Result<(), RuntimeError> {
    capacity::validate_retained_reports(&start.reports)
        .map_err(|error| RuntimeError::InvalidHistory(error.to_string()))?;
    let mut names = BTreeSet::new();
    let mut terminal = None;
    for (sequence, report) in (1u64..).zip(&start.reports) {
        if report.invocation() != start.dispatch.request().invocation()
            || report.sequence() != sequence
            || terminal.is_some()
        {
            return Err(invalid(
                "reports do not follow the entered invocation in order",
            ));
        }
        // Only named output events populate the result. A failure can retain
        // earlier publications even though its terminal lists no artifacts.
        if let Some((name, reference)) = report.kind().output()
            && (!names.insert(name)
                || task
                    .result
                    .as_ref()
                    .is_some_and(|result| result.outputs.get(name) != Some(reference)))
        {
            return Err(invalid("named output was repeated or changed"));
        }
        terminal = report.kind().terminal();
    }
    let resolved = start.peer.as_ref().is_some_and(|p| p.resolution.is_some());
    let Some(result) = &task.result else {
        if terminal.is_some()
            || !resolved && !matches!(task.state, TaskState::Running | TaskState::Uncertain)
        {
            return Err(invalid("task lost its terminal result"));
        }
        return Ok(());
    };
    if terminal != Some(&result.terminal)
        || names.len() != result.outputs.len()
        || !resolved && task.state != effects::terminal_outcome(&start.definition, result).0
    {
        return Err(invalid("task result contradicts its reports"));
    }
    // An uncertain terminal leaves the clock open through later observations.
    if result.recorded_at < clock.started_at
        || result.recorded_at > clock.accounted_at
        || !resolved
            && task
                .ended_at
                .is_some_and(|end| end != result.recorded_at || end != clock.accounted_at)
    {
        return Err(invalid("task result contradicts its execution clock"));
    }
    Ok(())
}

fn invalid(message: &str) -> RuntimeError {
    RuntimeError::InvalidHistory(message.into())
}
