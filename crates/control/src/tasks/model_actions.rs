//! Read immutable responses and route proposals through the same checked future-work command.
use super::TaskControlService;
use crate::{ActorAuthorityContext, ControlError};
use milkdrift_authority::{
    AuthorityBudget, AuthorityExecutionProvenance, AuthorityOperation, BoundaryTimeMillis,
    DecisionId, ExecutionAuthorityBasis, RequestedResourceFacts,
};
use milkdrift_blueprint::{
    MAX_TASK_INPUTS, TaskBatch, TaskChange, TaskId, TaskInputBinding, TaskInputValue,
};
use milkdrift_persistence::{
    ArtifactReadAuthority, ArtifactReadRequest, ArtifactStore, EvidenceId, PersistenceError,
    StorageFailureClass, WorkflowStore, WorkflowWakeReason,
};
use milkdrift_runtime::{CommandAuthorityClaim, ModelAdmissionStatus, ModelResponseSource};

impl TaskControlService {
    /// Processes a bounded page before daemon scheduling. A saved response survives failure at
    /// every boundary; admission and its source linkage share the runtime's receipt transaction.
    ///
    /// # Errors
    /// Returns unavailable/corrupt storage failures. Invalid proposals become retained decisions.
    pub fn process_model_admissions(
        &self,
        workflows: &dyn WorkflowStore,
    ) -> Result<(), ControlError> {
        let mut cursor = self
            .admission_cursor
            .lock()
            .map_err(|_| invalid("model admission cursor unavailable"))?;
        // Twelve sources per workflow let the owner yield to controls within
        // one slice even when all sixteen workflows have a backlog.
        let page = workflows.workflow_wakes(
            WorkflowWakeReason::Assess,
            self.clock.now()?,
            cursor.as_ref(),
            16,
        )?;
        for wake in &page.items {
            *cursor = Some((wake.due, wake.workflow.clone()));
            let mut after = None;
            for _ in 0..12 {
                let Some(record) = self
                    .runtime
                    .next_model_response(&wake.workflow, after.as_ref())?
                else {
                    break;
                };
                self.process_response(&record, self.artifacts.as_ref())?;
                after = Some(record.task.id);
            }
        }
        *cursor = page.next;
        Ok(())
    }

    fn process_response(
        &self,
        record: &ModelResponseSource,
        artifacts: &dyn ArtifactStore,
    ) -> Result<(), ControlError> {
        let admission = &record.admission;
        let task = &record.task;
        let source = &task.id;
        if task.state != milkdrift_runtime::TaskState::Completed {
            self.runtime.reject_model_batch(
                &record.id,
                source,
                "source response is retained but its task did not complete successfully",
                false,
            )?;
            return Ok(());
        }
        let basis = match record.execution_authority() {
            Ok(basis) => basis,
            Err(error) => {
                if admission.status == ModelAdmissionStatus::Rejected {
                    self.runtime
                        .refuse_model_repair(&record.id, source, &error.to_string())?;
                } else {
                    self.runtime.reject_model_batch(
                        &record.id,
                        source,
                        &error.to_string(),
                        false,
                    )?;
                }
                return Ok(());
            }
        };
        let context = ActorAuthorityContext::new(
            basis.actor().clone(),
            CommandAuthorityClaim::new(
                basis.grant().clone(),
                basis.grant_revision(),
                basis.grant_digest().clone(),
                basis.revocation_generation(),
            )?,
        );
        if admission.status == ModelAdmissionStatus::Rejected {
            let result = Self::feedback_batch(record).and_then(|batch| {
                self.authorize_batch(&context, record, &batch)?;
                Ok(self.runtime.admit_model_batch(
                    context.actor().as_str(),
                    &record.id,
                    source,
                    batch,
                    true,
                )?)
            });
            if let Err(error) = result {
                // Feedback uses the same exact receipt boundary as the original proposal.
                // An unavailable store is not proof that a repair was refused or uncommitted.
                if persistence_error(&error).is_some() && !is_capacity_error(&error) {
                    return Err(error);
                }
                self.runtime
                    .refuse_model_repair(&record.id, source, &error.to_string())?;
            }
            return Ok(());
        }
        let result = self.read_batch(record, basis, artifacts).and_then(|batch| {
            self.authorize_batch(&context, record, &batch)?;
            Ok(self.runtime.admit_model_batch(
                context.actor().as_str(),
                &record.id,
                source,
                batch,
                false,
            )?)
        });
        if let Err(error) = result {
            // Storage outages are retried from Pending. A durable admission may have committed
            // despite a lost response, so never convert an indeterminate store result to rejection.
            if persistence_error(&error).is_some() && !is_capacity_error(&error) {
                return Err(error);
            }
            let repair = !is_capacity_error(&error)
                && !matches!(
                    error,
                    ControlError::AuthorizationDenied { .. }
                        | ControlError::Authority(_)
                        | ControlError::Runtime(milkdrift_runtime::RuntimeError::Executor(
                            milkdrift_runtime::ExecutorError::AuthorityDenied { .. }
                        ))
                )
                && task
                    .definition
                    .actions
                    .as_ref()
                    .is_some_and(|policy| policy.automatic_repair);
            self.runtime
                .reject_model_batch(&record.id, source, &error.to_string(), repair)?;
        }
        Ok(())
    }

