//! Keep the proposed effects separate from the current direction and
//! earlier approvals. All task permissions come from the daemon's page.
use super::Review;
use crate::{error::CliError, output::line};
use milkdrift_control_protocol::tasks::{
    CheckApprovalDto, ProtectedCheckDto, TaskStateDto, TaskSummaryDto, WorkflowDecisionDto,
    WorkflowOperationDto, WorkflowReadDto, WorkflowReviewDto,
};

fn permission(enabled: bool) -> &'static str {
    if enabled { "allowed" } else { "held" }
}

fn operations(operations: &[WorkflowOperationDto]) -> Result<(), CliError> {
    line(format_args!(
        "Reviewed operations still require a current execution grant"
    ))?;
    for op in operations {
        line(format_args!(
            "  {} / {}  generation {}  tools {}  writes {}",
            op.capability.escape_debug(),
            op.operation.escape_debug(),
            op.generation,
            op.allow_tools,
            op.allow_writes,
        ))?;
    }
    Ok(())
}

fn check(workflow: &str, check: &ProtectedCheckDto) -> Result<(), CliError> {
    let approval = if check.owner_approval {
        "original owner only"
    } else {
        "direct approver"
    };
    line(format_args!(
        "  Check {}  {}  output {} must equal {:?}",
        check.name.escape_debug(),
        approval,
        check.output.escape_debug(),
        check.positive
    ))?;
    line(format_args!(
        "    Inspect verifier with milkdrift workflow task {} {}",
        workflow.escape_debug(),
        check.verifier.escape_debug()
    ))
}

fn dissent(workflow: &str, task: Option<&str>) -> Result<(), CliError> {
    if let Some(task) = task {
        line(format_args!(
            "  Challenge  milkdrift workflow result {} {}",
            workflow.escape_debug(),
            task.escape_debug()
        ))?;
    }
    Ok(())
}

