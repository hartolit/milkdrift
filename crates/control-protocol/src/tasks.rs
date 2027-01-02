//! Wire requests contain client aliases; acceptance returns daemon identities and exact receipts.
//!
//! These DTOs describe transport. Blueprint and control own validation and admission; generated
//! browser types are projections of these Rust declarations, never another semantic validator.

mod capacity;
mod direction;
pub use direction::{
    AdditionalImpactsDto, AssessmentDecisionDto, AssessmentDto, CheckApprovalDto,
    DependencyPredicateDto, DirectionDto, DirectionEvidenceDto, DirectionImpactDto,
    DirectionPreviewDto, DirectionPreviewRequest, ProtectedCheckDto, RecentAcceptanceDto,
    ReviewedChangeDto, WorkflowDecisionDto, WorkflowOperationDto, WorkflowReviewDto,
};
mod retention;
mod storage;
pub use capacity::{
    HostCapacityDto, StorageCapacityDto, WorkflowCapacityDto, WorkflowLoadDto, WorkflowWaitsDto,
};
pub use retention::{
    RetentionPreviewDto, RetentionPreviewRequest, RetentionReceipt, SetRetentionRequest,
};
pub use storage::{IncreaseStorageRequest, StorageAmountsDto, StorageIncreaseReceipt};

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Text and immutable uploaded content accepted as named inputs.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum InputValue {
    /// Supplied UTF-8 text.
    Text {
        /// Exact UTF-8 content to freeze when the task starts.
        text: String,
    },
    /// An actor-owned upload captured by the daemon.
    Uploaded {
        /// Identity returned by this actor's successful upload.
        input_id: String,
    },
    /// An explicitly absent optional value.
    Absent,
}

/// A declared source; task references name batch aliases when creating new tasks.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum InputBinding {
    /// Inline input.
    Inline {
        /// Value captured with this definition.
        value: InputValue,
    },
    /// Named workflow input; missing required values keep the task queued.
    Supplied {
        /// Key in the workflow's supplied inputs.
        name: String,
        /// Whether absence is an accepted value.
        optional: bool,
    },
    /// Named immutable producer output.
    TaskOutput {
        /// Producer task identity or an alias in this batch.
        task: String,
        /// Named output declared by the producer.
        output: String,
        /// Whether settled absence is an accepted value.
        optional: bool,
    },
    /// Settled producer state and available output, including failure.
    SettledOutcome {
        /// Producer whose retained outcome becomes the input.
        task: String,
    },
}

/// An exact configured capability choice, obtained from this daemon's catalog.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct TaskCapability {
    /// Stable capability identity.
    pub id: String,
    /// Supported operation.
    pub operation: String,
}

/// One real input or publication slot from an adapter's configured contract.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct TaskInputSlotDto {
    /// Mechanical name assigned by the adapter, never user-invented.
    pub name: String,
    /// Readable label for connection choices.
    pub label: String,
    /// Whether this input must be connected.
    pub required: bool,
    /// False for a configured inline scalar substitution that cannot consume result artifacts.
    pub accepts_artifacts: bool,
    /// Exact media constraint, when one exists.
    pub media_type: Option<String>,
    /// Adapter-enforced maximum bytes.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub max_bytes: u64,
}

/// A real adapter publication, which may be absent on successful settlement.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct TaskOutputPortDto {
    /// Exact name emitted by the adapter.
    pub name: String,
    /// Readable connection label.
    pub label: String,
    /// False means publication is conditional, not guaranteed on every success.
    pub required: bool,
    /// Media type emitted by the adapter.
    pub media_type: Option<String>,
    /// Maximum bytes permitted for the selected task output.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub max_bytes: u64,
}

