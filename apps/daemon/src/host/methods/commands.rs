//! Receipt recovery precedes every source lookup, including activation after source deletion.
use super::{
    ActorSession, AuthorityOperation, Owner, PublicFailure, RequestedResourceFacts, mapping,
    read_model,
};
use milkdrift_control_protocol::methods::{
    MethodCommandDto, MethodCommandRequest, MethodReceiptDto,
};
use milkdrift_persistence::{
    WorkflowCommandReceipt, WorkflowReader, WorkflowStore,
    method::{MethodMutation, MethodOperation, MethodStore},
};
use std::collections::BTreeMap;

fn receipt(op: MethodOperation) -> MethodReceiptDto {
    MethodReceiptDto {
        request_id: op.key,
        id: op.id,
        generation: op.generation,
        workflow_id: op.workflow.map(|id| id.to_string()),
        aliases: BTreeMap::new(),
        exports: BTreeMap::new(),
    }
}
fn activation(receipt: WorkflowCommandReceipt) -> Result<MethodReceiptDto, PublicFailure> {
    let key = receipt.acceptance.key;
    let result = receipt.acceptance.result;
    let method = result.get("method").ok_or_else(read_model::not_found)?;
    if method.get("use_id").and_then(serde_json::Value::as_str) != Some(&key) {
        return Err(read_model::internal());
    }
    Ok(MethodReceiptDto {
        id: key.clone(),
        request_id: key,
        generation: receipt.generation,
        workflow_id: Some(receipt.workflow.to_string()),
        aliases: mapping::convert(result.get("aliases").ok_or_else(read_model::internal)?)?,
        exports: mapping::convert(method.get("exports").ok_or_else(read_model::internal)?)?,
    })
}
fn next(version: u64) -> Result<u64, PublicFailure> {
    version
        .checked_add(1)
        .ok_or_else(|| read_model::conflict("No more method versions are available."))
}
fn identity(
    prefix: &str,
    id: Option<String>,
    generation: u64,
    hash: &str,
) -> Result<String, PublicFailure> {
    match (id, generation) {
        (None, 0) => Ok(format!("{prefix}:{hash}")),
        (Some(id), 1..) => Ok(id),
        _ => Err(read_model::invalid(
            "Use version zero and no ID to create. Provide the current ID and version for a change.",
        )),
    }
}
impl Owner {
    pub(super) fn method_receipt(
        &self,
        session: &ActorSession,
        key: &str,
        canonical: Option<&[u8]>,
    ) -> Result<Option<MethodReceiptDto>, PublicFailure> {
        if key.starts_with("use:") {
            let Some(saved) = self
                .store
                .workflow_receipt(session.actor.as_str(), key)
                .map_err(read_model::public_persistence)?
            else {
                return Ok(None);
            };
            self.authorize_task_workflow(session, &saved.workflow, AuthorityOperation::InspectRun)?;
            if let Some(request) = canonical {
                self.workflow()?
                    .task_control
                    .replay_exact(&session.context, key, Some(&saved.workflow), request)
                    .map_err(read_model::public_control)?
                    .ok_or_else(read_model::not_found)?;
            }
            return activation(saved).map(Some);
        }
        let Some(op) = self
            .store
            .method_operation(&session.actor, key)
            .map_err(read_model::public_persistence)?
        else {
            return Ok(None);
        };
        if let Some(workflow) = &op.workflow {
            self.authorize_task_workflow(session, workflow, AuthorityOperation::InspectRun)?;
        }
        if canonical.is_some_and(|bytes| bytes != op.canonical_request) {
            return Err(read_model::conflict(
                "This request already accepted different method content.",
            ));
        }
        Ok(Some(receipt(op)))
    }

