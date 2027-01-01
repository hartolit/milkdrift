#[cfg(any(test, feature = "test-support"))]
use std::{
    collections::BTreeMap,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use milkdrift_authority::{
    AuthorityBudget, AuthorityDecisionSnapshot, AuthorityEvaluator, AuthorityExecutionProvenance,
    AuthorityOperation, BoundaryTimeMillis, CapabilityExecutionRequirements, DecisionId,
    DecisionReasonCode, ExecutionAuthorityBasis, RequestedResourceFacts,
};
use milkdrift_blueprint::{NodeId, RevisionId, TaskId};
use milkdrift_capability::{
    CancellationAcknowledgement, CancellationRequest, CapabilityDescriptor, CapabilityRequirement,
    ContractError, InvocationAdmissionEnvelope, InvocationEvent, InvocationRequest, OperationId,
    ResolvedCapabilitySnapshot,
};
#[cfg(any(test, feature = "test-support"))]
use milkdrift_capability::{
    CapabilityCategory, InvocationEventKind, InvocationTerminal, TerminalStatus,
};
use milkdrift_persistence::{AttemptId, LeaseId, NodeExecutionId, TimestampMillis};
use milkdrift_workspace::RunId;
use thiserror::Error;

/// Maximum executor reports accepted from one dispatch before backpressure rejects it.
pub(crate) const MAX_REPORTS_PER_DISPATCH: usize = 1_024;

/// Error at the narrow capability-execution boundary.
#[derive(Debug, Error)]
pub enum ExecutorError {
    /// An immutable request and its exact capability snapshot disagree.
    #[error("invalid execution dispatch: {0}")]
    InvalidDispatch(String),
    /// No descriptor matched the exact semantic and policy constraints.
    #[error("capability resolution mismatch: {reasons:?}")]
    ResolutionMismatch {
        /// Stable mismatch fields.
        reasons: Vec<String>,
    },
    /// The canonical evaluator denied one exact semantically matching candidate.
    #[error("capability selection denied: {reasons:?}")]
    AuthorityDenied {
        /// Stable typed denial reasons.
        reasons: Vec<DecisionReasonCode>,
        /// Exact denied candidate decision when one was considered.
        decision: Box<AuthorityDecisionSnapshot>,
    },
    /// The exact persisted descriptor generation is no longer hosted.
    #[error("capability generation {capability}/{descriptor_revision} is unavailable")]
    UnavailableGeneration {
        /// Exact capability identity.
        capability: milkdrift_capability::CapabilityId,
        /// Exact descriptor revision.
        descriptor_revision: u64,
    },
    /// A generation is unhealthy, stale, draining for resolution, or otherwise unavailable.
    #[error("capability unavailable: {0}")]
    Unavailable(String),
    /// No immediate generation permit was available; this invocation did not enter or acquire one.
    #[error("capability capacity unavailable before entry: {0}")]
    CapacityUnavailable(String),
    /// Another attempt owns an overlapping native project path; this attempt did not enter.
    #[error("Project is in use")]
    NativePathBusy,
    /// This worker's admission was refused; another worker may own the same invocation.
    #[error("capability generation overloaded: {0}")]
    Overloaded(String),
    /// Host shutdown closed new admission before adapter entry.
    #[error("capability host admission is closed")]
    AdmissionClosed,
    /// A typed host failure occurred before external adapter entry.
    #[error("executor failed before adapter entry: {0}")]
    BoundaryBeforeEntry(String),
    /// Adapter code was entered and returned without a terminal durable observation.
    #[error("executor outcome is unknown after adapter entry: {0}")]
    BoundaryAfterEntry(String),
    /// The runtime durably requested a stop. A submitted progress event was retained.
    /// Stop further work and report terminal evidence once cleanup can be observed.
    #[error("task stop requested (execution duration exhausted={duration_exhausted})")]
    StopRequested {
        /// The attempt or cumulative duration limit has been reached.
        duration_exhausted: bool,
    },
    /// A complete provider response was observed, but local publication or reporting failed.
    /// Without a durable terminal observation this remains uncertain and cannot prove no effect.
    #[error("executor local failure after complete provider response: {0}")]
    BoundaryAfterResponse(String),
    /// Adapter code panicked; `after_entry` distinguishes uncertainty classification.
    #[error("adapter panicked (after_entry={after_entry})")]
    AdapterPanicked {
        /// Whether external adapter code had been entered.
        after_entry: bool,
    },
    /// Executor admission or execution failed before a valid report batch existed.
    #[error("executor boundary failed: {0}")]
    Boundary(String),
    /// An executor returned malformed, unbounded, or out-of-order reports.
    #[error("invalid executor reports: {0}")]
    InvalidReports(String),
    /// Capability contract validation failed.
    #[error(transparent)]
    Contract(#[from] ContractError),
}

/// Exact immutable resolution used by scheduling and dispatch.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedCapability {
    descriptor: CapabilityDescriptor,
    snapshot: ResolvedCapabilitySnapshot,
    authorization: Option<AuthorityDecisionSnapshot>,
}

impl ResolvedCapability {
    /// Constructs and cross-checks an exact descriptor/snapshot pair.
    ///
    /// # Errors
    /// Rejects a snapshot that differs from the exact immutable descriptor or operation contract.
    pub fn new(
        descriptor: CapabilityDescriptor,
        snapshot: ResolvedCapabilitySnapshot,
    ) -> Result<Self, ExecutorError> {
        snapshot.validate_against(&descriptor)?;
        Ok(Self {
            descriptor,
            snapshot,
            authorization: None,
        })
    }

    /// Constructs an exact resolution with its canonical allowed decision.
    ///
    /// # Errors
    /// Rejects mismatched descriptor/snapshot facts or a decision that does not allow and bind
    /// the exact capability, operation, profile, generation, locality, peer, and trust zones.
    pub fn new_authorized(
        descriptor: CapabilityDescriptor,
        snapshot: ResolvedCapabilitySnapshot,
        authorization: AuthorityDecisionSnapshot,
    ) -> Result<Self, ExecutorError> {
        snapshot.validate_against(&descriptor)?;
        Self::check_authorization(&snapshot, &authorization)?;
        Ok(Self {
            descriptor,
            snapshot,
            authorization: Some(authorization),
        })
    }

    pub(crate) fn check_authorization(
        snapshot: &ResolvedCapabilitySnapshot,
        authorization: &AuthorityDecisionSnapshot,
    ) -> Result<(), ExecutorError> {
        if !authorization.is_allowed()
            || authorization.request().resources.capability.as_ref() != Some(snapshot.capability())
            || authorization
                .request()
                .resources
                .capability_operation
                .as_ref()
                != Some(snapshot.operation())
            || authorization.request().resources.provider_profile.as_ref()
                != snapshot.provider_profile()
            || authorization.request().provenance.descriptor_revision
                != Some(snapshot.descriptor_revision())
            || authorization.request().resources.locality != Some(snapshot.locality())
            || authorization.request().resources.peer.as_ref() != snapshot.peer()
            || authorization.request().provenance.peer.as_ref() != snapshot.peer()
            || authorization.request().resources.trust_zones != *snapshot.trust_zones()
        {
            return Err(ExecutorError::InvalidDispatch(
                "resolution authorization does not bind the exact snapshot".to_owned(),
            ));
        }
        Ok(())
    }

    /// Exact immutable descriptor selected by the boundary.
    #[must_use]
    pub const fn descriptor(&self) -> &CapabilityDescriptor {
        &self.descriptor
    }

    /// Domain-separated operation snapshot supplied before dispatch.
    #[must_use]
    pub const fn snapshot(&self) -> &ResolvedCapabilitySnapshot {
        &self.snapshot
    }

    /// Exact canonical decision allowing this generation to be selected.
    #[must_use]
    pub const fn authorization(&self) -> Option<&AuthorityDecisionSnapshot> {
        self.authorization.as_ref()
    }
}

/// Frozen run authority plus exact scheduling coordinates supplied to candidate resolution.
#[derive(Clone, Debug, PartialEq)]
pub struct CapabilityResolutionContext {
    preview: bool,
    project_binding: Option<milkdrift_blueprint::TaskProjectBinding>,
    basis: ExecutionAuthorityBasis,
    revision: RevisionId,
    node: NodeId,
    execution: NodeExecutionId,
    attempt: AttemptId,
    filesystem: Vec<milkdrift_authority::FilesystemScope>,
}

impl CapabilityResolutionContext {
    /// Constructs an exact candidate-evaluation context for one attempt.
    #[must_use]
    pub fn new(
        basis: ExecutionAuthorityBasis,
        revision: RevisionId,
        node: NodeId,
        execution: NodeExecutionId,
        attempt: AttemptId,
    ) -> Self {
        Self {
            preview: false,
            project_binding: None,
            basis,
            revision,
            node,
            execution,
            attempt,
            filesystem: Vec::new(),
        }
    }

    pub(crate) fn for_preview(mut self) -> Self {
        self.preview = true;
        self
    }

    /// True for a method preview or a plan estimate. The host may inspect
    /// a busy, explicitly named generation. Admission and entry still
    /// require the ordinary capacity checks.
    #[must_use]
    pub const fn is_preview(&self) -> bool {
        self.preview
    }

    pub(crate) fn with_filesystem(
        mut self,
        filesystem: Vec<milkdrift_authority::FilesystemScope>,
    ) -> Self {
        self.filesystem = filesystem;
        self
    }

    /// Carries the admitted project identity to candidate compatibility checks.
    #[must_use]
    pub fn with_project_binding(
        mut self,
        binding: Option<milkdrift_blueprint::TaskProjectBinding>,
    ) -> Self {
        self.project_binding = binding;
        self
    }

    /// Accepted project provenance used by local capability resolution.
    #[must_use]
    pub const fn project_binding(&self) -> Option<&milkdrift_blueprint::TaskProjectBinding> {
        self.project_binding.as_ref()
    }

    /// Frozen run-level authority inherited by this attempt.
    #[must_use]
    pub const fn basis(&self) -> &ExecutionAuthorityBasis {
        &self.basis
    }

    /// Builds the complete exact candidate request seen by the canonical evaluator.
    ///
    /// # Errors
    /// Rejects operations absent from the descriptor and invalid derived decision identities.
    /// Constructing this request does not itself authorize the candidate.
    pub fn candidate_request(
        &self,
        descriptor: &CapabilityDescriptor,
        operation: &OperationId,
        requirements: &CapabilityExecutionRequirements,
        evaluated_at_unix_ms: u64,
        boundary: &str,
    ) -> Result<milkdrift_authority::AuthorityRequest, ExecutorError> {
        let contract = descriptor.operation(operation).ok_or_else(|| {
            ExecutorError::InvalidDispatch("candidate does not advertise the operation".to_owned())
        })?;
        let mut resources = RequestedResourceFacts::empty();
        resources.capability = Some(descriptor.identity().clone());
        resources.category = Some(descriptor.category().clone());
        resources.capability_operation = Some(operation.clone());
        resources.provider_profile = descriptor.provider_profile().cloned();
        resources.trust_zones = descriptor.trust_zones().clone();
        resources.execution_trust_class = Some(descriptor.execution_trust());
        resources.locality = Some(descriptor.locality());
        resources.peer = descriptor.peer().cloned();
        resources.side_effect = contract.side_effect();
        resources.filesystem = requirements.filesystem.clone();
        resources.filesystem.extend(self.filesystem.iter().cloned());
        resources.network_profiles = requirements.network_profiles.clone();
        resources.network_destinations = requirements.network_destinations.clone();
        resources.secrets = requirements.secrets.clone();
        let observations = descriptor.resource_observations();
        let budget = AuthorityBudget {
            cost_minor: maximum_budget(
                observations
                    .and_then(|value| value.estimated_cost_micros())
                    .map(|micros| micros.saturating_add(9_999) / 10_000),
                requirements.budget.cost_minor,
            ),
            duration_ms: maximum_budget(
                observations.and_then(|value| value.estimated_duration_ms()),
                requirements.budget.duration_ms,
            ),
            invocations: maximum_budget(Some(1), requirements.budget.invocations),
            artifact_bytes: requirements.budget.artifact_bytes,
            units: requirements.budget.units,
            concurrency: Some(requirements.budget.concurrency.unwrap_or(1).max(1)),
        };
        let identity = format!(
            "{}:{}:{}:{}:{}:{}:{}",
            self.basis.digest(),
            self.revision,
            self.node,
            self.execution,
            self.attempt,
            descriptor.identity(),
            boundary,
        );
        let digest = blake3::hash(identity.as_bytes());
        let decision = DecisionId::new(format!("decision:{digest}"))
            .map_err(|error| ExecutorError::BoundaryBeforeEntry(error.to_string()))?;
        self.basis
            .request(
                decision,
                AuthorityOperation::InvokeCapability,
                resources,
                budget,
                BoundaryTimeMillis::new(evaluated_at_unix_ms),
                AuthorityExecutionProvenance {
                    revision: Some(self.revision.clone()),
                    node: Some(self.node.clone()),
                    execution: Some(self.execution.to_string()),
                    attempt: Some(self.attempt.to_string()),
                    descriptor_revision: Some(descriptor.descriptor_revision()),
                    peer: descriptor.peer().cloned(),
                    idempotency: Some(contract.idempotency()),
                },
            )
            .map_err(|error| ExecutorError::BoundaryBeforeEntry(error.to_string()))
    }
}

fn maximum_budget(left: Option<u64>, right: Option<u64>) -> Option<u64> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.max(right)),
        (Some(value), None) | (None, Some(value)) => Some(value),
        (None, None) => None,
    }
}