/// Safe authoring choices for one current, authorized registered generation.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct TaskCapabilityAuthoringDto {
    /// Exact executor selected by the task.
    pub capability: TaskCapability,
    /// Registered immutable configuration generation.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub generation: u64,
    /// Actual configured model or process name.
    pub label: String,
    /// Explicit adapter category rather than a guess from its identity.
    pub category: String,
    /// External effects declared by this operation, using the capability catalog's labels.
    pub side_effect: String,
    /// Whether including this operation in a direction requires `allow_writes`.
    /// Accepting its external effects alone grants no file or tool access.
    pub requires_allow_writes: bool,
    /// Whether this generation can return the structured decisions needed for ongoing review.
    /// The owner must still authorize a reviewer in the current direction.
    pub supports_assessment: bool,
    /// Exact configured input choices.
    pub inputs: Vec<TaskInputSlotDto>,
    /// Whether generated additional context keys are supported.
    pub allows_additional_inputs: bool,
    /// Whether this model accepts structured follow-up proposals.
    #[serde(default)]
    pub supports_actions: bool,
    /// Whether this model accepts tools supplied by its execution host.
    #[serde(default)]
    pub supports_tools: bool,
    /// Whether this host can mediate file tools for this model.
    #[serde(default)]
    pub supports_file_tools: bool,
    /// Real publication choices.
    pub outputs: Vec<TaskOutputPortDto>,
    /// Preferred real publication, if the adapter defines one.
    pub default_output: Option<String>,
}

/// Filesystem scope already granted to this actor; selecting it does not grant permission.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct TaskFilesystemRootDto {
    /// Canonical root to combine with an optional relative subfolder.
    pub path: String,
    /// Last path component for display; path disambiguates equal labels.
    pub label: String,
    /// Current authority permits reads beneath this root.
    pub read: bool,
    /// Current authority permits writes beneath this root.
    pub write: bool,
}

/// A declared filesystem access coordinated by the host before entry.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct PathAccess {
    /// Absolute path within granted roots.
    pub path: String,
    /// Whether the task may write under this root.
    pub write: bool,
}

/// A named immutable output promised by a task.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct TaskOutputDeclarationDto {
    /// Whether successful settlement requires this output.
    #[serde(default = "required_by_default")]
    pub required: bool,
    /// Optional exact media type checked at settlement.
    pub media_type: Option<String>,
    /// Maximum retained bytes for this output.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub max_bytes: u64,
}

/// One prospective consumer binding redirected by an adopted correction.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct TaskBindingRedirectDto {
    /// Unstarted consumer whose existing binding will change.
    pub consumer: String,
    /// Exact version observed by the caller.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub expected_version: u64,
    /// Input currently bound to the original producer output.
    pub input: String,
}

/// Editable content until the owning runtime freezes the task's start.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct TaskDefinitionDto {
    /// Reviewed execution intent or unchanged accepted project provenance.
    #[serde(
        default,
        skip_serializing_if = "crate::task_execution::TaskExecutionDto::is_standalone"
    )]
    pub execution: crate::task_execution::TaskExecutionDto,
    /// Optional admission guard for the authoring contract observed while composing this task.
    /// It is not retained as a second capability selector in the accepted definition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "web-codegen", ts(optional, type = "number"))]
    pub authoring_generation: Option<u64>,
    /// Opt in to structured action proposals; plain model text remains result data.
    #[serde(default)]
    pub actions: Option<TaskActionPolicyDto>,
    /// Exact tools permitted during this task's bounded model loop.
    #[serde(default)]
    pub tools: Vec<TaskToolDto>,
    /// Human-readable task title.
    pub title: String,
    /// Short explanation shown in list and timeline.
    pub description: String,
    /// Instructions delivered to the capability.
    pub instructions: String,
    /// Configured external work implementation.
    pub capability: TaskCapability,
    /// Named inputs with declared provenance.
    pub inputs: BTreeMap<String, InputBinding>,
    /// Named immutable outputs available to future consumers.
    #[serde(default)]
    pub outputs: BTreeMap<String, TaskOutputDeclarationDto>,
    /// Explicit producer IDs or batch aliases.
    pub dependencies: Vec<String>,
    /// One required outcome for each producer, independent of bindings.
    #[serde(default)]
    pub dependency_predicates: BTreeMap<String, DependencyPredicateDto>,
    /// Whether completion requires success or adopted correction.
    #[serde(default = "required_by_default")]
    pub required: bool,
    /// Prior task this future work addresses.
    pub corrective_of: Option<String>,
    /// Declared native filesystem roots.
    pub paths: Vec<PathAccess>,
}

