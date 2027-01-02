//! Human views of first-task operations. Automation receives the complete protocol DTO.
use crate::{error::CliError, output::line, session::CliSession};
use milkdrift_control_protocol::tasks::{
    TaskResultDto, TaskSessionDto, TaskStateDto, TaskSummaryDto, WorkflowGrantDto, WorkflowPageDto,
    WorkflowReadDto, WorkflowReceipt,
};

fn grant(label: &str, value: &WorkflowGrantDto) -> Result<(), CliError> {
    line(format_args!(
        "{label}  {}  revision {}  revocation generation {}  digest {}",
        value.grant_id.escape_debug(),
        value.grant_revision.escape_debug(),
        value.revocation_generation.escape_debug(),
        value.grant_digest.escape_debug()
    ))
}

pub(super) fn receipt(
    session: &CliSession,
    kind: &str,
    value: &WorkflowReceipt,
) -> Result<(), CliError> {
    if value.renewal.as_ref().is_some_and(|approval| {
        approval.previous_grant.is_some() != approval.request.grant.is_some()
    }) {
        return Err(CliError::Guidance(
            "The renewal receipt has incomplete grant details. Recover the original receipt before trying again.",
        ));
    }
    if session.cli().json {
        return session.output(kind, value);
    }
    line(format_args!(
        "Accepted request {} at generation {}",
        value.request_id.escape_debug(),
        value.generation
    ))?;
    line(format_args!(
        "Inspect progress: milkdrift workflow show {}",
        value.workflow_id.escape_debug()
    ))?;
    if let Some(approval) = &value.renewal {
        let before = approval.before;
        let after = approval.after;
        line(format_args!(
            "{} approved account {}. {}",
            approval.actor.escape_debug(),
            after.revision,
            approval.request.reason.escape_debug()
        ))?;
        line(format_args!(
            "Tasks {} to {}, model batches {} to {}, execution {} to {} ms",
            before.tasks,
            after.tasks,
            before.model_batches,
            after.model_batches,
            before.active_execution_ms,
            after.active_execution_ms
        ))?;
        if let (Some(previous), Some(approved)) =
            (&approval.previous_grant, &approval.request.grant)
        {
            grant("Previous grant", previous)?;
            grant("Approved grant for new starts", approved)?;
            line(format_args!(
                "Existing holds remain in effect. Tasks with a recorded start keep their original grant."
            ))?;
        } else {
            line(format_args!(
                "Existing holds and execution permissions remain in effect."
            ))?;
        }
    }
    for (name, task) in &value.aliases {
        line(format_args!(
            "Result for {} when settled: milkdrift workflow result {} {}",
            name.escape_debug(),
            value.workflow_id.escape_debug(),
            task.escape_debug()
        ))?;
    }
    Ok(())
}

pub(super) fn list(session: &CliSession, page: &WorkflowPageDto) -> Result<(), CliError> {
    if session.cli().json {
        return session.output("workflow.list", page);
    }
    if page.items.is_empty() {
        if page.next_cursor.is_some() {
            line(format_args!(
                "No matches on this page. Continue searching retained history."
            ))?;
        } else {
            line(format_args!("No matching workflows on this page."))?;
        }
    }
    for item in &page.items {
        line(format_args!(
            "{}  [{}]  {}",
            item.title.escape_debug(),
            item.state.escape_debug(),
            item.id.escape_debug()
        ))?;
        if let Some(project) = &item.project_id {
            line(format_args!("  Project  {}", project.escape_debug()))?;
        }
        if item.expired_tasks > 0 {
            line(format_args!(
                "  Retained tasks  {}    Tasks with expired detail  {}",
                item.task_count, item.expired_tasks
            ))?;
        } else {
            line(format_args!("  Retained tasks  {}", item.task_count))?;
        }
    }
    if let [item] = page.items.as_slice() {
        line(format_args!(
            "Inspect tasks with milkdrift workflow show {}",
            item.id.escape_debug()
        ))?;
    }
    if let Some(cursor) = &page.next_cursor {
        line(format_args!(
            "Continue with --cursor {} and keep the same search and project options.",
            cursor.escape_debug()
        ))?;
    }
    if page.truncated {
        line(format_args!("Search reached its scan limit."))?;
    }
    Ok(())
}

