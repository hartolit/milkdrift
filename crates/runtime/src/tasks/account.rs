#![deny(clippy::arithmetic_side_effects)]

use super::WorkflowRecord;
use crate::{ExecutionDispatch, RuntimeError};
use milkdrift_authority::AuthorityBudget;
use milkdrift_capability::{AdmissionBound, AdmissionMonetaryBound, InvocationAdmissionEnvelope};

// Each read needs these checks before the account can authorize further
// spending. Offline verification also compares the ledger to every entry.
pub(super) fn check(record: &WorkflowRecord) -> Result<(), RuntimeError> {
    record.account.check(&record.limits).map_err(|error| {
        RuntimeError::InvalidHistory(format!("invalid workflow account or limits: {error}"))
    })?;
    if record.account.revision > record.decision_generation {
        return Err(RuntimeError::InvalidHistory(
            "workflow account is newer than its last decision".into(),
        ));
    }
    if record.admitted_tasks > record.limits.tasks
        || record.admitted_model_batches > record.limits.model_batches
        || record.admitted_model_batches > record.admitted_tasks
    {
        return Err(RuntimeError::InvalidHistory(
            "workflow admissions exceed the accepted limits or available model sources".into(),
        ));
    }
    if record.committed_allowance.cost_minor.is_some() && record.spending_currency.is_none()
        || record
            .spending_currency
            .as_ref()
            .is_some_and(|code| AdmissionMonetaryBound::new(0, code).is_err())
    {
        return Err(RuntimeError::InvalidHistory(
            "workflow spending currency is invalid or missing from a monetary charge".into(),
        ));
    }
    Ok(())
}

pub(super) fn charge_duration(dispatch: &ExecutionDispatch, maximum_ms: u64) -> u64 {
    let required = dispatch.entry_authorization().request().budget;
    required.duration_ms.unwrap_or(0).max(maximum_ms)
}

/// Reserve enforceable maxima permanently in the cumulative workflow account. A terminal
/// observation can prove actual usage, but cannot erase the allowance spent on an entry.
pub(super) fn reserve(
    workflow: &WorkflowRecord,
    dispatch: &ExecutionDispatch,
    envelope: &InvocationAdmissionEnvelope,
    duration_maximum_ms: u64,
) -> Result<(AuthorityBudget, Option<String>), RuntimeError> {
    let artifact_limit = dispatch
        .task_output_bytes()
        .ok_or_else(|| denied("task artifact ceiling is absent"))?;
    let (reservation, currency) = accumulate(
        workflow.allowance,
        workflow.committed_allowance,
        workflow.spending_currency.as_deref(),
        envelope,
        charge_duration(dispatch, duration_maximum_ms),
        artifact_limit,
    )?;
    let concurrent = workflow
        .tasks
        .values()
        .filter(|task| {
            task.frozen.as_ref().is_some_and(|start| start.entered) && !task.state.is_settled()
        })
        .count();
    let concurrent = u32::try_from(concurrent)
        .ok()
        .and_then(|count| count.checked_add(1))
        .ok_or_else(|| denied("concurrency reservation overflow"))?;
    if workflow
        .allowance
        .concurrency
        .is_none_or(|maximum| concurrent > maximum)
    {
        return Err(denied(
            "concurrent external execution allowance exhausted or absent",
        ));
    }
    // Old starts cannot borrow a later grant's increase, even when both
    // grants remain valid. Compare the whole account, including this entry.
    if dispatch.execution_authority() != &workflow.execution_authority
        && !(AuthorityBudget {
            concurrency: Some(concurrent),
            ..reservation
        })
        .fits_within(dispatch.resolution_authorization().evaluated_budget())
    {
        return Err(denied(
            "the frozen execution grant cannot cover cumulative spending",
        ));
    }
    Ok((reservation, currency))
}

// Planning can try a sequence of charges without reserving it or
// assuming those workers will run concurrently.
pub(super) fn accumulate(
    ceiling: AuthorityBudget,
    prior: AuthorityBudget,
    spending_currency: Option<&str>,
    envelope: &InvocationAdmissionEnvelope,
    duration_ms: u64,
    artifact_limit: u64,
) -> Result<(AuthorityBudget, Option<String>), RuntimeError> {
    let artifact_bytes = match envelope.artifact_bytes() {
        AdmissionBound::Bounded(value) => (*value).min(artifact_limit),
        AdmissionBound::NotApplicable => 0,
        AdmissionBound::Unknown => artifact_limit,
    };
    let units = bounded(envelope.input_units(), "input units")?
        .checked_add(bounded(envelope.output_units(), "output units")?)
        .ok_or_else(|| denied("unit reservation overflow"))?;
    let (cost_minor, currency) = match envelope.monetary_cost() {
        AdmissionBound::NotApplicable => (0, spending_currency.map(str::to_owned)),
        AdmissionBound::Unknown => {
            return Err(denied(
                "external monetary allowance has no enforceable bound",
            ));
        }
        AdmissionBound::Bounded(value) => {
            if spending_currency.is_some_and(|currency| currency != value.currency()) {
                return Err(denied("workflow spending account cannot mix currencies"));
            }
            let minor = value
                .maximum_micros()
                .checked_add(9_999)
                .and_then(|value| value.checked_div(10_000))
                .ok_or_else(|| denied("monetary reservation overflow"))?;
            (minor, Some(value.currency().to_owned()))
        }
    };
    let invocations = envelope
        .nested_invocations()
        .map_or(Some(1), |counts| {
            counts
                .process()
                .checked_add(counts.model())
                .and_then(|value| value.checked_add(1))
        })
        .ok_or_else(|| denied("invocation reservation overflow"))?;
    let reservation = AuthorityBudget {
        invocations: add(
            prior.invocations,
            invocations,
            ceiling.invocations,
            "external invocations",
        )?,
        units: add(prior.units, units, ceiling.units, "input/output units")?,
        artifact_bytes: add(
            prior.artifact_bytes,
            artifact_bytes,
            ceiling.artifact_bytes,
            "artifact bytes",
        )?,
        cost_minor: add(
            prior.cost_minor,
            cost_minor,
            ceiling.cost_minor,
            "monetary spending",
        )?,
        duration_ms: add(
            prior.duration_ms,
            duration_ms,
            ceiling.duration_ms,
            "execution duration",
        )?,
        concurrency: None,
    };
    Ok((reservation, currency))
}

fn bounded(bound: &AdmissionBound<u64>, name: &str) -> Result<u64, RuntimeError> {
    match bound {
        AdmissionBound::Bounded(value) => Ok(*value),
        AdmissionBound::NotApplicable => Ok(0),
        AdmissionBound::Unknown => Err(denied(&format!(
            "external {name} have no enforceable bound"
        ))),
    }
}

fn add(
    prior: Option<u64>,
    requested: u64,
    maximum: Option<u64>,
    name: &str,
) -> Result<Option<u64>, RuntimeError> {
    if requested == 0 {
        return Ok(prior);
    }
    let total = prior
        .unwrap_or(0)
        .checked_add(requested)
        .ok_or_else(|| denied(&format!("{name} cumulative reservation overflow")))?;
    if maximum.is_none_or(|maximum| total > maximum) {
        return Err(denied(&format!(
            "{name} cumulative allowance exhausted or absent"
        )));
    }
    Ok(Some(total))
}

fn denied(message: &str) -> RuntimeError {
    RuntimeError::Scheduling(message.to_owned())
}