/// Dispatch value delivered to an executor after schedule and lease facts are durable.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ExecutionDispatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project_binding: Option<milkdrift_blueprint::TaskProjectBinding>,
    #[serde(default)]
    task_inputs: bool,
    #[serde(default)]
    task_artifact_budget: Option<milkdrift_workspace::WorkspaceBudget>,
    #[serde(default)]
    native_path_claims: Vec<milkdrift_blueprint::TaskPathAccess>,
    #[serde(default)]
    task_tools: Vec<milkdrift_blueprint::TaskTool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command_results: Option<milkdrift_blueprint::TaskOutputDeclaration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    successful_command: Option<milkdrift_blueprint::TaskOutputDeclaration>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    project_check: bool,
    #[serde(default)]
    maximum_tool_calls: u32,
    run: RunId,
    revision: RevisionId,
    node: NodeId,
    execution: NodeExecutionId,
    attempt: AttemptId,
    lease: LeaseId,
    lease_expires_at: TimestampMillis,
    resolution: ResolvedCapabilitySnapshot,
    execution_authority: ExecutionAuthorityBasis,
    resolution_authorization: AuthorityDecisionSnapshot,
    entry_authorization: AuthorityDecisionSnapshot,
    request: InvocationRequest,
}

impl ExecutionDispatch {
    #[expect(
        clippy::too_many_arguments,
        reason = "Run/revision/node/execution/attempt/lease coordinates, three authority snapshots, resolution, and request are independently immutable dispatch facts."
    )]
    pub(crate) fn from_snapshot(
        run: RunId,
        revision: RevisionId,
        node: NodeId,
        execution: NodeExecutionId,
        attempt: AttemptId,
        lease: LeaseId,
        lease_expires_at: TimestampMillis,
        resolution: ResolvedCapabilitySnapshot,
        execution_authority: ExecutionAuthorityBasis,
        resolution_authorization: AuthorityDecisionSnapshot,
        entry_authorization: AuthorityDecisionSnapshot,
        request: InvocationRequest,
    ) -> Result<Self, ExecutorError> {
        let snapshot = &resolution;
        snapshot
            .validate_request(&request)
            .map_err(|error| ExecutorError::InvalidDispatch(error.to_string()))?;
        Ok(Self {
            project_binding: None,
            task_inputs: false,
            task_artifact_budget: None,
            native_path_claims: Vec::new(),
            task_tools: Vec::new(),
            command_results: None,
            successful_command: None,
            project_check: false,
            maximum_tool_calls: 0,
            run,
            revision,
            node,
            execution,
            attempt,
            lease,
            lease_expires_at,
            resolution,
            execution_authority,
            resolution_authorization,
            entry_authorization,
            request,
        })
    }

    /// Replaces the entry decision with a fresh check of the same frozen authority request.
    /// Runtime commits the final decision before consuming prepared external work.
    pub(crate) fn with_entry_authorization(
        &self,
        entry_authorization: AuthorityDecisionSnapshot,
    ) -> Result<Self, ExecutorError> {
        let prior = self.entry_authorization.request();
        let final_request = entry_authorization.request();
        if !entry_authorization.is_allowed()
            || final_request.actor != prior.actor
            || final_request.grant != prior.grant
            || final_request.grant_revision != prior.grant_revision
            || final_request.grant_digest != prior.grant_digest
            || final_request.revocation_generation != prior.revocation_generation
            || final_request.operation != prior.operation
            || final_request.resources != prior.resources
            || final_request.budget != prior.budget
            || final_request.provenance != prior.provenance
            || final_request.evaluated_at < prior.evaluated_at
        {
            return Err(ExecutorError::InvalidDispatch(
                "adapter-entry authorization does not bind the exact claimed candidate".to_owned(),
            ));
        }
        Self::from_snapshot(
            self.run.clone(),
            self.revision.clone(),
            self.node.clone(),
            self.execution.clone(),
            self.attempt.clone(),
            self.lease.clone(),
            self.lease_expires_at,
            self.resolution.clone(),
            self.execution_authority.clone(),
            self.resolution_authorization.clone(),
            entry_authorization,
            self.request.clone(),
        )
        .map(|mut dispatch| {
            dispatch.task_inputs = self.task_inputs;
            dispatch.task_artifact_budget = self.task_artifact_budget.clone();
            dispatch.native_path_claims = self.native_path_claims.clone();
            dispatch.task_tools = self.task_tools.clone();
            dispatch.command_results.clone_from(&self.command_results);
            dispatch
                .successful_command
                .clone_from(&self.successful_command);
            dispatch.project_check = self.project_check;
            dispatch.maximum_tool_calls = self.maximum_tool_calls;
            dispatch.project_binding = self.project_binding.clone();
            dispatch
        })
    }

    /// Attaches an ordinary task's accepted artifact budget and native path declarations.
    ///
    /// The trusted runtime composition supplies these facts after admission; this mechanical
    /// constructor does not grant access, reserve storage, or authorize adapter entry.
    #[must_use]
    pub fn for_task(
        mut self,
        budget: milkdrift_workspace::WorkspaceBudget,
        paths: Vec<milkdrift_blueprint::TaskPathAccess>,
    ) -> Self {
        self.task_inputs = true;
        self.task_artifact_budget = Some(budget);
        self.native_path_claims = paths;
        self
    }

    /// Ordinary tasks carry their exact explicit inputs directly in the frozen request.
    #[must_use]
    pub const fn is_task(&self) -> bool {
        self.task_inputs
    }

    /// Frozen aggregate workspace ceiling. Only outstanding tasks reserve output space.
    #[must_use]
    pub const fn task_artifact_budget(&self) -> Option<&milkdrift_workspace::WorkspaceBudget> {
        self.task_artifact_budget.as_ref()
    }

    /// Per-invocation output ceiling, separate from the workflow owner's aggregate artifact budget.
    #[must_use]
    pub const fn task_output_bytes(&self) -> Option<u64> {
        if self.task_inputs {
            Some(crate::tasks::TASK_OUTPUT_BYTES)
        } else {
            None
        }
    }

    /// Native filesystem access claims requested by this exact task definition.
    #[must_use]
    pub fn native_path_claims(&self) -> &[milkdrift_blueprint::TaskPathAccess] {
        &self.native_path_claims
    }

    /// Freezes the admitted tool selection and cumulative per-task call ceiling.
    #[must_use]
    pub fn with_task_tools(
        mut self,
        tools: Vec<milkdrift_blueprint::TaskTool>,
        maximum_calls: u32,
    ) -> Self {
        self.task_tools = tools;
        self.maximum_tool_calls = maximum_calls;
        self
    }

    /// Name of the optional result through which a process-enabled model
    /// task can explicitly request command output alongside status.
    pub const COMMAND_RESULTS: &str = "command_results";

    /// Declaring this exact output type opts a process-enabled model task
    /// into sharing text from its last command alongside the call statuses.
    pub const COMMAND_RESULTS_MEDIA: &str = "application/vnd.milkdrift.command-results.v1+json";

    /// Only a successful last process call can supply this optional host output.
    pub const SUCCESSFUL_COMMAND: &str = "successful_command";

    /// The original task opted in to working against the installed project checks.
    #[must_use]
    pub const fn project_check(&self) -> bool {
        self.project_check
    }

    // A name alone on a previously admitted task must never trigger a
    // checker. Only the exact required output opts a new start into it.
    pub(crate) fn requires_project_check(definition: &milkdrift_blueprint::TaskDefinition) -> bool {
        definition
            .outputs
            .get(milkdrift_capability::PROJECT_CHECK)
            .is_some_and(|output| {
                output.required
                    && output.media_type.as_deref()
                        == Some(milkdrift_capability::PROJECT_CHECK_MEDIA)
                    && output.max_bytes >= milkdrift_capability::PROJECT_CHECK_BYTES
            })
    }

    pub(crate) fn with_command_results(
        mut self,
        definition: &milkdrift_blueprint::TaskDefinition,
    ) -> Self {
        self.command_results = definition.outputs.get(Self::COMMAND_RESULTS).cloned();
        self.successful_command = definition.outputs.get(Self::SUCCESSFUL_COMMAND).cloned();
        self.project_check = Self::requires_project_check(definition);
        self
    }

    /// The original output declaration. Absence, including on an older
    /// frozen start, gives the host no permission to include output text.
    #[must_use]
    pub const fn command_results(&self) -> Option<&milkdrift_blueprint::TaskOutputDeclaration> {
        self.command_results.as_ref()
    }

    /// The frozen request for a success receipt. Renewing entry must never
    /// opt an older start into publishing a new result.
    #[must_use]
    pub const fn successful_command(&self) -> Option<&milkdrift_blueprint::TaskOutputDeclaration> {
        self.successful_command.as_ref()
    }

    /// Retains the accepted native folder and environment through preparation and entry.
    #[must_use]
    pub fn with_project_binding(
        mut self,
        binding: Option<milkdrift_blueprint::TaskProjectBinding>,
    ) -> Self {
        self.project_binding = binding;
        self
    }

    /// Exact project selection frozen with this invocation, if it is project work.
    #[must_use]
    pub const fn project_binding(&self) -> Option<&milkdrift_blueprint::TaskProjectBinding> {
        self.project_binding.as_ref()
    }

    /// Exact tools admitted with this definition.
    #[must_use]
    pub fn task_tools(&self) -> &[milkdrift_blueprint::TaskTool] {
        &self.task_tools
    }

    /// Maximum tool entries across the entire attempt.
    #[must_use]
    pub const fn maximum_tool_calls(&self) -> u32 {
        self.maximum_tool_calls
    }

    /// Owning run.
    #[must_use]
    pub const fn run(&self) -> &RunId {
        &self.run
    }

    /// Exact revision used by this invocation.
    #[must_use]
    pub const fn revision(&self) -> &RevisionId {
        &self.revision
    }

    /// Stable semantic node.
    #[must_use]
    pub const fn node(&self) -> &NodeId {
        &self.node
    }

    /// Logical execution identity.
    #[must_use]
    pub const fn execution(&self) -> &NodeExecutionId {
        &self.execution
    }

    /// Immutable attempt identity.
    #[must_use]
    pub const fn attempt(&self) -> &AttemptId {
        &self.attempt
    }

    /// Durable lease proving dispatch ownership.
    #[must_use]
    pub const fn lease(&self) -> &LeaseId {
        &self.lease
    }

    /// Recorded lease deadline.
    #[must_use]
    pub const fn lease_expires_at(&self) -> TimestampMillis {
        self.lease_expires_at
    }

    /// Exact capability resolution.
    #[must_use]
    pub const fn resolution(&self) -> &ResolvedCapabilitySnapshot {
        &self.resolution
    }

    /// Frozen authority basis inherited from the externally accepted run start.
    #[must_use]
    pub const fn execution_authority(&self) -> &ExecutionAuthorityBasis {
        &self.execution_authority
    }

    /// Exact decision that allowed candidate selection.
    #[must_use]
    pub const fn resolution_authorization(&self) -> &AuthorityDecisionSnapshot {
        &self.resolution_authorization
    }

    /// Fresh exact decision committed immediately before adapter entry.
    #[must_use]
    pub const fn entry_authorization(&self) -> &AuthorityDecisionSnapshot {
        &self.entry_authorization
    }

    /// Validated provider-neutral invocation request.
    #[must_use]
    pub const fn request(&self) -> &InvocationRequest {
        &self.request
    }
}

