//! Atomic storage of workflow metadata, changed tasks and recoverable receipts.

mod load;
mod scheduling;
pub use load::WorkflowLoad;
pub use scheduling::{SchedulingBudget, SchedulingRead};

use std::collections::{BTreeMap, BTreeSet};

use milkdrift_blueprint::{MAX_WORKFLOW_INPUT_NAME_BYTES, TaskId, TaskInputValue, WorkflowId};
use milkdrift_capability::{InvocationId, ResolvedCapabilitySnapshot};
use serde::{Deserialize, Serialize};

use crate::{AttemptId, PersistenceError, TimestampMillis};

/// Largest runtime document accepted by the task storage boundary.
pub const MAX_WORKFLOW_DOCUMENT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum number of task rows in a retained workflow inventory. Settled
/// and withdrawn tasks occupy rows without consuming live slots. Storage
/// may refuse an addition earlier when the byte budget runs out.
pub const MAX_RETAINED_TASK_ROWS: u32 = 16_384;

/// Keep enough accepted keys for a short return visit. Older keys remain
/// recoverable through the receipt index even after leaving this window.
pub const MAX_RECENT_WORKFLOW_ACCEPTANCES: usize = 8;
/// Maximum encoded size of the compact evidence for one expired task.
pub const MAX_EXPIRED_TASK_BYTES: usize = 4096;
/// Largest canonical client request retained for exact conflict detection.
pub const MAX_WORKFLOW_REQUEST_BYTES: usize = 1024 * 1024;

/// Frozen physical 19/20, internal 22 envelope. Only offline conversion may
/// consume this type. Its field order is part of the checked historical bytes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LegacyWorkflowSnapshot {
    /// Daemon-issued workflow identity.
    pub workflow: WorkflowId,
    /// Storage compare-and-swap generation; starts at one.
    pub generation: u64,
    /// Searchable workflow title.
    pub title: String,
    /// Searchable brief or description.
    pub description: String,
    /// Authenticated owner used by the public read authorization boundary.
    pub owner_actor: String,
    /// Last accepted runtime transition time.
    pub updated_at: TimestampMillis,
    /// Workflow-level state. Read task records separately at this generation.
    pub document: serde_json::Value,
    /// Runtime-certified external entries, retained monotonically for artifact provenance.
    pub entered_invocations: Vec<InvocationId>,
    /// Frozen managed selections and monotonic entry/settlement facts certified by runtime.
    pub managed_executions: Vec<WorkflowManagedExecution>,
    /// Aggregate accepted output ceiling while obligations remain unfinished.
    /// Storage credits already retained and pending outputs against this reservation.
    pub artifact_capacity: u64,
    /// Remaining bytes protected for accepted tasks' entry, result and settlement records.
    pub reserved_bytes: u64,
    /// Remaining mandatory control receipt slots, inaccessible to ordinary admission.
    pub reserved_receipts: u32,
}

/// Complete projection of one verified historical workflow, for offline adoption only.
/// No command is accepted and no generation is advanced by the conversion.
pub struct WorkflowImport {
    /// Only the values observed at cutover. Their original acceptance times are unknown.
    pub inputs: BTreeMap<String, TaskInputValue>,
    /// Accepted workflow state in the destination format.
    pub snapshot: WorkflowSnapshot,
    /// All task rows for this identity, including closed tasks.
    pub task_rows: BTreeMap<TaskId, serde_json::Value>,
}

/// Offline comparison and destination projection from the same guarded rows.
/// The converter compares the earlier index before replacing it and charges
/// any additional reservations before publishing the new store.
pub struct WorkflowIndexUpgrade {
    /// Pre-upgrade planners whose existing or future response requires individual review.
    pub hold_planners: std::collections::BTreeSet<TaskId>,
    /// Failure counts for closed roots reconstructed from retained detail,
    /// including zero. Physical 40 also checks each compact root against
    /// the original count while reading expired tasks.
    pub closed_lineages: BTreeMap<TaskId, u32>,
    /// Active obligations at adoption, before adding storage-owned pending releases.
    pub load: WorkflowLoad,
    /// Reconstructed earlier index, absent when the source had none.
    pub previous: Option<serde_json::Value>,
    /// Work and pending dependency pages for the destination.
    pub work_index: Option<serde_json::Value>,
    /// Remaining task and mandatory decision space at the destination.
    pub reserved_bytes: u64,
    /// Stop and review receipts protected at the destination.
    pub reserved_receipts: u32,
}

