use std::collections::{BTreeMap, BTreeSet};

use milkdrift_authority::{
    ActorRef, ArtifactAuthorityScope, AuthorityBudget, AuthorityGrant, AuthorityGrantBuilder,
    AuthorityOperation, BoundaryTimeMillis, CapabilityAuthorityScope, DaemonAuthorityScope,
    GrantId, NetworkScope, PeerAuthorityScope, ResourceScope, WorkflowRunScope,
    WorkspaceAuthorityScope,
};
use serde::{Deserialize, Serialize};

use crate::ControlError;

/// Convenient role names that expand into ordinary immutable grants.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthorityPreset {
    /// Invoke and observe public capabilities within explicit scope, without workflow administration.
    Invoker,
    /// Inspect only the exact state permitted by resource scope.
    Observer,
    /// Inspect future definitions; task edits require a stronger scoped role.
    Advisor,
    /// Edit future task definitions and request stop within exact scope.
    Supervisor,
    /// Create and execute tasks and administer permitted hosts and daemon names within explicit scope.
    Controller,
    /// Create and execute tasks under strict caller-supplied ceilings.
    Autonomous,
    /// Inspect a workflow and renew its allowance independently of task editing and execution.
    WorkflowRenewer,
    /// Inspect daemon health and increase shared storage without access to individual workflows.
    StorageManager,
    /// Inspect daemon health and manage expiry without access to individual workflows.
    RetentionManager,
    /// Create and execute tasks, steer work, amend requirements and approve evidence.
    WorkflowOwner,
    /// Edit and steer future work without changing requirements or approving evidence.
    WorkflowSteward,
    /// Read workflow facts and observe the original peer request without editing tasks.
    WorkflowReconciler,
    /// Inspect work and amend protected requirements without editing tasks.
    CriteriaEditor,
    /// Inspect work and attest to evidence without changing requirements or tasks.
    EvidenceApprover,
    /// Own a workflow and explicitly delegate bounded assessment of its evidence.
    WorkflowAssessor,
    /// Execute tasks and select permitted projects without changing shared settings.
    ProjectUser,
    /// Register and manage permitted folders alongside workflow assessment.
    ProjectOwner,
    /// Project user able to inspect and use the local method library.
    MethodUser,
    /// Project owner able to use methods and edit their own templates.
    MethodOwner,
}

impl AuthorityPreset {
    /// Expands this name into a grant template without granting any resource wildcard implicitly.
    #[must_use]
    pub fn template(
        self,
        identity: GrantId,
        revision: u64,
        actor: ActorRef,
        workflow_run: WorkflowRunScope,
        capability: CapabilityAuthorityScope,
        budget: AuthorityBudget,
    ) -> GrantTemplate {
        GrantTemplate {
            preset: self,
            identity,
            revision,
            actor,
            workflow_run,
            capability,
            resources: None,
            budget,
            valid_from: BoundaryTimeMillis::new(0),
            valid_until: BoundaryTimeMillis::new(u64::MAX),
            revocation_generation: 0,
        }
    }

