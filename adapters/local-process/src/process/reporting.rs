use std::{collections::BTreeMap, process::ExitStatus, time::Instant};

use milkdrift_capability::{
    BoundedJson, ErrorClass, ExtensionKey, InvocationEvent, InvocationEventKind, InvocationFailure,
    InvocationId, InvocationTerminal, SideEffectClass, TerminalStatus, UsageObservation,
};
use milkdrift_capability_host::{AdapterError, AdapterFailureKind, AdapterReporter};

use super::{
    bounded,
    lifecycle::IoCleanup,
    monitor::{ProcessObservation, Termination},
};

fn report(
    reporter: &dyn AdapterReporter,
    invocation: &InvocationId,
    sequence: &mut u64,
    kind: InvocationEventKind,
) -> Result<bool, AdapterError> {
    let progress = kind.progress().is_some();
    let event = InvocationEvent::new(invocation.clone(), *sequence, kind)
        .map_err(|error| AdapterError::external_failure(error.to_string()))?;
    // A stop after durable progress consumes this sequence. A failed write does not
    // authorize any further report, including one claiming successful cancellation.
    let stop_requested = match reporter.invocation(event) {
        Ok(()) => false,
        Err(error) if progress && error.kind() == AdapterFailureKind::StopRequested => true,
        Err(error) => return Err(error),
    };
    *sequence = sequence
        .checked_add(1)
        .ok_or_else(|| AdapterError::external_failure("invocation sequence overflow"))?;
    Ok(stop_requested)
}

pub(super) fn report_rejected(
    reporter: &dyn AdapterReporter,
    invocation: &InvocationId,
    sequence: &mut u64,
    class: ErrorClass,
    code: &str,
    message: &str,
) -> Result<(), AdapterError> {
    let failure = InvocationFailure::new(class, false, code, bounded(message), None)
        .map_err(|error| AdapterError::rejected(error.to_string()))?;
    let terminal = InvocationTerminal::new(
        TerminalStatus::Rejected,
        Vec::new(),
        Some(failure),
        None,
        SideEffectClass::None,
    )
    .map_err(|error| AdapterError::rejected(error.to_string()))?;
    report(
        reporter,
        invocation,
        sequence,
        InvocationEventKind::Terminal { terminal },
    )
    .map(|_| ())
}

/// Shared event sink and immutable terminal facts for one entered process invocation.
pub(super) struct TerminalReportContext<'a> {
    reporter: &'a dyn AdapterReporter,
    invocation: &'a InvocationId,
    sequence: &'a mut u64,
    side_effect: SideEffectClass,
    started: Instant,
    stop_requested: bool,
    cleanup: BTreeMap<ExtensionKey, BoundedJson>,
}

impl<'a> TerminalReportContext<'a> {
    pub(super) fn new(
        reporter: &'a dyn AdapterReporter,
        invocation: &'a InvocationId,
        sequence: &'a mut u64,
        side_effect: SideEffectClass,
        started: Instant,
    ) -> Self {
        Self {
            reporter,
            invocation,
            sequence,
            side_effect,
            started,
            stop_requested: false,
            cleanup: BTreeMap::new(),
        }
    }

    pub(super) fn report(&mut self, kind: InvocationEventKind) -> Result<(), AdapterError> {
        if report(self.reporter, self.invocation, self.sequence, kind)? {
            self.stop_requested = true;
        }
        Ok(())
    }

    pub(super) fn stop_requested(&self) -> bool {
        self.stop_requested
    }

    pub(super) fn heartbeat(&mut self) -> Result<(), AdapterError> {
        match self.reporter.heartbeat() {
            Err(error) if error.kind() == AdapterFailureKind::StopRequested => {
                self.stop_requested = true;
                Ok(())
            }
            result => result,
        }
    }