/// One supplied value. Two bindings of the same name in one request are separate facts,
/// even if both values are equal. A start keeps its original resolved inputs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowInputBinding {
    /// Name used by tasks that select this supplied value.
    pub name: String,
    /// Exact captured content, including any upload identity or explicit absence.
    pub value: TaskInputValue,
}

impl WorkflowInputBinding {
    /// Check the same name and content limits for creation, editing and offline adoption.
    ///
    /// # Errors
    /// Refuses an empty or oversized name or a value that fails its blueprint checks.
    pub fn validate(&self) -> Result<(), PersistenceError> {
        if self.name.is_empty() || self.name.len() > MAX_WORKFLOW_INPUT_NAME_BYTES {
            return Err(PersistenceError::Bounds {
                location: "workflow input name",
                reason: format!("expected 1..={MAX_WORKFLOW_INPUT_NAME_BYTES} UTF-8 bytes"),
            });
        }
        self.value
            .validate()
            .map_err(|error| PersistenceError::InvalidDocument(error.to_string()))
    }
}

/// Address of an immutable supplied value within its workflow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowInputPosition {
    /// Generation of acceptance, or the observed generation for an imported value.
    pub generation: u64,
    /// Zero-based index among bindings only. Creation and import use ascending name order.
    pub ordinal: u16,
    /// An offline observation carries no claim about when the owner supplied it.
    pub cutover: bool,
}

/// Saved runtime document plus the fields needed for authorized discovery and accounting.
/// Runtime owns the document's state machine; storage never interprets or schedules tasks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowSnapshot {
    /// Active obligations at this generation, reconstructed during offline
    /// conversion for earlier workflows which did not record their charge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load: Option<WorkflowLoad>,
    /// Runtime's selection of open attempts, queued work and outstanding obligations.
    /// It belongs to this generation and changes atomically with the contributing rows.
    /// Offline readers encounter earlier envelopes before runtime builds the index.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_index: Option<serde_json::Value>,
    /// Latest binding by name. Storage derives these addresses from the previous heads
    /// and the ordered change set. Runtime supplies an empty map when projecting a change.
    /// Omit an empty index so the offline reader can check pre-index envelope bytes exactly.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub input_heads: BTreeMap<String, WorkflowInputPosition>,
    /// Encoded live task rows and their immutable records, counted once by storage.
    /// New requests never supply this total.
    pub task_bytes: u64,
    /// Daemon-issued workflow identity.
    pub workflow: WorkflowId,
    /// Storage compare-and-swap generation; starts at one.
    pub generation: u64,
    /// Searchable workflow title.
    pub title: String,
    /// Searchable brief or description.
    pub description: String,
    /// Authenticated owner used by the public read authorization boundary.
    pub owner_actor: String,
    /// Last accepted runtime transition time.
    pub updated_at: TimestampMillis,
    /// Runtime metadata. Task records and supplied values have separate guarded reads.
    pub document: serde_json::Value,
    /// Current writers list exactly the invocation IDs in `open_outputs`, in key order.
    /// A historical projection includes settled entries until conversion checks their proofs.
    #[serde(default)]
    pub entered_invocations: Vec<InvocationId>,
    /// Unsettled managed selections in task order, including starts awaiting entry.
    /// Historical projections also include closed selections until the same check.
    pub managed_executions: Vec<WorkflowManagedExecution>,
    /// Bounded runtime facts used for discovery and selecting work to examine.
    pub activity: WorkflowActivity,
    /// Output promised to unfinished tasks that have yet to enter an executor.
    pub unentered_output_bytes: u64,
    /// Only these producers can draw down the remaining promises, up to their own ceiling.
    /// Completed producers retain their provenance without spending another task's allowance.
    pub open_outputs: BTreeMap<InvocationId, u64>,
    /// Remaining bytes protected for accepted tasks' entry, result and settlement records.
    pub reserved_bytes: u64,
    /// Remaining mandatory control receipt slots, inaccessible to ordinary admission.
    pub reserved_receipts: u32,
}

