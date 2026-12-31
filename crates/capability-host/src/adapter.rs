mod context;
mod direct;
pub use context::{AdapterExecutionContext, AdapterInputSelection, WorkflowExecutionContext};
pub use direct::DirectInputSelection;

use std::sync::Arc;

use milkdrift_authority::CapabilityExecutionRequirements;
use milkdrift_capability::{
    CancellationAcknowledgement, CancellationRequest, CapabilityObservation,
    InvocationAdmissionEnvelope, InvocationEvent, InvocationRequest, ResolvedCapabilitySnapshot,
};
use thiserror::Error;

/// Stable class of a bounded adapter failure summary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AdapterFailureKind {
    /// Adapter rejected local validation or state; the execution stage determines entry proof.
    Rejected,
    /// Adapter's external dependency was unavailable.
    Unavailable,
    /// Adapter entered its external boundary and could not prove an outcome.
    ExternalFailure,
    /// The owner requested a stop at a heartbeat or after retaining progress.
    /// The adapter may finish cleanup and submit terminal proof.
    StopRequested,
    /// A complete provider response was parsed, but local publication/reporting failed.
    ResponseObservedFailure,
}

/// Bounded adapter-owned error that contains no database or provider-client type.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
#[error("adapter {kind:?}: {summary}")]
pub struct AdapterError {
    kind: AdapterFailureKind,
    summary: String,
}

impl AdapterError {
    /// Constructs a failure with a summary limited to 512 bytes.
    ///
    /// # Errors
    /// Returns an error when the summary is empty or exceeds 512 bytes.
    pub fn new(
        kind: AdapterFailureKind,
        summary: impl Into<String>,
    ) -> Result<Self, HostAdapterContractError> {
        let summary = summary.into();
        if summary.is_empty() || summary.len() > 512 {
            return Err(HostAdapterContractError);
        }
        Ok(Self { kind, summary })
    }

    /// Stable failure class.
    #[must_use]
    pub const fn kind(&self) -> AdapterFailureKind {
        self.kind
    }

    /// Bounded non-secret summary.
    #[must_use]
    pub fn summary(&self) -> &str {
        &self.summary
    }

    /// Describes a bounded local rejection. Runtime treats this as no-entry proof only
    /// when it comes from preparation before durable entry intent, never from error text alone.
    #[must_use]
    pub fn rejected(summary: impl Into<String>) -> Self {
        Self::bounded(
            AdapterFailureKind::Rejected,
            summary,
            "adapter rejected request",
        )
    }

    /// Describes a bounded unavailable dependency. A post-intent return still requires
    /// conservative recovery when no terminal observation became durable.
    #[must_use]
    pub fn unavailable(summary: impl Into<String>) -> Self {
        Self::bounded(
            AdapterFailureKind::Unavailable,
            summary,
            "adapter dependency unavailable",
        )
    }

    /// Constructs a bounded post-entry external failure, truncating only the summary.
    #[must_use]
    pub fn external_failure(summary: impl Into<String>) -> Self {
        Self::bounded(
            AdapterFailureKind::ExternalFailure,
            summary,
            "adapter external failure",
        )
    }

    /// Preserves response completion when subsequent local work loses durable reporting.
    /// This is not terminal proof and must never authorize replay of the provider request.
    #[must_use]
    pub fn response_observed_failure(summary: impl Into<String>) -> Self {
        Self::bounded(
            AdapterFailureKind::ResponseObservedFailure,
            summary,
            "local failure after complete provider response",
        )
    }

    fn bounded(
        kind: AdapterFailureKind,
        summary: impl Into<String>,
        fallback: &'static str,
    ) -> Self {
        let mut summary = summary.into();
        if summary.is_empty() {
            summary = fallback.to_owned();
        }
        let boundary = milkdrift_contracts::truncate_utf8(&summary, 512).len();
        summary.truncate(boundary);
        Self { kind, summary }
    }

    pub(crate) fn reporter_failure(error: &milkdrift_runtime::ExecutorError) -> Self {
        if matches!(
            error,
            milkdrift_runtime::ExecutorError::StopRequested { .. }
        ) {
            Self::bounded(
                AdapterFailureKind::StopRequested,
                error.to_string(),
                "stop requested",
            )
        } else {
            Self::external_failure(error.to_string())
        }
    }
}

