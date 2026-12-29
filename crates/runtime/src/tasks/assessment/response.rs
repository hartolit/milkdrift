//! A disposition and its children are one generation-guarded edit. Refusing
//! a suggestion consumes only its own source and keeps the response readable.
use super::{
    AssessmentDisposition as Choice, AssessmentProposal, MAX_OBSERVED, MAX_REASON, Observation,
    TaskId, TaskRuntime, TaskState, WorkflowRecord, bounded, invalid,
};
use crate::{
    RuntimeError,
    tasks::{
        ModelAdmissionStatus, ModelResponseSource, admission::EditOrigin, grant,
        model_actions::admission_key,
    },
};
use milkdrift_blueprint::{
    TaskChange, TaskDefinition, TaskInputBinding as Binding, TaskInputValue as Value,
};
use milkdrift_capability::ArtifactReference;
use milkdrift_persistence::WorkflowCommandReceipt;
use std::collections::{BTreeMap, BTreeSet};

impl TaskRuntime {
    /// Accept an authorized recommendation and any future work as one command.
    ///
    /// # Errors
    /// Refuses a replaced source, stale evidence, repeated operation or invalid batch.
    pub fn admit_assessment(
        &self,
        source: &ModelResponseSource,
        proposal: AssessmentProposal,
        original: serde_json::Value,
    ) -> Result<WorkflowCommandReceipt, RuntimeError> {
        let id = &source.task.id;
        self.edit_request(
            source.execution_authority()?.actor().as_str(),
            &admission_key(&source.id, id, false),
            &source.id,
            proposal.batch.clone(),
            Some(original),
            EditOrigin::Assessment(id, &proposal, None),
        )
    }

    /// Consume an offered use and the review in the same workflow transaction.
    /// The use ID remains the single activation receipt, including after restart.
    ///
    /// # Errors
    /// Refuses a different selection, changed review, stale use or invalid expansion.
    pub fn admit_assessment_method(
        &self,
        source: &ModelResponseSource,
        proposal: AssessmentProposal,
        original: serde_json::Value,
        activation: &milkdrift_persistence::method::MethodActivation,
        choice: usize,
    ) -> Result<WorkflowCommandReceipt, RuntimeError> {
        let id = &source.task.id;
        source.verify_choice(activation.revision, choice, &activation.selection)?;
        if proposal.disposition != Choice::Investigate || proposal.batch.changes.is_empty() {
            return Err(invalid("Only an investigation can commission a method."));
        }
        self.edit_request(
            source.execution_authority()?.actor().as_str(),
            &activation.selection.id,
            &source.id,
            proposal.batch.clone(),
            Some(serde_json::json!({"review_source":id,"proposal":original})),
            EditOrigin::Assessment(id, &proposal, Some(activation)),
        )
    }

    /// Keep a refusal with its source. A late refusal cannot replace an accepted
    /// result. Only malformed output on an unchanged basis can buy one retry.
    ///
    /// # Errors
    /// Returns storage, clock or missing workflow errors.
    pub fn reject_assessment(
        &self,
        source: &ModelResponseSource,
        reason: &str,
        malformed: bool,
    ) -> Result<(), RuntimeError> {
        let _guard = self
            .gate
            .lock()
            .map_err(|_| invalid("assessment gate unavailable"))?;
        let id = &source.task.id;
        let (mut record, authority) = self.refusal_workflow(&source.id, id)?;
        if record.held() {
            return Ok(());
        }
        let generation = record
            .generation
            .checked_add(1)
            .ok_or_else(|| invalid("generation exhausted"))?;
        let Some((check, p)) = record
            .assessment
            .iter_mut()
            .find(|(_, p)| p.source.as_ref() == Some(id))
        else {
            return Ok(());
        };
        let entry = record
            .admissions
            .get_mut(id)
            .ok_or_else(|| invalid("missing assessment response"))?;
        if entry.status != ModelAdmissionStatus::Pending {
            return Ok(());
        }
        let stale = !p.current() || p.dirty || !p.proven(record.steering.as_ref(), check);
        let (kind, message) = if stale {
            (
                "conflict",
                "The evidence or direction changed. No work was admitted from the old review.",
            )
        } else if !authority {
            (
                "refused",
                "The grant changed. Review the response and authorize the reviewer again.",
            )
        } else if malformed {
            (
                "malformed",
                "The response did not match the assessment format. Return a structured disposition using the current snapshot.",
            )
        } else {
            ("refused", reason)
        };
        entry.status = ModelAdmissionStatus::Dismissed;

        p.decide(id.clone(), generation, kind, message, Vec::new(), None);
        if !stale {
            p.streak = p.streak.saturating_add(1);
            if authority && malformed && !p.repair && !p.waiting && p.exhausted().is_none() {
                p.repair = true;
                p.dirty = true;
                p.reason = bounded(message);
            } else {
                p.wait(message);
            }
        }
        let prior = self.advance(&mut record)?;
        let decision = serde_json::json!({"decline_review":id,"disposition":kind,"reason":super::digest(&message)?});
        let command = milkdrift_persistence::WorkflowCommandAcceptance {
            actor: record.owner_actor.clone(),
            key: format!("decline:{}:{}", record.id, id),
            reserved_action: Some(format!("dismiss:{}:{}", record.id, id)),
            canonical_request: crate::tasks::admission::canonical_request(
                Some(&record.id),
                decision,
            )?,
            result: crate::tasks::admission::command_result(
                &record.id,
                generation,
                &BTreeMap::new(),
            ),
        };
        self.save(&record, Some(prior), Some((command, Vec::new())))?;
        Ok(())
    }
}