/// The owner's choices for a planner and its response.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct TaskActionPolicyDto {
    /// Malformed proposals may request feedback within the same authority and allowance.
    pub automatic_repair: bool,
    /// In a single-goal plan the last project worker must pass the installed check.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "web-codegen", ts(as = "Option<bool>", optional))]
    pub require_project_check: bool,
}

/// Native file tools use declared task paths; process tools select a configured capability.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TaskToolDto {
    /// Read bounded UTF-8 content from a declared path.
    ReadFile,
    /// Write bounded UTF-8 content under a declared write root.
    WriteFile,
    /// Run the selected configured process tool.
    Process {
        /// Exact configured selection, subject to current authority.
        capability: TaskCapability,
    },
}

/// A client-local name paired with proposed task content.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct NewTaskDto {
    /// Alias valid only within this atomic request.
    pub alias: String,
    /// Proposed task.
    pub definition: TaskDefinitionDto,
}

fn required_by_default() -> bool {
    true
}

/// Effective cumulative workflow limits, displayed before submission.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct WorkflowLimitsDto {
    /// Total admitted tasks.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub tasks: u64,
    /// Simultaneously active tasks.
    pub concurrent_tasks: u32,
    /// Admitted model batches.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub model_batches: u64,
    /// Consecutive rejected responses.
    pub rejected_responses: u32,
    /// Failures on one corrective lineage.
    pub corrective_failures: u32,
    /// Cumulative active execution milliseconds.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub active_execution_ms: u64,
    /// Tool invocations per task.
    pub tool_calls_per_task: u32,
}

/// Creates one finite or open-ended workflow through the daemon's ordinary command queue.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct CreateWorkflowRequest {
    /// Optional association selected with the initial tasks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "web-codegen", ts(optional))]
    pub project_id: Option<String>,
    /// Exact request identity; changed reuse conflicts.
    pub request_id: String,
    /// Discoverable workflow title.
    pub title: String,
    /// Workflow brief.
    pub description: String,
    /// Initial tasks with client-local aliases.
    pub tasks: Vec<NewTaskDto>,
    /// Named values supplied at creation.
    pub inputs: BTreeMap<String, InputValue>,
    /// Explicit completion request for finite work.
    pub finish_when_settled: bool,
    /// Optional tighter policy; omitted uses daemon defaults.
    pub limits: Option<WorkflowLimitsDto>,
}

/// Cumulative ceilings approved for this workflow, separate from current policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct WorkflowAccountDto {
    /// Revision required by a prospective renewal.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub revision: u64,
    /// Total task admissions.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub tasks: u64,
    /// Total accepted model batches.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub model_batches: u64,
    /// Cumulative execution time across attempts.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub active_execution_ms: u64,
}

/// Exact operator-issued grant reference. The two counters use canonical
/// decimal text so a browser can return every digit without rounding.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct WorkflowGrantDto {
    /// Grant identity scoped to the workflow owner.
    pub grant_id: String,
    /// Immutable grant revision.
    pub grant_revision: String,
    /// Digest of that exact revision.
    pub grant_digest: String,
    /// Revocation generation evaluated for future starts.
    pub revocation_generation: String,
}

/// A finite renewal submitted separately from any edits or release of a hold.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct WorkflowRenewalDto {
    /// A separately issued grant selected explicitly for future starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "web-codegen", ts(optional))]
    pub grant: Option<WorkflowGrantDto>,
    /// Account revision observed by the approving actor.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub expected_account: u64,
    /// Additional admissions.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub tasks: u64,
    /// Additional model batches.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub model_batches: u64,
    /// Additional elapsed milliseconds.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub active_execution_ms: u64,
    /// Current spending currency, absent until established by an entry.
    pub currency: Option<String>,
    /// Explanation visible on the original receipt.
    pub reason: String,
}

/// The exact approval and its effect on cumulative ceilings.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct WorkflowRenewalReceiptDto {
    /// Basis replaced for future starts, absent on spending-only approvals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "web-codegen", ts(optional))]
    pub previous_grant: Option<WorkflowGrantDto>,
    /// Authenticated approving actor.
    pub actor: String,
    /// Increase, currency and reason at the observed account revision.
    pub request: WorkflowRenewalDto,
    /// Approved totals before this request.
    pub before: WorkflowAccountDto,
    /// Approved totals immediately after this request.
    pub after: WorkflowAccountDto,
}

