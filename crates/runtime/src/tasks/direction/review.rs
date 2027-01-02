use super::{
    CheckApproval, DirectionImpact, DirectionPreview, RECENT_CHANGES, ReviewedChange, Steering,
    TaskId, TaskRuntime, TaskState, TimestampMillis, WorkflowDecision, WorkflowId, WorkflowRecord,
    invalid,
};
use crate::RuntimeError;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

fn bind(proof: &str, claim: &crate::CommandAuthorityClaim) -> Result<String, RuntimeError> {
    Ok(blake3::hash(&serde_json::to_vec(&(proof, claim))?).to_string())
}

impl TaskRuntime {
    /// Evaluate a prospective direction without consuming a key, starting
    /// work or modifying the workflow. Control must first check the actor
    /// and then authorize every returned evidence reference.
    ///
    /// # Errors
    /// Refuses a stale generation, unsupported decision or incomplete review.
    pub fn preview_direction(
        &self,
        actor: &str,
        workflow: &WorkflowId,
        expected_generation: u64,
        decision: &WorkflowDecision,
        claim: Option<&crate::CommandAuthorityClaim>,
    ) -> Result<DirectionPreview, RuntimeError> {
        let mut record = self.direction_workflow(workflow, decision)?;
        if record.generation != expected_generation {
            return Err(invalid("workflow changed; review the new generation"));
        }
        if record.goal_check.is_some() {
            return Err(crate::tasks::admission::checked_plan_error());
        }
        let mut roots = record.review_roots(decision);
        let (next, proof) = record.prepare_direction(actor, decision, claim)?;
        let mut tasks = Vec::new();
        let mut evidence = Vec::new();
        roots.extend(next.pins().cloned());
        for (id, task) in &record.tasks {
            tasks.push(DirectionImpact {
                task: id.clone(),
                version: task.version,
                title: task.definition.title.clone(),
                state: task.state,
                frozen: task.frozen.is_some(),
                entered: task.frozen.as_ref().is_some_and(|s| s.entered),
                currently_permitted: record.permits_task(id),
                permitted: next.permits(task),
                requests_stop: record.requests_stop(task, &next),
                paths: task.definition.paths.clone(),
            });
            if roots.contains(id)
                && let Some(result) = task.effective_result()
            {
                for (name, reference) in &result.outputs {
                    evidence.push((id.clone(), name.clone(), reference.clone()));
                }
            }
        }
        Ok(DirectionPreview {
            operations: next.operations,
            approvals: if matches!(decision, WorkflowDecision::Finish { .. }) {
                next.approvals.into_values().collect()
            } else {
                Vec::new()
            },
            proof,
            generation: record.generation,
            tasks,
            evidence,
            checks: next.checks,
        })
    }
}

impl WorkflowRecord {
    fn reviewed_versions(&self, ids: &[TaskId]) -> Result<BTreeMap<TaskId, u64>, RuntimeError> {
        ids.iter()
            .map(|id| {
                let task = self
                    .tasks
                    .get(id)
                    .ok_or_else(|| invalid("unknown reviewed task"))?;
                Ok((id.clone(), task.version))
            })
            .collect()
    }

    pub(in crate::tasks) fn review_roots(&self, decision: &WorkflowDecision) -> BTreeSet<TaskId> {
        let mut ids = BTreeSet::new();
        if let WorkflowDecision::Assess { sources, .. } = decision {
            ids.extend(sources.iter().cloned());
            ids.extend(self.steering.iter().flat_map(|s| s.dissent.iter().cloned()));
        }
        if let Some(s) = &self.steering {
            ids.extend(s.protected.iter().cloned());
            ids.extend(s.carried.iter().cloned());
        }
        if let WorkflowDecision::Enroll { checks, .. } | WorkflowDecision::Amend { checks, .. } =
            decision
        {
            ids.extend(checks.iter().map(|check| check.verifier.clone()));
        }
        if let WorkflowDecision::Enroll { carry, .. } | WorkflowDecision::Redirect { carry, .. } =
            decision
        {
            ids.extend(carry.iter().cloned());
        }
        if let WorkflowDecision::Redirect {
            dissent: Some(source),
            ..
        } = decision
        {
            ids.insert(source.clone());
        }
        ids
    }

    fn review_proof(
        &self,
        actor: &str,
        decision: &WorkflowDecision,
    ) -> Result<String, RuntimeError> {
        let mut hash = blake3::Hasher::new();
        serde_json::to_writer(
            &mut hash,
            &(
                actor,
                &self.id,
                self.generation,
                &self.steering,
                &self.assessment,
                decision,
                &self.inputs,
            ),
        )?;
        for task in self.tasks.values() {
            serde_json::to_writer(&mut hash, task)?;
        }
        Ok(hash.finalize().to_string())
    }