/// Small runtime projection for work selection. A positive flag requires a fresh
/// state and authority check before any action can be taken.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowActivity {
    /// Scheduling hints at this generation. Older stores need one
    /// conservative inspection before their first exact projection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wakes: Option<WorkflowWakeTimes>,
    /// Public state as encoded by the runtime.
    pub state: String,
    /// Immutable creation time in boundary milliseconds.
    pub created_at: u64,
    /// Includes withdrawn tasks visible to public reads.
    pub task_count: u32,
    /// Settled identities whose details expired. These still count as admissions.
    #[serde(default, skip_serializing_if = "no_expired_tasks")]
    pub expired_tasks: u64,
    /// Frozen running and unresolved starts occupying execution slots.
    pub active_starts: u32,
    /// Waiting facts that invalidate older planning decisions when changed.
    pub wait_question: Option<String>,
    /// Model response that owns the current wait, if any.
    pub model_admission_wait: Option<TaskId>,
    /// The scheduler may need to start work or account running time.
    pub schedule: bool,
    /// At least one cancellation may need dispatch.
    pub cancel: bool,
    /// At least one response or repair needs an admission check.
    pub assess: bool,
}

fn no_expired_tasks(count: &u64) -> bool {
    *count == 0
}

/// One bounded sample of task detail under a proposed policy. A later
/// change to a task, a pin or the clock can change the eventual result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkflowRetentionPreview {
    /// Policy generation, independent of workflow updates.
    pub generation: u64,
    /// Existing period, absent when collection is disabled.
    pub current_seconds: Option<u32>,
    /// Accepted clock observation for this sample.
    pub observed_at: TimestampMillis,
    /// Last eligible settlement, absent when disabled or before the epoch.
    pub cutoff: Option<TimestampMillis>,
    /// Tasks that currently pass the age and reference checks.
    pub eligible_tasks: u32,
    /// Their retained detail charge before replacing it with compact evidence.
    pub eligible_bytes: u64,
    /// Recent, unfinished and otherwise protected tasks.
    pub protected_tasks: u32,
    /// Current charge for those tasks and their facts.
    pub protected_bytes: u64,
    /// Further task rows exist outside the sample.
    pub more: bool,
}

/// A single retained task selected for a guarded expiry check.
/// Selection does not grant permission to remove content.
#[derive(Clone, Debug)]
pub struct WorkflowExpiryCandidate {
    /// The complete envelope before expiration.
    pub snapshot: WorkflowSnapshot,
    /// Stable task identity in the selected workflow.
    pub task: TaskId,
    /// Full task including immutable facts.
    pub document: serde_json::Value,
    /// Latest settlement eligible under the current retention policy.
    pub cutoff: TimestampMillis,
    /// Durable clock observation for the selection.
    pub expired_at: TimestampMillis,
}

/// Runtime's proposed replacement of a settled task with compact evidence.
/// The store must recheck the generation and all pins before committing it.
#[derive(Clone, Debug)]
pub struct WorkflowExpiryProjection {
    /// Next envelope, with spending and active obligations preserved.
    pub snapshot: WorkflowSnapshot,
    /// Permanent evidence for the original task ID.
    pub compact: serde_json::Value,
}

/// Runtime-owned earliest useful times. A parked reason has no time.
/// A selection always rechecks the task, direction, holds and authority.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowWakeTimes {
    /// Earliest bounded observation of an uncertain peer operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer: Option<TimestampMillis>,
    /// Earliest turn that can select or explain work.
    pub schedule: Option<TimestampMillis>,
    /// First entered-task or shared elapsed-time limit requiring observation.
    pub deadline: Option<TimestampMillis>,
}

/// Independent sources of work. Each workflow has at most one pending
/// wake of each kind regardless of the number of requests or reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkflowWakeReason {
    /// Observe an accepted peer operation without entering it again.
    Peer,
    /// Check readiness for new or deferred starts.
    Schedule,
    /// Account for execution time even when all workers are occupied.
    Deadline,
    /// Deliver an authorized stop.
    Cancel,
    /// Assess a settled planner response or proposed repair.
    Assess,
    /// Confirm executor cleanup for a terminal task.
    Release,
    /// Restore occupied slots, frozen attempts and pending releases at startup.
    Recovery,
}

/// One versioned hint from the due index. It confers no execution authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkflowWake {
    /// Target of the next guarded read.
    pub workflow: WorkflowId,
    /// Generation that supplied this hint.
    pub generation: u64,
    /// Work to inspect independently of other queues.
    pub reason: WorkflowWakeReason,
    /// Inclusive earliest time.
    pub due: TimestampMillis,
}

/// A bounded slice ordered by time and stable workflow identity.
pub struct WorkflowWakes {
    /// At most 200 matching keys.
    pub items: Vec<WorkflowWake>,
    /// Exclusive last returned coordinate if further matching work exists.
    pub next: Option<(TimestampMillis, WorkflowId)>,
}