/// Exact cancellation effect claimed from durable run state.
#[derive(Clone, Debug, PartialEq)]
pub struct CancellationDispatch {
    run: RunId,
    task: TaskId,
    attempt: AttemptId,
    request: CancellationRequest,
}

impl CancellationDispatch {
    pub(crate) fn new(
        run: RunId,
        task: TaskId,
        attempt: AttemptId,
        request: CancellationRequest,
    ) -> Self {
        Self {
            run,
            task,
            attempt,
            request,
        }
    }

    pub(crate) const fn task(&self) -> &TaskId {
        &self.task
    }

    /// Owning run.
    #[must_use]
    pub const fn run(&self) -> &RunId {
        &self.run
    }

    /// Exact attempt whose invocation receives cancellation.
    #[must_use]
    pub const fn attempt(&self) -> &AttemptId {
        &self.attempt
    }

    /// Provider-neutral cancellation request.
    #[must_use]
    pub const fn request(&self) -> &CancellationRequest {
        &self.request
    }
}

/// One durably claimed external action for a caller-owned effect host.
#[derive(Debug, PartialEq)]
pub enum EffectAction {
    /// Execute one immutable invocation.
    Execute(Box<ExecutionDispatch>),
    /// Submit one cancellation request.
    Cancel(CancellationDispatch),
}