    pub(super) fn method_command(
        &self,
        session: &ActorSession,
        request: MethodCommandRequest,
        canonical: &[u8],
    ) -> Result<MethodReceiptDto, PublicFailure> {
        let key = request.request_id;
        if let Some(saved) = self.method_receipt(session, &key, Some(canonical))? {
            return Ok(saved);
        }
        let services = self.workflow()?;
        if let MethodCommandDto::Activate {
            use_id,
            expected_version,
        } = &request.command
        {
            if &key != use_id {
                return Err(read_model::invalid(
                    "Activate with the use ID as the request ID.",
                ));
            }
            let catalog = self.methods()?;
            if catalog
                .queued
                .get(use_id)
                .is_none_or(|entry| entry.actor != session.actor)
            {
                return Err(read_model::not_found());
            }
            let saved = services
                .task_control
                .activate_method(
                    &session.context,
                    &catalog,
                    use_id,
                    *expected_version,
                    canonical,
                )
                .map_err(activation_failure)?;
            services.methods.changed();
            return activation(saved);
        }
        if key.starts_with("use:") {
            return Err(read_model::invalid("Use IDs are reserved for activation."));
        }
        if matches!(
            request.command,
            MethodCommandDto::Save { .. } | MethodCommandDto::Delete { .. }
        ) {
            self.authorize(
                session,
                AuthorityOperation::EditMethod,
                RequestedResourceFacts::empty(),
                "method-edit",
            )?;
        }
        let hash = blake3::hash(
            &serde_json::to_vec(&(&self.host_id, &session.actor, &key))
                .map_err(|_| read_model::internal())?,
        )
        .to_string();
        let catalog = self.methods()?;
        let mut op = MethodOperation {
            actor: session.actor.clone(),
            key,
            canonical_request: canonical.to_vec(),
            id: String::new(),
            generation: 0,
            workflow: None,
            workflow_generation: None,
        };
        let mutation = match request.command {
            MethodCommandDto::Save {
                method_id,
                expected_generation,
                template,
            } => {
                op.id = identity("method", method_id, expected_generation, &hash)?;
                op.generation = next(expected_generation)?;
                if expected_generation > 0
                    && catalog
                        .templates
                        .get(&op.id)
                        .is_none_or(|r| r.owner != session.actor)
                {
                    return Err(read_model::unauthorized());
                }
                MethodMutation::Save(self.method_record(
                    session,
                    op.id.clone(),
                    op.generation,
                    template,
                )?)
            }
            MethodCommandDto::Delete {
                method_id,
                expected_generation,
            } => {
                if catalog
                    .templates
                    .get(&method_id)
                    .is_none_or(|r| r.owner != session.actor)
                {
                    return Err(read_model::unauthorized());
                }
                op.id = method_id.clone();
                op.generation = expected_generation;
                MethodMutation::Delete(method_id)
            }
            MethodCommandDto::Queue {
                use_id,
                expected_version,
                selection,
                interface,
                envelope,
            } => {
                op.id = identity("use", use_id, expected_version, &hash)?;
                op.generation = next(expected_version)?;
                if expected_version > 0
                    && catalog
                        .queued
                        .get(&op.id)
                        .is_none_or(|r| r.actor != session.actor)
                {
                    return Err(read_model::not_found());
                }
                let candidate =
                    mapping::selection(session, selection, op.id.clone(), op.generation)?;
                let preview = services
                    .task_control
                    .preview_method(&session.context, &catalog, candidate)
                    .map_err(read_model::public_control)?;
                let reviewed = preview.activation.selection;
                if reviewed.interface != interface || reviewed.envelope != envelope {
                    return Err(read_model::conflict(
                        "Review the current interface and execution choices before queuing.",
                    ));
                }
                op.workflow = Some(reviewed.workflow.clone());
                op.workflow_generation = Some(preview.batch.expected_generation);
                MethodMutation::Queue(reviewed)
            }
            MethodCommandDto::Withdraw {
                use_id,
                expected_version,
            } => {
                let entry = catalog
                    .queued
                    .get(&use_id)
                    .filter(|r| r.actor == session.actor)
                    .ok_or_else(read_model::not_found)?;
                self.authorize_task_workflow(
                    session,
                    &entry.workflow,
                    AuthorityOperation::InspectRun,
                )?;
                self.authorize_task_workflow(session, &entry.workflow, AuthorityOperation::Apply)?;
                op.workflow_generation = Some(
                    self.store
                        .workflow_header(&entry.workflow)
                        .map_err(read_model::public_persistence)?
                        .ok_or_else(read_model::not_found)?
                        .generation,
                );
                op.workflow = Some(entry.workflow.clone());
                op.id = use_id.clone();
                op.generation = expected_version;
                MethodMutation::Withdraw(use_id)
            }
            MethodCommandDto::Activate { .. } => return Err(read_model::internal()),
        };
        let accepted = self
            .store
            .mutate_method(catalog.revision, op, mutation)
            .map_err(read_model::public_persistence)?;
        services.methods.changed();
        Ok(receipt(accepted))
    }
}

fn activation_failure(error: milkdrift_control::ControlError) -> PublicFailure {
    use milkdrift_runtime::{ExecutorError, RuntimeError};
    match error {
        milkdrift_control::ControlError::Runtime(RuntimeError::Executor(
            ExecutorError::CapacityUnavailable(_)
            | ExecutorError::Unavailable(_)
            | ExecutorError::Overloaded(_)
            | ExecutorError::NativePathBusy,
        )) => PublicFailure::new(
            milkdrift_control_protocol::ErrorCode::Unavailable,
            "The selected executor is busy or unavailable. The use is still queued.",
            true,
        ),
        other => read_model::public_control(other),
    }
}
