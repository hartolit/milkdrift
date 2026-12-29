//! Only facts explicitly named by this check or admitted for it can wake it.
//! Progress text and changes to other branches leave the evidence epoch alone.
use super::{
    Assessment, MAX_OBSERVED, Observation, TaskId, TaskRecord, TaskState, WorkflowDecision,
    WorkflowRecord, bounded, digest, invalid, requirements::requirement,
};
use crate::{CommandAuthorityClaim, RuntimeError, Steering, tasks::grant};
use milkdrift_persistence::review::{UNAVAILABLE, valid_digest};
use std::collections::{BTreeSet, VecDeque};

// Earlier refreshes followed an unselected task across any edit. An old
// stamp alone cannot prove who commissioned a later definition.
const COMMISSIONED: &str = "commissioned:";
pub(super) const UNPROVEN: &str = "An earlier review cannot establish who commissioned a revision. Authorize the reviewer again and select any required evidence.";

impl Observation {
    pub(super) fn read(task: &TaskRecord) -> Result<Self, RuntimeError> {
        let entered = task.frozen.as_ref().is_some_and(|start| start.entered);
        Ok(Self {
            state: task.state,
            entered,
            version: task.version,
            stamp: digest(&(
                task.version,
                task.state,
                task.removed,
                &task.adopted_correction,
                task.effective_result().map(|r| &r.outputs),
            ))?,
        })
    }

    pub(super) fn commissioned(task: &TaskRecord) -> Result<Self, RuntimeError> {
        let mut observation = Self::read(task)?;
        if observation.version > 1 {
            observation.stamp.insert_str(0, COMMISSIONED);
        }
        Ok(observation)
    }

    pub(super) fn refresh(&self, task: &TaskRecord) -> Result<Self, RuntimeError> {
        if self.marked_revision() {
            Self::commissioned(task)
        } else {
            Self::read(task)
        }
    }

    fn marked_revision(&self) -> bool {
        self.stamp
            .strip_prefix(COMMISSIONED)
            .is_some_and(valid_digest)
    }

    fn proves_commission(&self) -> bool {
        self.version == 1 || self.marked_revision()
    }
}

fn selected(direction: Option<&Steering>, check: &str, sources: &[TaskId], id: &TaskId) -> bool {
    sources.contains(id)
        || direction.is_some_and(|s| {
            s.dissent.as_ref() == Some(id)
                || s.checks
                    .iter()
                    .any(|c| c.name == check && &c.verifier == id)
        })
}

impl Assessment {
    pub(in crate::tasks) fn proven(&self, direction: Option<&Steering>, check: &str) -> bool {
        self.observed.iter().all(|(id, observation)| {
            observation.proves_commission() || selected(direction, check, &self.sources, id)
        })
    }
}

fn gap(direction: &Steering, check: &str) -> Option<String> {
    if direction.checks.is_empty() && check == "objective" {
        return Some(bounded(&direction.objective));
    }
    direction.checks.iter().find(|c| c.name == check).map(|c| {
        bounded(&format!(
            "Verify {} using {} from {}. {}",
            c.name,
            c.output,
            c.verifier,
            if c.owner_approval {
                "Owner approval is required."
            } else {
                "Review the verdict."
            }
        ))
    })
}

fn changed_objective(previous: &Steering, next: &Steering) -> bool {
    let words = |s: &str| {
        s.split_whitespace()
            .map(str::to_lowercase)
            .collect::<Vec<_>>()
    };
    words(&previous.objective) != words(&next.objective)
}

impl WorkflowRecord {
    pub(in crate::tasks) fn reviewing(&self, source: &TaskId) -> Option<(&str, &Assessment)> {
        self.assessment
            .iter()
            .find(|(_, p)| p.source.as_ref() == Some(source))
            .map(|(check, p)| (check.as_str(), p))
    }