/// Durable result of submitting one executor observation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObservationDisposition {
    /// The observation advanced authoritative run state.
    Applied,
    /// An exact previously committed observation was returned idempotently.
    Replayed,
    /// A terminal observation arrived after ownership became uncertain and was kept as evidence.
    LateEvidence,
}

/// Incremental durable observation boundary supplied to long-running executors.
///
/// Calls may apply storage backpressure. A successful return means the observation is
/// already durable; adapters must not treat merely writing to an in-memory channel as
/// completion.
pub trait ExecutionReporter: Send + Sync {
    /// Record the exact request before any staging or submission to a peer.
    ///
    /// # Errors
    /// Without durable acknowledgement the caller must not contact the peer for execution.
    fn bind_peer(&self, _binding: crate::PeerBinding) -> Result<(), ExecutorError> {
        Err(ExecutorError::BoundaryAfterEntry(
            "no peer binding owner".into(),
        ))
    }

    /// Commit one local provider or tool entry before the external call. A false result
    /// ends this conversation without entering the proposed step.
    ///
    /// # Errors
    /// Any failure must propagate without entering or retrying the proposed step.
    fn enter_step(&self, _step: &crate::StepRequest<'_>) -> Result<bool, ExecutorError> {
        Err(ExecutorError::BoundaryAfterEntry(
            "no local step owner".into(),
        ))
    }