/// Failure to construct a bounded adapter error.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
#[error("adapter failure summary must contain 1..=512 bytes")]
pub struct HostAdapterContractError;

/// Narrow immutable invocation view supplied to a concrete adapter.
pub struct AdapterInvocation<'a> {
    resolution: &'a ResolvedCapabilitySnapshot,
    request: &'a InvocationRequest,
    context: Option<&'a AdapterExecutionContext>,
}

impl<'a> AdapterInvocation<'a> {
    /// Constructs an immutable invocation view without durable execution provenance.
    #[must_use]
    pub const fn new(
        resolution: &'a ResolvedCapabilitySnapshot,
        request: &'a InvocationRequest,
    ) -> Self {
        Self {
            resolution,
            request,
            context: None,
        }
    }

    /// Constructs an immutable invocation view with exact durable execution provenance.
    #[must_use]
    pub const fn with_context(
        resolution: &'a ResolvedCapabilitySnapshot,
        request: &'a InvocationRequest,
        context: &'a AdapterExecutionContext,
    ) -> Self {
        Self {
            resolution,
            request,
            context: Some(context),
        }
    }

    /// Exact persisted descriptor/operation selection.
    #[must_use]
    pub const fn resolution(&self) -> &ResolvedCapabilitySnapshot {
        self.resolution
    }

    /// Provider-neutral immutable invocation request.
    #[must_use]
    pub const fn request(&self) -> &InvocationRequest {
        self.request
    }

    /// Exact durable execution provenance when invoked through `RuntimeService`.
    #[must_use]
    pub const fn context(&self) -> Option<&AdapterExecutionContext> {
        self.context
    }
}

/// Durable observation sink exposed without runtime state-mutation APIs.
///
/// The host supplies a sink scoped to exactly one invocation. Adapters must propagate every sink
/// failure, preserve contiguous invocation sequence numbers (one for the first observation),
/// and emit at most one terminal observation with nothing after it. A successful
/// return from [`AdapterReporter::invocation`] means the observation crossed the owning durable
/// boundary; it is not merely queued in adapter memory.
pub trait AdapterReporter: Send + Sync {
    /// Acknowledge the original request including its deadline before staging any inputs.
    ///
    /// # Errors
    /// A missing workflow owner or failed commit forbids remote submission.
    fn bind_peer(&self, _binding: milkdrift_runtime::PeerBinding) -> Result<(), AdapterError> {
        Err(AdapterError::external_failure(
            "no workflow peer binding owner",
        ))
    }

    /// Obtain one durable entry decision for a locally mediated model or tool call.
    /// A refusal ends the conversation. The caller must not enter this step.
    ///
    /// # Errors
    /// Propagate missing local ownership or unconfirmed evidence without retry.
    fn enter_step(&self, _step: &milkdrift_runtime::StepRequest<'_>) -> Result<bool, AdapterError> {
        Err(AdapterError::rejected(
            "a local workflow owner is required for tool entry",
        ))
    }

    /// Submits one bounded sequenced invocation observation durably.
    ///
    /// # Errors
    /// [`AdapterFailureKind::StopRequested`] after progress acknowledges this sequence
    /// and permits only cleanup and a terminal report. Propagate every other failure.
    fn invocation(&self, event: InvocationEvent) -> Result<(), AdapterError>;

    /// Requests a runtime-chosen lease extension and waits for durability.
    ///
    /// # Errors
    /// [`AdapterFailureKind::StopRequested`] permits only cleanup and a terminal report.
    /// Propagate other failures without assuming a renewed lease.
    fn heartbeat(&self) -> Result<(), AdapterError>;
}