/// Prospective task editing and settlement controls.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TaskChangeDto {
    /// Observe the original execution without submitting another request.
    Reconcile {
        /// Task with a retained peer request binding.
        task: String,
    },
    /// Commit an individually previewed decision.
    Guide {
        /// Same typed action supplied to the preview.
        decision: WorkflowDecisionDto,
        /// Proof returned to this actor.
        preview: String,
    },
    /// Close a rejected response decision, optionally alongside reviewed future edits.
    DismissAdmission {
        /// Source task whose response was reviewed.
        task: String,
    },
    /// Prospectively change ceilings without clearing any spending or uncertainty.
    SetLimits {
        /// Complete next finite limits.
        limits: WorkflowLimitsDto,
    },
    /// Independently approve additional work. Must be the only change in this batch.
    Renew {
        /// Delta and explanation at the observed account revision.
        renewal: WorkflowRenewalDto,
    },
    /// Add future work.
    Add {
        /// Name used by other new tasks in this batch.
        alias: String,
        /// Proposed future task content.
        definition: TaskDefinitionDto,
    },
    /// Replace an unstarted definition.
    Revise {
        /// Unstarted task to change.
        task: String,
        /// Last observed definition version.
        #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
        expected_version: u64,
        /// Replacement future definition.
        definition: TaskDefinitionDto,
    },
    /// Remove an unstarted task.
    Remove {
        /// Unstarted task to withdraw.
        task: String,
        /// Last observed definition version.
        #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
        expected_version: u64,
    },
    /// Supply or replace future input.
    BindInput {
        /// Workflow input name.
        name: String,
        /// Value used only by future starts.
        value: InputValue,
    },
    /// Request cancellation of the exact task attempt.
    Stop {
        /// Task whose exact attempt should receive cancellation.
        task: String,
    },
    /// Adopt a successful correction while retaining original history.
    AdoptCorrection {
        /// Original failed or stopped obligation.
        task: String,
        /// Successful corrective task accepted for that obligation.
        correction: String,
        /// Explicit, version-guarded future bindings to redirect.
        #[serde(default)]
        redirects: Vec<TaskBindingRedirectDto>,
    },
    /// Reconsider a policy hold. This cannot release an explicit pause.
    Continue,
    /// Answer only the explicit pause observed by this client.
    Resume {
        /// Identity of the pause within this workflow, stable across unrelated edits.
        #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
        pause_generation: u64,
    },
    /// Wait for a person.
    Wait {
        /// Explanation requiring a person's decision.
        question: String,
    },
    /// Request completion when obligations settle.
    Finish,
}

/// Atomic generation-guarded mutation.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct ChangeWorkflowRequest {
    /// Exact request identity or reserved action identity returned by the task.
    pub request_id: String,
    /// Last observed workflow edit generation.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub expected_generation: u64,
    /// The whole batch succeeds or none of it does.
    pub changes: Vec<TaskChangeDto>,
}

/// Lookup-only route parameters. The body is the original public request before defaults.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct WorkflowReceiptQuery {
    /// Original control protocol major.
    pub major: u16,
    /// Original control protocol minor.
    pub minor: u16,
    /// Original destination for an edit. Omit for a create.
    pub workflow: Option<String>,
}

impl WorkflowReceiptQuery {
    /// Only known public task envelopes can be compared. A match does not attest
    /// the sending client's version, which was absent from historical request bytes.
    #[must_use]
    pub fn supported(&self) -> bool {
        self.major == 3 && matches!(self.minor, 1..=3 | 7..=24)
    }
}

/// Durable acceptance returned unchanged after exact replay.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct WorkflowReceipt {
    /// Present only on the separately approved renewal, also after later renewals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "web-codegen", ts(optional))]
    pub renewal: Option<WorkflowRenewalReceiptDto>,
    /// Client identity binding exact canonical request content.
    pub request_id: String,
    /// Daemon-assigned workflow identity.
    pub workflow_id: String,
    /// Accepted edit generation.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub generation: u64,
    /// New task aliases mapped to durable identities.
    pub aliases: BTreeMap<String, String>,
}