impl WorkflowRecord {
    // Output and outcome bindings require explicit dependencies. Inline
    // references need a separate comparison against actual review inputs.
    pub(super) fn check_assessment_inputs(
        definition: &TaskDefinition,
        selected: impl Fn(&ArtifactReference) -> bool,
    ) -> Result<(), RuntimeError> {
        for input in definition.inputs.values() {
            match input {
                Binding::Supplied { .. } => {
                    return Err(invalid(
                        "a review cannot select an unobserved workflow input",
                    ));
                }
                Binding::Inline {
                    value: Value::Artifact { reference },
                } if !selected(reference) => {
                    return Err(invalid("an artifact was not part of this assessment"));
                }
                Binding::Inline {
                    value:
                        Value::TextFile {
                            source_artifact: Some(_),
                            ..
                        },
                } => return Err(invalid("select a reviewed source for file content")),
                _ => {}
            }
        }
        Ok(())
    }

    pub(in crate::tasks) fn check_proposal(
        &self,
        source: &TaskId,
        proposal: &AssessmentProposal,
    ) -> Result<(), RuntimeError> {
        let (check, p) = self
            .reviewing(source)
            .ok_or_else(|| invalid("no active review for this source"))?;
        let entry = self
            .admissions
            .get(source)
            .ok_or_else(|| invalid("assessment response absent"))?;
        if !p.current()
            || !p.proven(self.steering.as_ref(), check)
            || p.waiting
            || p.dirty
            || !self.permits_task(source)
            || self.held()
            || p.grant != grant::reference(&self.execution_authority)
            || !self.source_has_current_grant(source)?
            || self
                .tasks
                .get(source)
                .is_none_or(|t| t.state != TaskState::Completed)
            || entry.status != ModelAdmissionStatus::Pending
            || proposal.batch.expected_generation != entry.expected_generation
        {
            return Err(invalid(
                "review snapshot conflict. Inspect the current evidence and authorization",
            ));
        }
        if let Some(reason) = self.review_hold() {
            return Err(invalid(reason));
        }
        if self.admitted_model_batches >= self.limits.model_batches
            || self.active_execution_ms >= self.limits.active_execution_ms
        {
            return Err(invalid(
                "workflow allowance exhausted. Review spending before continuing",
            ));
        }
        if proposal.reason.trim().is_empty() || proposal.reason.len() > MAX_REASON {
            return Err(invalid(format!(
                "give a nonempty assessment reason of at most {MAX_REASON} UTF-8 bytes"
            )));
        }
        if proposal.evidence.is_empty() && !p.observed.is_empty()
            || proposal.evidence.len() > MAX_OBSERVED
            || proposal.evidence.iter().collect::<BTreeSet<_>>().len() != proposal.evidence.len()
            || proposal
                .evidence
                .iter()
                .any(|id| !p.observed.contains_key(id))
        {
            return Err(invalid(
                "cite distinct task IDs exactly as observed. Leave evidence empty only when there are no observations",
            ));
        }
        for (id, observation) in &p.observed {
            let task = self
                .tasks
                .get(id)
                .ok_or_else(|| invalid("observation missing"))?;
            if observation.refresh(task)? != *observation || task.state == TaskState::Uncertain {
                return Err(invalid(
                    "current evidence does not support this recommendation",
                ));
            }
        }
        let changes = &proposal.batch.changes;
        let needs_work = matches!(proposal.disposition, Choice::Investigate | Choice::Repair);
        if needs_work && changes.is_empty() {
            return Err(invalid(
                "the reviewer chose to investigate or repair but supplied no task changes",
            ));
        }
        if !needs_work && !changes.is_empty() {
            return Err(invalid("only investigation or repair can introduce work"));
        }
        let aliases: BTreeSet<_> = changes
            .iter()
            .filter_map(|change| {
                if let TaskChange::Add { alias, .. } = change {
                    Some(alias)
                } else {
                    None
                }
            })
            .collect();
        if aliases.len() + p.observed.len() > MAX_OBSERVED {
            return Err(invalid("narrow the assessment before adding more work"));
        }
        for change in changes {
            let definition = match change {
                TaskChange::Add { definition, .. } => definition,
                TaskChange::Revise {
                    task, definition, ..
                } if p.observed.contains_key(task) && self.permits_task(task) => definition,
                _ => {
                    return Err(invalid(
                        "assessments may only add work or revise an observed future task",
                    ));
                }
            };
            if definition
                .dependencies
                .iter()
                .any(|id| !aliases.contains(id) && !p.observed.contains_key(id))
                || definition.actions.is_some()
            {
                return Err(invalid("the proposal uses work outside its review"));
            }
            match (&definition.corrective_of, proposal.disposition) {
                (Some(id), Choice::Repair)
                    if p.observed
                        .get(id)
                        .is_some_and(|o| o.state == TaskState::Failed) => {}
                (None, Choice::Investigate) => {}
                _ => return Err(invalid("repair must link an observed failed task")),
            }
            let start = self
                .tasks
                .get(source)
                .and_then(|task| task.frozen.as_ref())
                .ok_or_else(|| invalid("missing reviewer start"))?;
            Self::check_assessment_inputs(definition, |reference| {
                start.inputs.values().any(
                    |value| matches!(value, Value::Artifact { reference: r } if r == reference),
                )
            })?;
        }
        Ok(())
    }

