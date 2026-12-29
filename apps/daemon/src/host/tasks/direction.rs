//! Both clients receive the same scoped review. Keep internal permission
//! sets, stored approval credentials and off-page rows out of the response.
use super::{
    ActorSession, AuthorityOperation, Owner, PublicFailure, TaskWindow, WorkflowId, failure, reads,
};
use milkdrift_blueprint::{WorkflowDecision, WorkflowOperation};
use milkdrift_control_protocol::{
    ErrorCode,
    tasks::{
        AdditionalImpactsDto, CheckApprovalDto, DirectionDto, DirectionEvidenceDto,
        DirectionImpactDto, DirectionPreviewDto, DirectionPreviewRequest, PathAccess,
        RecentAcceptanceDto, ReviewedChangeDto, TaskSummaryDto, WorkflowDecisionDto,
        WorkflowReviewDto,
    },
};
use milkdrift_runtime::{AssessmentStatus, CheckApproval, Steering};
use std::collections::BTreeMap;

// Withdrawing permission needs the actor's current grant, but it does
// not need the former executors to remain available for new work.
fn withdraws_permission(decision: &WorkflowDecision) -> bool {
    matches!(
        decision,
        WorkflowDecision::Stop { .. } | WorkflowDecision::DisableAssessment { .. }
    )
}

impl Owner {
    pub(super) fn direction_decision(
        &self,
        session: &ActorSession,
        workflow: &WorkflowId,
        choice: WorkflowDecisionDto,
    ) -> Result<WorkflowDecision, PublicFailure> {
        let decision: WorkflowDecision =
            serde_json::from_value(serde_json::to_value(choice).map_err(failure)?)
                .map_err(failure)?;
        decision.validate().map_err(failure)?;
        match &decision {
            decision if withdraws_permission(decision) => {}
            WorkflowDecision::Enroll { operations, .. } => {
                self.check_operations(session, operations, &decision)?
            }
            _ => {
                let record = self.task_window(
                    session,
                    workflow,
                    super::TaskSelection::Page {
                        after: None,
                        limit: 1,
                    },
                )?;
                if let Some(direction) = record.steering {
                    self.check_operations(session, &direction.operations, &decision)?;
                }
            }
        }
        Ok(decision)
    }

    fn check_operations(
        &self,
        session: &ActorSession,
        operations: &[WorkflowOperation],
        decision: &WorkflowDecision,
    ) -> Result<(), PublicFailure> {
        let choices = self.capability_generations(session)?;
        // Check the whole selection before suggesting a permission change.
        // A missing generation or lost peer grant takes precedence.
        let mut refusal = None;
        for (index, selection) in operations.iter().enumerate() {
            let selected = choices
                .iter()
                .filter(|entry| {
                    entry.current
                        && !entry.draining
                        && entry.capability.as_str() == selection.capability
                        && entry.descriptor_revision == selection.generation
                })
                .find_map(|entry| {
                    let (operation, contract) = entry
                        .operation_contracts
                        .iter()
                        .find(|(operation, _)| operation.as_str() == selection.operation)?;
                    let authoring = entry.task_authoring.get(operation);
                    // Peer processes cannot inherit local tool grants.
                    let allowed = match entry.locality {
                        milkdrift_capability::Locality::Peer => {
                            entry.peer.is_some()
                                && entry.category
                                    == milkdrift_capability::CapabilityCategory::Process
                                && !selection.allow_tools
                        }
                        _ => authoring.is_some_and(|a| !selection.allow_tools || a.supports_tools),
                    };
                    allowed.then_some((entry, operation, contract, authoring))
                });
            let Some((entry, operation, contract, authoring)) = selected else {
                return Err(PublicFailure::new(
                    ErrorCode::Conflict,
                    "An executor, its allowed tools or its generation has changed. Review the current choices.",
                    false,
                ));
            };
            if let Some(peer) = &entry.peer {
                self.authorize_peer(
                    session,
                    peer.as_str(),
                    AuthorityOperation::InspectPeer,
                    "review:workflow-executor",
                )?;
            }
            if refusal.is_some() {
                continue;
            }
            if !selection.allow_writes
                && let Some(reason) = Steering::write_requirement(contract.side_effect())
            {
                let mut error = PublicFailure::new(
                    ErrorCode::Conflict,
                    format!("For {} ({}), {reason}.", entry.capability, operation),
                    false,
                );
                error
                    .details
                    .insert("requires_allow_writes_index".into(), index.to_string());
                refusal = Some(error);
            } else if let WorkflowDecision::Assess { reviewer, .. } = decision
                && reviewer == &selection.capability
                && operation.as_str() == "model.generate"
                && !authoring.is_some_and(|a| {
                    super::authoring::supports_assessment(&entry.category, operation, a)
                })
            {
                let mut error = PublicFailure::new(
                    ErrorCode::Conflict,
                    "This model cannot return the structured proposals needed for ongoing review. Choose an eligible model in the direction or follow up manually.",
                    false,
                );
                error
                    .details
                    .insert("reviewer_unsupported".into(), "true".into());
                refusal = Some(error);
            }
        }
        refusal.map_or(Ok(()), Err)
    }

