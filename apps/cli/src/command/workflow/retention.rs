//! Keep the preview proof out of terminal output and process arguments.
//! A private, create-only file lets a later invocation replay the decision
//! without asking the daemon for a new policy generation or proof.
use crate::{
    error::CliError,
    output::{PendingFile, line},
    session::CliSession,
};
use milkdrift_control_protocol::{
    MAX_DOCUMENT_BYTES, decode_json, encode_json,
    tasks::{RetentionPreviewDto, RetentionPreviewRequest, RetentionReceipt, SetRetentionRequest},
};
use std::{io::Write as _, path::Path};

pub(super) fn period(seconds: Option<u32>) -> String {
    match seconds {
        Some(1) => "1 second".into(),
        Some(seconds) => format!("{seconds} seconds"),
        None => "collection disabled".into(),
    }
}

pub(super) async fn preview(
    session: &CliSession,
    daemon_id: &str,
    period_seconds: Option<u32>,
    output: Option<&Path>,
) -> Result<(), CliError> {
    let sample = session
        .client()
        .preview_workflow_retention(&RetentionPreviewRequest {
            daemon_id: daemon_id.to_owned(),
            period_seconds,
        })
        .await?;
    if let Some(path) = output {
        let bytes = encode_json(&sample).map_err(|_| {
            CliError::Internal("the daemon preview cannot be saved for approval".into())
        })?;
        let mut file = PendingFile::create(path)?;
        let outcome = file.write_all(&bytes).and_then(|()| file.commit());
        file.finish(outcome.map_err(CliError::from))?;
    }
    if session.cli().json {
        let mut public = serde_json::to_value(&sample)
            .map_err(|_| CliError::Internal("could not present the preview".into()))?;
        public
            .as_object_mut()
            .and_then(|fields| fields.remove("preview"))
            .ok_or_else(|| CliError::Internal("invalid preview shape".into()))?;
        return session.output("workflow.preview-retention", &public);
    }
    describe(&sample)?;
    if output.is_some() {
        line(format_args!(
            "Keep the saved preview private. To approve, run milkdrift workflow set-retention FILE --request NEW_ID --reason REASON."
        ))
    } else {
        line(format_args!(
            "To prepare an approval, repeat the preview with --output PREVIEW.json in a private directory."
        ))
    }
}

fn describe(sample: &RetentionPreviewDto) -> Result<(), CliError> {
    line(format_args!(
        "Retention preview for {} at policy generation {}. No change submitted.",
        sample.daemon_id.escape_debug(),
        sample.generation
    ))?;
    line(format_args!(
        "After settlement  {} at preview   Proposed  {}",
        period(sample.current_seconds),
        period(sample.period_seconds)
    ))?;
    let cutoff = sample.cutoff.map_or_else(
        || "no cutoff".to_owned(),
        |time| format!("settled at or before {time} ms"),
    );
    line(format_args!(
        "Observed at {} ms (Unix time)   Eligible age  {cutoff}",
        sample.observed_at
    ))?;
    if sample.more {
        line(format_args!(
            "Partial sample. More tasks exist outside these counts."
        ))?;
    }
    line(format_args!(
        "Eligible  {} tasks  {} detail bytes before replacement with compact history",
        sample.eligible_tasks, sample.eligible_bytes
    ))?;
    line(format_args!(
        "Protected  {} tasks  {} detail bytes. Recent, active, uncertain and referenced work can stay protected.",
        sample.protected_tasks, sample.protected_bytes
    ))?;
    if sample.period_seconds.is_some() {
        line(format_args!(
            "Actual savings can be smaller. Collection continues as tasks age and references are released."
        ))?;
    }
    line(format_args!(
        "Expired detail cannot be restored. Spending, compact history, receipts with submitted text and project files remain."
    ))
}

pub(super) async fn approve(
    session: &CliSession,
    path: &Path,
    key: &str,
    reason: &str,
) -> Result<(), CliError> {
    if key.trim().is_empty() || reason.trim().is_empty() || reason.len() > 512 {
        return Err(CliError::Guidance(
            "Supply --request and a nonblank --reason of up to 512 UTF-8 bytes.",
        ));
    }
    if !session.cli().yes && path == Path::new("-") {
        return Err(CliError::Guidance("A preview from stdin requires --yes."));
    }
    let bytes = session
        .read_bounded(path, MAX_DOCUMENT_BYTES, "retention preview")
        .await?;
    let invalid = CliError::Guidance(
        "Use the unchanged file saved by workflow preview-retention --output PREVIEW.json.",
    );
    // Serde accepts positional arrays for structs. Only the original named
    // preview may supply a decision, including explicit null to disable it.
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err(invalid);
    }
    let Ok(sample) = decode_json::<RetentionPreviewDto>(&bytes) else {
        return Err(invalid);
    };
    if sample.preview.trim().is_empty() || sample.period_seconds == Some(0) {
        return Err(invalid);
    }
    if !session.cli().yes && !session.cli().json {
        describe(&sample)?;
    }
    session
        .confirm("change retention across all workflows on this daemon")
        .await?;
    let request = SetRetentionRequest {
        request_id: key.to_owned(),
        daemon_id: sample.daemon_id,
        expected_generation: sample.generation,
        period_seconds: sample.period_seconds,
        reason: reason.to_owned(),
        preview: sample.preview,
    };
    let accepted = session.client().set_workflow_retention(&request).await?;
    if accepted.previous_seconds != sample.current_seconds {
        return Err(milkdrift_control_client::ClientError::Transport(
            "the receipt disagrees with the previous retention period".into(),
        )
        .into());
    }
    receipt(session, &accepted)
}

pub(super) fn receipt(session: &CliSession, value: &RetentionReceipt) -> Result<(), CliError> {
    if session.cli().json {
        return session.output("workflow.retention-receipt", value);
    }
    line(format_args!(
        "Retention approval {} on {} at policy generation {}",
        value.request_id.escape_debug(),
        value.daemon_id.escape_debug(),
        value.generation
    ))?;
    line(format_args!(
        "Approved by {}  {}",
        value.actor.escape_debug(),
        value.reason.escape_debug()
    ))?;
    line(format_args!(
        "Previous  {}    Approved  {}",
        period(value.previous_seconds),
        period(value.period_seconds)
    ))?;
    line(format_args!(
        "This decision applied at acceptance. Use milkdrift workflow capacity for the current period."
    ))
}