    pub(super) fn record_cleanup(
        &mut self,
        observed: &ProcessObservation,
        joined: &IoCleanup,
    ) -> Result<(), AdapterError> {
        let key = ExtensionKey::new("org.milkdrift/process-cleanup")
            .map_err(|error| AdapterError::external_failure(error.to_string()))?;
        let facts = BoundedJson::new(serde_json::json!({
            "parent_exit_observed": observed.status.is_some(),
            "parent_exit_code": observed.status.and_then(|status| status.code()),
            "owned_group_absent": if cfg!(unix) { Some(observed.termination_confirmed) } else { None },
            "local_io_joined": true,
            "forced_cleanup": joined.process,
            "stdin": joined.stdin,
            "stdout": { "eof": observed.stdout_closed, "capture_limit_exceeded": observed.stdout_overflow, "captured_bytes": observed.stdout.len(), "worker": joined.stdout },
            "stderr": { "eof": observed.stderr_closed, "capture_limit_exceeded": observed.stderr_overflow, "captured_bytes": observed.stderr.len(), "worker": joined.stderr },
            "external_descendants": "not_observed"
        })).map_err(|error| AdapterError::external_failure(error.to_string()))?;
        self.cleanup.insert(key, facts);
        Ok(())
    }

    pub(super) fn usage(&self) -> Option<UsageObservation> {
        let duration = u64::try_from(self.started.elapsed().as_millis()).ok();
        UsageObservation::new(None, None, duration, None, None, self.cleanup.clone()).ok()
    }

    pub(super) fn failure(
        &mut self,
        class: ErrorClass,
        code: &str,
        message: &str,
    ) -> Result<(), AdapterError> {
        let failure = InvocationFailure::new(class, false, code, bounded(message), None)
            .map_err(|error| AdapterError::external_failure(error.to_string()))?;
        let terminal = InvocationTerminal::new(
            TerminalStatus::Failure,
            Vec::new(),
            Some(failure),
            self.usage(),
            self.side_effect,
        )
        .map_err(|error| AdapterError::external_failure(error.to_string()))?;
        self.report(InvocationEventKind::Terminal { terminal })
    }

    pub(super) fn uncertain(&mut self, code: &str, message: &str) -> Result<(), AdapterError> {
        let failure =
            InvocationFailure::new(ErrorClass::Unknown, false, code, bounded(message), None)
                .map_err(|error| AdapterError::external_failure(error.to_string()))?;
        let terminal = InvocationTerminal::new(
            TerminalStatus::Uncertain,
            Vec::new(),
            Some(failure),
            self.usage(),
            self.side_effect,
        )
        .map_err(|error| AdapterError::external_failure(error.to_string()))?;
        self.report(InvocationEventKind::Terminal { terminal })
    }

    pub(super) fn for_termination(
        &mut self,
        termination: Termination,
        termination_confirmed: bool,
    ) -> Result<(), AdapterError> {
        match termination {
            Termination::Cancelled if termination_confirmed => {
                let terminal = InvocationTerminal::new(
                    TerminalStatus::Cancelled,
                    Vec::new(),
                    None,
                    self.usage(),
                    self.side_effect,
                )
                .map_err(|error| AdapterError::external_failure(error.to_string()))?;
                self.report(InvocationEventKind::Terminal { terminal })
            }
            Termination::Cancelled => self.uncertain(
                "process_descendants_unresolved",
                "cancellation was requested but owned process termination or descendant cleanup was not proven",
            ),
            Termination::TimedOut if termination_confirmed => self.failure(
                ErrorClass::Provider,
                "process_timeout",
                "process exceeded its wall timeout and owned process termination was confirmed",
            ),
            Termination::OutputOverflow if termination_confirmed => self.failure(
                ErrorClass::Adapter,
                "process_output_overflow",
                "process output exceeded a terminate-on-overflow bound",
            ),
            Termination::UnexpectedDescendants if termination_confirmed => self.failure(
                ErrorClass::Adapter,
                "process_descendant_contract_violated",
                "the immediate process exited while owned descendants remained; the group was terminated",
            ),
            Termination::TimedOut
            | Termination::OutputOverflow
            | Termination::UnexpectedDescendants
            | Termination::Unresolved => self.uncertain(
                "process_termination_unresolved",
                "process termination or descendant cleanup could not be proven",
            ),
        }
    }
}

pub(super) fn exit_failure(status: &ExitStatus) -> (String, String) {
    if let Some(code) = status.code() {
        return (
            "process_nonzero_exit".to_owned(),
            format!("process exited with status code {code}"),
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return (
                "process_signal_exit".to_owned(),
                format!("process terminated by signal {signal}"),
            );
        }
    }
    (
        "process_unknown_exit".to_owned(),
        "process exited without a portable status code".to_owned(),
    )
}