/// Object-safe boundary implemented by process, model, peer, or human adapters.
///
/// One implementation instance represents one immutable descriptor generation. The capability
/// host calls adapter code without holding its registry lock, contains panics at every hook, and
/// owns registration visibility and exact-generation permits. Implementations own only their
/// external mechanism and live resources: they never re-resolve, fall back, mutate workflow state,
/// or treat cancellation receipt as terminal evidence.
///
/// Lifecycle hooks deliberately have no defaults. Stateless implementations must spell out their
/// idempotent no-resource behavior; resource-owning implementations must make replay, drain, and
/// shutdown behavior explicit in their own state machine.
pub trait CapabilityAdapter: Send + Sync + 'static {
    /// Safe task-editor choices from this immutable adapter configuration. Absence means that
    /// direct authoring is unavailable, not that the client may guess input or output keys.
    fn task_authoring(
        &self,
    ) -> std::collections::BTreeMap<milkdrift_capability::OperationId, crate::TaskAuthoringContract>
    {
        std::collections::BTreeMap::new()
    }

    /// Independent bound for durable workflow continuations. Ordinary synchronous adapters have
    /// no continuation slots. These lifetime pins do not consume an execution permit.
    fn maximum_pending_workflows(&self) -> Option<u32> {
        None
    }

    /// Upper bound for one model request or process call, using configuration alone.
    /// `attached` means the process would mount the project. Return `None` if the
    /// bound depends on task inputs. Planning never claims resources or authorizes entry.
    fn planning_envelope(&self, _attached: bool) -> Option<InvocationAdmissionEnvelope> {
        None
    }

    /// Whether this adapter implements independent, explicitly selected inputs.
    /// Workflow-only adapters remain absent from the independent invocation catalog.
    fn accepts_direct_inputs(&self) -> bool {
        false
    }

    /// Absolute configured directories this adapter may change outside a selected project.
    /// The host claims them before task or serving preparation without granting file tools
    /// additional access. Process tools declare their directories before model entry, when
    /// their eventual inputs are still unknown. Uncertain writers retain claims until settlement.
    ///
    /// # Errors
    /// Refuses unavailable configured roots or an invocation whose native scope cannot be resolved.
    fn native_write_directories(
        &self,
        _invocation: &AdapterInvocation<'_>,
    ) -> Result<Vec<std::path::PathBuf>, AdapterError> {
        Ok(Vec::new())
    }

    /// Prepares local request data without contacting an external capability.
    ///
    /// The host holds the exact generation permit while this runs. Local reads must be
    /// bounded and authorized. The returned closure owns the prepared bytes until the
    /// final authority/account transaction permits its single entry. The default only
    /// freezes admission facts; adapters with local request validation should override it.
    ///
    /// # Errors
    /// Returns an error when local validation, bounded input reads, or admission-envelope
    /// construction fails. Preparation must not have entered the external capability.
    fn prepare(
        self: Arc<Self>,
        invocation: &AdapterInvocation<'_>,
    ) -> Result<PreparedAdapterExecution, AdapterError> {
        let envelope = self.admission_envelope(invocation)?;
        Ok(PreparedAdapterExecution::new(
            envelope,
            move |invocation, reporter| self.execute(invocation, reporter),
        ))
    }

    /// Derives enforceable bounds for this exact immutable request and generation.
    /// This hook runs before durable entry intent; it must not start external work. Return
    /// unknown resource dimensions honestly so runtime can refuse unsupported reservations.
    ///
    /// # Errors
    /// Returns an error when the exact request cannot be validated or its enforceable bounds
    /// cannot be represented. Unknown dimensions must remain unknown rather than invented.
    fn admission_envelope(
        &self,
        invocation: &AdapterInvocation<'_>,
    ) -> Result<InvocationAdmissionEnvelope, AdapterError>;

    /// Returns immutable filesystem/network/secret and budget facts for canonical evaluation.
    ///
    /// The result must be deterministic for this generation and must not consult mutable ambient
    /// authority. The host snapshots it before registration becomes visible.
    fn authority_requirements(&self) -> CapabilityExecutionRequirements;

    /// Starts adapter-owned live resources before registration becomes visible.
    ///
    /// Repeated calls must either replay idempotently or return a stable typed lifecycle conflict.
    /// A failed call must remain safe for one cleanup call to [`CapabilityAdapter::shutdown`].
    ///
    /// # Errors
    /// Returns an error if resources cannot start or lifecycle replay conflicts. The host will
    /// call shutdown once after a failed start; failure itself does not prove cleanup.
    fn start(&self) -> Result<(), AdapterError>;

    /// Executes exactly the supplied immutable selection with no fallback.
    /// Emit observations through the reporter and propagate its failures. A successful method
    /// return without durable terminal evidence does not establish completion. Resource-owning
    /// implementations must also arrange cleanup when reporting fails after external entry.
    ///
    /// # Errors
    /// Returns an error on external execution or durable reporter failure. An error after entry
    /// does not prove the external effect stopped or authorize replay.
    fn execute(
        &self,
        invocation: &AdapterInvocation<'_>,
        reporter: &dyn AdapterReporter,
    ) -> Result<(), AdapterError>;

    /// Routes cancellation to the adapter generation owning the invocation.
    ///
    /// # Errors
    /// Returns an error if cancellation cannot be routed or the mechanism cannot report its
    /// acknowledgement. Neither an error nor receipt alone establishes termination.
    fn cancel(
        &self,
        request: &CancellationRequest,
    ) -> Result<CancellationAcknowledgement, AdapterError>;

    /// Returns one bounded observation at an explicitly supplied boundary time.
    ///
    /// # Errors
    /// Returns an error if the mechanism cannot produce a bounded observation at the supplied
    /// time. The host must not turn that failure into an available observation.
    fn health(&self, observed_at_unix_ms: u64) -> Result<CapabilityObservation, AdapterError>;

    /// Stops adapter-owned admission while already selected exact work and active work can finish.
    ///
    /// The host separately removes this generation from new resolution before invoking the hook.
    /// Repeated drain calls must be idempotent.
    ///
    /// # Errors
    /// Returns an error if admission cannot be stopped. Existing work retains its resource
    /// ownership until independently established completion or shutdown.
    fn begin_drain(&self) -> Result<(), AdapterError>;

    /// Releases adapter-owned live resources after admission and in-flight work close.
    ///
    /// Repeated calls must be idempotent. Resource-owning implementations must join or release
    /// everything they own, while stateless implementations explicitly return the no-resource
    /// outcome.
    ///
    /// # Errors
    /// Returns an error if owned resources cannot be joined or released. Callers must retain
    /// uncertainty about external quiescence when shutdown fails.
    fn shutdown(&self) -> Result<(), AdapterError>;
}

