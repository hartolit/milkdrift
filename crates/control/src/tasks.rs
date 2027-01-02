//! Shared scoped admission for human, CLI, browser and model-proposed ordinary task changes.
mod direction;
mod methods;
pub use methods::MethodPreview;
mod model_actions;
mod projects;
mod sources;

use crate::{ActorAuthorityContext, ControlError};
use milkdrift_authority::{
    AuthorityBudget, AuthorityDecisionSnapshot, AuthorityEvaluator, AuthorityExecutionProvenance,
    AuthorityOperation, AuthorityRequest, BoundaryTimeMillis, DecisionId, RequestedResourceFacts,
};
use milkdrift_blueprint::{TaskBatch, TaskChange, WorkflowCreate, WorkflowId};
use milkdrift_persistence::WorkflowCommandReceipt;
use milkdrift_runtime::{BoundaryClock, TaskRuntime, WorkflowRecord};
use milkdrift_workspace::RunId;
use std::sync::Arc;

/// All ordinary edits enter through the same evaluator and runtime transaction owner.
pub struct TaskControlService {
    projects: Option<Arc<dyn milkdrift_persistence::ProjectStore>>,
    methods: Option<Arc<dyn milkdrift_persistence::method::MethodStore>>,
    runtime: Arc<TaskRuntime>,
    authority: Arc<dyn AuthorityEvaluator>,
    clock: Arc<dyn BoundaryClock>,
    artifacts: Arc<dyn milkdrift_persistence::ArtifactStore>,
    admission_cursor:
        std::sync::Mutex<Option<(milkdrift_persistence::TimestampMillis, WorkflowId)>>,
}

impl TaskControlService {
    /// Recover this actor's acceptance under the current grant. Keys span workflows,
    /// so the recorded destination decides which inspection permission is needed.
    ///
    /// # Errors
    /// Refuses a denied read or inaccessible receipt storage.
    pub fn workflow_receipt(
        &self,
        context: &ActorAuthorityContext,
        key: &str,
    ) -> Result<Option<WorkflowCommandReceipt>, ControlError> {
        let receipt = self
            .runtime
            .workflow_receipt(context.actor().as_str(), key)?;
        if let Some(saved) = &receipt {
            self.authorize(
                context,
                &saved.workflow,
                AuthorityOperation::InspectRun,
                "read-receipt",
            )?;
        }
        Ok(receipt)
    }

    fn submitted_receipt(
        &self,
        context: &ActorAuthorityContext,
        key: &str,
        requested: &WorkflowId,
    ) -> Result<Option<WorkflowCommandReceipt>, ControlError> {
        let receipt = self.workflow_receipt(context, key)?;
        if let Some(saved) = &receipt
            && &saved.workflow != requested
        {
            self.authorize(
                context,
                requested,
                AuthorityOperation::InspectRun,
                "read-receipt",
            )?;
        }
        Ok(receipt)
    }

    /// Recovers an already accepted exact public request without resolving today's authoring choices.
    /// This is an actor-scoped receipt read. Absence still requires the ordinary command admission.
    ///
    /// # Errors
    /// Refuses current workflow read scope, a conflicting envelope, or unavailable receipt storage.
    pub fn replay_exact(
        &self,
        context: &ActorAuthorityContext,
        key: &str,
        workflow: Option<&WorkflowId>,
        canonical_transport: &[u8],
    ) -> Result<Option<WorkflowCommandReceipt>, ControlError> {
        let identity;
        let requested = match workflow {
            Some(id) => id,
            None => {
                identity = TaskRuntime::workflow_identity(context.actor().as_str(), key)?;
                &identity
            }
        };
        let receipt = self.submitted_receipt(context, key, requested)?;
        TaskRuntime::verify_exact(receipt.as_ref(), workflow, canonical_transport)?;
        Ok(receipt)
    }

    /// Connects scoped command admission to the same runtime used by execution workers.
    #[must_use]
    pub fn new(
        runtime: Arc<TaskRuntime>,
        authority: Arc<dyn AuthorityEvaluator>,
        clock: Arc<dyn BoundaryClock>,
        artifacts: Arc<dyn milkdrift_persistence::ArtifactStore>,
    ) -> Self {
        Self {
            projects: None,
            methods: None,
            runtime,
            authority,
            clock,
            artifacts,
            admission_cursor: std::sync::Mutex::new(None),
        }
    }

    /// Connects project registration to every human and model future-work admission.
    #[must_use]
    pub fn with_projects(mut self, projects: Arc<dyn milkdrift_persistence::ProjectStore>) -> Self {
        self.projects = Some(projects);
        self
    }