/// Public lifecycle labels distinguish requests from evidence.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum TaskStateDto {
    /// Waiting for inputs, dependencies or safe retry before external entry.
    Queued,
    /// Durable start accepted; external work may be running.
    Running,
    /// Completed with retained results.
    Completed,
    /// A failure was durably reported.
    Failed,
    /// Proven stopped before or after entry.
    Stopped,
    /// Entry may have happened and no terminal evidence exists.
    Uncertain,
}

/// Selected worker environment. A model may finish without invoking its tool.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct ProjectWorkerDto {
    /// Local managed worker.
    pub capability: String,
    /// Approved deployment generation.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub generation: u64,
    /// Authorized mount mode.
    pub access: crate::task_execution::TaskProjectAccessDto,
    /// Worker-side project directory.
    pub directory: String,
}

/// Immutable task result and selected input identities.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct TaskResultDto {
    /// Project worker selected by the accepted task, where visible to the reader.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "web-codegen", ts(optional))]
    pub project_worker: Option<ProjectWorkerDto>,
    /// Named publication to connect for a manual follow-up, if the caller can
    /// edit and the daemon can select one readable answer without guessing.
    pub follow_up_output: Option<String>,
    /// Actual named publications, independent of the producer's declaration map.
    #[serde(default)]
    pub outputs: BTreeMap<String, TaskPublishedOutputDto>,
    /// Declared text artifacts contain non-UTF-8 bytes; download individual artifacts.
    #[serde(default)]
    pub text_unavailable: bool,
    /// Displayable result content retained by the daemon.
    pub text: String,
    /// Whether text is a bounded preview of the complete retained result.
    pub text_truncated: bool,
    /// Content identity of the complete retained text, including bytes outside a preview.
    pub digest: String,
    /// Named immutable output artifacts.
    pub artifacts: Vec<String>,
    /// Selected named input byte identities.
    pub input_digests: BTreeMap<String, String>,
}

/// An actual retained named publication, not a display preview or invented default port.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct TaskPublishedOutputDto {
    /// Immutable artifact identity when current authority permits disclosure.
    pub artifact_id: Option<String>,
    /// Retained media type, when supplied by its owner.
    pub media_type: Option<String>,
    /// Exact retained byte count.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub bytes: u64,
    /// Whether the selected actor can currently retrieve this artifact.
    pub available: bool,
}

/// Current supplied value and provenance, bounded separately from frozen start inputs.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct TaskSuppliedInputDto {
    /// Available, restricted by authority, or expired; an absent map key means missing.
    pub availability: String,
    /// Bounded captured value when readable.
    pub value: Option<FrozenInputDto>,
}

/// One task as observed through the selected daemon and actor.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct TaskReadDto {
    /// Visible only under current workflow and peer read scope.
    #[serde(default)]
    #[cfg_attr(feature="web-codegen",ts(optional = nullable))]
    pub peer_recovery: Option<PeerRecoveryDto>,
    /// Captured inline values and upload provenance from this task's owning definition.
    #[serde(default)]
    pub inline_inputs: BTreeMap<String, TaskSuppliedInputDto>,
    /// Current shared values referenced by this task, separate from its frozen start.
    #[serde(default)]
    pub supplied_inputs: BTreeMap<String, TaskSuppliedInputDto>,
    /// Source response that admitted this task, available independently of workflow task paging.
    pub origin: Option<ModelAdmissionDto>,
    /// Frozen origin of a method copy, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "web-codegen", ts(optional))]
    pub method_origin: Option<crate::methods::MethodOriginDto>,
    /// Stable workflow-local task identity.
    pub id: String,
    /// Last accepted definition generation.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub version: u64,
    /// Actual accepted content.
    pub definition: TaskDefinitionDto,
    /// Durable runtime state.
    pub state: TaskStateDto,
    /// Missing input, failure, or uncertainty explanation.
    pub reason: Option<String>,
    /// Frozen start acceptance; retained while a pre-entry start waits again.
    #[cfg_attr(feature = "web-codegen", ts(type = "number | null"))]
    pub started_at: Option<u64>,
    /// Recorded settlement time; uncertainty has none.
    #[cfg_attr(feature = "web-codegen", ts(type = "number | null"))]
    pub ended_at: Option<u64>,
    /// A stop request does not prove the task stopped.
    pub stop_requested: bool,
    /// Server-issued bounded action identity for stopping this task.
    pub stop_request_id: String,
    /// Exact selected input bytes, capability generation and authority accepted at start.
    pub frozen: Option<FrozenTaskDto>,
    /// Available immutable result.
    pub result: Option<TaskResultDto>,
    /// Result exists but current artifact authority does not permit its projection.
    pub result_restricted: bool,
}