    pub(in crate::tasks) fn accept_assessment(
        &mut self,
        source: &TaskId,
        key: &str,
        proposal: &AssessmentProposal,
        aliases: &BTreeMap<TaskId, TaskId>,
        reviewed: &[TaskId],
    ) -> Result<(), RuntimeError> {
        self.reserve_operations(reviewed)?;
        let generation = self
            .generation
            .checked_add(1)
            .ok_or_else(|| invalid("generation exhausted"))?;
        let p = self
            .assessment
            .values_mut()
            .find(|p| p.source.as_ref() == Some(source))
            .ok_or_else(|| invalid("missing assessment"))?;
        for id in reviewed {
            p.observed.insert(
                id.clone(),
                Observation::commissioned(
                    self.tasks
                        .get(id)
                        .ok_or_else(|| invalid("missing admitted task"))?,
                )?,
            );
        }
        self.admitted_model_batches = self
            .admitted_model_batches
            .checked_add(1)
            .ok_or_else(|| invalid("batch account exhausted"))?;
        let entry = self
            .admissions
            .get_mut(source)
            .ok_or_else(|| invalid("missing response"))?;
        entry.status = ModelAdmissionStatus::Accepted;
        entry.receipt_key = Some(key.to_owned());
        entry.aliases = aliases.clone();
        let kind = serde_json::to_value(proposal.disposition)?;
        p.decide(
            source.clone(),
            generation,
            kind.as_str()
                .ok_or_else(|| invalid("invalid disposition"))?,
            &proposal.reason,
            reviewed.to_vec(),
            entry.response.as_ref().map(|r| r.identity().to_string()),
        );
        p.streak = p.streak.saturating_add(1);
        p.repair = false;
        p.reason.clone_from(&proposal.reason);
        if matches!(
            proposal.disposition,
            Choice::Ask | Choice::Stop | Choice::ProposeFinish
        ) {
            p.wait(&proposal.reason);
        }
        Ok(())
    }
}
