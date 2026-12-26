//! Remaining record growth is reserved before accepting work, independently of artifact bytes.
#![deny(clippy::arithmetic_side_effects)]

pub(super) mod scheduling;

use milkdrift_blueprint::TaskInputBinding;
use milkdrift_capability::InvocationEvent;

use super::{ModelAdmissionStatus, TaskRecord, WorkflowRecord, model_actions::REASON_BYTES};
use crate::RuntimeError;

pub(super) const MAX_DISPATCH_BYTES: usize = 65_536;
const REPORT_BYTES: u64 = 262_144;
const TERMINAL_BYTES: u64 = 262_144;
const MAX_TASK_REPORTS: usize = 256;

// A diagnostic can cost six JSON bytes per source byte. A refusal can put it
// in the admission and its decision, the wait and its decision, and the two
// activity projections. The rest covers the response reference, the wait's
// source, decision keys and metadata, including a first post-conversion write.
const ESCAPED_REASON: u64 = 6 * REASON_BYTES as u64;
const REFUSAL: u64 = 6 * ESCAPED_REASON + 24 * 1024;
// Closing review retains one final copy and indexes it by the source task.
const DISMISSAL: u64 = ESCAPED_REASON + 20 * 1024;
const PENDING: u64 = 2 * REFUSAL + DISMISSAL;
// Publication can write the response reference in both the current proposal
// and its immutable decision before the source reports a terminal outcome.
pub(super) const PLANNER: u64 = 32 * 1024 + PENDING;

// Each item also protects one dismissal receipt. A response replaces its
// planner's credit even if the source stays uncertain. A late review can be
// the only outstanding obligation, with no selected task rows at all.
fn proposals(workflow: &WorkflowRecord) -> impl Iterator<Item = u64> {
    let omitted = workflow
        .tasks
        .baseline
        .as_deref()
        .map_or(0, |baseline| baseline.omitted_planners);
    let planners = workflow.tasks.values().filter(|task| {
        !task.state.is_settled()
            && task.definition.actions.is_some()
            && !workflow.admissions.contains_key(&task.id)
    });
    let open = workflow.admissions.values().filter_map(|entry| {
        use ModelAdmissionStatus::{Accepted, Dismissed, Pending, Rejected, Repaired};
        match entry.status {
            Pending => Some(PENDING),
            Rejected if entry.repair_allowed => Some(REFUSAL + DISMISSAL),
            Rejected => Some(DISMISSAL),
            Accepted | Repaired | Dismissed => None,
        }
    });
    (0..omitted)
        .map(|_| PLANNER)
        .chain(planners.map(|_| PLANNER))
        .chain(open)
}

pub(super) fn controls(workflow: &WorkflowRecord) -> Result<u32, RuntimeError> {
    let stops = super::reserved_controls(workflow)?;
    let reviews = u32::try_from(proposals(workflow).count()).map_err(invalid)?;
    stops
        .checked_add(reviews)
        .ok_or_else(|| invalid("workflow control reservation overflow"))
}

pub(super) fn remaining(workflow: &WorkflowRecord) -> Result<u64, RuntimeError> {
    let base = remaining_for_format(workflow, true)?;
    // An unfrozen stop settles immediately. Once frozen, the request and its
    // acknowledgment can each advance the generation without settling. The
    // scheduler separately covers the growth of the live diagnostic.
    let stops = workflow.tasks.values().filter_map(|task| {
        if task.state.is_settled() || task.frozen.is_none() || task.cancellation_sent {
            None
        } else if task.stop_requested {
            Some(1024)
        } else {
            Some(8192 + 1024)
        }
    });
    proposals(workflow)
        .chain(stops)
        .chain(
            workflow
                .assessment
                .values()
                .map(super::Assessment::remaining_bytes),
        )
        .try_fold(base, |sum, bytes| {
            sum.checked_add(bytes)
                .ok_or_else(|| invalid("workflow decision reservation overflow"))
        })
}

pub(super) fn remaining_for_format(
    workflow: &WorkflowRecord,
    step_accounts: bool,
) -> Result<u64, RuntimeError> {
    workflow.tasks.values().try_fold(0_u64, |sum, task| {
        sum.checked_add(reservation(task, step_accounts)?)
            .ok_or_else(|| invalid("remaining record reservation overflow"))
    })
}

