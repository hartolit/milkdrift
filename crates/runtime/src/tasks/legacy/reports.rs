//! Check task outcomes and charges against the retained sequence of reports.
//! Work without terminal proof must keep its original execution status.
#![deny(clippy::arithmetic_side_effects)]

use super::super::{
    FrozenTaskStart, TaskExecutionDuration, TaskRecord, TaskState, WorkflowRecord, account,
    capacity, effects,
};
use crate::RuntimeError;
use milkdrift_authority::AuthorityBudget;
use milkdrift_capability::AdmissionMonetaryBound;
use std::collections::BTreeSet;

pub(super) fn check(record: &WorkflowRecord) -> Result<(), RuntimeError> {
    let overflow = || invalid("converted execution account overflow");
    let mut elapsed = 0u64;
    let mut reserved = 0u64;
    let mut entered = 0u64;
    let mut open = 0u32;
    for task in record.tasks.values() {
        check_lifecycle(record, task)?;
        let Some(start) = &task.frozen else {
            continue;
        };
        let Some(clock) = &start.execution_duration else {
            continue;
        };
        let charged = clock
            .accounted_at
            .get()
            .checked_sub(clock.started_at.get())
            .ok_or_else(overflow)?;
        elapsed = elapsed.checked_add(charged).ok_or_else(overflow)?;
        // Ambiguous preparation starts a conservative clock without committing
        // the authority reservation that only final entry can spend.
        if start.entered {
            entered = entered.checked_add(1).ok_or_else(overflow)?;
            open = open
                .checked_add(u32::from(!task.state.is_settled()))
                .ok_or_else(overflow)?;
            reserved = reserved
                .checked_add(account::charge_duration(&start.dispatch, clock.maximum_ms))
                .ok_or_else(overflow)?;
            check_reports(task, start, clock)?;
        }
    }
    if elapsed != record.active_execution_ms
        || (reserved != 0).then_some(reserved) != record.committed_allowance.duration_ms
    {
        return Err(invalid(
            "converted execution clocks disagree with charged duration",
        ));
    }
    check_spending(record, entered, open)
}

fn check_spending(record: &WorkflowRecord, entered: u64, open: u32) -> Result<(), RuntimeError> {
    let spent = record.committed_allowance;
    let ceiling = record.allowance;
    // Older entries can prepay nested calls without retaining the envelope.
    // Each entered parent still needs at least one invocation in the ledger.
    if entered == 0 && (spent != AuthorityBudget::default() || record.spending_currency.is_some())
        || entered != 0
            && (spent.invocations.unwrap_or(0) < entered
                || ceiling.concurrency.unwrap_or(0) < open.max(1))
        || spent.concurrency.is_some()
        || spent.cost_minor.is_some() && record.spending_currency.is_none()
        || record
            .spending_currency
            .as_ref()
            .is_some_and(|code| AdmissionMonetaryBound::new(0, code).is_err())
    {
        return Err(invalid(
            "converted entry evidence contradicts committed spending",
        ));
    }
    for (used, limit) in [
        (spent.invocations, ceiling.invocations),
        (spent.duration_ms, ceiling.duration_ms),
        (spent.artifact_bytes, ceiling.artifact_bytes),
        (spent.units, ceiling.units),
        (spent.cost_minor, ceiling.cost_minor),
    ] {
        if used == Some(0) || used > limit {
            return Err(invalid(
                "converted spending contradicts the workflow allowance",
            ));
        }
    }
    Ok(())
}

fn check_lifecycle(record: &WorkflowRecord, task: &TaskRecord) -> Result<(), RuntimeError> {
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
        return Err(invalid(
            "converted task times contradict its start or settlement",
        ));
    }
    if task.cancellation_sent
        && (!task.stop_requested
            || task
                .frozen
                .as_ref()
                .is_none_or(|start| start.execution_duration.is_none()))
    {
        return Err(invalid(
            "converted cancellation has no matching stop or execution",
        ));
    }
    let Some(start) = &task.frozen else {
        let valid = match task.state {
            TaskState::Queued | TaskState::Failed => !task.removed && !task.stop_requested,
            TaskState::Stopped => task.removed != task.stop_requested,
            TaskState::Running | TaskState::Completed | TaskState::Uncertain => false,
        };
        if !valid || task.result.is_some() {
            return Err(invalid(
                "converted task has execution evidence without a start",
            ));
        }
        return Ok(());
    };
    if task.removed
        || start.execution_duration.is_some()
            != (start.entered || task.state == TaskState::Uncertain)
    {
        return Err(invalid(
            "converted start contradicts removal or timing evidence",
        ));
    }
    if !start.entered
        && (task.result.is_some()
            || !start.reports.is_empty()
            || task.state == TaskState::Completed
            || task.state == TaskState::Stopped && !task.stop_requested
            || start.execution_duration.as_ref().is_some_and(|clock| {
                Some(clock.started_at) != task.started_at || clock.maximum_ms == 0
            }))
    {
        return Err(invalid(
            "converted unentered task contradicts its execution evidence",
        ));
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
                "converted reports do not follow the entered invocation in order",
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
            return Err(invalid("converted named output was repeated or changed"));
        }
        terminal = report.kind().terminal();
    }
    let Some(result) = &task.result else {
        if terminal.is_some() || !matches!(task.state, TaskState::Running | TaskState::Uncertain) {
            return Err(invalid("converted task lost its terminal result"));
        }
        return Ok(());
    };
    if terminal != Some(&result.terminal)
        || names.len() != result.outputs.len()
        || task.state != effects::terminal_outcome(&start.definition, result).0
    {
        return Err(invalid("converted task result contradicts its reports"));
    }
    // An uncertain terminal leaves the clock open through later observations.
    if result.recorded_at < clock.started_at
        || result.recorded_at > clock.accounted_at
        || task
            .ended_at
            .is_some_and(|end| end != result.recorded_at || end != clock.accounted_at)
    {
        return Err(invalid(
            "converted task result contradicts its execution clock",
        ));
    }
    Ok(())
}

fn invalid(message: &str) -> RuntimeError {
    RuntimeError::InvalidHistory(message.into())
}