    pub(super) fn preview_direction(
        &self,
        session: &ActorSession,
        workflow: &str,
        request: DirectionPreviewRequest,
    ) -> Result<DirectionPreviewDto, PublicFailure> {
        let id = WorkflowId::new(workflow).map_err(failure)?;
        let decision: WorkflowDecision =
            serde_json::from_value(serde_json::to_value(request.decision).map_err(failure)?)
                .map_err(failure)?;
        let review = self
            .workflow()?
            .task_control
            .preview_direction(
                &session.context,
                &id,
                request.expected_generation,
                &decision,
            )
            .map_err(super::super::read_model::public_control)?;
        if !withdraws_permission(&decision) {
            self.check_operations(session, &review.operations, &decision)?;
        }
        let (tasks, additional) = impact_window(review.tasks.into_iter().map(|impact| {
            DirectionImpactDto {
                task: impact.task.to_string(),
                version: impact.version,
                title: impact.title,
                state: reads::public_state(impact.state),
                currently_permitted: impact.currently_permitted,
                permitted: impact.permitted,
                requests_stop: impact.requests_stop,
                frozen: impact.frozen,
                entered: impact.entered,
                paths: impact
                    .paths
                    .into_iter()
                    .map(|claim| PathAccess {
                        path: claim.path,
                        write: claim.write,
                    })
                    .collect(),
            }
        }))?;
        let response = DirectionPreviewDto {
            generation: review.generation,
            proof: review.proof,
            tasks,
            additional,
            evidence: review
                .evidence
                .into_iter()
                .map(|(task, output, reference)| DirectionEvidenceDto {
                    task: task.to_string(),
                    output,
                    artifact_id: reference.identity().into(),
                    digest: reference.digest().into(),
                })
                .collect(),
            checks: serde_json::from_value(serde_json::to_value(review.checks).map_err(failure)?)
                .map_err(failure)?,
        };
        if serde_json::to_vec(&response).map_err(failure)?.len() > 1_100_000 {
            return Err(failure(
                "The evidence exceeds the review window. Select fewer sources before continuing.",
            ));
        }
        Ok(response)
    }
}

fn impact_window(
    impacts: impl Iterator<Item = DirectionImpactDto>,
) -> Result<(Vec<DirectionImpactDto>, Option<AdditionalImpactsDto>), PublicFailure> {
    let mut page = Vec::new();
    let mut remaining = 400_000usize;
    let mut others = None;
    for impact in impacts {
        if others.is_none()
            && page.len() < 64
            && let Some(left) =
                remaining.checked_sub(serde_json::to_vec(&impact).map_err(failure)?.len())
        {
            remaining = left;
            page.push(impact);
            continue;
        }
        let counts = others.get_or_insert_with(AdditionalImpactsDto::default);
        counts.stop_requests += u32::from(impact.requests_stop);
        match (impact.currently_permitted, impact.permitted) {
            (true, false) => counts.withdrawn += 1,
            (false, true) => counts.released += 1,
            (true, true) => counts.retained += 1,
            (false, false) => counts.held += 1,
        }
        if impact.entered
            && matches!(
                impact.state,
                milkdrift_control_protocol::tasks::TaskStateDto::Running
                    | milkdrift_control_protocol::tasks::TaskStateDto::Uncertain
            )
        {
            counts.outstanding += 1;
        }
    }
    Ok((page, others))
}