    fn review(&self, actor: &str, decision: &WorkflowDecision) -> Result<Steering, RuntimeError> {
        let generation = self
            .generation
            .checked_add(1)
            .ok_or_else(|| invalid("workflow generation exhausted"))?;
        let mut superseded = BTreeMap::new();
        let mut next;
        match decision {
            WorkflowDecision::Enroll {
                objective,
                reason,
                operations,
                checks,
                carry,
            } => {
                if self.steering.is_some() {
                    return Err(invalid("this workflow already has a direction"));
                }
                next = Steering {
                    version: generation,
                    objective: objective.clone(),
                    reason: reason.clone(),
                    operations: operations.clone(),
                    checks: checks.clone(),
                    dissent: None,
                    stopped: false,
                    changes: VecDeque::new(),
                    approvals: BTreeMap::new(),
                    previous_permissions: None,
                    inherited: None,
                    survivors: Some(self.reviewed_versions(carry)?),
                    carried: BTreeSet::new(),
                    protected: BTreeSet::new(),
                    bindings: BTreeSet::new(),
                };
                for id in carry {
                    let task = self
                        .tasks
                        .get(id)
                        .ok_or_else(|| invalid("unknown initial task"))?;
                    next.check_task(self, task)?;
                }
                next.protect(self)?;
            }
            _ => {
                next = self
                    .steering
                    .clone()
                    .ok_or_else(|| invalid("enroll this workflow before making a decision"))?;
                if next.stopped {
                    return Err(invalid("this workflow has been stopped"));
                }
                if self.finish_when_settled
                    && !matches!(
                        decision,
                        WorkflowDecision::Redirect { .. } | WorkflowDecision::Stop { .. }
                    )
                {
                    return Err(invalid("review a new direction to reopen this workflow"));
                }
                match decision {
                    WorkflowDecision::Assess { .. }
                    | WorkflowDecision::DisableAssessment { .. } => {
                        self.check_assessment_command(actor, decision, &next)?;
                    }
                    WorkflowDecision::Redirect {
                        objective,
                        reason,
                        dissent,
                        carry,
                    } => {
                        if dissent.as_ref().is_some_and(|id| {
                            self.tasks.get(id).is_none_or(|task| {
                                task.effective_result().is_none()
                                    || task.state != TaskState::Completed
                            })
                        }) {
                            return Err(invalid("select a completed review as the challenge"));
                        }
                        next.dissent = dissent.clone();
                        next.objective = objective.clone();
                        next.reason = reason.clone();
                        next.version = generation;
                        next.inherited = None;
                        next.survivors = Some(self.reviewed_versions(carry)?);
                        next.carried = carry.iter().cloned().collect();
                        for id in carry {
                            let task = self
                                .tasks
                                .get(id)
                                .ok_or_else(|| invalid("unknown survivor"))?;
                            next.check_task(self, task)?;
                            Steering::check_carried_inputs(self, task)?;
                            if !task.definition.paths.is_empty()
                                || !task.definition.tools.is_empty()
                                || task.definition.corrective_of.is_some()
                                || task.adopted_correction.is_some()
                                || next.operation(&task.definition)?.allow_writes
                            {
                                return Err(invalid(
                                    "cannot prove independent resources for this task; hold it and submit new work",
                                ));
                            }
                        }
                        // A held verifier stays protected even when the actor
                        // has not given it permission for another direction.
                        superseded = std::mem::take(&mut next.approvals);
                        next.pin_carried_inputs(self);
                    }
                    WorkflowDecision::Amend { checks, .. } => {
                        if *checks == next.checks {
                            return Err(invalid("the proposed requirements are unchanged"));
                        }
                        superseded = std::mem::take(&mut next.approvals);
                        next.checks = checks.clone();
                        next.protect(self)?;
                    }
                    WorkflowDecision::Attest { check, reason } => {
                        let contract = next
                            .checks
                            .iter()
                            .find(|c| &c.name == check)
                            .ok_or_else(|| invalid("the reviewed check no longer exists"))?;
                        if contract.owner_approval && actor != self.owner_actor {
                            return Err(invalid(
                                "this check requires the original owner's direct approval",
                            ));
                        }
                        if next.approvals.contains_key(check) {
                            return Err(invalid("this check has already been closed"));
                        }
                        let evidence = next.evidence_digest(self, contract)?;
                        next.approvals.insert(
                            check.clone(),
                            CheckApproval {
                                authority: None,
                                generation,
                                actor: actor.into(),
                                evidence,
                                reason: reason.clone(),
                            },
                        );
                    }
                    WorkflowDecision::Stop { .. } => {
                        next.stopped = true;
                    }
                    WorkflowDecision::Finish { .. } => {
                        if self
                            .assessment
                            .values()
                            .any(super::super::Assessment::blocks_finish)
                        {
                            return Err(invalid(
                                "review outstanding assessment decisions or withdraw their permission before finishing",
                            ));
                        }
                        for check in &next.checks {
                            let approval = next.approvals.get(&check.name).ok_or_else(|| {
                                invalid("close every protected check before finishing")
                            })?;
                            if approval.evidence != next.evidence_digest(self, check)? {
                                return Err(invalid(
                                    "the attestation no longer matches the required evidence",
                                ));
                            }
                        }
                        if self.held()
                            || self
                                .admissions
                                .values()
                                .any(|entry| entry.status.blocks_completion())
                            || self.tasks.values().any(|task| !task.state.is_settled())
                        {
                            return Err(invalid(
                                "settle or withdraw remaining work and resolve outstanding decisions before finishing",
                            ));
                        }
                    }
                    WorkflowDecision::Enroll { .. } => return Err(invalid("duplicate enrollment")),
                }
            }
        }
        if next.changes.len() == RECENT_CHANGES {
            next.changes.pop_front();
        }
        next.changes.push_back(ReviewedChange {
            generation,
            actor: actor.to_owned(),
            action: milkdrift_persistence::review::Action::from(decision)
                .as_str()
                .into(),
            reason: decision.reason().to_owned(),
            superseded,
        });
        Ok(next)
    }