/// Discovery and worker selection are independent of historical task contents.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowHeader {
    /// Identity of the workflow.
    pub workflow: WorkflowId,
    /// Uninterpreted document version. Unknown versions require a checked runtime read.
    pub document_version: Option<u64>,
    /// Generation of the projected facts.
    pub generation: u64,
    /// Display title for an authorized reader.
    pub title: String,
    /// Searchable description for an authorized reader.
    pub description: String,
    /// Time of the last accepted transition.
    pub updated_at: TimestampMillis,
    /// Runtime-owned summary and candidate flags.
    pub activity: WorkflowActivity,
}

/// Bounded identity-ordered window of compact headers.
pub struct WorkflowHeaders {
    /// At most 200 headers.
    pub items: Vec<WorkflowHeader>,
    /// Exclusive continuation when more identities remain.
    pub next: Option<String>,
}

/// The runtime's exact accepted managed operation, consumed by same-transaction host guards.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowManagedExecution {
    /// Task whose immutable frozen start owns this selection.
    pub task: TaskId,
    /// Exact adapter-facing invocation identity.
    pub invocation: InvocationId,
    /// Workflow generation at the first accepted frozen start.
    pub accepted_generation: u64,
    /// Exact capability generation and its managed binding.
    pub selection: ResolvedCapabilitySnapshot,
    /// Final entry intent has committed; false permits no-entry release after settlement.
    pub entered: bool,
    /// Runtime has accepted terminal evidence; physical stop is a separate managed guard.
    pub settled: bool,
}

/// Exact actor-scoped request and result accepted with one workflow transition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowCommandAcceptance {
    /// Authenticated actor, never an actor asserted in model output.
    pub actor: String,
    /// Bounded actor-local idempotency identity.
    pub key: String,
    /// Runtime-issued stop or dismissal target. Its first standalone action
    /// spends the target's slot independently of the actor's retry key.
    pub reserved_action: Option<String>,
    /// Exact canonical request bytes, retained even after display detail expires.
    pub canonical_request: Vec<u8>,
    /// Exact compact result, including daemon-issued IDs and alias mapping.
    pub result: serde_json::Value,
}

/// Recoverable response to an accepted request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowCommandReceipt {
    /// Workflow changed by the original request.
    pub workflow: WorkflowId,
    /// Storage generation at the original acceptance.
    pub generation: u64,
    /// Original request and compact result.
    pub acceptance: WorkflowCommandAcceptance,
}

/// All durable facts of a task transition, committed atomically.
#[derive(Clone, Debug)]
pub struct WorkflowCommit {
    /// Tasks whose detail may no longer be needed by a runtime decision.
    /// Requeue their settlements atomically with the decision. A candidate
    /// still needs every ordinary collection check, including overlapping
    /// references and the current generation. At most MAX_RETAINED_TASK_ROWS.
    pub released_pins: BTreeSet<TaskId>,
    /// Present only on the ordinary edit that consumes one queued method use.
    pub method_activation: Option<crate::method::MethodActivation>,
    /// Reviewed project generation for newly resolved task bindings, checked in this transaction.
    pub project_guard: Option<(String, u64)>,
    /// Initial project association, committed with a new workflow and never inferred from paths.
    pub project_id: Option<String>,
    /// Closed corrective roots changed by this transition. Store the exact
    /// failure count, even zero. Remove the proof when a root returns to
    /// the work index. Omitted roots keep their current evidence.
    pub lineage_changes: BTreeMap<TaskId, Option<u32>>,
    /// All accepted bindings in order. Creation supplies the initial map in name order.
    /// An edit preserves repeated names and equal values, and other transitions send none.
    /// Nonempty changes require a command receipt and commit with it or not at all.
    pub input_bindings: Vec<WorkflowInputBinding>,
    /// Only rows changed since the guarded read. Absence preserves all other task rows.
    pub task_rows: BTreeMap<TaskId, serde_json::Value>,
    /// None means a new identity must be absent; Some guards an existing state.
    pub expected_generation: Option<u64>,
    /// Next workflow-level state and its discovery fields.
    pub snapshot: WorkflowSnapshot,
    /// External requests retain a receipt; internal runtime transitions do not allocate one.
    pub command: Option<WorkflowCommandAcceptance>,
}