    fn assessment_scope(
        &self,
        direction: &Steering,
        check: &str,
        reviewer: &str,
        sources: &[TaskId],
    ) -> Result<BTreeSet<TaskId>, RuntimeError> {
        let mut selected: BTreeSet<_> = sources.iter().cloned().collect();
        selected.extend(direction.dissent.iter().cloned());
        if let Some(c) = direction.checks.iter().find(|c| c.name == check) {
            selected.insert(c.verifier.clone());
        }
        // A change of requirement disables its old grant. Extending a
        // live grant can keep that check's own unstarted work in view.
        // Making the reader a source would instead wait for it to finish.
        // Never recover plans from a decision log or another check's claims.
        let mut scope = selected.clone();
        if let Some(prior) = self.assessment.get(check)
            && prior.enabled
            && prior.version == direction.version
            && prior.reviewer == reviewer
            && prior.grant == grant::reference(&self.execution_authority)
            && prior.sources.iter().all(|id| sources.contains(id))
        {
            let published = |reference: &milkdrift_capability::ArtifactReference| {
                selected.iter().any(|id| {
                    self.tasks
                        .get(id)
                        .filter(|t| t.state == TaskState::Completed)
                        .and_then(TaskRecord::effective_result)
                        .is_some_and(|result| result.outputs.values().any(|r| r == reference))
                })
            };
            for (id, observation) in &prior.observed {
                if let Some(task) = self.tasks.get(id)
                    && task.version == observation.version
                    && observation.proves_commission()
                    && self.reserves_unstarted(task)
                    && direction.permits(task)
                    && task
                        .definition
                        .dependencies
                        .iter()
                        .chain(&task.definition.corrective_of)
                        .all(|source| selected.contains(source))
                    && Self::check_assessment_inputs(&task.definition, published).is_ok()
                {
                    scope.insert(id.clone());
                }
            }
        }
        if scope.len() > MAX_OBSERVED {
            return Err(invalid("narrow the assessment before adding more sources"));
        }
        Ok(scope)
    }

    pub(in crate::tasks) fn check_assessment_command(
        &self,
        actor: &str,
        decision: &WorkflowDecision,
        direction: &Steering,
    ) -> Result<(), RuntimeError> {
        if actor != self.owner_actor {
            return Err(invalid("only the workflow owner may change ongoing review"));
        }
        match decision {
            WorkflowDecision::Assess {
                check,
                reviewer,
                sources,
                round_limit,
                ..
            } => {
                if gap(direction, check).is_none() || direction.approvals.contains_key(check) {
                    return Err(invalid("choose an open requirement in this direction"));
                }
                if !direction
                    .operations
                    .iter()
                    .any(|op| &op.capability == reviewer && op.operation == "model.generate")
                {
                    return Err(invalid("select a reviewed model.generate capability"));
                }
                let rounds = self.allocation(direction, check)?.rounds;
                if rounds >= *round_limit {
                    return Err(RuntimeError::AssessmentLimit { rounds });
                }
                for id in sources {
                    if self.tasks.get(id).is_none_or(|t| {
                        t.removed
                            || t.definition.actions.is_some()
                            || !direction.permits(t) && direction.dissent.as_ref() != Some(id)
                    }) {
                        return Err(invalid(
                            "choose available source tasks within this direction",
                        ));
                    }
                }
                self.assessment_scope(direction, check, reviewer, sources)?;
            }
            WorkflowDecision::DisableAssessment { check, .. }
                if !self.assessment.get(check).is_some_and(|p| p.enabled) =>
            {
                return Err(invalid("there is no active review for this requirement"));
            }
            _ => {}
        }
        Ok(())
    }