type AdapterEntry = Box<
    dyn FnOnce(&AdapterInvocation<'_>, &dyn AdapterReporter) -> Result<(), AdapterError> + Send,
>;

/// Adapter-owned request preparation retained by the host's exact one-shot dispatch.
///
/// Only the host can consume this handle. Its runtime dispatch binds request, context,
/// generation, and authority; the closure receives the final durably accepted entry context. Dropping an unentered handle releases its ephemeral data.
pub struct PreparedAdapterExecution {
    envelope: InvocationAdmissionEnvelope,
    entry: AdapterEntry,
}

impl PreparedAdapterExecution {
    /// Captures bounded local preparation and the only operation that may submit it.
    pub fn new(
        envelope: InvocationAdmissionEnvelope,
        entry: impl FnOnce(&AdapterInvocation<'_>, &dyn AdapterReporter) -> Result<(), AdapterError>
        + Send
        + 'static,
    ) -> Self {
        Self {
            envelope,
            entry: Box::new(entry),
        }
    }

    /// Add an adapter's resource-entry guard around already prepared work without preparing again.
    /// The host invokes the wrapper only after final authority and durable entry. The wrapped
    /// one-shot entry cannot escape before that boundary, and the original admission envelope stays fixed.
    ///
    /// # Errors
    /// The wrapper may refuse entry when its resource guard cannot be established.
    pub fn with_entry_wrapper(
        self,
        wrapper: impl FnOnce(
            &AdapterInvocation<'_>,
            &dyn AdapterReporter,
            AdapterEntry,
        ) -> Result<(), AdapterError>
        + Send
        + 'static,
    ) -> Result<Self, AdapterError> {
        Ok(Self::new(self.envelope, move |invocation, reporter| {
            wrapper(invocation, reporter, self.entry)
        }))
    }

    pub(crate) fn envelope(&self) -> &InvocationAdmissionEnvelope {
        &self.envelope
    }

    pub(crate) fn enter(
        self,
        invocation: &AdapterInvocation<'_>,
        reporter: &dyn AdapterReporter,
    ) -> Result<(), AdapterError> {
        (self.entry)(invocation, reporter)
    }
}