pub(super) fn show(session: &CliSession, work: &WorkflowReadDto) -> Result<(), CliError> {
    if session.cli().json {
        return session.output("workflow.show", work);
    }
    line(format_args!(
        "{}  [{}]",
        work.title.escape_debug(),
        work.state.escape_debug()
    ))?;
    line(format_args!(
        "Generation {}  Account {}",
        work.generation, work.account.revision
    ))?;
    if let Some(project) = &work.project_id {
        line(format_args!("Project  {}", project.escape_debug()))?;
    }
    if work.checked_goal_needs_restart {
        line(format_args!(
            "No worker can complete the required check. Start a new goal with --delegate --check-project, including any answer the planner needs."
        ))?;
    } else if work.require_project_check {
        line(format_args!(
            "A passing project check is required. Inspect the final worker's project_check output."
        ))?;
    }
    if let Some(review) = &work.review {
        line(format_args!(
            "Next decision  {}",
            review.next_decision.escape_debug()
        ))?;
    }
    line(format_args!(
        "Remaining under current limits  {} tasks  {} model batches  {} ms of execution",
        work.limits.tasks.saturating_sub(work.admitted_tasks),
        work.limits
            .model_batches
            .saturating_sub(work.admitted_model_batches),
        work.limits
            .active_execution_ms
            .saturating_sub(work.active_execution_ms),
    ))?;
    line(format_args!(
        "Active starts  {}  Uncertain outcomes  {}  Stops awaiting proof  {}",
        work.capacity.active_starts, work.capacity.waits.uncertain, work.capacity.waits.stopping,
    ))?;
    holds(work)?;
    if let Some(review) = &work.review {
        super::direction::review(work, review)?;
    }
    super::capacity::workflow(work)?;
    if work.expired_tasks > 0 {
        line(format_args!(
            "Tasks with expired detail  {}. Compact history and spending remain. Receipts can still contain submitted text.",
            work.expired_tasks
        ))?;
    }
    if let Some(currency) = &work.spending_currency {
        line(format_args!(
            "Spending currency  {}",
            currency.escape_debug()
        ))?;
    }
    if let Some(current) = &work.execution_grant {
        grant("Execution grant for new starts", current)?;
    }
    if work.can_renew {
        line(format_args!(
            "Use milkdrift workflow renew {} --generation {} --account {} --request REQUEST --reason REASON with any additional amounts.",
            work.id.escape_debug(),
            work.generation,
            work.account.revision
        ))?;
        if let Some(currency) = &work.spending_currency {
            line(format_args!(
                "Include --currency {}.",
                currency.escape_debug()
            ))?;
        }
        if let Some(offer) = &work.offered_grant {
            line(format_args!(
                "To replace the grant for new starts, include all four offered values. Amounts can stay at zero."
            ))?;
            line(format_args!(
                "  --grant-id {} --grant-revision {} --grant-digest {} --revocation-generation {}",
                offer.grant_id.escape_debug(),
                offer.grant_revision.escape_debug(),
                offer.grant_digest.escape_debug(),
                offer.revocation_generation.escape_debug()
            ))?;
        }
    }
    tasks(work)
}

fn holds(work: &WorkflowReadDto) -> Result<(), CliError> {
    if let Some(pause) = &work.pause {
        line(format_args!(
            "Paused at decision {}. {}",
            pause.generation,
            pause.question.escape_debug()
        ))?;
        line(format_args!(
            "Entered operations can still finish. Other holds remain after resume."
        ))?;
        if work.checked_goal_needs_restart {
            line(format_args!("Resume only releases the pause."))?;
        } else if work.can_edit {
            line(format_args!(
                "  milkdrift workflow resume {} {}",
                work.id.escape_debug(),
                pause.generation
            ))?;
        }
    }
    if let Some(question) = &work.wait_question {
        if let Some(source) = &work.capacity.model_admission_wait {
            line(format_args!(
                "Model hold from task {}",
                source.escape_debug()
            ))?;
        } else {
            line(format_args!("Policy hold"))?;
        }
        line(format_args!("  {}", question.escape_debug()))?;
    }
    Ok(())
}