    pub(in crate::tasks) fn direct_assessment(
        &mut self,
        next: &Steering,
        decision: &WorkflowDecision,
        claim: Option<&CommandAuthorityClaim>,
    ) -> Result<(), RuntimeError> {
        let generation = self
            .generation
            .checked_add(1)
            .ok_or_else(|| invalid("generation exhausted"))?;
        self.bind_earlier_grants()?;
        if matches!(decision, WorkflowDecision::Amend { .. }) {
            self.amend_balances(next)?;
        }
        if let WorkflowDecision::Assess {
            check,
            reviewer,
            sources,
            round_limit,
            stall_limit,
            ..
        } = decision
        {
            let authority = &self.execution_authority;
            if claim.is_none_or(|c| !c.matches_execution(authority)) {
                return Err(invalid(
                    "use the current workflow execution grant for ongoing review",
                ));
            }
            let observed = self
                .assessment_scope(next, check, reviewer, sources)?
                .into_iter()
                .map(|id| {
                    let task = self
                        .tasks
                        .get(&id)
                        .ok_or_else(|| invalid("source absent"))?;
                    let observation = if selected(Some(next), check, sources, &id) {
                        Observation::read(task)?
                    } else {
                        Observation::commissioned(task)?
                    };
                    Ok((id, observation))
                })
                .collect::<Result<_, RuntimeError>>()?;
            let account = self.allocation(next, check)?;
            self.detached_reviews = account.detached;
            let prior = self.assessment.remove(check);
            let mut policy = Assessment {
                reviewer: reviewer.clone(),
                sources: sources.clone(),
                rounds: account.rounds,
                round_limit: *round_limit,
                streak: account.streak,
                stall_limit: *stall_limit,
                reason: decision.reason().into(),
                gap: gap(next, check).ok_or_else(|| invalid("check absent"))?,
                source: None,
                version: next.version,
                decisions: VecDeque::new(),
                grant: grant::reference(authority),
                enabled: true,
                waiting: false,
                dirty: true,
                repair: false,
                epoch: generation,
                launched: 0,
                observed,
                operations: Vec::new(),
                operations_truncated: false,
                retired_requirement: None,
                requirement: Some(account.requirement),
            };
            if let Some(old) = prior {
                policy.source = old.source;
                policy.launched = old.launched;
                policy.operations = old.operations;
                policy.operations_truncated = old.operations_truncated;
                policy.decisions = old.decisions;
            }
            self.assessment.insert(check.clone(), policy);
            return Ok(());
        }
        let objective_changed = self
            .steering
            .as_ref()
            .is_some_and(|s| changed_objective(s, next));
        for (check, p) in &mut self.assessment {
            p.version = next.version;
            if !p.enabled {
                continue;
            }
            let changed = matches!(decision, WorkflowDecision::Amend { .. })
                && (p.requirement.is_none() || p.requirement != requirement(next, check)?);
            if matches!(decision, WorkflowDecision::DisableAssessment {check:name,..} if name==check)
                || next.stopped
                || next.approvals.contains_key(check)
                || changed
                || matches!(decision, WorkflowDecision::Finish { .. })
            {
                p.enabled = false;
                p.dirty = false;
                p.sources.clear();
                p.observed.clear();
                p.epoch = generation;
                p.reason = if changed {
                    "The requirement changed or moved. Authorize the reviewer for the current check.".into()
                } else {
                    bounded(decision.reason())
                };
                continue;
            }
            if matches!(
                decision,
                WorkflowDecision::Redirect { .. } | WorkflowDecision::Amend { .. }
            ) {
                p.gap = gap(next, check).ok_or_else(|| invalid("check absent"))?;
                // An unchanged requirement keeps the same direction and
                // commissioned work. Refresh the review without losing a
                // queued reader that may still need a different publication.
                if matches!(decision, WorkflowDecision::Amend { .. }) {
                    p.wake(
                        generation,
                        "The protected checks changed. Review the current evidence.",
                    );
                    continue;
                }
                if objective_changed {
                    p.streak = 0;
                }
                p.sources.retain(|id| {
                    self.tasks.get(id).is_some_and(|task| next.permits(task))
                        || next.dissent.as_ref() == Some(id)
                });
                p.observed.retain(|id, _| p.sources.contains(id));
                if let Some(id) = &next.dissent {
                    p.observed.insert(
                        id.clone(),
                        Observation::read(
                            self.tasks
                                .get(id)
                                .ok_or_else(|| invalid("challenge absent"))?,
                        )?,
                    );
                }
                if let Some(c) = next.checks.iter().find(|c| &c.name == check) {
                    p.observed.insert(
                        c.verifier.clone(),
                        Observation::read(
                            self.tasks
                                .get(&c.verifier)
                                .ok_or_else(|| invalid("verifier absent"))?,
                        )?,
                    );
                }
                p.wake(
                    generation,
                    "The direction changed. Assess the current evidence and challenge.",
                );
            }
        }
        Ok(())
    }