    /// Resolve method uses explicitly offered to a workflow's objective reviewer.
    #[must_use]
    pub fn with_methods(
        mut self,
        methods: Arc<dyn milkdrift_persistence::method::MethodStore>,
    ) -> Self {
        self.methods = Some(methods);
        self
    }

    /// Authorizes initial scope before runtime allocates task identities or accepts a receipt.
    ///
    /// # Errors
    /// Returns grant denials, invalid task definitions, conflicting request reuse or store failure.
    pub fn create(
        &self,
        context: &ActorAuthorityContext,
        key: &str,
        request: WorkflowCreate,
    ) -> Result<WorkflowCommandReceipt, ControlError> {
        self.create_request(context, key, request, None)
    }

    /// Admits mapped task content while binding replay to the original canonical public request.
    ///
    /// # Errors
    /// Returns authority, canonical request, task validation, replay or storage failures.
    pub fn create_exact(
        &self,
        context: &ActorAuthorityContext,
        key: &str,
        request: WorkflowCreate,
        canonical_transport: &[u8],
    ) -> Result<WorkflowCommandReceipt, ControlError> {
        self.create_request(context, key, request, Some(canonical_transport))
    }

    fn create_request(
        &self,
        context: &ActorAuthorityContext,
        key: &str,
        mut request: WorkflowCreate,
        transport: Option<&[u8]>,
    ) -> Result<WorkflowCommandReceipt, ControlError> {
        let workflow = TaskRuntime::workflow_identity(context.actor().as_str(), key)?;
        self.authorize(context, &workflow, AuthorityOperation::CreateRun, key)?;
        let decision = self.authorize(context, &workflow, AuthorityOperation::StartRun, key)?;
        let saved = self.submitted_receipt(context, key, &workflow)?;
        if let Some(bytes) = transport {
            TaskRuntime::verify_exact(saved.as_ref(), None, bytes)?;
        } else if let Some(receipt) = &saved {
            TaskRuntime::verify_create(receipt, &request)?;
        }
        if let Some(receipt) = saved {
            return Ok(receipt);
        }
        let original = request.clone();
        let project = self.project(request.project_id.as_deref())?;
        for task in &mut request.tasks {
            self.resolve_new_task(context, project.as_ref(), &mut task.definition)?;
            self.check_delegated_worker(
                context,
                &decision,
                &workflow,
                project.as_ref(),
                &task.definition,
            )?;
        }
        Ok(match transport {
            Some(bytes) => self.runtime.create_exact(
                context.actor().as_str(),
                key,
                request,
                decision,
                bytes,
            )?,
            None => self.runtime.create_resolved(
                context.actor().as_str(),
                key,
                request,
                decision,
                &original,
            )?,
        })
    }

    /// Stop requires cancellation scope; changing future definitions requires scoped edit scope.
    ///
    /// # Errors
    /// Refuses denied scope, stale versions, invalid edits, conflicting keys or store failures.
    pub fn edit(
        &self,
        context: &ActorAuthorityContext,
        key: &str,
        workflow: &WorkflowId,
        batch: TaskBatch,
    ) -> Result<WorkflowCommandReceipt, ControlError> {
        self.edit_request(context, key, workflow, batch, None)
    }

    /// Applies an authorized edit with exact public-envelope replay identity.
    ///
    /// # Errors
    /// Returns authority, canonical request, task edit, replay or storage failures.
    pub fn edit_exact(
        &self,
        context: &ActorAuthorityContext,
        key: &str,
        workflow: &WorkflowId,
        batch: TaskBatch,
        canonical_transport: &[u8],
    ) -> Result<WorkflowCommandReceipt, ControlError> {
        self.edit_request(context, key, workflow, batch, Some(canonical_transport))
    }

    fn replay_edit(
        &self,
        context: &ActorAuthorityContext,
        key: &str,
        workflow: &WorkflowId,
        batch: &TaskBatch,
        transport: Option<&[u8]>,
    ) -> Result<Option<WorkflowCommandReceipt>, ControlError> {
        let saved = self.submitted_receipt(context, key, workflow)?;
        if let Some(bytes) = transport {
            TaskRuntime::verify_exact(saved.as_ref(), Some(workflow), bytes)?;
        } else if let Some(receipt) = &saved {
            TaskRuntime::verify_edit(receipt, workflow, batch)?;
        }
        Ok(saved)
    }

