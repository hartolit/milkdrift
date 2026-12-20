//! Conversion can compare the workflow's cumulative charges with every task clock.
#![deny(clippy::arithmetic_side_effects)]

use super::super::{WorkflowRecord, account, reports};
use crate::RuntimeError;
use milkdrift_authority::AuthorityBudget;
use milkdrift_capability::AdmissionMonetaryBound;

pub(super) fn check(record: &WorkflowRecord) -> Result<(), RuntimeError> {
    let overflow = || invalid("converted execution account overflow");
    let mut elapsed = 0u64;
    let mut reserved = 0u64;
    let mut entered = 0u64;
    let mut open = 0u32;
    for task in record.tasks.values() {
        reports::check_task(record, task)?;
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

fn invalid(message: &str) -> RuntimeError {
    RuntimeError::InvalidHistory(message.into())
}