    fn operations(self) -> BTreeSet<AuthorityOperation> {
        use AuthorityOperation::{
            AdministerCapabilities, AdministerPeer, AmendWorkflowCriteria, Apply,
            ApproveWorkflowEvidence, Cancel, CancelCapability, CreateRun, IncreaseWorkflowStorage,
            Inspect, InspectCapabilityHealth, InspectDaemonHealth, InspectOwnAuthority,
            InspectPeer, InspectProviderProfile, InspectRun, InvokeCapability, ListCapabilities,
            ManageWorkflowRetention, NegotiateControlProtocol, PublishArtifact,
            ReadArtifactContent, ReadArtifactMetadata, ReadCapabilityOutput, ReadReadiness,
            RenameDaemon, RenewWorkflow, StartRun, SteerWorkflow,
        };
        let reads = [
            Inspect,
            InspectRun,
            ListCapabilities,
            InspectCapabilityHealth,
            InspectProviderProfile,
            ReadArtifactMetadata,
            ReadArtifactContent,
            ReadCapabilityOutput,
            NegotiateControlProtocol,
            ReadReadiness,
            InspectDaemonHealth,
            InspectOwnAuthority,
            InspectPeer,
        ];
        let daemon_manager = |operation| {
            BTreeSet::from([
                NegotiateControlProtocol,
                ReadReadiness,
                InspectDaemonHealth,
                InspectOwnAuthority,
                operation,
            ])
        };
        match self {
            Self::Invoker => [
                Inspect,
                ListCapabilities,
                InspectCapabilityHealth,
                InspectProviderProfile,
                ReadCapabilityOutput,
                ReadArtifactMetadata,
                ReadArtifactContent,
                PublishArtifact,
                InvokeCapability,
                CancelCapability,
                NegotiateControlProtocol,
                ReadReadiness,
                InspectOwnAuthority,
            ]
            .into_iter()
            .collect(),
            Self::Observer | Self::Advisor => reads.into_iter().collect(),
            Self::Supervisor => reads.into_iter().chain([Apply, Cancel]).collect(),
            Self::Controller => reads
                .into_iter()
                .chain([
                    CreateRun,
                    StartRun,
                    Apply,
                    Cancel,
                    InvokeCapability,
                    CancelCapability,
                    PublishArtifact,
                    AdministerPeer,
                    AdministerCapabilities,
                    RenameDaemon,
                ])
                .collect(),
            Self::Autonomous => reads
                .into_iter()
                .chain([
                    CreateRun,
                    StartRun,
                    Apply,
                    Cancel,
                    InvokeCapability,
                    CancelCapability,
                    PublishArtifact,
                ])
                .collect(),
            Self::WorkflowRenewer => BTreeSet::from([
                InspectRun,
                NegotiateControlProtocol,
                ReadReadiness,
                InspectDaemonHealth,
                InspectOwnAuthority,
                RenewWorkflow,
            ]),
            Self::StorageManager => daemon_manager(IncreaseWorkflowStorage),
            Self::RetentionManager => daemon_manager(ManageWorkflowRetention),
            Self::WorkflowOwner => {
                let mut operations = Self::Autonomous.operations();
                operations.extend([
                    SteerWorkflow,
                    AmendWorkflowCriteria,
                    ApproveWorkflowEvidence,
                ]);
                operations
            }
            Self::MethodUser => {
                let mut operations = Self::ProjectUser.operations();
                operations.insert(AuthorityOperation::UseMethod);
                operations
            }
            Self::MethodOwner => {
                let mut operations = Self::ProjectOwner.operations();
                operations.extend([
                    AuthorityOperation::UseMethod,
                    AuthorityOperation::EditMethod,
                ]);
                operations
            }
            Self::ProjectUser => {
                let mut operations = Self::Autonomous.operations();
                operations.insert(AuthorityOperation::InspectProject);
                operations
            }
            Self::ProjectOwner => {
                let mut operations = Self::WorkflowAssessor.operations();
                operations.extend([
                    AuthorityOperation::InspectProject,
                    AuthorityOperation::ManageProject,
                ]);
                operations
            }
            Self::WorkflowAssessor => {
                let mut operations = Self::WorkflowOwner.operations();
                operations.insert(AuthorityOperation::AssessWorkflow);
                operations
            }
            Self::WorkflowSteward => {
                let mut operations = Self::Supervisor.operations();
                operations.insert(SteerWorkflow);
                operations
            }
            Self::WorkflowReconciler => reads
                .into_iter()
                .chain([AuthorityOperation::ReconcileWorkflowPeer])
                .collect(),
            Self::CriteriaEditor => reads.into_iter().chain([AmendWorkflowCriteria]).collect(),
            Self::EvidenceApprover => reads.into_iter().chain([ApproveWorkflowEvidence]).collect(),
        }
    }
}

/// Immutable inputs used to build one ordinary authority grant revision.
#[derive(Clone, Debug)]
pub struct GrantTemplate {
    preset: AuthorityPreset,
    identity: GrantId,
    revision: u64,
    actor: ActorRef,
    workflow_run: WorkflowRunScope,
    capability: CapabilityAuthorityScope,
    resources: Option<ResourceScope>,
    budget: AuthorityBudget,
    valid_from: BoundaryTimeMillis,
    valid_until: BoundaryTimeMillis,
    revocation_generation: u64,
}

impl GrantTemplate {
    /// Replaces the complete ordinary resource scope, including path/network/secret facts.
    #[must_use]
    pub fn resources(mut self, resources: ResourceScope) -> Self {
        self.resources = Some(resources);
        self
    }

    /// Narrows or replaces the inclusive validity interval.
    #[must_use]
    pub const fn validity(
        mut self,
        valid_from: BoundaryTimeMillis,
        valid_until: BoundaryTimeMillis,
    ) -> Self {
        self.valid_from = valid_from;
        self.valid_until = valid_until;
        self
    }

    /// Sets the exact revocation generation expected by this grant revision.
    #[must_use]
    pub const fn revocation_generation(mut self, generation: u64) -> Self {
        self.revocation_generation = generation;
        self
    }

    /// Publishes the template as a normal immutable authority grant.
    ///
    /// # Errors
    /// Returns authority validation errors for the chosen grant revision, operations, resource scopes,
    /// budget, validity interval, or revocation facts. The template itself grants no authority.
    pub fn build(self) -> Result<AuthorityGrant, ControlError> {
        let resources = match self.resources {
            Some(resources) => resources,
            None => ResourceScope {
                workflow_run: self.workflow_run,
                capability: self.capability,
                filesystem: Vec::new(),
                network: NetworkScope::new(BTreeSet::new(), BTreeSet::new())?,
                secrets: BTreeSet::new(),
                artifacts: ArtifactAuthorityScope::none(),
                peers: PeerAuthorityScope::none(),
                daemon: DaemonAuthorityScope::default(),
                workspace: WorkspaceAuthorityScope::none(),
            },
        };
        Ok(
            AuthorityGrantBuilder::new(self.identity, self.revision, self.actor)
                .operations(self.preset.operations())
                .resources(resources)
                .budget(self.budget)
                .validity(self.valid_from, self.valid_until)
                .revocation_generation(self.revocation_generation)
                .extensions(BTreeMap::new())
                .build()?,
        )
    }
}