    /// Persists one exactly correlated invocation observation.
    ///
    /// # Errors
    /// [`ExecutorError::StopRequested`] after progress means that event is durable and
    /// only cleanup may continue. Propagate other errors without assuming a durable write.
    fn invocation(&self, report: InvocationEvent) -> Result<ObservationDisposition, ExecutorError>;

    /// Persists a policy-bounded lease extension while the invocation is still alive.
    ///
    /// The runtime chooses the new expiry from its trusted boundary clock and lease policy;
    /// an adapter cannot pin ownership arbitrarily far into the future.
    ///
    /// # Errors
    /// [`ExecutorError::StopRequested`] permits only cleanup and terminal evidence.
    /// Propagate clock, ownership and storage failures without assuming a renewed lease.
    fn heartbeat(&self) -> Result<ObservationDisposition, ExecutorError>;
}

type PreparedEntry<'a> = Box<
    dyn FnOnce(&ExecutionDispatch, &dyn ExecutionReporter) -> Result<(), ExecutorError> + Send + 'a,
>;

/// One-shot exact-generation entry prepared before the durable final-entry commit.
///
/// The executor captures the exact generation/permit and request-specific resource
/// envelope through local-only preparation. Runtime rechecks authority and commits account
/// admission, then consumes this handle. Dropping it before entry releases captured
/// ownership. The in-memory one-shot closure complements the durable entry guard; it
/// cannot by itself prevent another invocation after a process restart.
pub struct PreparedExecution<'a> {
    dispatch: ExecutionDispatch,
    envelope: InvocationAdmissionEnvelope,
    action: PreparedEntry<'a>,
}