pub(super) fn proposal(review: &Review) -> Result<(), CliError> {
    let preview = &review.preview;
    line(format_args!(
        "Review {} at generation {} on {} as {}",
        review.workflow_id.escape_debug(),
        preview.generation,
        review.daemon_id.escape_debug(),
        review.actor_id.escape_debug(),
    ))?;
    match &review.decision {
        WorkflowDecisionDto::Assess {
            check,
            reviewer,
            sources,
            round_limit,
            stall_limit,
            reason,
        } => {
            line(format_args!(
                "Allow {} to assess {} while away. Up to {} total rounds, wait after {} without progress.",
                reviewer.escape_debug(),
                check.escape_debug(),
                round_limit,
                stall_limit
            ))?;
            line(format_args!(
                "  Sources {sources:?}  {}",
                reason.escape_debug()
            ))?;
        }
        WorkflowDecisionDto::DisableAssessment { check, reason } => {
            line(format_args!(
                "Withdraw assessment for {}  {}",
                check.escape_debug(),
                reason.escape_debug()
            ))?;
        }
        WorkflowDecisionDto::Enroll {
            objective,
            reason,
            operations: allowed,
            carry,
            ..
        } => {
            line(format_args!(
                "Enroll  {}  {}",
                objective.escape_debug(),
                reason.escape_debug()
            ))?;
            operations(allowed)?;
            line(format_args!("  Include {carry:?}"))?;
        }
        WorkflowDecisionDto::Redirect {
            objective,
            reason,
            dissent: challenge,
            carry,
        } => {
            line(format_args!(
                "Redirect  {}  {}",
                objective.escape_debug(),
                reason.escape_debug()
            ))?;
            dissent(&review.workflow_id, challenge.as_deref())?;
            line(format_args!(
                "  Carry forward {carry:?}. Other earlier work is held. Review evidence again for this direction."
            ))?;
        }
        WorkflowDecisionDto::Amend { reason, .. } => {
            line(format_args!(
                "Replace the complete check list and reopen approvals  {}",
                reason.escape_debug()
            ))?;
        }
        WorkflowDecisionDto::Attest { check, reason } => {
            line(format_args!(
                "Approve evidence for {}  {}",
                check.escape_debug(),
                reason.escape_debug()
            ))?;
        }
        WorkflowDecisionDto::Stop { reason } => {
            line(format_args!(
                "Withdraw future work and request cancellation of outstanding effects  {}",
                reason.escape_debug()
            ))?;
        }
        WorkflowDecisionDto::Finish { reason } => {
            line(format_args!(
                "Request completion  {}",
                reason.escape_debug()
            ))?;
        }
    }
    line(format_args!(
        "Checks after this change  {}",
        preview.checks.len()
    ))?;
    for item in &preview.checks {
        check(&review.workflow_id, item)?;
    }
    if let Some(other) = &preview.additional {
        line(format_args!(
            "Beyond this preview  {} lose permission, {} gain it, {} stay permitted, {} stay held. {} have outstanding effects. Stop requests for {} tasks. Inspect the workflow pages before accepting.",
            other.withdrawn,
            other.released,
            other.retained,
            other.held,
            other.outstanding,
            other.stop_requests
        ))?;
    }
    for effect in &preview.tasks {
        let entry = if effect.entered {
            "entry recorded"
        } else if effect.frozen {
            "frozen before entry"
        } else {
            "no recorded start"
        };
        let stop = match (effect.requests_stop, effect.entered) {
            (true, false) => "  stops before entry",
            (true, true) => "  stop requested, effects may still occur",
            (false, _) => "",
        };
        line(format_args!(
            "  {}  {}  version {}  {:?}  {}  direction permission {} to {}{stop}",
            effect.task.escape_debug(),
            effect.title.escape_debug(),
            effect.version,
            effect.state,
            entry,
            permission(effect.currently_permitted),
            permission(effect.permitted),
        ))?;
        for root in &effect.paths {
            line(format_args!(
                "    {}  {}",
                if root.write { "Write" } else { "Read" },
                root.path.escape_debug()
            ))?;
        }
    }
    for evidence in &preview.evidence {
        line(format_args!(
            "  Evidence {} / {}  artifact {}  digest {}",
            evidence.task.escape_debug(),
            evidence.output.escape_debug(),
            evidence.artifact_id.escape_debug(),
            evidence.digest.escape_debug()
        ))?;
    }
    line(format_args!(
        "Recorded entries can still finish and stay charged. A stop request needs settlement evidence."
    ))
}

fn approval(status: &str, name: &str, value: &CheckApprovalDto) -> Result<(), CliError> {
    line(format_args!(
        "    {} approval for {}  {} at generation {}  {}",
        status,
        name.escape_debug(),
        value.actor.escape_debug(),
        value.generation,
        value.reason.escape_debug(),
    ))?;
    line(format_args!(
        "      Evidence  {}",
        value.evidence.escape_debug()
    ))
}