fn approvals(values: &BTreeMap<String, CheckApproval>) -> BTreeMap<String, CheckApprovalDto> {
    values
        .iter()
        .map(|(name, value)| {
            (
                name.clone(),
                CheckApprovalDto {
                    actor: value.actor.clone(),
                    generation: value.generation,
                    evidence: value.evidence.clone(),
                    reason: value.reason.clone(),
                },
            )
        })
        .collect()
}

fn direction(s: &Steering) -> Result<DirectionDto, PublicFailure> {
    Ok(DirectionDto {
        version: s.version,
        objective: s.objective.clone(),
        reason: s.reason.clone(),
        dissent: s.dissent.as_ref().map(ToString::to_string),
        operations: serde_json::from_value(serde_json::to_value(&s.operations).map_err(failure)?)
            .map_err(failure)?,
        checks: serde_json::from_value(serde_json::to_value(&s.checks).map_err(failure)?)
            .map_err(failure)?,
        approvals: approvals(&s.approvals),
        stopped: s.stopped,
        changes: s
            .changes
            .iter()
            .map(|change| ReviewedChangeDto {
                actor: change.actor.clone(),
                generation: change.generation,
                action: change.action.clone(),
                reason: change.reason.clone(),
                superseded: approvals(&change.superseded),
            })
            .collect(),
    })
}