impl<'a> PreparedExecution<'a> {
    fn require_final_dispatch(&self, dispatch: &ExecutionDispatch) -> Result<(), ExecutorError> {
        let exact = self
            .dispatch
            .with_entry_authorization(dispatch.entry_authorization().clone())?;
        if dispatch != &exact {
            return Err(ExecutorError::InvalidDispatch(
                "final dispatch differs from the exact prepared entry".to_owned(),
            ));
        }
        Ok(())
    }

    /// Constructs a prepared handle around one exact dispatch and one entry closure.
    pub fn new(
        dispatch: &ExecutionDispatch,
        envelope: InvocationAdmissionEnvelope,
        entry: impl FnOnce(&ExecutionDispatch, &dyn ExecutionReporter) -> Result<(), ExecutorError>
        + Send
        + 'a,
    ) -> Self {
        Self {
            dispatch: dispatch.clone(),
            envelope,
            action: Box::new(entry),
        }
    }

    /// Request-specific enforceable admission facts.
    #[must_use]
    pub const fn admission_envelope(&self) -> &InvocationAdmissionEnvelope {
        &self.envelope
    }

    /// Consumes this handle and enters the exact prepared generation once.
    ///
    /// # Errors
    /// Rejects a dispatch that differs from the prepared facts;
    /// propagates external-entry and reporter failures without implying safe replay.
    pub fn enter(
        self,
        dispatch: &ExecutionDispatch,
        reporter: &dyn ExecutionReporter,
    ) -> Result<(), ExecutorError> {
        self.require_final_dispatch(dispatch)?;
        (self.action)(dispatch, reporter)
    }
}

/// Resolution chooses an immutable generation; preparation retains that exact generation
/// without entering external work. Runtime then commits the final entry decision and
/// consumes the prepared handle. Implementations report through [`ExecutionReporter`]
/// and distinguish failure before entry from loss of an outcome after entry. They must
/// not append run events, retry effects independently, or substitute a newer generation.
pub trait TaskExecutor: Send + Sync {
    /// Estimate one worker from its authorized selection without preparing
    /// an invocation or acquiring an execution permit. Zero calls means a
    /// single model request. A missing quote leaves capacity unknown.
    fn model_budget(
        &self,
        _model: &ResolvedCapabilitySnapshot,
        _processes: &[ResolvedCapabilitySnapshot],
        _maximum_calls: u32,
        _attached: bool,
    ) -> Option<InvocationAdmissionEnvelope> {
        None
    }