    // Both paths start with a private working record. Bind the proof to
    // the original observations before projecting the new review grants.
    fn prepare_direction(
        &mut self,
        actor: &str,
        decision: &WorkflowDecision,
        claim: Option<&crate::CommandAuthorityClaim>,
    ) -> Result<(Steering, String), RuntimeError> {
        let mut next = self.review(actor, decision)?;
        let mut proof = self.review_proof(actor, decision)?;
        if let Some(claim) = claim {
            proof = bind(&proof, claim)?;
        }
        if let WorkflowDecision::Attest { check, .. } = decision {
            next.approvals
                .get_mut(check)
                .ok_or_else(|| invalid("missing attestation"))?
                .authority = Some(
                claim
                    .ok_or_else(|| invalid("approval requires a direct grant"))?
                    .clone(),
            );
        }
        self.direct_assessment(&next, decision, claim)?;
        Ok((next, proof))
    }

    fn requests_stop(&self, task: &super::TaskRecord, next: &Steering) -> bool {
        let superseded = self.assessment_for(&task.id).is_some_and(|p| !p.current())
            && task.frozen.as_ref().is_none_or(|start| !start.entered);
        !task.state.is_settled()
            && (superseded
                || !next.permits(task)
                    && (next.stopped || task.frozen.as_ref().is_some_and(|start| !start.entered)))
    }

    pub(in crate::tasks) fn apply_direction(
        &mut self,
        actor: &str,
        decision: &WorkflowDecision,
        preview: &str,
        now: TimestampMillis,
        claim: Option<&crate::CommandAuthorityClaim>,
    ) -> Result<(), RuntimeError> {
        let (next, proof) = self.prepare_direction(actor, decision, claim)?;
        if preview != proof {
            return Err(invalid(
                "the direction preview no longer matches this decision; review it again",
            ));
        }
        let mut changed = Vec::new();
        for (id, task) in &self.tasks {
            let planner = !task.removed
                && self.assessment_for(id).is_none()
                && !task.legacy_planner
                && (self.admissions.contains_key(id)
                    || !task.state.is_settled() && task.definition.actions.is_some());
            let stop = self.requests_stop(task, &next);
            if planner || stop {
                changed.push((id.clone(), planner, stop));
            }
        }
        for (id, planner, stop) in changed {
            let task = self
                .tasks
                .get_mut(&id)
                .ok_or_else(|| invalid("reviewed task disappeared"))?;
            if planner {
                task.legacy_planner = true;
                if let Some(proposal) = self.admissions.get_mut(&id) {
                    proposal.repair_allowed = false;
                }
            }
            if stop {
                task.stop_requested = true;
                if task.frozen.is_none() {
                    task.state = TaskState::Stopped;
                    task.ended_at = Some(now);
                    task.reason = Some("Withdrawn by the owner's decision".into());
                }
            }
        }
        self.finish_when_settled = matches!(decision, WorkflowDecision::Finish { .. });
        self.steering = Some(next);
        if matches!(decision, WorkflowDecision::Enroll { .. }) {
            self.remember_at_enrollment()?;
        }
        Ok(())
    }
}
