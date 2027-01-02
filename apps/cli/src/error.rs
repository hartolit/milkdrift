//! Stable failure categories, redaction and process exits.
use milkdrift_control_client::{ClientError, status_class};
use milkdrift_control_protocol::ErrorCode;
use serde_json::{Value, json};
use std::io::Write as _;

#[derive(Debug, thiserror::Error)]
pub(crate) enum CliError {
    #[error("{0}")]
    Guidance(&'static str),
    #[error("invalid input: {0}")]
    Invalid(String),
    #[error(transparent)]
    Client(#[from] ClientError),
    #[error("{guidance}")]
    DirectionConflict { guidance: String, retryable: bool },
    #[error("resource not found: {0}")]
    NotFound(String),
    #[error("invocation was refused or did not complete successfully")]
    InvocationFailed(Box<Value>),
    #[error("internal CLI failure: {0}")]
    Internal(String),
    #[error("private output staging cleanup unconfirmed: {operation}; cleanup: {cleanup:?}")]
    OutputCleanup {
        operation: Box<CliError>,
        cleanup: std::io::ErrorKind,
    },
    #[error("output published, but directory durability is unconfirmed: {operation}")]
    OutputPublished { operation: Box<CliError> },
    #[error(
        "command deadline or polling/reconnect bound reached; submitted work may still be running"
    )]
    Deadline,
    #[error("client cancelled; submitted work may still be running")]
    Cancelled,
}

impl From<std::io::Error> for CliError {
    fn from(error: std::io::Error) -> Self {
        Self::Internal(format!("I/O operation failed: {:?}", error.kind()))
    }
}

pub(crate) fn exit_code(error: &CliError) -> u8 {
    match error {
        CliError::Invalid(_)
        | CliError::Guidance(_)
        | CliError::Client(ClientError::Configuration(_)) => 2,
        CliError::NotFound(_) => 6,
        CliError::DirectionConflict { .. } => 4,
        CliError::Internal(_)
        | CliError::OutputCleanup { .. }
        | CliError::OutputPublished { .. } => 9,
        CliError::InvocationFailed(_) => 8,
        CliError::Deadline => 10,
        CliError::Cancelled => 130,
        CliError::Client(client) => match status_class(client).map(|status| status.as_u16()) {
            Some(401 | 403) => 3,
            Some(409) => 4,
            Some(429 | 502 | 503 | 504) | None if client.retryable() => 5,
            Some(404) => 6,
            Some(_) => 7,
            None => 9,
        },
    }
}

pub(crate) fn report(
    json: bool,
    operation: &str,
    command_id: Option<&str>,
    error: &CliError,
) -> std::process::ExitCode {
    // A failed diagnostic cannot be reported through the same failed channel. Preserve a
    // nonzero exit even when neither the human nor the machine envelope can be delivered.
    std::process::ExitCode::from(if emit_error(json, operation, command_id, error).is_ok() {
        exit_code(error)
    } else {
        9
    })
}