pub(super) fn status(task: &TaskSummaryDto) -> &'static str {
    match task.state {
        TaskStateDto::Uncertain => "Uncertain · outcome unresolved",
        TaskStateDto::Stopped => "Stopped",
        TaskStateDto::Completed => "Completed",
        TaskStateDto::Failed => "Failed",
        _ if task.stop_requested => "Stopping · settlement pending",
        _ if task.entered => "Running · entry recorded",
        _ if task.started_at.is_some() => "Frozen · no entry recorded",
        _ => "Queued",
    }
}

fn tasks(work: &WorkflowReadDto) -> Result<(), CliError> {
    for task in &work.tasks {
        line(format_args!(
            "  {}  [{}]  {}",
            task.title.escape_debug(),
            status(task),
            task.id.escape_debug()
        ))?;
        if let Some(review) = &work.review {
            super::direction::task(review, task)?;
        }
        if let Some(reason) = &task.reason {
            line(format_args!("    {}", reason.escape_debug()))?;
        }
        if let Some(decision) = work.admissions.iter().find(|item| item.task_id == task.id) {
            let review = if decision.review_required {
                "  Review required"
            } else {
                ""
            };
            line(format_args!(
                "    Model proposal  {}{review}",
                decision.status.escape_debug()
            ))?;
            if let Some(reason) = &decision.reason {
                line(format_args!("    {}", reason.escape_debug()))?;
            }
        }
        if task.stop_requested {
            line(format_args!("    Stop requested"))?;
        }
        if task.has_result {
            line(format_args!(
                "    milkdrift workflow result {} {}",
                work.id.escape_debug(),
                task.id.escape_debug()
            ))?;
        }
    }
    if let Some(cursor) = &work.next_task_cursor {
        line(format_args!(
            "Continue with --cursor {}",
            cursor.escape_debug()
        ))?;
    }
    Ok(())
}

// A failed choice must leave stdout empty. Use only this authenticated
// page and let the reader choose a task, even if only one result is visible.
pub(super) fn result_choices(work: &WorkflowReadDto) -> Result<bool, CliError> {
    use std::io::Write as _;
    let mut errors = std::io::stderr().lock();
    let mut shown = false;
    for task in work.tasks.iter().filter(|task| task.has_result) {
        shown = true;
        writeln!(
            errors,
            "  {}  [{}]",
            task.title.escape_debug(),
            status(task)
        )?;
        writeln!(
            errors,
            "    milkdrift workflow result {} {}",
            work.id.escape_debug(),
            task.id.escape_debug()
        )?;
    }
    if let Some(cursor) = &work.next_task_cursor {
        writeln!(
            errors,
            "More tasks  milkdrift workflow show {} --cursor {}",
            work.id.escape_debug(),
            cursor.escape_debug()
        )?;
    }
    Ok(shown)
}

