//! A workflow page and a fresh daemon session have different scopes and lifetimes.
use crate::{error::CliError, output::line, session::CliSession};
use milkdrift_control_protocol::tasks::{StorageIncreaseReceipt, TaskSessionDto, WorkflowReadDto};

fn status(exhausted: &[String], limit: &str) -> &'static str {
    if exhausted.iter().any(|code| code == limit) {
        "  Exhausted"
    } else {
        ""
    }
}

pub(super) fn host(session: &CliSession, observed: &TaskSessionDto) -> Result<(), CliError> {
    if session.cli().json {
        return session.output("workflow.capacity", &observed.host_capacity);
    }
    let Some(host) = &observed.host_capacity else {
        return line(format_args!(
            "Capacity is unavailable for this session. Use a workflow daemon and an account with detailed health access."
        ));
    };
    line(format_args!(
        "Current capacity across all workflows on {}",
        observed.daemon_name.escape_debug()
    ))?;
    line(format_args!(
        "Daemon ID  {}  Storage generation  {}",
        observed.daemon_id.escape_debug(),
        host.generation
    ))?;
    if host.can_increase {
        line(format_args!(
            "Maximum history bytes  {}  Receipt bytes  {}  Receipt slots  {}",
            host.maximums.history_bytes, host.maximums.receipt_bytes, host.maximums.receipt_entries
        ))?;
        line(format_args!(
            "To approve more storage, use milkdrift workflow increase-capacity REQUEST.json."
        ))?;
    }
    if host.can_manage_retention {
        line(format_args!(
            "Settled task detail retention  {}",
            super::retention::period(host.retention_seconds)
        ))?;
        line(format_args!(
            "Review a change with milkdrift workflow preview-retention {} --period-seconds N or --disable. Add --output PREVIEW.json to save it for approval.",
            observed.daemon_id.escape_debug()
        ))?;
    }
    let used = &host.active;
    let limit = &host.active_limits;
    for (code, name, charged, ceiling) in [
        ("rows", "Active rows", used.rows, limit.rows),
        ("edges", "Dependency edges", used.edges, limit.edges),
        ("checks", "Checks", used.checks, limit.checks),
        (
            "reservations",
            "Execution reservations including pending releases",
            used.reservations,
            limit.reservations,
        ),
        ("bytes", "Active bytes", used.bytes, limit.bytes),
    ] {
        line(format_args!(
            "{name}  {charged} of {ceiling}{}",
            status(&host.exhausted, code)
        ))?;
    }
    for (code, name, amount) in [
        ("history_bytes", "History bytes", &host.history_bytes),
        ("receipt_bytes", "Receipt bytes", &host.receipt_bytes),
        ("receipt_entries", "Receipt slots", &host.receipt_entries),
    ] {
        line(format_args!(
            "{name}  {} charged of {}  (includes {} protected){}",
            amount.charged,
            amount.limit,
            amount.protected,
            status(&host.exhausted, code)
        ))?;
    }
    line(format_args!(
        "Receipts can retain submitted text. Renewing a workflow leaves these limits unchanged."
    ))
}

pub(super) fn approval(
    session: &CliSession,
    receipt: &StorageIncreaseReceipt,
) -> Result<(), CliError> {
    if session.cli().json {
        return session.output("workflow.capacity-receipt", receipt);
    }
    line(format_args!(
        "Storage approval {} on {} at generation {}",
        receipt.request_id.escape_debug(),
        receipt.daemon_id.escape_debug(),
        receipt.generation
    ))?;
    line(format_args!(
        "Approved by {}  {}",
        receipt.actor.escape_debug(),
        receipt.reason.escape_debug()
    ))?;
    let (old, delta, new) = (&receipt.previous, &receipt.delta, &receipt.limits);
    line(format_args!(
        "History bytes  {} + {} = {}",
        old.history_bytes, delta.history_bytes, new.history_bytes
    ))?;
    line(format_args!(
        "Receipt bytes  {} + {} = {}",
        old.receipt_bytes, delta.receipt_bytes, new.receipt_bytes
    ))?;
    line(format_args!(
        "Receipt slots  {} + {} = {}",
        old.receipt_entries, delta.receipt_entries, new.receipt_entries
    ))?;
    line(format_args!(
        "These limits applied at acceptance. Use milkdrift workflow capacity for current totals."
    ))
}

pub(super) fn workflow(work: &WorkflowReadDto) -> Result<(), CliError> {
    let capacity = &work.capacity;
    let mark = |code| status(&capacity.exhausted, code);
    for (code, name, used, limit, approved) in [
        (
            "admissions",
            "Task admissions",
            work.admitted_tasks,
            work.limits.tasks,
            work.account.tasks,
        ),
        (
            "model_batches",
            "Model batches",
            work.admitted_model_batches,
            work.limits.model_batches,
            work.account.model_batches,
        ),
        (
            "execution_time",
            "Execution (ms)",
            work.active_execution_ms,
            work.limits.active_execution_ms,
            work.account.active_execution_ms,
        ),
    ] {
        line(format_args!(
            "{name}  {used} used  {limit} current limit  {approved} approved{}",
            mark(code)
        ))?;
    }
    for (code, label, count) in [
        ("live_tasks", "open proposals", capacity.open_proposals),
        (
            "executor_releases",
            "pending executor releases",
            capacity.pending_releases,
        ),
    ] {
        line(format_args!(
            "Live tasks + {label}  {} + {count} of {}{}",
            capacity.live_tasks,
            capacity.live_limit,
            mark(code)
        ))?;
    }
    line(format_args!(
        "Retained tasks  {} of {}{}    Concurrent starts  {} of {}{}",
        work.task_count,
        capacity.retained_limit,
        mark("retained_tasks"),
        capacity.active_starts,
        capacity.effective_concurrency,
        mark("concurrency")
    ))?;
    line(format_args!(
        "Consecutive rejections  {} of {}{}    Corrective failures per lineage  limit {}{}",
        work.rejected_responses,
        work.limits.rejected_responses,
        mark("rejections"),
        work.limits.corrective_failures,
        mark("corrective_failures")
    ))?;
    let active = &capacity.active;
    line(format_args!(
        "Active work  {} rows  {} edges  {} checks  {} reservations  {} bytes (excludes pending releases)",
        active.rows, active.edges, active.checks, active.reservations, active.bytes
    ))?;
    line(format_args!(
        "Task records  {} bytes    Protected for runtime  {} bytes    Reserved receipt slots  {}",
        capacity.task_bytes, capacity.runtime_reserved_bytes, capacity.reserved_receipts
    ))?;
    line(format_args!(
        "Output ceilings for unsettled tasks  {} bytes (including published output)",
        capacity.promised_output_bytes
    ))?;
    let waits = &capacity.waits;
    let counts = [
        ("Tasks missing input", waits.missing_input),
        ("Tasks waiting on dependencies", waits.dependencies),
        ("Tasks waiting for a busy resource", waits.busy),
        ("Uncertain outcomes", waits.uncertain),
        ("Stops awaiting proof", waits.stopping),
        ("Settled requirements still unmet", waits.unmet),
        (
            "Correction lineages at their limit",
            waits.exhausted_lineages,
        ),
    ];
    if counts.iter().any(|(_, count)| *count != 0) {
        line(format_args!("Workflow waits (counts may overlap)"))?;
    }
    for (name, count) in counts.into_iter().filter(|(_, count)| *count != 0) {
        line(format_args!("  {name}  {count}"))?;
    }
    Ok(())
}