    /// Captures effective project scopes using the execution host's native identity owner.
    ///
    /// # Errors
    /// Refuses unsupported native paths, escaped roots or substituted registered directories.
    fn pin_project_paths(
        &self,
        _binding: &milkdrift_blueprint::TaskProjectBinding,
    ) -> Result<Vec<milkdrift_blueprint::TaskProjectFolder>, ExecutorError> {
        Err(ExecutorError::BoundaryBeforeEntry(
            "project filesystem identity is unsupported by this executor".into(),
        ))
    }
    /// Releases durable native path claims only after runtime has committed settlement evidence.
    ///
    /// # Errors
    /// Returns a failure to release the exact settled attempt's retained resources.
    fn settle(&self, _dispatch: &ExecutionDispatch) -> Result<(), ExecutorError> {
        Ok(())
    }

    /// Releases preparation claims for an exact attempt proven not to have entered.
    ///
    /// Runtime drops the prepared handle before calling this hook and retains exclusive worker
    /// ownership until cleanup finishes. This does not settle the task or replace its frozen start.
    /// Cleanup must be exact and idempotent: a failed durable handoff can require it again.
    /// Executors without durable preparation claims need no additional cleanup.
    ///
    /// # Errors
    /// Returns an unresolved release failure; runtime must retain uncertainty instead of retrying.
    fn defer_before_entry(&self, _dispatch: &ExecutionDispatch) -> Result<(), ExecutorError> {
        Ok(())
    }

    /// Deterministically resolves an exact immutable descriptor and operation snapshot.
    ///
    /// # Errors
    /// Returns semantic mismatch, unavailable-generation, health, capacity, or resolver failures.
    /// Successful resolution alone does not acquire an execution permit.
    fn resolve(
        &self,
        requirement: &CapabilityRequirement,
        observed_at_unix_ms: u64,
    ) -> Result<ResolvedCapability, ExecutorError>;

    /// Resolves under one exact run/attempt authority context.
    ///
    /// The default checks the resolved descriptor with empty adapter requirements. Hosts
    /// with path, network, secret, or resource requirements must override it so those
    /// facts participate in candidate authorization; the production capability host does.
    ///
    /// # Errors
    /// Returns resolution or authority-evaluation failures, a denied decision, or a decision
    /// inconsistent with the exact selected generation and required resources.
    fn resolve_authorized(
        &self,
        requirement: &CapabilityRequirement,
        authority: &CapabilityResolutionContext,
        evaluator: &dyn AuthorityEvaluator,
        observed_at_unix_ms: u64,
    ) -> Result<ResolvedCapability, ExecutorError> {
        let resolved = self.resolve(requirement, observed_at_unix_ms)?;
        let request = authority.candidate_request(
            resolved.descriptor(),
            requirement.operation(),
            &CapabilityExecutionRequirements::default(),
            observed_at_unix_ms,
            "resolve",
        )?;
        let decision = evaluator
            .evaluate(&request)
            .map_err(|error| ExecutorError::BoundaryBeforeEntry(error.to_string()))?;
        if !decision.is_allowed() {
            return Err(ExecutorError::AuthorityDenied {
                reasons: decision.reason_codes().to_vec(),
                decision: Box::new(decision),
            });
        }
        ResolvedCapability::new_authorized(resolved.descriptor, resolved.snapshot, decision)
    }

    /// Acquires one exact generation, prepared request, and envelope without external work.
    ///
    /// # Errors
    /// Rejects mismatched dispatch, closed admission, unavailable generations, or exhausted
    /// permits; returns local preparation failures before external work begins.
    fn prepare_exact_entry<'a>(
        &'a self,
        dispatch: &ExecutionDispatch,
    ) -> Result<PreparedExecution<'a>, ExecutorError>;

    /// Requests cancellation without implying a terminal outcome.
    ///
    /// # Errors
    /// Returns an error when exact ownership cannot be found, cancellation fails, or its
    /// acknowledgement is invalid. Acknowledgement alone is not terminal evidence.
    fn cancel(
        &self,
        request: &CancellationRequest,
    ) -> Result<CancellationAcknowledgement, ExecutorError>;
}

/// Deterministic bounded executor used by runtime and crash-recovery tests.
#[cfg(any(test, feature = "test-support"))]
pub struct DeterministicExecutor {
    descriptor: CapabilityDescriptor,
    scripts: Mutex<BTreeMap<OperationId, Vec<InvocationEventKind>>>,
    entries: AtomicU64,
}

#[cfg(any(test, feature = "test-support"))]
impl DeterministicExecutor {
    /// Creates a deterministic executor around one immutable descriptor.
    #[must_use]
    pub fn new(descriptor: CapabilityDescriptor) -> Self {
        Self {
            descriptor,
            scripts: Mutex::new(BTreeMap::new()),
            entries: AtomicU64::new(0),
        }
    }

    /// Number of times adapter-equivalent execution was actually entered.
    #[must_use]
    pub fn entry_count(&self) -> u64 {
        self.entries.load(Ordering::SeqCst)
    }