pub(super) fn result(
    session: &CliSession,
    workflow: &str,
    task: &str,
    value: &TaskResultDto,
) -> Result<(), CliError> {
    if session.cli().json {
        return session.output("workflow.result", value);
    }
    if let Some(worker) = &value.project_worker {
        use milkdrift_control_protocol::task_execution::TaskProjectAccessDto;
        let access = match worker.access {
            TaskProjectAccessDto::Read => "read only",
            TaskProjectAccessDto::Write => "read and write",
            TaskProjectAccessDto::None => "no access",
        };
        line(format_args!(
            "Selected Podman worker  {} · generation {} · {} · {access}",
            worker.capability.escape_debug(),
            worker.generation,
            worker.directory.escape_debug()
        ))?;
    }
    if value.text_unavailable {
        line(format_args!(
            "Some output is unavailable as text. Inspect the retained artifacts."
        ))?;
    }
    // The daemon places a published final_text first in its combined UTF-8 preview.
    // Use the named byte boundary, never a guess based on JSON or line breaks.
    let answer = value
        .outputs
        .get("final_text")
        .filter(|output| output.available && output.media_type.as_deref() == Some("text/plain"))
        .and_then(|output| usize::try_from(output.bytes).ok())
        .filter(|size| {
            *size > 0
                && (*size == value.text.len() || value.text.as_bytes().get(*size) == Some(&b'\n'))
        })
        .and_then(|size| value.text.get(..size));
    if value.text_truncated && answer.is_none() {
        line(format_args!(
            "Result preview (full digest {})",
            value.digest.escape_debug()
        ))?;
    }
    for text in answer.unwrap_or(&value.text).lines() {
        // Preserve line breaks while keeping remote control characters out of the terminal.
        line(format_args!(
            "{}",
            text.chars()
                .map(|ch| if ch.is_control() && ch != '\t' {
                    '\u{fffd}'
                } else {
                    ch
                })
                .collect::<String>()
        ))?;
    }
    if value.text.is_empty() && value.outputs.is_empty() && !value.text_unavailable {
        line(format_args!("No text in this result."))?;
    }
    let multiple = value.outputs.len() > 1;
    if multiple {
        line(format_args!(
            "For a verifier, compare the exact named output required by the check."
        ))?;
    }
    if multiple || value.text.is_empty() || value.text_unavailable {
        for (name, output) in &value.outputs {
            let name = name.escape_debug();
            if output.available
                && let Some(id) = &output.artifact_id
            {
                line(format_args!(
                    "Output {name} ({} bytes)  milkdrift artifact get {} --output NEW_FILE",
                    output.bytes,
                    id.escape_debug()
                ))?;
            } else {
                line(format_args!("Output {name} is unavailable."))?;
            }
        }
    }
    if answer.is_some_and(|text| text.len() < value.text.len() || value.text_truncated) {
        line(format_args!(
            "\nUse --json for the combined preview and artifact IDs."
        ))?;
    } else if !multiple {
        for id in &value.artifacts {
            line(format_args!("Artifact: {}", id.escape_debug()))?;
        }
    }
    if let Some(output) = &value.follow_up_output {
        line(format_args!(
            "A follow-up adds a task using {} as context. Choose a model with --agent if needed.",
            output.escape_debug()
        ))?;
        line(format_args!(
            "  milkdrift workflow follow-up {} 'QUESTION' --from {}",
            workflow.escape_debug(),
            task.escape_debug(),
        ))?;
    }
    Ok(())
}

pub(super) fn capabilities(
    session: &CliSession,
    available: &TaskSessionDto,
) -> Result<(), CliError> {
    if session.cli().json {
        return session.output("workflow.capabilities", available);
    }
    line(format_args!(
        "Available on {} for {}",
        available.daemon_name.escape_debug(),
        available.actor_id.escape_debug()
    ))?;
    if available.capabilities.is_empty() {
        line(format_args!(
            "No executors available. Ask the daemon operator to register one and grant this account access."
        ))?;
    }
    for cap in &available.capabilities {
        let contract = available
            .authoring
            .iter()
            .find(|item| item.capability == *cap);
        let label = contract.map_or(cap.id.as_str(), |item| &item.label);
        line(format_args!(
            "  {}  --agent {}  ({})",
            label.escape_debug(),
            cap.id.escape_debug(),
            cap.operation.escape_debug()
        ))?;
        if let Some(selected) = contract {
            let writes = if selected.requires_allow_writes {
                "direction requires allow_writes even without tools"
            } else {
                "operation itself needs no write permission"
            };
            line(format_args!(
                "    Generation {} · external effects {} · {writes}",
                selected.generation,
                selected.side_effect.escape_debug(),
            ))?;
        }
        if let Some(model) = contract.filter(|item| item.category == "model") {
            let available = |enabled| if enabled { "available" } else { "unavailable" };
            line(format_args!(
                "    Task proposals {} · ongoing review {}",
                available(model.supports_actions),
                available(model.supports_assessment),
            ))?;
            line(format_args!(
                "    Process tools {} · project files {} · project checks {}",
                available(model.supports_tools),
                available(model.supports_file_tools),
                available(super::start::project_check(model).is_some()),
            ))?;
        }
    }
    Ok(())
}
