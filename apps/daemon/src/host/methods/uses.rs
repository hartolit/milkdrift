use super::{
    ActorSession, AuthorityOperation, MethodCatalog, Owner, PublicFailure, mapping, read_model,
};
use milkdrift_blueprint::WorkflowId;
use milkdrift_control_protocol::methods::{MethodQueuedDto, MethodSelectionDto, MethodUsesDto};
use std::collections::BTreeSet;

impl Owner {
    pub(super) fn method_uses(
        &self,
        session: &ActorSession,
        workflow: Option<String>,
        method: Option<String>,
    ) -> Result<MethodUsesDto, PublicFailure> {
        let catalog = self.methods()?;
        let mut editor = false;
        let mut affected = BTreeSet::new();
        match (&workflow, &method) {
            (Some(workflow), None) => {
                let id =
                    WorkflowId::new(workflow).map_err(|e| read_model::invalid(&e.to_string()))?;
                self.authorize_task_workflow(session, &id, AuthorityOperation::InspectRun)?;
            }
            (None, Some(id)) => {
                let record = catalog
                    .templates
                    .get(id)
                    .ok_or_else(read_model::not_found)?;
                editor = mapping::summary(session, record).can_edit;
                affected = parents(&catalog, id);
            }
            _ => return Err(read_model::invalid("Choose one workflow or method.")),
        }
        let mut items = Vec::new();
        for entry in catalog.queued.values() {
            if (entry.actor != session.actor && !editor)
                || workflow
                    .as_ref()
                    .is_some_and(|id| entry.workflow.as_str() != id)
                || method.is_some() && !affected.contains(entry.method_id.as_str())
                || self
                    .authorize_task_workflow(
                        session,
                        &entry.workflow,
                        AuthorityOperation::InspectRun,
                    )
                    .is_err()
            {
                continue;
            }
            // An editor can discover affected uses but cannot stand in for their consumers.
            let blocked = if entry.actor == session.actor {
                match self
                    .workflow()?
                    .task_control
                    .review_method(&session.context, &catalog, entry)
                {
                    Ok(preview) => preview.blocked,
                    Err(error) => Some(read_model::public_control(error).message),
                }
            } else {
                Some("Only the consumer can review or change this use.".into())
            };
            let selection = MethodSelectionDto {
                workflow_id: entry.workflow.to_string(),
                method_id: entry.method_id.clone(),
                bindings: mapping::convert(&entry.bindings)?,
                prerequisites: mapping::convert(&entry.prerequisites)?,
                purpose: entry.purpose.clone(),
                automatic: entry.automatic,
                reviewer: entry.reviewer.clone(),
            };
            items.push(MethodQueuedDto {
                id: entry.id.clone(),
                version: entry.version,
                selection,
                interface: entry.interface.clone(),
                envelope: entry.envelope.clone(),
                blocked,
            });
        }
        Ok(MethodUsesDto { items })
    }
}

// Discover saved parents even after an interface change makes a queued expansion invalid.
fn parents<'a>(catalog: &'a MethodCatalog, id: &'a str) -> BTreeSet<&'a str> {
    let mut affected = BTreeSet::from([id]);
    loop {
        let before = affected.len();
        for record in catalog.templates.values() {
            if record
                .template
                .calls
                .iter()
                .any(|call| affected.contains(call.method_id.as_str()))
            {
                affected.insert(&record.id);
            }
        }
        if before == affected.len() {
            return affected;
        }
    }
}
