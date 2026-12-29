//! An assessment is one ordinary task. Its receipt and its outstanding
//! source are committed together, so a restart never needs a client to retry.
use super::{AssessmentRequest, TaskId, TaskRuntime, WorkflowId, WorkflowRecord, digest, invalid};
use crate::{
    RuntimeError,
    tasks::{admission::EditOrigin, grant},
};
use milkdrift_blueprint::{TaskBatch, TaskChange};
use milkdrift_persistence::WorkflowCommandReceipt;
use std::collections::BTreeMap;

impl WorkflowRecord {
    fn prepare_assessment(&self, check: &str) -> Result<AssessmentRequest, RuntimeError> {
        let policy = self
            .assessment
            .get(check)
            .filter(|p| p.due())
            .ok_or_else(|| invalid("the review is not due"))?;
        if self.held() || policy.grant != grant::reference(&self.execution_authority) {
            return Err(invalid("review permission or workflow hold changed"));
        }
        if let Some(reason) = self.review_hold() {
            return Err(invalid(reason));
        }
        if let Some(reason) = policy.exhausted() {
            return Err(invalid(reason));
        }
        if self.admitted_model_batches >= self.limits.model_batches
            || self.admitted_tasks >= self.limits.tasks
            || self.active_execution_ms >= self.limits.active_execution_ms
        {
            return Err(invalid(
                "workflow allowance exhausted. Review spending before another assessment",
            ));
        }
        let definition = policy.definition(self, check)?;
        let identity = digest(&(
            &self.id,
            check,
            policy.version,
            policy.epoch,
            policy.rounds,
            &definition,
        ))?;
        let key = format!("assessment:{identity}");
        Ok(AssessmentRequest {
            id: self.id.clone(),
            authority: self.execution_authority.clone(),
            batch: TaskBatch {
                expected_generation: self.generation,
                changes: vec![TaskChange::Add {
                    alias: TaskId::new(format!("review_{identity}")).map_err(invalid)?,
                    definition,
                }],
            },
            check: check.into(),
            key,
            objective: self
                .steering
                .as_ref()
                .filter(|s| s.checks.is_empty())
                .map(|s| (s.version, policy.reviewer.clone())),
            choices: None,
        })
    }

    pub(in crate::tasks) fn check_launch(
        &self,
        request: &AssessmentRequest,
    ) -> Result<(), RuntimeError> {
        let mut expected = self.prepare_assessment(&request.check)?;
        if let Some(offers) = &request.choices {
            expected.attach(offers.clone())?;
        }
        // Control may bind the reviewer to a project, but never give it filesystem rights.
        if let [TaskChange::Add { definition, .. }] = request.batch.changes.as_slice()
            && let Some(binding) = definition.execution.binding()
            && binding.access == milkdrift_blueprint::TaskProjectAccess::None
            && !binding.settings.allow_changes
            && binding.settings.environment == milkdrift_blueprint::ProjectEnvironment::Host
            && binding.paths.is_empty()
            && binding.tools.is_empty()
            && binding.scopes.is_empty()
            && let [
                TaskChange::Add {
                    definition: review, ..
                },
            ] = expected.batch.changes.as_mut_slice()
        {
            review.execution = definition.execution.clone();
        }
        if expected.key != request.key
            || expected.batch != request.batch
            || expected.authority != request.authority
        {
            return Err(invalid("the assessment changed during authorization"));
        }
        Ok(())
    }

    pub(in crate::tasks) fn launched(
        &mut self,
        request: &AssessmentRequest,
        aliases: &BTreeMap<TaskId, TaskId>,
    ) -> Result<(), RuntimeError> {
        let source = aliases
            .values()
            .next()
            .filter(|_| aliases.len() == 1)
            .ok_or_else(|| invalid("missing review identity"))?;
        self.bind_earlier_grants()?;
        let p = self
            .assessment
            .get_mut(&request.check)
            .ok_or_else(|| invalid("missing assessment"))?;
        p.source = Some(source.clone());
        p.rounds = p
            .rounds
            .checked_add(1)
            .ok_or_else(|| invalid("assessment round overflow"))?;
        p.launched = p.epoch;
        p.dirty = false;
        p.reason = if p.repair {
            "Correcting the response format on the same evidence.".into()
        } else {
            "Reviewing the current evidence.".into()
        };
        Ok(())
    }
}

impl TaskRuntime {
    /// Select one due review without admitting an external effect.
    ///
    /// # Errors
    /// Refuses a corrupt selection or a failed durable wait.
    pub fn next_assessment(
        &self,
        id: &WorkflowId,
    ) -> Result<Option<AssessmentRequest>, RuntimeError> {
        let _guard = self
            .gate
            .lock()
            .map_err(|_| invalid("assessment gate unavailable"))?;
        let mut record = self.assessment_workflow(id)?;
        if !record.assessment_due() {
            return Ok(None);
        }
        let check = record
            .assessment
            .iter()
            .find(|(_, p)| p.due())
            .map(|(key, _)| key.clone())
            .ok_or_else(|| invalid("missing due review"))?;
        match record.prepare_assessment(&check) {
            Ok(request) => Ok(Some(request)),
            Err(error) => {
                record
                    .assessment
                    .get_mut(&check)
                    .ok_or_else(|| invalid("check absent"))?
                    .wait(&error.to_string());
                let prior = self.advance(&mut record)?;
                self.save(&record, Some(prior), None)?;
                Ok(None)
            }
        }
    }

    /// Submit the exact review authorized by Control through ordinary admission.
    ///
    /// # Errors
    /// Refuses changed evidence, grant, effects, capacity or workflow generation.
    pub fn launch_assessment(
        &self,
        request: &AssessmentRequest,
    ) -> Result<WorkflowCommandReceipt, RuntimeError> {
        self.edit_request(
            request.authority.actor().as_str(),
            &request.key,
            &request.id,
            request.batch.clone(),
            None,
            EditOrigin::Launch(request),
        )
    }

    /// Retain the reason the selected review could not proceed. An old denial
    /// cannot overwrite a more recent owner decision.
    ///
    /// # Errors
    /// Returns storage, clock or selection failures.
    pub fn park_assessment(
        &self,
        request: &AssessmentRequest,
        reason: &str,
    ) -> Result<(), RuntimeError> {
        let _guard = self
            .gate
            .lock()
            .map_err(|_| invalid("assessment gate unavailable"))?;
        let mut record = self.control_workflow(&request.id, None)?;
        if record.generation != request.batch.expected_generation {
            return Ok(());
        }
        let policy = record
            .assessment
            .get_mut(&request.check)
            .filter(|p| p.due())
            .ok_or_else(|| invalid("missing due review"))?;
        policy.wait(reason);
        let prior = self.advance(&mut record)?;
        self.save(&record, Some(prior), None)?;
        Ok(())
    }
}