pub(super) fn reservation(task: &TaskRecord, step_accounts: bool) -> Result<u64, RuntimeError> {
    if task.state.is_settled() {
        return Ok(0);
    }
    let Some(frozen) = &task.frozen else {
        return queued_reservation(task, step_accounts);
    };
    let steps = if !step_accounts || task.definition.tools.is_empty() {
        0
    } else {
        let used = frozen
            .steps
            .as_ref()
            .map(super::steps::StepAccount::bytes)
            .transpose()?
            .unwrap_or(0);
        super::steps::MAX_STEP_BYTES.saturating_sub(used)
    };
    let peer = if let Some(binding) = &frozen.peer {
        let bytes = u64::try_from(serde_json::to_vec(binding)?.len()).map_err(invalid)?;
        super::peer::RESERVE
            .checked_sub(bytes)
            .ok_or_else(|| invalid("peer recovery reservation exhausted"))?
    } else {
        0
    };
    let used = u64::try_from(serde_json::to_vec(&frozen.reports)?.len()).map_err(invalid)?;
    REPORT_BYTES
        .saturating_sub(used)
        .checked_add(TERMINAL_BYTES)
        .and_then(|bytes| bytes.checked_add(steps))
        .and_then(|bytes| bytes.checked_add(peer))
        .ok_or_else(|| invalid("step reservation overflow"))
}

// The active window keeps this original maximum through settlement. The
// retained storage account instead spends it as each new record arrives.
pub(super) fn queued_reservation(
    task: &TaskRecord,
    step_accounts: bool,
) -> Result<u64, RuntimeError> {
    let definition = u64::try_from(serde_json::to_vec(&task.definition)?.len()).map_err(invalid)?;
    let inputs = task
        .definition
        .inputs
        .values()
        .try_fold(0_u64, |sum, input| {
            let bytes = match input {
                TaskInputBinding::Inline { value } => {
                    u64::try_from(serde_json::to_vec(value)?.len()).map_err(invalid)?
                }
                TaskInputBinding::TaskOutput { .. } => 2048,
                TaskInputBinding::Supplied { .. } | TaskInputBinding::SettledOutcome { .. } => {
                    1_048_576
                }
            };
            sum.checked_add(bytes)
                .ok_or_else(|| invalid("frozen input reservation overflow"))
        })?;
    let steps = if step_accounts && !task.definition.tools.is_empty() {
        super::steps::MAX_STEP_BYTES
    } else {
        0
    };
    // Dispatch has a checked byte ceiling; names, timestamps and stop facts have bounded slack.
    definition
        .checked_add(inputs)
        .and_then(|n| n.checked_add(131_072 + REPORT_BYTES + TERMINAL_BYTES))
        .and_then(|n| n.checked_add(steps))
        .ok_or_else(|| invalid("frozen start reservation overflow"))
}

// The observation count, encoded bytes and output charges only grow. Checking
// the last observation and the separate terminal slot covers every prefix
// without serializing the same history once per report during conversion.
pub(super) fn validate_retained_reports(reports: &[InvocationEvent]) -> Result<(), RuntimeError> {
    let Some((last, prior)) = reports.split_last() else {
        return Ok(());
    };
    validate_report(prior, last)?;
    if last.kind().terminal().is_some()
        && let Some((observation, earlier)) = prior.split_last()
    {
        validate_report(earlier, observation)?;
    }
    Ok(())
}

pub(super) fn validate_report(
    prior: &[InvocationEvent],
    report: &InvocationEvent,
) -> Result<(), RuntimeError> {
    if prior.len() >= MAX_TASK_REPORTS
        || report.kind().terminal().is_none() && prior.len() >= MAX_TASK_REPORTS.saturating_sub(1)
    {
        return Err(invalid(
            "task observation capacity exhausted; terminal slot remains reserved",
        ));
    }
    let bytes = serde_json::to_vec(report)?.len();
    if report.kind().terminal().is_some() {
        if bytes > 131_072 {
            return Err(invalid("terminal report exceeds its reserved allowance"));
        }
    } else {
        let used = serde_json::to_vec(prior)?.len();
        if used
            .checked_add(bytes)
            .and_then(|n| n.checked_add(1))
            .is_none_or(|n| u64::try_from(n).map_or(true, |n| n > REPORT_BYTES))
        {
            return Err(invalid(
                "task progress capacity exhausted; terminal allowance remains reserved",
            ));
        }
        let outputs = prior
            .iter()
            .chain(std::iter::once(report))
            .filter_map(|event| event.kind().output());
        let mut total = 0u64;
        for (index, (_, reference)) in outputs.enumerate() {
            total = reference
                .size_bytes()
                .and_then(|size| total.checked_add(size))
                .filter(|&bytes| index < 64 && bytes <= super::TASK_OUTPUT_BYTES)
                .ok_or_else(|| invalid("task output count or byte allowance exceeded"))?;
        }
    }
    Ok(())
}

fn invalid(error: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::InvalidTransition(error.to_string())
}