    fn authorize_batch(
        &self,
        context: &ActorAuthorityContext,
        record: &ModelResponseSource,
        batch: &TaskBatch,
    ) -> Result<(), ControlError> {
        for change in &batch.changes {
            match change {
                TaskChange::Guide { .. } => {
                    return Err(invalid(
                        "model proposals cannot direct the workflow or approve evidence",
                    ));
                }
                TaskChange::Add { definition, .. } | TaskChange::Revise { definition, .. }
                    if !definition.has_explicit_predicates() =>
                {
                    return Err(invalid("declare the outcome predicate for each dependency"));
                }
                _ => {}
            }
        }
        if batch
            .changes
            .iter()
            .any(|change| matches!(change, TaskChange::Renew { .. }))
        {
            return Err(invalid("model proposals cannot renew workflow allowances"));
        }
        self.authorize(
            context,
            &record.id,
            AuthorityOperation::Apply,
            "model-actions",
        )?;
        if batch
            .changes
            .iter()
            .any(|change| matches!(change, TaskChange::Stop { .. }))
        {
            self.authorize(
                context,
                &record.id,
                AuthorityOperation::Cancel,
                "model-actions",
            )?;
        }
        self.authorize_sources(context, &record.id, record.generation, batch)?;
        Ok(())
    }

    fn read_batch(
        &self,
        record: &ModelResponseSource,
        basis: &ExecutionAuthorityBasis,
        artifacts: &dyn ArtifactStore,
    ) -> Result<TaskBatch, ControlError> {
        let source = &record.task.id;
        let reference = record.admission.response.as_ref().ok_or_else(|| {
            invalid("action-enabled task did not publish a canonical model_response")
        })?;
        let artifact = milkdrift_workspace::ArtifactId::new(reference.identity())
            .map_err(|error| invalid(error.to_string()))?;
        let metadata = artifacts
            .metadata(&artifact)?
            .ok_or_else(|| invalid("saved model response is unavailable"))?;
        let mut resources = RequestedResourceFacts::empty();
        resources.artifact = Some(artifact);
        resources.artifact_sensitivity = Some(metadata.sensitivity());
        let request = basis.request(
            DecisionId::new(format!("model_read_{source}"))?,
            AuthorityOperation::ReadArtifactContent,
            resources,
            AuthorityBudget::default(),
            BoundaryTimeMillis::new(self.clock.now()?.get()),
            AuthorityExecutionProvenance::default(),
        )?;
        let decision = self.authority.evaluate(&request)?;
        if !decision.is_allowed() {
            return Err(ControlError::AuthorizationDenied {
                reasons: decision.reason_codes().to_vec(),
                decision_digest: Some(decision.digest().into()),
            });
        }
        if reference.size_bytes().is_none_or(|bytes| bytes > 2_097_152) {
            return Err(invalid("model response exceeds the bounded reader"));
        }
        let authority = ArtifactReadAuthority::Authorized {
            actor: basis.actor().clone(),
            evidence: EvidenceId::new(format!("model-read-{}", decision.digest()))?,
        };
        let mut bytes = Vec::new();
        loop {
            let offset = u64::try_from(bytes.len()).map_err(|error| invalid(error.to_string()))?;
            let chunk = artifacts.read_chunk(&ArtifactReadRequest::new(
                metadata.reference().clone(),
                offset,
                262_144,
                authority.clone(),
            )?)?;
            if bytes
                .len()
                .checked_add(chunk.bytes.len())
                .is_none_or(|size| size > 2_097_152)
                || chunk.bytes.is_empty() && !chunk.end_of_artifact
            {
                return Err(invalid(
                    "model response chunk exceeded its bound or made no progress",
                ));
            }
            bytes.extend(chunk.bytes);
            if chunk.end_of_artifact {
                break;
            }
        }
        if u64::try_from(bytes.len()).ok() != reference.size_bytes()
            || blake3::hash(&bytes).to_hex().as_str() != reference.digest()
        {
            return Err(invalid(
                "retained model response differs from its immutable reference",
            ));
        }
        let response = milkdrift_model::ModelResponseDocument::from_json(&bytes)
            .map_err(|error| invalid(error.to_string()))?;
        let structured = response.body().structured().ok_or_else(|| invalid("model response has no structured TaskBatch; result text is never interpreted as actions"))?;
        Ok(serde_json::from_value(structured.value().clone())?)
    }