/// Exact replay precedes generation and capacity checks.
#[derive(Clone, Debug, PartialEq)]
pub enum WorkflowCommitOutcome {
    /// The new state and optional external receipt committed together.
    Applied(Option<WorkflowCommandReceipt>),
    /// The original response is returned without changing any workflow state.
    Replay(WorkflowCommandReceipt),
}

/// Stable identity-ordered bounded storage page. Public cursors additionally bind authority.
#[derive(Clone, Debug)]
pub struct WorkflowPage {
    /// At most the requested number of records.
    pub items: Vec<WorkflowSnapshot>,
    /// Last returned identity when additional records remain.
    pub next: Option<String>,
}

/// A generation-checked, identity-ordered task page. Row payloads belong to runtime.
#[derive(Debug)]
pub struct StoredTaskPage {
    /// Accepted rows in this page.
    pub items: Vec<(TaskId, serde_json::Value)>,
    /// Exclusive continuation if more task rows remain.
    pub next: Option<TaskId>,
}

/// Independent bounds for retained task facts and exact command recovery content.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowStorageLimits {
    /// Retained snapshots, promised state/output growth, pending writes and committed content.
    pub history_bytes: u64,
    /// Exact requests and compact results, including promised mandatory action space.
    pub receipt_bytes: u64,
    /// Accepted receipts plus promised mandatory action slots.
    pub receipt_entries: u32,
}

impl Default for WorkflowStorageLimits {
    fn default() -> Self {
        Self {
            history_bytes: 1024 * 1024 * 1024,
            receipt_bytes: 256 * 1024 * 1024,
            receipt_entries: 100_000,
        }
    }
}

/// Current retained usage and capacity promised to accepted work.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkflowStorageUsage {
    /// Aggregate commitments, including dispatches awaiting executor release.
    pub active: WorkflowLoad,
    /// Encoded workflow, task, discovery and provenance bytes.
    pub history_bytes: u64,
    /// Exact retained command receipt bytes.
    pub receipt_bytes: u64,
    /// Exact retained command receipt count.
    pub receipt_entries: u64,
    /// Bytes protected for remaining runtime records.
    pub reserved_bytes: u64,
    /// Slots protected for required controls and one storage increase.
    pub reserved_receipts: u64,
    /// Remaining accepted output space not already written.
    pub artifact_reserved_bytes: u64,
    /// Artifact bytes with durable writable publication intent.
    pub pending_artifact_bytes: u64,
    /// Verified committed content bytes, deduplicated physically.
    pub artifact_content_bytes: u64,
}

/// Actual and protected charges sampled together with the current limits.
/// Each charged amount already includes its protected portion.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkflowStorageCapacity {
    /// Accepted limits generation. Storage approval is independent of task writes.
    pub generation: u64,
    /// Observed balances from one read transaction.
    pub usage: WorkflowStorageUsage,
    /// Current limits checked at admission.
    pub limits: WorkflowStorageLimits,
    /// Total history, future records and artifact bytes.
    pub charged_history_bytes: u64,
    /// Pending uploads, unspent output promises and runtime reserves.
    pub protected_history_bytes: u64,
    /// Accepted receipt bytes plus the reserved control space.
    pub charged_receipt_bytes: u64,
    /// Space held for mandatory control receipts.
    pub protected_receipt_bytes: u64,
    /// Issued receipts and protected slots.
    pub charged_receipt_entries: u64,
}

/// Choose the closed model decisions needed for a task view.
#[derive(Clone, Copy, Debug)]
pub enum WorkflowAdmissionSelection<'a> {
    /// Include the task's own decision and any earlier decision that created
    /// the task. The new task can itself be a planner.
    One(&'a TaskId),
    /// Order by proposal source, starting after the last source returned.
    Page {
        /// Exclusive source identity. Omit for the first page.
        after: Option<&'a TaskId>,
        /// Maximum entries, from 1 to 200.
        limit: u16,
    },
}

/// Read the evidence behind one workflow snapshot without granting permission to commit.
/// A generation conflict invalidates any partially assembled record.
pub trait WorkflowReader: Send + Sync {
    /// Recover the failure count before reopening a closed corrective root.
    /// A closed root with no failures has an explicit zero count.
    ///
    /// # Errors
    /// Refuse stale generations and absent or damaged evidence. A caller
    /// cannot recover a missing proof by assuming an unspent allowance.
    fn workflow_closed_lineage(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        root: &TaskId,
    ) -> Result<u32, PersistenceError>;