pub(in crate::command::workflow) fn review(
    work: &WorkflowReadDto,
    view: &WorkflowReviewDto,
) -> Result<(), CliError> {
    let workflow = &work.id;
    if let Some(current) = &view.direction {
        line(format_args!(
            "Direction {}  {}",
            current.version,
            current.objective.escape_debug()
        ))?;
        line(format_args!("  Reason  {}", current.reason.escape_debug()))?;
        if current.stopped {
            line(format_args!(
                "  Future work withdrawn. Outstanding effects can still settle."
            ))?;
        }
        dissent(workflow, current.dissent.as_deref())?;
        operations(&current.operations)?;
        for item in &current.checks {
            check(workflow, item)?;
            if let Some(value) = current.approvals.get(&item.name) {
                approval("Current", &item.name, value)?;
            } else if let Some(task) = work.tasks.iter().find(|task| task.id == item.verifier) {
                line(format_args!(
                    "    Verifier  {}  No approval recorded.",
                    super::super::display::status(task)
                ))?;
                if task.has_result {
                    line(format_args!(
                        "    Find the named output with milkdrift --json workflow result {} {}",
                        workflow.escape_debug(),
                        task.id.escape_debug()
                    ))?;
                }
            } else {
                line(format_args!(
                    "    Verifier outside this page. No approval recorded. If available, find the named output with milkdrift --json workflow result {} {}",
                    workflow.escape_debug(),
                    item.verifier.escape_debug()
                ))?;
            }
        }
        for assessment in view.assessments.iter().flatten() {
            line(format_args!(
                "  {} {} by {}  {}  rounds {}/{}  without progress {}/{}",
                if assessment.status == "disabled" {
                    "Earlier assessment"
                } else {
                    "Assessment"
                },
                assessment.check.escape_debug(),
                assessment.reviewer.escape_debug(),
                assessment.status.escape_debug(),
                assessment.rounds,
                assessment.round_limit,
                assessment.streak,
                assessment.stall_limit
            ))?;
            line(format_args!(
                "    Evidence needed  {}",
                assessment.gap.escape_debug()
            ))?;
            if assessment
                .decisions
                .first()
                .is_none_or(|latest| latest.reason != assessment.reason)
            {
                line(format_args!("    {}", assessment.reason.escape_debug()))?;
            }
            if let Some(task) = &assessment.source {
                line(format_args!(
                    "    Reviewing in task {}",
                    task.escape_debug()
                ))?;
            }
            for decision in &assessment.decisions {
                line(format_args!(
                    "    Generation {}  {} from {}  {}",
                    decision.generation,
                    decision.disposition.escape_debug(),
                    decision.source.escape_debug(),
                    decision.reason.escape_debug()
                ))?;
                for task in &decision.tasks {
                    line(format_args!("      Accepted task {}", task.escape_debug()))?;
                }
            }
        }
        for change in &current.changes {
            line(format_args!(
                "  Generation {}  {} by {}  {}",
                change.generation,
                change.action.escape_debug(),
                change.actor.escape_debug(),
                change.reason.escape_debug()
            ))?;
            for (name, value) in &change.superseded {
                approval("Superseded", name, value)?;
            }
        }
    } else if view.can_steer {
        line(format_args!(
            "Manual workflow. No direction has been adopted."
        ))?;
    }
    if view.direction.is_some() || view.can_steer {
        line(format_args!(
            "Your scope  steer {}  amend checks {}  approve evidence {}  original owner {}  ongoing assessment {}  withdraw assessment {}",
            view.can_steer,
            view.can_amend,
            view.can_attest,
            view.is_owner,
            view.can_assess,
            view.can_withdraw_assessment
        ))?;
    }
    if !view.recent.is_empty() {
        line(format_args!("Your recent accepted requests"))?;
        for accepted in &view.recent {
            line(format_args!(
                "  Generation {}  milkdrift workflow receipt {:?}",
                accepted.generation, accepted.request_id
            ))?;
        }
    }
    Ok(())
}

pub(in crate::command::workflow) fn task(
    view: &WorkflowReviewDto,
    task: &TaskSummaryDto,
) -> Result<(), CliError> {
    let includes = |items: &[String]| items.contains(&task.id);
    if includes(&view.held) {
        let scope = match task.state {
            TaskStateDto::Completed | TaskStateDto::Stopped | TaskStateDto::Failed => {
                "Settled history outside the current direction"
            }
            _ if task.entered => {
                "Outside the current direction. The recorded entry can still settle."
            }
            _ => "Held outside the current direction",
        };
        line(format_args!("    {scope}"))?;
    }
    if includes(&view.carried) {
        line(format_args!("    Reviewed for carry-forward"))?;
    }
    if includes(&view.protected) {
        line(format_args!("    Protected by an evidence check"))?;
    }
    if includes(&view.outstanding) {
        line(format_args!("    Entry recorded. Effect still unsettled."))?;
    }
    Ok(())
}