/// Actual selected bytes or immutable artifact identity, independent of a later file edit.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct FrozenInputDto {
    /// Current artifact authority prevents releasing this captured input.
    pub restricted: bool,
    /// Text, captured file, absent value or immutable artifact.
    pub kind: String,
    /// Captured filename, when present.
    pub name: Option<String>,
    /// Selected UTF-8 bytes, when text is available.
    pub text: Option<String>,
    /// Whether captured text was omitted or shortened by the inspector budget.
    pub text_truncated: bool,
    /// Exact selected byte digest.
    pub digest: Option<String>,
    /// Immutable artifact identity, when supplied as a reference.
    pub artifact_id: Option<String>,
}

/// Start facts remain unchanged by subsequent edits or capability refreshes.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct FrozenTaskDto {
    /// Selected inputs with causal names.
    pub inputs: BTreeMap<String, FrozenInputDto>,
    /// Exact selected capability generation.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub capability_generation: u64,
    /// Authenticated actor whose authority governed start.
    pub actor_id: String,
    /// Frozen grant identity.
    pub grant_id: String,
    /// Frozen grant revision.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub grant_revision: u64,
    /// Durable external-entry intent; false means entry has not yet been recorded.
    pub entered: bool,
}

/// Compact lifecycle projection; selected task content is fetched separately.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct TaskSummaryDto {
    /// Stable task identity.
    pub id: String,
    /// Accepted definition version.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub version: u64,
    /// Human-readable accepted title.
    pub title: String,
    /// Human-readable accepted description.
    pub description: String,
    /// Accepted producer task identities used by the timeline.
    pub dependencies: Vec<String>,
    /// Durable lifecycle state.
    pub state: TaskStateDto,
    /// Durable external-entry intent, independent of frozen start acceptance.
    pub entered: bool,
    /// Missing input or settlement explanation.
    pub reason: Option<String>,
    /// Frozen start acceptance; a deferred queued task may retain this timestamp.
    #[cfg_attr(feature = "web-codegen", ts(type = "number | null"))]
    pub started_at: Option<u64>,
    /// Proven settlement time.
    #[cfg_attr(feature = "web-codegen", ts(type = "number | null"))]
    pub ended_at: Option<u64>,
    /// Whether cancellation has been requested.
    pub stop_requested: bool,
    /// Reserved exact stop action identity.
    pub stop_request_id: String,
    /// Whether a retained result can be inspected.
    pub has_result: bool,
}

/// Original peer execution evidence for a task with a lost reply.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct PeerRecoveryDto {
    /// Original configured host.
    pub peer: String,
    /// Original invocation, never regenerated by a lookup.
    pub invocation: String,
    /// Original remote key, empty when an older start has no binding.
    pub request: String,
    /// Digest covering the original deadline, empty without a binding.
    pub request_digest: String,
    /// Exact decimal descriptor revision at entry. It can exceed JavaScript integer precision.
    pub generation: String,
    /// Exact deadline at submission, absent for unbound starts.
    #[cfg_attr(feature = "web-codegen", ts(type = "number | null"))]
    pub deadline_unix_ms: Option<u64>,
    /// Scheduled observations made so far.
    pub attempts: u8,
    /// One of pending, waiting, disputed, resolved or unbound.
    pub status: String,
    /// Accepted peer execution ID after resolution.
    pub execution: Option<String>,
    /// Terminal outcome, independent of result availability.
    pub terminal: Option<String>,
    /// A terminal was proved without readable content.
    pub missing_content: bool,
    /// First incompatible proof retained for review.
    pub dispute: Option<String>,
    /// Whether this actor can request another observation now.
    pub can_reconcile: bool,
}