// Only a known structured limit can establish this refusal. Never echo
// arbitrary server diagnostics, limit names or other response details.
fn active_limit(error: &CliError) -> Option<&'static str> {
    let CliError::Client(ClientError::Api(api)) = error else {
        return None;
    };
    if api.code != ErrorCode::Overload {
        return None;
    }
    match api.details.get("limit")?.as_str() {
        "method.history_bytes" => Some(
            "Method history is full. Try a smaller change. You can still run method uses --workflow WORKFLOW and method withdraw USE_ID --expected-version VERSION.",
        ),
        "method.receipt_entries" => Some(
            "No method receipt slots are free. Recover a prior request with method receipt REQUEST_ID. For a waiting use, run method uses --workflow WORKFLOW and method withdraw USE_ID --expected-version VERSION.",
        ),
        "workflow.storage.history_bytes" => {
            Some("retained history is full. Inspect workflow capacity before submitting more work")
        }
        "workflow.storage.receipt_bytes" => Some(
            "receipt storage is full. Ask a storage manager to increase the receipt byte limit",
        ),
        "workflow.storage.receipt_entries" => Some(
            "receipt slots are full. Ask a storage manager to increase the receipt entry limit",
        ),
        "workflow.storage.successor" => Some(
            "the increase must leave space for the next storage approval. Include enough receipt bytes and slots",
        ),
        "workflow.active.rows" => {
            Some("active task or wait limit reached. Finish outstanding work or submit fewer tasks")
        }
        "workflow.active.edges" => Some(
            "active dependency limit reached. Narrow the dependency set or wait for work to settle",
        ),
        "workflow.active.checks" => {
            Some("active check limit reached. Resolve outstanding checks or narrow the change")
        }
        "workflow.active.reservations" => Some(
            "execution reservation limit reached. Wait for tasks and executor cleanup to finish",
        ),
        "workflow.active.bytes" => {
            Some("active byte limit reached. Narrow the change or wait for work to settle")
        }
        _ => None,
    }
}

