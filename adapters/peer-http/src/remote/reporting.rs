//! Report an initial remote outcome in the local invocation's sequence.
//! Restart recovery retains original peer sequence numbers separately.
use milkdrift_capability::{
    ErrorClass, InvocationEvent, InvocationEventKind, InvocationFailure, InvocationId,
    InvocationTerminal, TerminalStatus,
};
use milkdrift_capability_host::{AdapterError, AdapterReporter};
use milkdrift_peer_protocol::ArchivedExecutionSummary;
pub(super) fn report_uncertainty(
    invocation: &InvocationId,
    sequence: u64,
    side_effect: milkdrift_capability::SideEffectClass,
    message: &str,
    reporter: &dyn AdapterReporter,
) -> Result<(), AdapterError> {
    let failure = InvocationFailure::new(
        ErrorClass::Unknown,
        false,
        "remote_outcome_uncertain",
        message,
        None,
    )
    .map_err(|error| AdapterError::external_failure(error.to_string()))?;
    let terminal = InvocationTerminal::new(
        TerminalStatus::Uncertain,
        Vec::new(),
        Some(failure),
        None,
        side_effect,
    )
    .map_err(|error| AdapterError::external_failure(error.to_string()))?;
    reporter.invocation(
        InvocationEvent::new(
            invocation.clone(),
            sequence,
            InvocationEventKind::Terminal { terminal },
        )
        .map_err(|error| AdapterError::external_failure(error.to_string()))?,
    )
}

pub(super) fn report_archived_summary(
    invocation: &InvocationId,
    sequence: u64,
    side_effect: milkdrift_capability::SideEffectClass,
    summary: &ArchivedExecutionSummary,
    reporter: &dyn AdapterReporter,
) -> Result<(), AdapterError> {
    if let Some(observation) = &summary.final_observation
        && let Some(terminal) = observation.event.kind().terminal()
    {
        if observation.event.invocation() != invocation {
            return Err(AdapterError::external_failure(
                "archived terminal targets another invocation",
            ));
        }
        let event = InvocationEvent::new(
            invocation.clone(),
            sequence,
            InvocationEventKind::Terminal {
                terminal: terminal.clone(),
            },
        )
        .map_err(|error| AdapterError::external_failure(error.to_string()))?;
        return reporter.invocation(event);
    }
    report_uncertainty(
        invocation,
        sequence,
        side_effect,
        summary
            .uncertainty_reason
            .as_deref()
            .unwrap_or("remote execution history was archived without terminal evidence"),
        reporter,
    )
}