/// The first matching task in a workflow. Read the task again to check current access.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct WorkflowSearchMatchDto {
    /// Task to inspect in the enclosing workflow.
    pub task_id: String,
    /// Task title at search time.
    pub title: String,
    /// True for a retained text result, false for a task title or description.
    pub result: bool,
}

/// Discovery metadata without task definitions, captured inputs or result bodies.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct WorkflowSummaryDto {
    /// Present only when a task supplied the match. Workflow metadata takes precedence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "web-codegen", ts(optional))]
    pub search_match: Option<WorkflowSearchMatchDto>,
    /// Current project organization; null when absent or restricted.
    #[serde(default)]
    pub project_id: Option<String>,
    /// Stable workflow identity.
    pub id: String,
    /// Discoverable accepted title.
    pub title: String,
    /// Workflow brief.
    pub description: String,
    /// Accepted edit generation.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub generation: u64,
    /// Current lifecycle state.
    pub state: String,
    /// Creation timestamp.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub created_at: u64,
    /// Most recent recorded change.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub updated_at: u64,
    /// Number of retained tasks in this workflow.
    pub task_count: u32,
    /// Settled identities for which only compact evidence remains.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub expired_tasks: u64,
}

/// A durable question that blocks new entry until explicitly answered.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct WorkflowPauseDto {
    /// Supply this identity when resuming the workflow.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub generation: u64,
    /// Question the actor must see before deciding.
    pub question: String,
}

/// Authorized workflow projection used by both discovery and the inspector.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct WorkflowReadDto {
    /// Planning ended without workers. The owner can start a new goal with the clarification.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "web-codegen", ts(as = "Option<bool>", optional))]
    pub checked_goal_needs_restart: bool,
    /// Delegated check required across this workflow. Only the worker result proves passage.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "web-codegen", ts(as = "Option<bool>", optional))]
    pub require_project_check: bool,
    /// Visible project association, if any.
    #[serde(default)]
    pub project_id: Option<String>,
    /// Bounded return information for this actor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "web-codegen", ts(optional))]
    pub review: Option<WorkflowReviewDto>,
    /// Capacity and waits for this workflow across all its pages.
    pub capacity: WorkflowCapacityDto,
    /// Current basis for future starts, visible to the owner or a reviewer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "web-codegen", ts(optional))]
    pub execution_grant: Option<WorkflowGrantDto>,
    /// Exact separately issued replacement, visible only to a reviewer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "web-codegen", ts(optional))]
    pub offered_grant: Option<WorkflowGrantDto>,
    /// Accepted ceilings that bound ordinary policy edits.
    pub account: WorkflowAccountDto,
    /// Currency of prior monetary reservations.
    pub spending_currency: Option<String>,
    /// Current actor is independent of the owner and has the scoped renewal grant.
    /// The daemon checks it again at admission.
    pub can_renew: bool,
    /// Present ordinary edits for this workflow only when currently authorized.
    pub can_edit: bool,
    /// Present task cancellation separately from editing.
    pub can_stop: bool,
    /// Shared daemon-owned sources with bounded previews; absence means no supplied value.
    #[serde(default)]
    pub supplied_inputs: BTreeMap<String, TaskSuppliedInputDto>,
    /// Explicit pause independent of input readiness and policy.
    pub pause: Option<WorkflowPauseDto>,
    /// Policy or model diagnostic preventing new entry.
    pub wait_question: Option<String>,
    /// Cumulative task admissions, including removed and failed tasks.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub admitted_tasks: u64,
    /// Cumulative accepted model batches, including feedback tasks.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub admitted_model_batches: u64,
    /// Consecutive rejected or nonprogressing responses.
    pub rejected_responses: u32,
    /// Cumulative elapsed execution across all simultaneous attempts.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub active_execution_ms: u64,
    /// Response decisions for source tasks on this page; complete history follows task paging.
    pub admissions: Vec<ModelAdmissionDto>,
    /// Stable daemon-assigned workflow identity.
    pub id: String,
    /// Discoverable title.
    pub title: String,
    /// Brief and description.
    pub description: String,
    /// Optimistic edit generation.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub generation: u64,
    /// Workflow lifecycle with waiting distinct from completion.
    pub state: String,
    /// Recorded creation time.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub created_at: u64,
    /// Latest recorded update time.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub updated_at: u64,
    /// Effective cumulative ceilings.
    pub limits: WorkflowLimitsDto,
    /// Tasks ordered for stable presentation; order does not schedule work.
    pub tasks: Vec<TaskSummaryDto>,
    /// Number of retained tasks across all pages.
    pub task_count: u32,
    /// Settled identities for which only compact evidence remains.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub expired_tasks: u64,
    /// Continue the live task list without loading full task content.
    pub next_task_cursor: Option<String>,
}