    /// Recover final model dispositions keyed by their source. Pending and
    /// rejected proposals remain in the current workflow. For a page, an
    /// empty result proves exhaustion. A single task has at most two matches.
    ///
    /// # Errors
    /// Refuses stale generations, invalid limits and inconsistent records.
    fn workflow_admissions(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        selection: WorkflowAdmissionSelection<'_>,
    ) -> Result<BTreeMap<TaskId, serde_json::Value>, PersistenceError>;

    /// Resolve only the current supplied values at the selected generation.
    /// An absent name and an explicitly absent value have different meanings.
    ///
    /// # Errors
    /// Refuses a stale generation, a missing binding or a mismatched input address.
    fn workflow_inputs(
        &self,
        workflow: &WorkflowId,
        generation: u64,
    ) -> Result<BTreeMap<String, TaskInputValue>, PersistenceError>;

    /// Read up to 200 task records under the generation that selected them.
    ///
    /// # Errors
    /// Refuses a stale generation, an invalid bound or inconsistent rows.
    fn workflow_tasks(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        after: Option<&TaskId>,
        limit: u16,
    ) -> Result<StoredTaskPage, PersistenceError>;

    /// Read one expired identity. A retained task has no compact record.
    ///
    /// # Errors
    /// Refuses a stale generation or broken evidence.
    fn workflow_expired_task(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        task: &TaskId,
    ) -> Result<Option<serde_json::Value>, PersistenceError>;

    /// Read up to 200 compact records in task order for verification.
    ///
    /// # Errors
    /// Refuses a stale generation, an invalid bound or broken evidence.
    fn workflow_expired_tasks(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        after: Option<&TaskId>,
        limit: u16,
    ) -> Result<StoredTaskPage, PersistenceError>;

    /// Recover an actor-scoped request result without knowing its workflow identity.
    ///
    /// # Errors
    /// Refuses malformed identities and returns storage failures.
    fn workflow_receipt(
        &self,
        actor: &str,
        key: &str,
    ) -> Result<Option<WorkflowCommandReceipt>, PersistenceError>;
}

/// A terminal dispatch whose executor may still hold resources. A successful
/// release acknowledges just this attempt, without advancing the workflow.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowSettlement {
    /// Workflow that accepted the dispatch.
    pub workflow: WorkflowId,
    /// Task with a retained frozen start and terminal evidence.
    pub task: TaskId,
    /// Exact worker attempt that may own claims.
    pub attempt: AttemptId,
    /// Invocation belonging to that same start.
    pub invocation: InvocationId,
}