    fn feedback_batch(record: &ModelResponseSource) -> Result<TaskBatch, ControlError> {
        let admission = &record.admission;
        let original = &record.task;
        let source = &original.id;
        let mut definition = original.definition.clone();
        definition.title = format!(
            "Repair actions: {}",
            milkdrift_contracts::truncate_utf8(&original.definition.title, 220)
        );
        definition.description = format!("Feedback for retained model response from {source}");
        definition.corrective_of = None;
        definition.required = false;
        definition.inputs = original
            .frozen
            .as_ref()
            .map(|start| {
                start
                    .inputs
                    .iter()
                    .map(|(name, value)| {
                        (
                            name.clone(),
                            TaskInputBinding::Inline {
                                value: value.clone(),
                            },
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        definition.dependencies.clear();
        definition.dependency_predicates.clear();
        definition.instructions = format!(
            "Repair the rejected structured action batch. Preserve the original intent within the same authority. Use the refreshed snapshot supplied with this task. Do not repeat started work. Rejection: {}\nOriginal instructions: {}",
            admission.reason.as_deref().unwrap_or("invalid actions"),
            original.definition.instructions
        );
        if let Some(response) = &admission.response {
            if definition.inputs.len() >= MAX_TASK_INPUTS {
                return Err(invalid(format!(
                    "automatic feedback cannot add its response to {MAX_TASK_INPUTS} frozen inputs"
                )));
            }
            let name = (0..=MAX_TASK_INPUTS)
                .map(|index| {
                    if index == 0 {
                        "rejected_response".to_owned()
                    } else {
                        format!("rejected_response_{index}")
                    }
                })
                .find(|name| !definition.inputs.contains_key(name))
                .ok_or_else(|| invalid("automatic feedback response input namespace exhausted"))?;
            definition.instructions.push_str(&format!(
                "\nThe immutable rejected response is supplied as input {name}."
            ));
            definition.inputs.insert(
                name,
                TaskInputBinding::Inline {
                    value: TaskInputValue::Artifact {
                        reference: response.clone(),
                    },
                },
            );
        }
        Ok(TaskBatch {
            expected_generation: record.generation,
            changes: vec![TaskChange::Add {
                alias: TaskId::new("feedback").map_err(|error| invalid(error.to_string()))?,
                definition,
            }],
        })
    }
}

fn invalid(message: impl Into<String>) -> ControlError {
    ControlError::InvalidContract(message.into())
}

fn persistence_error(error: &ControlError) -> Option<&PersistenceError> {
    match error {
        ControlError::Persistence(error)
        | ControlError::Runtime(milkdrift_runtime::RuntimeError::Persistence(error)) => Some(error),
        _ => None,
    }
}

fn is_capacity_error(error: &ControlError) -> bool {
    // Capacity cannot improve by generating another task. Rejection/refusal rereads the source
    // under the runtime gate, so an admission that committed before this error stays accepted.
    matches!(
        persistence_error(error),
        Some(
            PersistenceError::Bounds { .. }
                | PersistenceError::Storage {
                    class: StorageFailureClass::ResourceExhausted,
                    ..
                }
        )
    )
}
