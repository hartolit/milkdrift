//! Only facts explicitly named by this check or admitted for it can wake it.
//! Progress text and changes to other branches leave the evidence epoch alone.
use super::{
    Assessment, MAX_CHECKS, Observation, TaskRecord, TaskState, WorkflowDecision, WorkflowRecord,
    bounded, digest, invalid,
};
use crate::{CommandAuthorityClaim, RuntimeError, Steering, tasks::grant};
use std::collections::{BTreeMap, VecDeque};

impl Observation {
    pub(super) fn read(task: &TaskRecord) -> Result<Self, RuntimeError> {
        Ok(Self {
            state: task.state,
            entered: task.frozen.is_some(),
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

impl WorkflowRecord {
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
                if let Some(policy) = self.assessment.get(check) {
                    if policy.rounds >= *round_limit {
                        return Err(invalid("allow for the rounds already spent"));
                    }
                } else if self.assessment.len() >= MAX_CHECKS {
                    return Err(invalid("the workflow already has eight review accounts"));
                }
                for id in sources {
                    if self
                        .tasks
                        .get(id)
                        .is_none_or(|t| t.removed || t.definition.actions.is_some())
                        || !direction.permits(id) && direction.dissent.as_ref() != Some(id)
                    {
                        return Err(invalid(
                            "choose available source tasks within this direction",
                        ));
                    }
                }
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
            if claim.is_none_or(|c| {
                c.grant() != authority.grant()
                    || c.grant_revision() != authority.grant_revision()
                    || c.grant_digest() != authority.grant_digest()
                    || c.revocation_generation() != authority.revocation_generation()
            }) {
                return Err(invalid(
                    "use the current workflow execution grant for ongoing review",
                ));
            }
            let mut observed = BTreeMap::new();
            for id in sources {
                observed.insert(
                    id.clone(),
                    Observation::read(self.tasks.get(id).ok_or_else(|| invalid("source absent"))?)?,
                );
            }
            if let Some(c) = next.checks.iter().find(|c| &c.name == check) {
                observed.insert(
                    c.verifier.clone(),
                    Observation::read(
                        self.tasks
                            .get(&c.verifier)
                            .ok_or_else(|| invalid("verifier absent"))?,
                    )?,
                );
            }
            let prior = self.assessment.remove(check);
            let mut policy = Assessment {
                reviewer: reviewer.clone(),
                sources: sources.clone(),
                rounds: 0,
                round_limit: *round_limit,
                streak: 0,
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
            };
            if let Some(old) = prior {
                policy.rounds = old.rounds;
                policy.streak = old.streak;
                policy.source = old.source;
                policy.launched = old.launched;
                policy.operations = old.operations;
                policy.decisions = old.decisions;
            }
            self.assessment.insert(check.clone(), policy);
            return Ok(());
        }
        let mut previous = Vec::new();
        if matches!(decision, WorkflowDecision::Redirect { .. })
            && self.assessment.values().any(|p| p.enabled)
        {
            for task in self.tasks.values().filter(|t| {
                t.definition.actions.is_none()
                    && !next.permits(&t.id)
                    && next.dissent.as_ref() != Some(&t.id)
                    && t.frozen.as_ref().is_some_and(|start| start.entered)
            }) {
                previous.push(self.operation_identity(&task.definition)?);
            }
        }
        for (check, p) in &mut self.assessment {
            p.version = next.version;
            if matches!(decision, WorkflowDecision::DisableAssessment {check:name,..} if name==check)
                || next.stopped
                || next.approvals.contains_key(check)
                || gap(next, check).is_none()
                || matches!(decision, WorkflowDecision::Finish { .. })
            {
                p.enabled = false;
                p.dirty = false;
                p.epoch = generation;
                p.reason = bounded(decision.reason());
                continue;
            }
            if !p.enabled {
                continue;
            }
            if matches!(
                decision,
                WorkflowDecision::Redirect { .. } | WorkflowDecision::Amend { .. }
            ) {
                if self
                    .steering
                    .as_ref()
                    .is_some_and(|s| s.objective != next.objective || s.checks != next.checks)
                {
                    p.streak = 0;
                }
                p.gap = gap(next, check).ok_or_else(|| invalid("check absent"))?;
                p.sources
                    .retain(|id| next.permits(id) || next.dissent.as_ref() == Some(id));
                p.observed.retain(|id, _| p.sources.contains(id));
                for key in &previous {
                    if !p.operations.contains(key) {
                        if p.operations.len() >= 32 {
                            p.enabled = false;
                            p.reason = "Review operation memory is full. Continue manually.".into();
                            break;
                        }
                        p.operations.push(key.clone());
                    }
                }
                if !p.enabled {
                    continue;
                }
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
        for (check, p) in &mut self.assessment {
            if let Some(id) = p.source.clone()
                && let Some(task) = self.tasks.get(&id)
                && task.state.is_settled()
                && (!self.admissions.contains_key(&id) || task.legacy_planner)
            {
                p.decide(
                    id,
                    self.generation,
                    "unavailable",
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
            let mut changed = false;
            for (id, observation) in &mut p.observed {
                if let Some(task) = self.tasks.get(id) {
                    let latest = Observation::read(task)?;
                    if latest.stamp != observation.stamp {
                        // A named positive verdict is progress. A new task ID, a
                        // different explanation or another output alone is not.
                        if latest.state == TaskState::Completed
                            && observation.state != TaskState::Completed
                            && let Some(s) = self.steering.as_ref()
                            && let Some(c) = s
                                .checks
                                .iter()
                                .find(|c| &c.name == check && &c.verifier == id && s.permits(id))
                            && let Some(verdict) = task
                                .effective_result()
                                .and_then(|r| r.outputs.get(&c.output))
                            && verdict.media_type() == Some("text/plain")
                            && verdict.digest()
                                == blake3::hash(c.positive.as_bytes()).to_hex().as_str()
                        {
                            p.streak = 0;
                        }
                        changed |= latest.state.is_settled()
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
            if p.grant != grant::reference(&self.execution_authority) {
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