    fn edit_request(
        &self,
        context: &ActorAuthorityContext,
        key: &str,
        workflow: &WorkflowId,
        mut batch: TaskBatch,
        transport: Option<&[u8]>,
    ) -> Result<WorkflowCommandReceipt, ControlError> {
        if batch
            .changes
            .iter()
            .any(|change| matches!(change, TaskChange::Guide { .. }))
        {
            let [TaskChange::Guide { decision, preview }] = batch.changes.as_slice() else {
                return Err(ControlError::InvalidContract(
                    "review each steering decision separately".into(),
                ));
            };
            if let Some(receipt) = self.replay_edit(context, key, workflow, &batch, transport)? {
                return Ok(receipt);
            }
            self.authorize(context, workflow, AuthorityOperation::InspectRun, key)?;
            let reviewed =
                self.preview_direction(context, workflow, batch.expected_generation, decision)?;
            if reviewed.proof != *preview {
                return Err(milkdrift_runtime::RuntimeError::InvalidTransition(
                    "review this decision again under the current grant and generation".into(),
                )
                .into());
            }
            return Ok(self.runtime.guide(
                context.actor().as_str(),
                key,
                workflow,
                batch,
                transport,
                context.authority(),
            )?);
        }
        if batch
            .changes
            .iter()
            .any(|change| matches!(change, TaskChange::Renew { .. }))
        {
            self.authorize(context, workflow, AuthorityOperation::RenewWorkflow, key)?;
            if batch.changes.len() != 1 {
                return Err(ControlError::InvalidContract(
                    "renew the workflow in a separate request".into(),
                ));
            }
        }
        if batch
            .changes
            .iter()
            .any(|change| matches!(change, TaskChange::Stop { .. }))
        {
            self.authorize(context, workflow, AuthorityOperation::Cancel, key)?;
        }
        if batch
            .changes
            .iter()
            .any(|change| !matches!(change, TaskChange::Stop { .. } | TaskChange::Renew { .. }))
        {
            self.authorize(context, workflow, AuthorityOperation::Apply, key)?;
        }
        if let Some(receipt) = self.replay_edit(context, key, workflow, &batch, transport)? {
            return Ok(receipt);
        }
        self.authorize_sources(
            context,
            workflow,
            batch.expected_generation,
            &batch,
            sources::SourceUse::Connection,
        )?;
        let original = batch.clone();
        self.resolve_project_batch(
            context,
            workflow,
            batch.expected_generation,
            &mut batch,
            false,
        )?;
        Ok(match transport {
            Some(bytes) => {
                self.runtime
                    .edit_exact(context.actor().as_str(), key, workflow, batch, bytes)?
            }
            None => self.runtime.edit_resolved(
                context.actor().as_str(),
                key,
                workflow,
                batch,
                &original,
            )?,
        })
    }

    /// Rechecks current grants for every read, including reconnect and cached stream refresh.
    ///
    /// # Errors
    /// Returns authorization denials and runtime storage or integrity failures.
    pub fn workflow(
        &self,
        context: &ActorAuthorityContext,
        workflow: &WorkflowId,
    ) -> Result<Option<WorkflowRecord>, ControlError> {
        self.authorize(
            context,
            workflow,
            AuthorityOperation::InspectRun,
            "read-workflow",
        )?;
        Ok(self.runtime.workflow(workflow)?)
    }

    /// Shared read/discovery admission. A denial reveals no hidden workflow facts.
    ///
    /// # Errors
    /// Refuses invalid authority coordinates, clock failures, or denied current grants.
    pub fn authorize(
        &self,
        context: &ActorAuthorityContext,
        workflow: &WorkflowId,
        operation: AuthorityOperation,
        request_key: &str,
    ) -> Result<AuthorityDecisionSnapshot, ControlError> {
        let mut resources = RequestedResourceFacts::empty();
        resources.workflow = Some(workflow.clone());
        resources.run = Some(
            RunId::new(workflow.as_str())
                .map_err(|e| ControlError::InvalidContract(e.to_string()))?,
        );
        let claim = context.authority();
        let identity = serde_json::to_vec(&(context.actor(), workflow, operation, request_key))?;
        let request = AuthorityRequest {
            decision: DecisionId::new(format!("task_decision_{}", blake3::hash(&identity)))?,
            actor: context.actor().clone(),
            grant: claim.grant().clone(),
            grant_revision: claim.grant_revision(),
            grant_digest: claim.grant_digest().clone(),
            revocation_generation: claim.revocation_generation(),
            operation,
            resources,
            budget: AuthorityBudget::default(),
            evaluated_at: BoundaryTimeMillis::new(self.clock.now()?.get()),
            provenance: AuthorityExecutionProvenance::default(),
        };
        let decision = self.authority.evaluate(&request)?;
        if !decision.is_allowed() {
            return Err(ControlError::AuthorizationDenied {
                reasons: decision.reason_codes().to_vec(),
                decision_digest: Some(decision.digest().to_owned()),
            });
        }
        Ok(decision)
    }
}