/// Inspectable link between immutable model output and its accepted or refused future work.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct ModelAdmissionDto {
    /// Source task on this workflow page.
    pub task_id: String,
    /// A settled response from a pre-upgrade planner needs an individual decision.
    pub review_required: bool,
    /// Pending, accepted, rejected, repaired or dismissed.
    pub status: String,
    /// Canonical immutable response digest, if the model published it.
    pub response_digest: Option<String>,
    /// Bounded rejection or decision reason.
    pub reason: Option<String>,
    /// Accepted request receipt identity.
    pub receipt_key: Option<String>,
    /// Stable identities allocated by the accepted batch.
    pub aliases: BTreeMap<String, String>,
}

/// One bounded search/list page; cursors bind daemon, actor and exact query.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct WorkflowPageDto {
    /// Accessible workflows in this page.
    pub items: Vec<WorkflowSummaryDto>,
    /// Opaque continuation, if more accessible results remain.
    pub next_cursor: Option<String>,
    /// True when the bounded search window is exhausted.
    pub truncated: bool,
}

/// Connection handshake after authenticated authorization.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct TaskSessionDto {
    /// Actor may request scoped project reads.
    pub can_inspect_projects: bool,
    /// Actor may change registrations within filesystem scope.
    pub can_manage_projects: bool,
    /// May read templates and request expansion with workflow permission.
    pub can_use_methods: bool,
    /// May create and revise owned templates.
    pub can_edit_methods: bool,
    /// Whether this actor can request workflow discovery. Each workflow
    /// still requires its own access check.
    pub can_inspect_workflows: bool,
    /// Shared capacity at the time of this session read. Omitted without
    /// detailed health access or on an execution-only host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "web-codegen", ts(optional))]
    pub host_capacity: Option<HostCapacityDto>,
    /// This grant includes both create and start operations. The exact workflow
    /// identity and resources are checked when the request is submitted.
    pub can_create: bool,
    /// Safe real connector choices for the permitted current executor generations.
    #[serde(default)]
    pub authoring: Vec<TaskCapabilityAuthoringDto>,
    /// Permitted configured filesystem roots for explicitly selected native file tools.
    #[serde(default)]
    pub filesystem_roots: Vec<TaskFilesystemRootDto>,
    /// Maximum UTF-8 bytes in a supplied text value or captured file.
    pub input_limit_bytes: u32,
    /// Aggregate declared output allowance per task. Zero means an older server omitted it.
    #[serde(default)]
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub task_output_limit_bytes: u64,
    /// Installation identity required on subsequent task operations.
    pub daemon_id: String,
    /// Shared current daemon name; never a connection-local label.
    pub daemon_name: String,
    /// Generation of the observed name, independent of workflow changes.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub daemon_name_generation: u64,
    /// Whether the authenticated actor may change the shared daemon name.
    pub can_rename_daemon: bool,
    /// Server-owned authenticated actor identity.
    pub actor_id: String,
    /// Effective default policy offered before start.
    pub limits: WorkflowLimitsDto,
    /// Available and permitted configured choices.
    pub capabilities: Vec<TaskCapability>,
}

/// Bounded UTF-8 upload. Binary files are refused until a supported mapping exists.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct TaskUploadRequest {
    /// Exact upload request identity.
    pub request_id: String,
    /// Basename shown as provenance.
    pub name: String,
    /// Text media type.
    pub media_type: String,
    /// Actual UTF-8 bytes captured by the daemon.
    pub text: String,
}

/// Exact uploaded content reference.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct TaskUploadReceipt {
    /// Actor-owned immutable input identity.
    pub input_id: String,
    /// Uploaded basename.
    pub name: String,
    /// Checked captured byte identity.
    pub digest: String,
    /// UTF-8 byte count.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub bytes: u64,
}