pub(super) fn review(
    record: &TaskWindow,
    session: &ActorSession,
    page: &[TaskSummaryDto],
    can_edit: bool,
    permitted: impl Fn(AuthorityOperation) -> bool,
    may_read: impl Fn(&str) -> Result<bool, PublicFailure>,
) -> Result<WorkflowReviewDto, PublicFailure> {
    let steering = record.steering.as_ref();
    let mut held = Vec::new();
    let mut protected = Vec::new();
    let mut carried = Vec::new();
    let mut outstanding = Vec::new();
    for (id, task) in &record.tasks {
        if !page.iter().any(|item| item.id == id.as_str()) {
            continue;
        }
        if let Some(s) = steering {
            if !s.permits(task) {
                held.push(id.to_string());
            }
            if s.protects(id) {
                protected.push(id.to_string());
            }
            if s.carries(id) {
                carried.push(id.to_string());
            }
        }
        if !task.state.is_settled() && task.frozen.as_ref().is_some_and(|start| start.entered) {
            outstanding.push(id.to_string());
        }
    }
    let actor = session.context.actor().as_str();
    let is_owner = actor == record.owner_actor;
    let can_steer = permitted(AuthorityOperation::SteerWorkflow);
    let can_attest = permitted(AuthorityOperation::ApproveWorkflowEvidence);
    let next_decision = match steering {
        None if can_steer => "Continue with ordinary tasks or choose a direction.",
        None => "Review the workflow tasks.",
        Some(s) if s.stopped => "Work was stopped. Check any remaining effects.",
        Some(_) if record.header.activity.state == "completed" => {
            if can_steer {
                "Complete. Review the evidence or choose a new direction."
            } else {
                "Complete. Review the evidence."
            }
        }
        Some(_) if record.pause.is_some() && !can_edit => "Review the pause.",
        Some(_) if record.pause.is_some() => "Review the pause before resuming.",
        Some(_) if record.header.activity.wait_question.is_some() => {
            "Review the outstanding question."
        }
        Some(_)
            if record
                .assessment
                .values()
                .any(|a| a.status() == AssessmentStatus::Waiting) =>
        {
            "Check what the reviewer needs."
        }
        Some(_)
            if record.assessment.values().any(|a| {
                matches!(
                    a.status(),
                    AssessmentStatus::Pending | AssessmentStatus::Reviewing
                )
            }) =>
        {
            "The daemon is reviewing the evidence. You can leave and return later."
        }
        Some(_) if record.header.activity.active_starts > 0 => {
            "Check the outstanding work and any unresolved effects."
        }
        // A task page cannot prove that the verifier consumed the required
        // publications and returned the exact verdict. Preview checks both.
        Some(s) if s.checks.len() != s.approvals.len() => {
            if !can_attest {
                "Review the open checks. Your current grant does not allow approval."
            } else if !is_owner
                && s.checks
                    .iter()
                    .all(|check| check.owner_approval || s.approvals.contains_key(&check.name))
            {
                "Review the open checks. Only the original owner can approve these checks."
            } else {
                "Review the open checks. Inspect each verifier’s inputs and result."
            }
        }
        Some(_) if can_steer => "Review remaining work before finishing.",
        Some(_) => "Review remaining work.",
    };
    // Reviewers can quote their inputs. Recheck the response before
    // disclosing model text, even when its task is outside the visible page.
    let mut assessments = Vec::new();
    for (check, p) in &record.assessment {
        let mut reason = p.reason.clone();
        let mut decisions = Vec::new();
        for d in &p.decisions {
            let allowed = match d.response_artifact.as_deref() {
                Some(id) => may_read(id)?,
                None => true,
            };
            let explanation = if allowed {
                d.reason.clone()
            } else {
                let restricted = "Read access to the reviewer response is required.";
                if p.reason == d.reason {
                    reason = restricted.to_owned();
                }
                restricted.to_owned()
            };
            decisions.push(milkdrift_control_protocol::tasks::AssessmentDecisionDto {
                source: d.source.to_string(),
                disposition: d.disposition.clone(),
                reason: explanation,
                generation: d.generation,
                tasks: d.tasks.iter().map(ToString::to_string).collect(),
            });
        }
        assessments.push(milkdrift_control_protocol::tasks::AssessmentDto {
            check: check.clone(),
            reviewer: p.reviewer.clone(),
            sources: p.sources.iter().map(ToString::to_string).collect(),
            rounds: p.rounds,
            round_limit: p.round_limit,
            streak: p.streak,
            stall_limit: p.stall_limit,
            status: match p.status() {
                AssessmentStatus::Disabled => "disabled",
                AssessmentStatus::Reviewing => "reviewing",
                AssessmentStatus::Waiting => "waiting",
                AssessmentStatus::Pending => "pending",
                AssessmentStatus::Watching => "watching",
            }
            .into(),
            reason,
            gap: p.gap.clone(),
            source: p.source.as_ref().map(ToString::to_string),
            version: p.version,
            decisions,
        });
    }
    let can_withdraw_assessment =
        is_owner && can_edit && can_steer && permitted(AuthorityOperation::AssessWorkflow);
    Ok(WorkflowReviewDto {
        can_assess: can_withdraw_assessment
            && session
                .context
                .authority()
                .matches_execution(&record.execution_authority),
        can_withdraw_assessment,
        assessments: (!assessments.is_empty()).then_some(assessments),
        can_steer,
        can_amend: permitted(AuthorityOperation::AmendWorkflowCriteria),
        can_attest,
        is_owner,
        direction: steering.map(direction).transpose()?,
        recent: record
            .recent_acceptances(actor)
            .map(|(key, generation)| RecentAcceptanceDto {
                request_id: key.into(),
                generation,
            })
            .collect(),
        held,
        protected,
        carried,
        outstanding,
        next_decision: next_decision.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::{AdditionalImpactsDto, DirectionImpactDto, impact_window};
    use milkdrift_control_protocol::tasks::TaskStateDto;

    #[test]
    fn preview_counts_all_off_page_permissions_and_only_unsettled_entries()
    -> Result<(), Box<dyn std::error::Error>> {
        let rows = (0..68).map(|id| DirectionImpactDto {
            task: id.to_string(),
            version: 1,
            title: "Clock".into(),
            state: if id == 64 {
                TaskStateDto::Uncertain
            } else {
                TaskStateDto::Completed
            },
            currently_permitted: id % 2 == 0,
            permitted: id % 4 >= 2,
            requests_stop: id == 64,
            entered: true,
            frozen: true,
            paths: Vec::new(),
        });
        let (page, rest) = impact_window(rows).map_err(|_| "review failed")?;
        assert_eq!(page.len(), 64);
        assert_eq!(
            rest,
            Some(AdditionalImpactsDto {
                withdrawn: 1,
                released: 1,
                held: 1,
                retained: 1,
                outstanding: 1,
                stop_requests: 1,
            })
        );
        Ok(())
    }
}