    pub(in crate::tasks) fn resume_assessments(&mut self) -> Result<(), RuntimeError> {
        let generation = self
            .generation
            .checked_add(1)
            .ok_or_else(|| invalid("generation exhausted"))?;
        for policy in self.assessment.values_mut() {
            if policy.enabled
                && policy.waiting
                && policy.source.is_none()
                && policy.exhausted().is_none()
            {
                policy.wake(generation, "Review resumed under the current direction.");
            }
        }
        Ok(())
    }

    pub(in crate::tasks) fn refresh_assessments(&mut self) -> Result<(), RuntimeError> {
        self.refresh_operations()?;
        for (check, p) in &mut self.assessment {
            if let Some(id) = p.source.clone()
                && let Some(task) = self.tasks.get(&id)
                && task.state.is_settled()
                && (!self.admissions.contains_key(&id) || task.legacy_planner)
            {
                p.decide(
                    id,
                    self.generation,
                    UNAVAILABLE,
                    "The reviewer did not supply a current response.",
                    Vec::new(),
                    None,
                );
                if !p.dirty {
                    p.wait("Inspect the failed or interrupted review before continuing.");
                }
            }
            if !p.enabled {
                continue;
            }
            // The admitting review has already installed observations
            // for its own revisions. An edit from elsewhere instead
            // withdraws that plan and invalidates any outstanding reply.
            let prior = p.observed.len();
            p.observed.retain(|id, observation| {
                self.tasks
                    .get(id)
                    .is_none_or(|task| task.version == observation.version)
                    || selected(self.steering.as_ref(), check, &p.sources, id)
            });
            let mut changed = p.observed.len() != prior;
            for (id, observation) in &mut p.observed {
                if let Some(task) = self.tasks.get(id) {
                    let latest = observation.refresh(task)?;
                    if latest != *observation {
                        // A named positive verdict is progress. A new task ID, a
                        // different explanation or another output alone is not.
                        if latest.state == TaskState::Completed
                            && observation.state != TaskState::Completed
                            && let Some(s) = self.steering.as_ref()
                            && let Some(c) = s
                                .checks
                                .iter()
                                .find(|c| &c.name == check && &c.verifier == id && s.permits(task))
                            && let Some(verdict) = task
                                .effective_result()
                                .and_then(|r| r.outputs.get(&c.output))
                            && verdict.media_type() == Some("text/plain")
                            && verdict.digest()
                                == blake3::hash(c.positive.as_bytes()).to_hex().as_str()
                        {
                            p.streak = 0;
                        }
                        changed |= latest.state.is_settled() && latest.stamp != observation.stamp
                            || latest.state == TaskState::Uncertain
                            || latest.version != observation.version
                            || p.source.is_some();
                        *observation = latest;
                    }
                }
            }
            if changed {
                p.wake(
                    self.generation,
                    "A relevant observation changed. Review the current evidence.",
                );
            }
            if p.source
                .as_ref()
                .and_then(|id| self.tasks.get(id))
                .is_some_and(|task| task.state == TaskState::Uncertain)
            {
                p.wait("The reviewer's outcome is uncertain. Inspect the outstanding review. Another round cannot start while it is unresolved.");
            } else if !p.proven(self.steering.as_ref(), check) {
                p.wait(UNPROVEN);
            } else if p.grant != grant::reference(&self.execution_authority) {
                p.wait("The owner's execution grant changed. Authorize the reviewer again.");
            } else if p.observed.values().any(|o| o.state == TaskState::Uncertain) {
                p.wait("Resolve the uncertain effect before another assessment.");
            } else if p
                .sources
                .iter()
                .any(|id| p.observed.get(id).is_none_or(|o| !o.state.is_settled()))
            {
                p.wait(
                    "Waiting for the selected evidence to settle. Check any unresolved effects.",
                );
            } else if p.source.is_none()
                && let Some(message) = p.exhausted()
            {
                p.wait(message);
            }
            // A new observation can arrive after freeze but before final
            // entry. The existing worker must clean up its own prepared handle.
            if (!p.current() || p.waiting)
                && let Some(id) = &p.source
                && let Some(task) = self.tasks.get_mut(id)
                && task.frozen.as_ref().is_some_and(|start| !start.entered)
                && !task.state.is_settled()
            {
                task.stop_requested = true;
            }
        }
        Ok(())
    }
}