/// A retained target whose referring tasks can be read without opening the whole graph.
#[derive(Clone, Copy, Debug)]
pub enum WorkflowDependency<'a> {
    /// An input slot that can still select a supplied value, including optional slots.
    Input(&'a str),
    /// A named producer or a task linked through a correction.
    Task(&'a TaskId),
    /// An artifact referenced in the current definition, frozen inputs or execution evidence.
    Artifact(&'a str),
}

/// Time order for inspecting work. A timestamp alone cannot authorize an
/// execution, prove that a worker stopped or permit deleting a result.
#[derive(Clone, Copy, Debug)]
pub enum WorkflowDeadline {
    /// The saved dispatch lease of an unsettled start.
    Lease,
    /// When terminal evidence settled a task.
    Settled,
}

/// Atomic task state/receipt port. Its implementation preserves exact requests, reserves
/// settlement capacity, and refuses conflicting reuse before considering the supplied state.
pub trait WorkflowStore: WorkflowReader {
    /// Sample retained detail under a proposed period using the same age,
    /// pin and runtime checks as collection. No detail is removed.
    ///
    /// # Errors
    /// Refuses invalid periods, clock rollback and inconsistent evidence.
    fn preview_workflow_retention(
        &self,
        period_seconds: Option<u32>,
        project: fn(
            WorkflowExpiryCandidate,
        ) -> Result<Option<WorkflowExpiryProjection>, PersistenceError>,
    ) -> Result<WorkflowRetentionPreview, PersistenceError>;

    /// Earliest time to revisit a settled task under the current policy.
    /// Disabled collection and an empty queue have no deadline.
    ///
    /// # Errors
    /// Refuses a damaged policy or an inconsistent queue.
    fn next_workflow_expiry(&self) -> Result<Option<TimestampMillis>, PersistenceError>;

    /// Recheck one due item under the writer. Return true after removing
    /// detail or parking protected work until its owners release it.
    /// Skip up to three unfinished scheduler reads at their exact generations.
    ///
    /// # Errors
    /// Refuses inconsistent records, clock rollback and failed publication.
    fn collect_due_workflow_task(
        &self,
        preserve: &[(&WorkflowId, u64)],
        project: fn(
            WorkflowExpiryCandidate,
        ) -> Result<Option<WorkflowExpiryProjection>, PersistenceError>,
    ) -> Result<bool, PersistenceError>;

    /// Inspect a settled task under the accepted clock and retention policy.
    /// Run the projection only after checking storage pins. Return true
    /// only when the compact record and next generation commit together.
    ///
    /// # Errors
    /// Refuses a stale generation, clock rollback, damaged history, an
    /// inconsistent projection or a failed write.
    fn collect_workflow_task(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        task: &TaskId,
        project: fn(
            WorkflowExpiryCandidate,
        ) -> Result<Option<WorkflowExpiryProjection>, PersistenceError>,
    ) -> Result<bool, PersistenceError>;

    /// Read one workflow for a scheduling turn. Charge the envelope before
    /// decoding it, sharing the budget with all subsequent selections.
    ///
    /// # Errors
    /// Refuses inconsistent workflow records or a failed storage operation.
    fn scheduling_snapshot(
        &self,
        id: &WorkflowId,
        budget: &mut SchedulingBudget,
    ) -> Result<SchedulingRead<Option<WorkflowSnapshot>>, PersistenceError>;

    /// Select a task and restore its addressed facts at one generation.
    /// Even a missing task costs a lookup.
    ///
    /// # Errors
    /// Refuses stale generations and inconsistent rows or evidence.
    fn scheduling_task(
        &self,
        id: &WorkflowId,
        generation: u64,
        task: &TaskId,
        budget: &mut SchedulingBudget,
    ) -> Result<SchedulingRead<Option<serde_json::Value>>, PersistenceError>;

    /// Select task context in identity order after an exclusive cursor.
    /// A short page may have a continuation. Every returned row and its
    /// restored facts must fit, including the first one.
    ///
    /// # Errors
    /// Refuses stale generations, invalid limits and inconsistent evidence.
    fn scheduling_page(
        &self,
        id: &WorkflowId,
        generation: u64,
        after: Option<&TaskId>,
        limit: u16,
        budget: &mut SchedulingBudget,
    ) -> Result<SchedulingRead<StoredTaskPage>, PersistenceError>;

    /// Read the current bindings identified by a scheduling snapshot in
    /// name order. Continue after the last returned name until the selected
    /// keys match all input heads. Keep the same generation across pages.
    ///
    /// # Errors
    /// Refuses stale generations and inconsistent positions or bindings.
    fn scheduling_inputs(
        &self,
        snapshot: &WorkflowSnapshot,
        after: Option<&str>,
        budget: &mut SchedulingBudget,
    ) -> Result<SchedulingRead<BTreeMap<String, TaskInputValue>>, PersistenceError>;

    /// Select up to `limit` keys due through the supplied clock reading.
    /// Advancing a workflow can make a selected hint obsolete.
    ///
    /// # Errors
    /// Refuses limits outside 1..=200 or an inconsistent index.
    fn workflow_wakes(
        &self,
        reason: WorkflowWakeReason,
        through: TimestampMillis,
        after: Option<&(TimestampMillis, WorkflowId)>,
        limit: u16,
    ) -> Result<WorkflowWakes, PersistenceError>;

    /// Returns the earliest saved time for one reason, including future work.
    ///
    /// # Errors
    /// Returns storage errors or a disagreement with the current workflow.
    fn next_workflow_wake(
        &self,
        reason: WorkflowWakeReason,
    ) -> Result<Option<TimestampMillis>, PersistenceError>;

    /// Delay this exact hint following a bounded attempt. An obsolete hint
    /// cannot overwrite a newer decision. Only a conservative readiness
    /// check that found no work can park its wake without a retry.
    ///
    /// # Errors
    /// Refuses postponing a deadline or recovery, invalid delays and
    /// inconsistent durable coordinates.
    fn reschedule_workflow_wake(
        &self,
        wake: &WorkflowWake,
        due: Option<TimestampMillis>,
    ) -> Result<(), PersistenceError>;

    /// Returns the total running and unresolved starts across this store.
    ///
    /// # Errors
    /// Refuses missing or inconsistent accounting.
    fn active_workflow_starts(&self) -> Result<u64, PersistenceError>;

    /// Read the immutable artifact workspace budget at this generation.
    /// Returns `None` until the first start or publication initializes
    /// the workspace. A change to admission limits cannot replace it.
    ///
    /// # Errors
    /// Refuses a stale generation, a broken budget or missing usage.
    fn workflow_artifact_budget(
        &self,
        workflow: &WorkflowId,
        generation: u64,
    ) -> Result<Option<milkdrift_workspace::WorkspaceBudget>, PersistenceError>;

    /// Read up to 200 referring tasks in identity order, excluding `after`.
    /// An empty page proves exhaustion. Each consumer occurs at most once.
    ///
    /// # Errors
    /// Refuses stale generations, invalid limits and inconsistent links.
    fn workflow_dependents(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        target: WorkflowDependency<'_>,
        after: Option<&TaskId>,
        limit: u16,
    ) -> Result<Vec<TaskId>, PersistenceError>;

    /// Read up to 200 task times in ascending time and identity order.
    /// Continue after the last pair until an empty page proves exhaustion.
    ///
    /// # Errors
    /// Refuses stale generations, invalid limits and inconsistent entries.
    fn workflow_deadlines(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        selection: WorkflowDeadline,
        after: Option<&(TimestampMillis, TaskId)>,
        limit: u16,
    ) -> Result<Vec<(TimestampMillis, TaskId)>, PersistenceError>;

    /// List outstanding terminal releases in task order, excluding `after`.
    /// Request 1 to 200 at a time. An empty page proves the end of the range.
    ///
    /// # Errors
    /// Refuses stale generations, invalid limits and inconsistent evidence.
    fn workflow_settlements(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        after: Option<&TaskId>,
        limit: u16,
    ) -> Result<Vec<WorkflowSettlement>, PersistenceError>;

    /// Confirm an idempotent release after the executor reports success.
    /// Repeating the same confirmation cannot spend or release anything twice.
    ///
    /// # Errors
    /// Returns storage failures and refuses a different pending dispatch.
    fn acknowledge_workflow_settlement(
        &self,
        settlement: &WorkflowSettlement,
    ) -> Result<(), PersistenceError>;

    /// Count settled tasks still waiting for the host to confirm release.
    /// Cleanup may complete without advancing the workflow generation.
    ///
    /// # Errors
    /// Refuses a stale generation or an inconsistent release inventory.
    fn workflow_pending_releases(
        &self,
        workflow: &WorkflowId,
        generation: u64,
    ) -> Result<u32, PersistenceError>;

    /// Read current retained usage without changing state or observing the clock.
    ///
    /// # Errors
    /// Returns unavailable or corrupt accounting failures.
    fn workflow_storage_usage(&self) -> Result<WorkflowStorageUsage, PersistenceError>;

    /// Look up one task without decoding neighboring records.
    ///
    /// # Errors
    /// Refuses a stale generation or an inconsistent record.
    fn workflow_task(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        task: &TaskId,
    ) -> Result<Option<serde_json::Value>, PersistenceError>;

    /// Read one projection for an in-progress guarded transition.
    ///
    /// # Errors
    /// Returns storage or projection integrity failures.
    fn workflow_header(&self, id: &WorkflowId) -> Result<Option<WorkflowHeader>, PersistenceError>;

    /// Read a bounded window without fetching workflow history.
    ///
    /// # Errors
    /// Refuses unbounded requests, inconsistent headers or storage failures.
    fn workflow_headers(
        &self,
        after: Option<&str>,
        limit: u16,
    ) -> Result<WorkflowHeaders, PersistenceError>;

    /// Read workflow-level state and the generation for task reads.
    ///
    /// # Errors
    /// Returns storage corruption or unavailable-store failures.
    fn workflow(&self, workflow: &WorkflowId)
    -> Result<Option<WorkflowSnapshot>, PersistenceError>;
    /// Read an identity-ordered page, with a maximum of 200 rows.
    ///
    /// # Errors
    /// Refuses invalid limits/cursors and returns storage failures.
    fn workflows(&self, after: Option<&str>, limit: u16) -> Result<WorkflowPage, PersistenceError>;

    /// Commit state, discovery fields, capacity accounting and exact response together.
    ///
    /// # Errors
    /// Refuses stale generations, conflicting keys, invalid documents and exhausted capacity.
    fn commit_workflow(
        &self,
        commit: WorkflowCommit,
    ) -> Result<WorkflowCommitOutcome, PersistenceError>;
}