    /// Installs a bounded deterministic script for an operation.
    ///
    /// # Errors
    /// Rejects empty/oversized scripts and scripts that do not end with exactly one terminal
    /// observation; returns an error if the script registry lock is poisoned.
    pub fn set_script(
        &self,
        operation: OperationId,
        events: Vec<InvocationEventKind>,
    ) -> Result<(), ExecutorError> {
        if events.is_empty() || events.len() > MAX_REPORTS_PER_DISPATCH {
            return Err(ExecutorError::InvalidReports(format!(
                "a script must contain 1..={MAX_REPORTS_PER_DISPATCH} events"
            )));
        }
        let terminal_count = events
            .iter()
            .filter(|event| event.terminal().is_some())
            .count();
        if terminal_count != 1
            || events
                .last()
                .and_then(InvocationEventKind::terminal)
                .is_none()
        {
            return Err(ExecutorError::InvalidReports(
                "a script must end in exactly one terminal event".to_owned(),
            ));
        }
        let mut scripts = self.scripts.lock().map_err(|_| {
            ExecutorError::Boundary("deterministic executor lock poisoned".to_owned())
        })?;
        scripts.insert(operation, events);
        Ok(())
    }

    fn default_script(
        &self,
        operation: &OperationId,
    ) -> Result<Vec<InvocationEventKind>, ExecutorError> {
        let contract = self.descriptor.operation(operation).ok_or_else(|| {
            ExecutorError::ResolutionMismatch {
                reasons: vec![format!("operation '{operation}' is not advertised")],
            }
        })?;
        let terminal = InvocationTerminal::new(
            TerminalStatus::Success,
            Vec::new(),
            None,
            None,
            contract.side_effect(),
        )?;
        Ok(vec![InvocationEventKind::Terminal { terminal }])
    }
}

#[cfg(any(test, feature = "test-support"))]
impl TaskExecutor for DeterministicExecutor {
    fn resolve(
        &self,
        requirement: &CapabilityRequirement,
        _observed_at_unix_ms: u64,
    ) -> Result<ResolvedCapability, ExecutorError> {
        let result = self.descriptor.matches(requirement);
        if !result.is_match() {
            return Err(ExecutorError::ResolutionMismatch {
                reasons: result.mismatch_reasons().to_vec(),
            });
        }
        let snapshot =
            ResolvedCapabilitySnapshot::from_descriptor(&self.descriptor, requirement.operation())?;
        ResolvedCapability::new(self.descriptor.clone(), snapshot)
    }

    fn prepare_exact_entry<'a>(
        &'a self,
        dispatch: &ExecutionDispatch,
    ) -> Result<PreparedExecution<'a>, ExecutorError> {
        let envelope = match self.descriptor.category() {
            CapabilityCategory::Model | CapabilityCategory::Peer => {
                InvocationAdmissionEnvelope::unknown()
            }
            CapabilityCategory::Tool
            | CapabilityCategory::Process
            | CapabilityCategory::Human
            | CapabilityCategory::Custom(_) => InvocationAdmissionEnvelope::not_applicable(),
        };
        Ok(PreparedExecution::new(
            dispatch,
            envelope,
            move |dispatch, reporter| {
                self.entries.fetch_add(1, Ordering::SeqCst);
                let kinds = {
                    let scripts = self.scripts.lock().map_err(|_| {
                        ExecutorError::Boundary("deterministic executor lock poisoned".to_owned())
                    })?;
                    scripts.get(dispatch.request().operation()).cloned()
                };
                let kinds = match kinds {
                    Some(kinds) => kinds,
                    None => self.default_script(dispatch.request().operation())?,
                };
                for (index, kind) in kinds.into_iter().enumerate() {
                    let sequence = u64::try_from(index)
                        .ok()
                        .and_then(|value| value.checked_add(1))
                        .ok_or_else(|| {
                            ExecutorError::InvalidReports("report sequence overflow".to_owned())
                        })?;
                    let report = InvocationEvent::new(
                        dispatch.request().invocation().clone(),
                        sequence,
                        kind,
                    )?;
                    let _disposition = reporter.invocation(report)?;
                }
                Ok(())
            },
        ))
    }

    fn cancel(
        &self,
        request: &CancellationRequest,
    ) -> Result<CancellationAcknowledgement, ExecutorError> {
        CancellationAcknowledgement::new(
            request.invocation().clone(),
            request.request_sequence(),
            false,
            false,
            Some("deterministic executor has no concurrently running invocation".to_owned()),
        )
        .map_err(ExecutorError::from)
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use milkdrift_capability::{CapabilityDescriptorDocument, InvocationId};

    use super::*;

    type TestResult<T = ()> = Result<T, Box<dyn Error>>;

    #[test]
    fn deterministic_cancellation_acknowledges_the_exact_request_without_claiming_terminal()
    -> TestResult {
        let document = CapabilityDescriptorDocument::from_json(include_bytes!(
            "../../capability/tests/fixtures/descriptor-v1.json"
        ))?;
        let executor = DeterministicExecutor::new(document.body().clone());
        let request = CancellationRequest::new(
            InvocationId::new("invocation-cancel")?,
            7,
            "operator requested cancellation",
        )?;
        let acknowledgement = executor.cancel(&request)?;
        assert_eq!(acknowledgement.invocation(), request.invocation());
        assert_eq!(acknowledgement.request_sequence(), 7);
        assert!(!acknowledgement.accepted());
        assert!(!acknowledgement.terminal_boundary());
        assert!(acknowledgement.detail().is_some());
        Ok(())
    }
}
