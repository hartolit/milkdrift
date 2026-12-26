//! Register and organize existing folders. All writes stay in the daemon database.
use super::{
    ActorSession, Owner, PublicFailure, domain_settings, invalid, public_receipt, revalidate,
};
use crate::host::read_model;
use milkdrift_authority::AuthorityOperation;
use milkdrift_blueprint::WorkflowId;
use milkdrift_control_protocol::{
    ErrorCode,
    projects::{ProjectCommandDto, ProjectCommandRequest, ProjectReceiptDto},
};
use milkdrift_persistence::{
    DaemonDisplayName, ProjectMutation, ProjectOperation, ProjectRecord, ProjectStore,
};
use std::path::Path;

impl Owner {
    pub(in crate::host) fn project_command(
        &self,
        session: &ActorSession,
        request: ProjectCommandRequest,
        canonical_request: Vec<u8>,
    ) -> Result<ProjectReceiptDto, PublicFailure> {
        if let Some(existing) = self
            .store
            .project_operation(&session.actor, &request.request_id)
            .map_err(read_model::public_persistence)?
        {
            self.authorize_operation_read(session, &existing)?;
            if existing.canonical_request != canonical_request {
                return Err(PublicFailure::new(
                    ErrorCode::Conflict,
                    "project request identity already binds different content",
                    false,
                ));
            }
            return Ok(public_receipt(existing));
        }
        let hash = blake3::hash(
            &serde_json::to_vec(&(&self.host_id, &session.actor, &request.request_id))
                .map_err(|_| read_model::internal())?,
        )
        .to_string();
        let mutation = match request.command {
            ProjectCommandDto::Attach {
                name,
                folder,
                settings,
            } => {
                self.validate_project_settings(session, &settings)?;
                let folder = self.capture_project(
                    session,
                    Path::new(&folder),
                    AuthorityOperation::ManageProject,
                    settings.allow_changes,
                )?;
                self.dedicated_project_folder(&folder)?;
                ProjectMutation::Attach(ProjectRecord {
                    id: format!("project:{hash}"),
                    name: DaemonDisplayName::new(name).map_err(read_model::public_persistence)?,
                    generation: 1,
                    folder,
                    settings: domain_settings(settings),
                })
            }
            ProjectCommandDto::Rename {
                project_id,
                expected_generation,
                name,
            } => {
                let mut project = self.authorized_project(
                    session,
                    &project_id,
                    AuthorityOperation::ManageProject,
                )?;
                project.name =
                    DaemonDisplayName::new(name).map_err(read_model::public_persistence)?;
                project.generation = expected_generation
                    .checked_add(1)
                    .ok_or_else(|| invalid("project generation exhausted"))?;
                ProjectMutation::Update {
                    project,
                    expected_generation,
                }
            }
            ProjectCommandDto::Settings {
                project_id,
                expected_generation,
                settings,
            } => {
                let mut project = self.authorized_project(
                    session,
                    &project_id,
                    AuthorityOperation::ManageProject,
                )?;
                revalidate(&project.folder)?;
                self.dedicated_project_folder(&project.folder)?;
                self.validate_project_settings(session, &settings)?;
                self.authorize_project_root(
                    session,
                    &project.folder,
                    AuthorityOperation::ManageProject,
                    settings.allow_changes,
                )?;
                project.folder.write = settings.allow_changes;
                project.settings = domain_settings(settings);
                project.generation = expected_generation
                    .checked_add(1)
                    .ok_or_else(|| invalid("project generation exhausted"))?;
                ProjectMutation::Update {
                    project,
                    expected_generation,
                }
            }
            ProjectCommandDto::Remove {
                project_id,
                expected_generation,
            } => ProjectMutation::Remove {
                id: project_id,
                expected_generation,
            },
            ProjectCommandDto::Associate {
                project_id,
                expected_generation,
                workflow_id,
            } => {
                self.authorized_project(session, &project_id, AuthorityOperation::ManageProject)?;
                let workflow = WorkflowId::new(workflow_id).map_err(|e| invalid(&e.to_string()))?;
                self.authorize_task_workflow(session, &workflow, AuthorityOperation::Apply)?;
                ProjectMutation::Associate {
                    id: project_id,
                    expected_generation,
                    workflow,
                }
            }
        };
        let (project, workflow) = match &mutation {
            ProjectMutation::Attach(p) | ProjectMutation::Update { project: p, .. } => {
                (p.clone(), None)
            }
            ProjectMutation::Remove { id, .. } => (
                self.authorized_project(session, id, AuthorityOperation::ManageProject)?,
                None,
            ),
            ProjectMutation::Associate { id, workflow, .. } => (
                self.require_project_available(session, id)?,
                Some(workflow.clone()),
            ),
        };
        let operation = ProjectOperation {
            actor: session.actor.clone(),
            key: request.request_id,
            canonical_request,
            project,
            workflow,
        };
        self.store
            .mutate_project(operation, mutation)
            .map(public_receipt)
            .map_err(read_model::public_persistence)
    }
}