fn emit_error(
    json: bool,
    operation: &str,
    command_id: Option<&str>,
    error: &CliError,
) -> Result<(), CliError> {
    let limit = active_limit(error);
    let (classification, detail) = match error {
        CliError::Guidance(message) => ("invalid_input", *message),
        CliError::DirectionConflict { guidance, .. } => ("conflict", guidance.as_str()),
        CliError::Invalid(_) | CliError::Client(ClientError::Configuration(_)) => (
            "invalid_input",
            "input rejected; check command help and the document contract",
        ),
        CliError::NotFound(_) => ("not_found", "resource not found"),
        CliError::InvocationFailed(_) => (
            "invocation_failed",
            "invocation was refused or did not complete successfully; inspect retained evidence",
        ),
        CliError::Deadline => (
            "timeout",
            "command deadline or polling/reconnect bound reached; submitted work may still be running",
        ),
        CliError::Cancelled => (
            "cancelled",
            "client cancelled; submitted work may still be running",
        ),
        CliError::OutputCleanup { .. } => (
            "internal_client",
            "private output staging cleanup could not be confirmed; inspect retained staging before removal",
        ),
        CliError::OutputPublished { .. } => (
            "internal_client",
            "output was published, but directory durability is unconfirmed; inspect the destination before retrying",
        ),
        CliError::Internal(_)
        | CliError::Client(ClientError::Protocol(_) | ClientError::Stream(_)) => {
            ("internal_client", "internal client or protocol failure")
        }
        CliError::Client(ClientError::Transport(_) | ClientError::Timeout) => (
            "unavailable",
            "control endpoint unavailable; submitted work may still be running",
        ),
        CliError::Client(ClientError::Api(api)) => match api.code {
            ErrorCode::Unauthorized if operation == "project" => (
                "authorization",
                "Project access refused. Check the actor, folder, requested write permission and selected capability with the daemon operator.",
            ),
            ErrorCode::Unauthorized if operation == "workflow.preview-direction" => (
                "authorization",
                "Preview refused. Check your current permissions in workflow show WORKFLOW and ask the operator about access to the executors and evidence.",
            ),
            ErrorCode::Unauthorized if operation == "workflow.guide" => (
                "authorization",
                "Decision refused. Check workflow receipt REQUEST_ID as the original actor, then review your permissions and the current direction in workflow show WORKFLOW.",
            ),
            ErrorCode::Unauthenticated | ErrorCode::Unauthorized => {
                ("authorization", "authentication or authority refused")
            }
            ErrorCode::Conflict if !json && operation == "workflow.list" => (
                "conflict",
                "The workflow list changed or the cursor is stale. Retry from the first page with the same search and project options, omitting --cursor.",
            ),
            ErrorCode::Conflict if operation == "project.preview" => (
                "conflict",
                "Run project show PROJECT_ID and project environments, then preview again with the current project and executor generations. No work was submitted.",
            ),
            ErrorCode::Conflict if operation == "project" => (
                "conflict",
                "Check project receipt REQUEST_ID before retrying. Review project show PROJECT_ID and use a new request ID for a different command.",
            ),
            ErrorCode::Conflict if operation == "workflow.create" => (
                "conflict",
                "Check workflow receipt REQUEST_ID first. Review workflow capabilities and, for project tasks, project environments. Use a new request ID for changed work.",
            ),
            ErrorCode::Conflict if operation == "workflow.set-retention" => (
                "conflict",
                "Check workflow retention-receipt DAEMON_ID REQUEST_ID for a previous approval. If the policy changed, review a fresh preview and use a new request ID for a new decision.",
            ),
            ErrorCode::Conflict if operation == "workflow.guide" => (
                "conflict",
                "Check workflow receipt REQUEST_ID first. If the workflow changed, read workflow show WORKFLOW and review a new workflow preview-direction before submitting a fresh request ID.",
            ),
            ErrorCode::Conflict if operation == "method" => (
                "conflict",
                "Check method receipt REQUEST_ID first. For activation use the queued use ID. Refresh method uses --workflow WORKFLOW and review the current preview before replacing a waiting use.",
            ),
            ErrorCode::Conflict => (
                "conflict",
                "exact request, generation or runtime policy conflict",
            ),
            ErrorCode::DaemonIdentityMismatch => (
                "daemon_identity_mismatch",
                "the address now serves a different daemon; verify the intended connection before starting a new session",
            ),
            ErrorCode::Uncertain => (
                "uncertain",
                "operation outcome is unknown; inspect retained evidence and recover with the exact original request and command ID",
            ),
            ErrorCode::NotFound
                if matches!(
                    operation,
                    "workflow.task" | "workflow.result" | "workflow.follow-up"
                ) =>
            {
                (
                    "not_found",
                    "No matching detail in retained history. Check the workflow and task IDs with workflow show WORKFLOW.",
                )
            }
            ErrorCode::NotFound if operation == "workflow.retention-receipt" => (
                "not_found",
                "No receipt found for this operator and request. Verify the daemon, operator and request ID before retrying the exact decision.",
            ),
            ErrorCode::NotFound => ("not_found", "resource not found"),
            ErrorCode::Overload => (
                "unavailable",
                limit
                    .unwrap_or("control endpoint unavailable; submitted work may still be running"),
            ),
            ErrorCode::Unavailable | ErrorCode::Timeout => (
                "unavailable",
                "control endpoint unavailable; submitted work may still be running",
            ),
            ErrorCode::InvalidInput if operation == "project" => (
                "daemon_api",
                "Check the folder and project environments. For a tool assistant, use workflow capabilities to find a current model with project files available. Check its generation and availability with the operator or turn the assistant off.",
            ),
            ErrorCode::InvalidInput if operation == "method" => (
                "daemon_api",
                "Check method show METHOD and the current workflow. Review parameter names, task choices and prerequisites. For a queued use, see method uses --workflow WORKFLOW for the reason it is waiting.",
            ),
            ErrorCode::InvalidInput | ErrorCode::UnsupportedVersion => (
                "daemon_api",
                "daemon rejected the request contract or protocol version",
            ),
            ErrorCode::Corruption | ErrorCode::Internal => (
                "daemon_api",
                "daemon could not establish a reliable result; inspect retained evidence before recovery",
            ),
        },
    };
    let detail = if matches!(
        operation,
        "workflow.increase-capacity" | "workflow.set-retention" | "workflow.guide"
    ) && limit.is_none()
        && !matches!(error, CliError::Client(ClientError::Api(api)) if matches!(api.code, ErrorCode::InvalidInput | ErrorCode::UnsupportedVersion))
        && matches!(
            classification,
            "timeout"
                | "cancelled"
                | "internal_client"
                | "unavailable"
                | "uncertain"
                | "daemon_api"
        ) {
        if operation == "workflow.guide" {
            "The decision is unconfirmed. Use workflow receipt REQUEST_ID as the original actor on the same daemon. Replay only the same review file and --request ID."
        } else if operation == "workflow.set-retention" {
            "If the approval is unconfirmed, use workflow retention-receipt DAEMON_ID REQUEST_ID as the original operator. Replay only the same preview file, --request and --reason."
        } else {
            "If the approval is unconfirmed, use workflow capacity-receipt DAEMON_ID REQUEST_ID with the original actor and values from the request file. Replay only the exact file."
        }
    } else {
        detail
    };
    if !json {
        let mut stderr = std::io::stderr().lock();
        match error {
            CliError::Invalid(_) => writeln!(stderr, "milkdrift: {error}")?,
            _ => writeln!(stderr, "milkdrift: {detail}")?,
        }
        if matches!(operation, "workflow.start" | "workflow.follow-up")
            && limit.is_none()
            && !matches!(error, CliError::Guidance(_) | CliError::Invalid(_))
            && let Some(id) = command_id
        {
            writeln!(
                stderr,
                "To check whether the daemon accepted this request, use workflow receipt {id:?}."
            )?;
        }
        stderr.flush()?;
        return Ok(());
    }
    let daemon_code = match error {
        CliError::DirectionConflict { .. } => Some(ErrorCode::Conflict),
        CliError::Client(ClientError::Api(api)) => Some(api.code),
        _ => None,
    };
    let retryable = match error {
        CliError::DirectionConflict { retryable, .. } => Some(*retryable),
        CliError::Client(client) => Some(client.retryable()),
        CliError::Deadline | CliError::Cancelled => None,
        _ => Some(false),
    };
    let value = match error {
        CliError::InvocationFailed(value) => (**value).clone(),
        _ => Value::Null,
    };
    let code = daemon_code
        .map(serde_json::to_value)
        .transpose()
        .map_err(|error| CliError::Internal(error.to_string()))?
        .unwrap_or_else(|| Value::String(classification.to_owned()));
    let failure = json!({"classification": classification, "code": code, "daemon_code": daemon_code, "retryable": retryable, "detail": detail});
    let encoded = crate::output::encode(operation, command_id, "failure", value, failure, true)?;
    crate::output::line(format_args!("{encoded}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use milkdrift_control_protocol::ErrorEnvelope;

    #[test]
    fn exit_codes_are_stable() {
        assert_eq!(exit_code(&CliError::Invalid("fixture".to_owned())), 2);
        assert_eq!(exit_code(&CliError::NotFound("fixture".to_owned())), 6);
        assert_eq!(exit_code(&CliError::Internal("fixture".to_owned())), 9);
        assert_eq!(exit_code(&CliError::Deadline), 10);
        assert_eq!(exit_code(&CliError::Cancelled), 130);
        for (code, retry, exit) in [
            (ErrorCode::Unauthenticated, false, 3),
            (ErrorCode::Unauthorized, false, 3),
            (ErrorCode::Conflict, false, 4),
            (ErrorCode::DaemonIdentityMismatch, false, 4),
            (ErrorCode::Uncertain, false, 4),
            (ErrorCode::Uncertain, true, 4),
            (ErrorCode::Overload, true, 5),
            (ErrorCode::Overload, false, 7),
            (ErrorCode::Unavailable, true, 5),
            (ErrorCode::Unavailable, false, 7),
            (ErrorCode::Timeout, true, 5),
            (ErrorCode::Timeout, false, 7),
            (ErrorCode::NotFound, false, 6),
            (ErrorCode::InvalidInput, false, 7),
            (ErrorCode::UnsupportedVersion, false, 7),
            (ErrorCode::Corruption, false, 7),
            (ErrorCode::Internal, false, 7),
        ] {
            assert_eq!(
                exit_code(&CliError::Client(ClientError::Api(ErrorEnvelope::new(
                    code, "fixture", retry
                )))),
                exit
            );
        }
    }
}
