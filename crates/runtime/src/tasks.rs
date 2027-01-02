//! The daemon-owned ordinary task state machine and its durable execution boundary.

mod account;
mod admission;
mod assessment;
mod authoring;
mod cancellation;
mod capacity;
mod decisions;
mod direction;
pub use assessment::{
    Assessment, AssessmentDecision, AssessmentDisposition, AssessmentProposal, AssessmentRequest,
    AssessmentStatus,
};
mod dispatch;
mod duration;
mod effects;
mod expiry;
mod grant;
mod index;
mod inputs;
mod legacy;
mod model_actions;
mod peer;
mod plan_selection;
mod planning;
pub use peer::{
    MAX_PEER_PROOF_BYTES, MAX_PEER_PROOF_EVENTS, PeerBinding, PeerLookup, PeerObservationProof,
    PeerRecovery, PeerResolution,
};
mod policy;
mod proofs;
mod recent;
mod recovery;
mod reports;
mod rows;
pub use rows::WorkflowTasks;
mod scheduling;
mod selection;
mod steps;
mod window;
mod worker;

pub use direction::{CheckApproval, DirectionImpact, DirectionPreview, ReviewedChange, Steering};
pub use index::WorkflowCapacity;
pub use window::{TaskRows, TaskSelection, TaskWindow};

pub use model_actions::{ModelAdmission, ModelAdmissionStatus, ModelResponseSource};
pub use steps::{StepAccount, StepEntry, StepKind, StepRequest};

use crate::{BoundaryClock, ExecutionDispatch, IdGenerator, RuntimeError, TaskExecutor};
use index::{project, workflow_state};
use milkdrift_authority::{AuthorityBudget, AuthorityEvaluator, ExecutionAuthorityBasis};
use milkdrift_blueprint::{
    TaskDefinition, TaskId, TaskInputValue, WorkflowAccount, WorkflowId, WorkflowLimits,
};
use milkdrift_capability::{InvocationEvent, InvocationTerminal};
use milkdrift_persistence::{
    TimestampMillis, WorkflowCommandAcceptance, WorkflowCommit, WorkflowCommitOutcome,
    WorkflowInputBinding, WorkflowReader, WorkflowSnapshot, WorkflowStore,
};
use proofs::ProofScope;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex},
};

/// The externally observable outcome of an ordinary task.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    /// The task awaits readiness or redispatch of its exact, proven-unentered frozen start.
    Queued,
    /// An exact start is frozen and owned by the external execution boundary.
    Running,
    /// Durable successful terminal evidence and immutable result are retained.
    Completed,
    /// A live refusal or durable failure ended the task.
    Failed,
    /// Non-entry or terminal cancellation evidence proves this task stopped.
    Stopped,
    /// External entry may have happened and its outcome remains unresolved.
    Uncertain,
}

impl TaskState {
    /// Whether ordinary dependents accepting any settled outcome may proceed.
    #[must_use]
    pub const fn is_settled(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Stopped)
    }
}

/// Workflow completion requires the explicit finish request and settled obligations.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowState {
    /// No current entry is running and the workflow needs input, continuation, or a finish request.
    Waiting,
    /// At least one task currently has an active start.
    Running,
    /// Explicit finish was requested and all required obligations succeeded.
    Completed,
    /// Failure or unresolved entry prevents the required work from completing.
    Blocked,
    /// Every admitted task has proven stopped.
    Stopped,
}

/// Exact instructions, bytes and selected generation accepted before any external entry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrozenTaskStart {
    /// An owner-authorized review, whose own decision can close an invalid response.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub assessment: bool,
    /// Workflow generation that atomically accepted this immutable start.
    pub accepted_generation: u64,
    /// Exact accepted definition used by this attempt.
    pub definition: TaskDefinition,
    /// Selected bytes and immutable output references, independent of later input edits.
    pub inputs: BTreeMap<String, TaskInputValue>,
    /// Exact capability generation, authority basis, and invocation identity.
    pub dispatch: ExecutionDispatch,
    /// Durable final-entry intent; absence alone does not resolve uncertain preparation.
    pub entered: bool,
    /// Time and enforceable duration reserved at final external entry.
    /// Unresolved work keeps this reservation until terminal evidence proves settlement.
    pub execution_duration: Option<TaskExecutionDuration>,
    /// Subentries of a locally mediated conversation. Older starts have no such evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<StepAccount>,
    /// Original peer handoff and any later observation, absent for local or unbound starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer: Option<PeerRecovery>,
    /// Bounded append-only adapter observations, including exact sequence replay evidence.
    pub reports: Vec<InvocationEvent>,
}

/// Durable duration evidence owned by one frozen execution and the workflow account.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskExecutionDuration {
    /// Final entry time, excluding local preparation. Uncertain preparation uses the earlier
    /// accepted start conservatively because absence of external entry could not be established.
    pub started_at: TimestampMillis,
    /// Last timestamp charged to the workflow's cumulative elapsed-time ledger.
    pub accounted_at: TimestampMillis,
    /// The adapter's enforceable maximum, reserved before entry; zero is explicit non-applicability.
    pub maximum_ms: u64,
}

/// Immutable terminal result. Outputs are content-addressed capability artifact references.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskResult {
    /// Original provider-neutral terminal observation, never rewritten by a correction.
    pub terminal: InvocationTerminal,
    /// Named content references published before terminal acceptance.
    pub outputs: BTreeMap<String, milkdrift_capability::ArtifactReference>,
    /// Durable acceptance time of the result.
    pub recorded_at: TimestampMillis,
}

/// Definition versions can change only before the first accepted start.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskRecord {
    /// Set only when converting a planner that predates individual review.
    /// Later edits, execution and feedback never release its responses automatically.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub legacy_planner: bool,
    /// Daemon-assigned task identity, stable across future definition edits.
    pub id: TaskId,
    /// Latest accepted future definition version.
    pub version: u64,
    // Keyed by the definition version. A redirect never modifies these
    // admissions, even when it explicitly keeps the task in scope.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    directions: BTreeMap<u64, u64>,
    // Stopped copies bind the old membership proof to exactly one definition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inherited_direction: Option<(u64, u64)>,
    /// Latest definition; a started task additionally retains the exact frozen copy.
    pub definition: TaskDefinition,
    /// Prior accepted future definitions, in increasing version order.
    pub previous_definitions: Vec<TaskDefinition>,
    /// Removal closes the obligation while retaining its accepted definition and identity.
    pub removed: bool,
    /// Current state derived from accepted starts, requests and reports.
    pub state: TaskState,
    /// Bounded missing-input, progress, refusal, or uncertainty explanation.
    pub reason: Option<String>,
    /// Original task admission time.
    pub created_at: TimestampMillis,
    /// Original accepted start time, retained when a proven-unentered start returns to the queue.
    pub started_at: Option<TimestampMillis>,
    /// Time durable terminal evidence settled the task; uncertainty has none.
    pub ended_at: Option<TimestampMillis>,
    /// An accepted stop request, independent of terminal stop evidence.
    pub stop_requested: bool,
    /// The exact cancellation request was acknowledged; this does not imply settlement.
    pub cancellation_sent: bool,
    /// Accepted definition, bytes and external-entry evidence.
    pub frozen: Option<FrozenTaskStart>,
    /// Immutable original terminal result when one was observed.
    pub result: Option<TaskResult>,
    /// Successful explicitly linked work satisfying this task's failed obligation.
    pub adopted_correction: Option<TaskId>,
}

/// A decision requested by an explicit Wait, independent of automatic holds.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowPause {
    /// Version that accepted this pause or first identified a retained legacy question.
    pub generation: u64,
    /// Bounded question for the person deciding whether to resume.
    pub question: String,
}

/// Runtime's canonical task projection, persisted atomically with public request receipts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowRecord {
    // Checked atomically with new selections. Association lives in the project store.
    #[serde(skip)]
    admission_project_guard: Option<(String, u64)>,
    // A settled planner may leave no workers. Its owner's requirement must
    // survive dismissal, pause and loading a page without the planner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    goal_check: Option<admission::GoalCheck>,
    /// Ongoing review is absent until the owner explicitly grants it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub assessment: BTreeMap<String, Assessment>,
    #[serde(default, skip_serializing_if = "assessment::Operations::is_empty")]
    operations: assessment::Operations,
    // Spending displaced when a label is deliberately assigned to another check.
    #[serde(default, skip_serializing_if = "assessment::Displaced::is_empty")]
    detached_reviews: assessment::Displaced,
    /// Omitted until a directly authorized actor enrolls this workflow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steering: Option<Steering>,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    recent_acceptances: VecDeque<recent::Acceptance>,
    /// Last edit, initial start or wait change. Redispatch preserves this generation.
    pub decision_generation: u64,
    // Last change to future work. A pause alone cannot invalidate feedback.
    #[serde(default, skip_serializing_if = "is_zero")]
    feedback_basis: u64,
    /// Durable model response admissions, keyed by their unique source task.
    pub admissions: BTreeMap<TaskId, ModelAdmission>,
    /// Accepted model batches, including automatic feedback task batches.
    pub admitted_model_batches: u64,
    /// Consecutive rejected or nonprogressing model responses.
    pub rejected_responses: u32,
    /// Runtime document schema, interpreted independently of physical storage version.
    pub schema_version: u32,
    /// Owning daemon's workflow identity.
    pub id: WorkflowId,
    /// Searchable human-facing title.
    pub title: String,
    /// Bounded human-facing purpose.
    pub description: String,
    /// Compare-and-swap generation including internal starts and observations.
    pub generation: u64,
    /// Authenticated original owner; current access still requires a grant check.
    pub owner_actor: String,
    /// Original workflow acceptance time.
    pub created_at: TimestampMillis,
    /// Most recent accepted transition time.
    pub updated_at: TimestampMillis,
    /// Current aggregate outcome, including explicit completion intent.
    pub state: WorkflowState,
    /// Latest supplied values for future starts, read at this generation. Frozen
    /// starts retain their own bytes when a later binding replaces a value.
    #[serde(default, skip_serializing)]
    pub inputs: BTreeMap<String, TaskInputValue>,
    /// Ceilings authorized at creation and by later independent renewals.
    pub account: WorkflowAccount,
    /// Current policy. Ordinary edits can tighten it and restore it within the account.
    pub limits: WorkflowLimits,
    /// Explicit initial or later request to finish after all obligations settle.
    pub finish_when_settled: bool,
    /// Only an authorized resume naming this generation can release the pause.
    pub pause: Option<WorkflowPause>,
    /// Policy or diagnostic hold, independent of any explicit pause.
    pub wait_question: Option<String>,
    /// Rejected model source that owns this diagnostic wait; explicit and policy waits have none.
    pub model_admission_wait: Option<TaskId>,
    /// Retained task detail, including removed obligations and failed attempts.
    #[serde(default, skip_serializing)]
    pub tasks: WorkflowTasks,
    /// Currently approved basis for new starts. Each start keeps its original basis.
    pub execution_authority: ExecutionAuthorityBasis,
    /// Most recent explicit binding. Absence preserves the creation authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authority_generation: Option<u64>,
    /// Cumulative tasks ever admitted, unaffected by removal or restart.
    pub admitted_tasks: u64,
    /// Cumulative elapsed execution, including every concurrently live or unresolved start.
    pub active_execution_ms: u64,
    /// Accepted grant ceilings. New entries never reset these cumulative limits.
    pub allowance: AuthorityBudget,
    /// Conservative resource maxima already committed for entered attempts.
    pub committed_allowance: AuthorityBudget,
    /// A workflow cannot combine incomparable currency amounts in one spending account.
    pub spending_currency: Option<String>,
}

enum WorkflowLayout {
    EmbeddedTasks,
    EmbeddedInputs,
    EmbeddedAdmissions(WorkflowTasks),
    Stopped(WorkflowTasks),
    Current(WorkflowTasks),
}

impl WorkflowRecord {
    fn held(&self) -> bool {
        self.pause.is_some() || self.wait_question.is_some()
    }

    fn read_document(
        mut document: serde_json::Value,
        layout: WorkflowLayout,
    ) -> Result<Self, RuntimeError> {
        let version = document
            .get("schema_version")
            .and_then(serde_json::Value::as_u64);
        let current = version == Some(u64::from(duration::SCHEMA_VERSION));
        let accounted = current || version == Some(7);
        if current != document.get("recent_acceptances").is_some()
            || (!current && document.get("steering").is_some())
        {
            return Err(RuntimeError::InvalidHistory(
                "workflow control fields contradict the document version".into(),
            ));
        }
        let supported = match layout {
            WorkflowLayout::EmbeddedTasks => matches!(version, Some(3 | 4)),
            WorkflowLayout::EmbeddedInputs => version == Some(5),
            WorkflowLayout::EmbeddedAdmissions(_) => version == Some(6) || accounted,
            WorkflowLayout::Stopped(_) | WorkflowLayout::Current(_) => accounted,
        };
        if !supported {
            return Err(RuntimeError::InvalidHistory(
                "unsupported task workflow document schema for this storage layout".into(),
            ));
        }
        if document.get("tasks").is_some() != matches!(layout, WorkflowLayout::EmbeddedTasks) {
            return Err(RuntimeError::InvalidHistory(
                "workflow has ambiguous task ownership".into(),
            ));
        }
        if document.get("inputs").is_some()
            != matches!(
                layout,
                WorkflowLayout::EmbeddedTasks | WorkflowLayout::EmbeddedInputs
            )
        {
            return Err(RuntimeError::InvalidHistory(
                "workflow supplied inputs are missing or have two owners".into(),
            ));
        }
        let legacy = version == Some(3);
        if document.get("pause").is_some() == legacy {
            return Err(RuntimeError::InvalidHistory(
                "pause field contradicts workflow version".into(),
            ));
        }
        if !accounted {
            Self::adopt_account(&mut document)?;
        } else if document.get("account").is_none() || document.get("spending_currency").is_none() {
            return Err(RuntimeError::InvalidHistory(
                "workflow account or spending currency missing".into(),
            ));
        }
        let mut record: Self = serde_json::from_value(document)?;
        record.check_recent()?;
        let stopped_copy = matches!(layout, WorkflowLayout::Stopped(_));
        record.check_direction(stopped_copy)?;
        if record.feedback_basis > record.generation {
            return Err(RuntimeError::InvalidHistory(
                "invalid feedback basis".into(),
            ));
        }
        record.check_assessments(stopped_copy)?;
        account::check(&record)?;
        dispatch::check_basis(&record)?;
        if matches!(
            layout,
            WorkflowLayout::Current(_) | WorkflowLayout::Stopped(_)
        ) {
            record.check_active_admissions()?;
        }
        if let WorkflowLayout::Current(rows)
        | WorkflowLayout::Stopped(rows)
        | WorkflowLayout::EmbeddedAdmissions(rows) = layout
        {
            record.tasks = rows;
        } else {
            record.check_cutover()?;
            // Offline adoption cannot infer the order of earlier request keys.
            record.schema_version = 7;
        }
        if legacy {
            // Version 3 stored user questions and policy diagnostics together. An unowned
            // question must survive as a hold even if a later input or repair becomes ready.
            if record.model_admission_wait.is_none() {
                record.pause = record.wait_question.take().map(|question| WorkflowPause {
                    generation: record.generation,
                    question,
                });
            }
        }
        record.tasks.check_starts(record.updated_at, legacy)?;
        if record.pause.as_ref().is_some_and(|pause| {
            pause.generation == 0
                || pause.generation > record.generation
                || pause.question.trim().is_empty()
                || pause.question.len() > 4096
        }) {
            return Err(RuntimeError::InvalidHistory(
                "invalid workflow pause".into(),
            ));
        }
        Ok(record)
    }

    fn check_envelope(&self, snapshot: &WorkflowSnapshot) -> Result<(), RuntimeError> {
        if self.id != snapshot.workflow
            || self.generation != snapshot.generation
            || self.owner_actor != snapshot.owner_actor
            || self.title != snapshot.title
            || self.description != snapshot.description
            || self.updated_at != snapshot.updated_at
            || u64::from(snapshot.activity.task_count).checked_add(snapshot.activity.expired_tasks)
                != Some(self.admitted_tasks)
            || self.created_at.get() != snapshot.activity.created_at
            || self.wait_question != snapshot.activity.wait_question
            || self.model_admission_wait != snapshot.activity.model_admission_wait
            || serde_json::to_value(self.state)? != snapshot.activity.state
        {
            return Err(RuntimeError::InvalidHistory(
                "workflow metadata differs from its durable document".into(),
            ));
        }
        Ok(())
    }

    fn read_envelope(
        store: &dyn WorkflowReader,
        snapshot: &mut WorkflowSnapshot,
        layout: WorkflowLayout,
    ) -> Result<Self, RuntimeError> {
        let mut record = Self::read_document(snapshot.document.take(), layout)?;
        record.check_envelope(snapshot)?;
        record.read_inputs(store, snapshot)?;
        Ok(record)
    }

    fn read_inputs(
        &mut self,
        store: &dyn WorkflowReader,
        snapshot: &WorkflowSnapshot,
    ) -> Result<(), RuntimeError> {
        self.inputs = store.workflow_inputs(&self.id, self.generation)?;
        if self.inputs.keys().ne(snapshot.input_heads.keys()) {
            return Err(RuntimeError::InvalidHistory(
                "workflow inputs differ from the selected generation's names".into(),
            ));
        }
        Ok(())
    }

    /// Reassemble retained tasks and model decisions at the snapshot's generation.
    /// This complete read checks compact settlements and each closed root's
    /// stored failure count. Use a task window to avoid walking history.
    ///
    /// # Errors
    /// Refuses stale generations, unsupported versions and inconsistent task or decision evidence.
    pub fn from_snapshot(
        store: &dyn WorkflowReader,
        snapshot: WorkflowSnapshot,
    ) -> Result<Self, RuntimeError> {
        let mut record = Self::read_checked_graph(store, snapshot)?;
        record.read_decisions(store)?;
        Ok(record)
    }

    // Full reconstruction also verifies the index against every task.
    fn read_checked_graph(
        store: &dyn WorkflowReader,
        mut snapshot: WorkflowSnapshot,
    ) -> Result<Self, RuntimeError> {
        let record = Self::read_graph(store, &mut snapshot, WorkflowLayout::Current)?;
        record.check_work_index(store, &snapshot)?;
        Ok(record)
    }

    fn check_work_index(
        &self,
        store: &dyn WorkflowReader,
        snapshot: &WorkflowSnapshot,
    ) -> Result<(), RuntimeError> {
        let rebuilt = index::reconstruct(self, snapshot)?;
        if snapshot.work_index.as_ref() != Some(&rebuilt.work_index)
            || snapshot.load != Some(rebuilt.load)
        {
            return Err(RuntimeError::InvalidHistory(
                "work index differs from the accepted task evidence".into(),
            ));
        }
        self.check_closed_lineages(store, &rebuilt.closed_lineages)
    }

    fn check_closed_lineages(
        &self,
        store: &dyn WorkflowReader,
        counts: &BTreeMap<TaskId, u32>,
    ) -> Result<(), RuntimeError> {
        for (root, failures) in counts {
            if store.workflow_closed_lineage(&self.id, self.generation, root)? != *failures {
                return Err(RuntimeError::InvalidHistory(
                    "closed lineage differs from its settled tasks".into(),
                ));
            }
        }
        Ok(())
    }

    fn read_graph(
        store: &dyn WorkflowReader,
        snapshot: &mut WorkflowSnapshot,
        layout: fn(WorkflowTasks) -> WorkflowLayout,
    ) -> Result<Self, RuntimeError> {
        let tasks = WorkflowTasks::read(store, snapshot)?;
        let mut record = Self::read_envelope(store, snapshot, layout(tasks))?;
        record.read_expired(store, snapshot.activity.expired_tasks)?;
        record.check_graph(snapshot, ProofScope::Open)?;
        Ok(record)
    }

    fn check_graph(
        &self,
        snapshot: &WorkflowSnapshot,
        scope: ProofScope,
    ) -> Result<(), RuntimeError> {
        let proofs = scope.project(self)?;
        if index::checked_activity(self, snapshot)? != snapshot.activity
            || proofs.unentered_bytes != snapshot.unentered_output_bytes
            || proofs.open_outputs != snapshot.open_outputs
            || proofs.entered != snapshot.entered_invocations
            || proofs.managed != snapshot.managed_executions
        {
            return Err(RuntimeError::InvalidHistory(
                "task workflow envelope or pause differs from its durable document".into(),
            ));
        }
        Ok(())
    }
}

type PlanningProject = dyn Fn(&WorkflowId, &TaskDefinition) -> Option<TaskDefinition> + Send + Sync;

/// One ordinary scheduler. The daemon supplies bounded workers; this service owns no thread.
pub struct TaskRuntime {
    store: Arc<dyn WorkflowStore>,
    planning_project: Option<Box<PlanningProject>>,
    executor: Arc<dyn TaskExecutor>,
    authority: Arc<dyn AuthorityEvaluator>,
    clock: Arc<dyn BoundaryClock>,
    ids: Arc<dyn IdGenerator>,
    gate: Mutex<()>,
    cursor: Mutex<SchedulingCursor>,
    cancellation_cursor: Mutex<cancellation::CancellationCursor>,
    release_cursor: Mutex<Option<(TimestampMillis, WorkflowId)>>,
    maximum_active_tasks: u32,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    executing: Mutex<BTreeSet<milkdrift_capability::InvocationId>>,
    failed_executions: Mutex<VecDeque<FailedExecution>>,
    resources_released: std::sync::atomic::AtomicBool,
    admission_closed: std::sync::atomic::AtomicBool,
}

#[derive(Default)]
struct SchedulingCursor {
    partial: Option<selection::PartialSelection>,
    deadline_partial: Option<selection::PartialSelection>,
    recovery_partial: Option<selection::PartialSelection>,
    after: Option<(TimestampMillis, WorkflowId)>,
    recovery_after: Option<(TimestampMillis, WorkflowId)>,
    pending: Vec<ExecutionDispatch>,
}

struct FailedExecution {
    dispatch: ExecutionDispatch,
    non_entry_proven: bool,
}

impl TaskRuntime {
    /// Pins native project scopes before admission using the same host that will execute them.
    ///
    /// # Errors
    /// Refuses replaced, escaped or unsupported folders without accepting task content.
    pub fn pin_project_paths(
        &self,
        definition: &mut milkdrift_blueprint::TaskDefinition,
    ) -> Result<(), RuntimeError> {
        if let milkdrift_blueprint::TaskExecution::Bound { binding } = &mut definition.execution {
            binding.scopes = self.executor.pin_project_paths(binding)?;
        }
        Ok(())
    }
    /// Connects one durable task owner to explicit execution, authority, clock and ID boundaries.
    #[must_use]
    pub fn new(
        store: Arc<dyn WorkflowStore>,
        executor: Arc<dyn TaskExecutor>,
        authority: Arc<dyn AuthorityEvaluator>,
        clock: Arc<dyn BoundaryClock>,
        ids: Arc<dyn IdGenerator>,
    ) -> Self {
        Self {
            store,
            planning_project: None,
            executor,
            authority,
            clock,
            ids,
            gate: Mutex::new(()),
            cursor: Mutex::new(SchedulingCursor::default()),
            cancellation_cursor: Mutex::default(),
            release_cursor: Mutex::default(),
            maximum_active_tasks: 32,
            wake: None,
            executing: Mutex::new(BTreeSet::new()),
            failed_executions: Mutex::new(VecDeque::new()),
            resources_released: std::sync::atomic::AtomicBool::new(false),
            admission_closed: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Ask the project owner which tools a worker would inherit from the
    /// planner's reviewed project. The answer only informs the estimate.
    /// Actual proposals still need ordinary project admission.
    #[must_use]
    pub fn with_planning_project(
        mut self,
        resolve: impl Fn(&WorkflowId, &TaskDefinition) -> Option<TaskDefinition> + Send + Sync + 'static,
    ) -> Self {
        self.planning_project = Some(Box::new(resolve));
        self
    }

    /// Bounds dispatched and unresolved starts across all workflows on this daemon.
    /// Deferred, proven-unentered starts retain their identity without occupying an execution slot.
    ///
    /// # Errors
    /// Refuses zero or a bound above 65,536 tasks.
    pub fn with_maximum_active_tasks(mut self, maximum: u32) -> Result<Self, RuntimeError> {
        if maximum == 0 || maximum > 65_536 {
            return Err(RuntimeError::Scheduling(
                "global task concurrency must be 1..=65,536".into(),
            ));
        }
        self.maximum_active_tasks = maximum;
        Ok(self)
    }

    /// Notify the owner after a committed transition or a worker handoff.
    /// The callback must be nonblocking. Durable keys survive dropped notifications.
    #[must_use]
    pub fn with_wake(mut self, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.wake = Some(wake);
        self
    }

    fn notify_wake(&self) {
        if let Some(wake) = &self.wake {
            wake();
        }
    }

    /// Whether a resource release still needs a scheduling turn. An interrupted
    /// early retry must finish even when its ordinary timer is still in the future.
    #[must_use]
    pub fn has_released_resources(&self) -> bool {
        self.resources_released
            .load(std::sync::atomic::Ordering::Acquire)
            || self
                .cursor
                .lock()
                .is_ok_and(|cursor| cursor.partial.as_ref().is_some_and(|saved| saved.early()))
    }

    fn active_task_count(&self) -> Result<u64, RuntimeError> {
        Ok(self.store.active_workflow_starts()?)
    }

    /// Whether a new dispatch could fit under the global concurrency bound.
    /// Selection rechecks this observation under the transition gate.
    ///
    /// # Errors
    /// Returns storage errors while checking occupied slots.
    pub fn execution_slots_available(&self) -> Result<bool, RuntimeError> {
        Ok(self.active_task_count()? < u64::from(self.maximum_active_tasks))
    }

    /// Whether a prior turn froze starts before another attempted selection failed.
    ///
    /// # Errors
    /// Refuses a poisoned scheduling cursor.
    pub fn has_pending_dispatches(&self) -> Result<bool, RuntimeError> {
        Ok(!self
            .cursor
            .lock()
            .map_err(|_| RuntimeError::Scheduling("task cursor unavailable".into()))?
            .pending
            .is_empty())
    }

    /// Closes new admission and scheduling while accepted reports and stop requests remain writable.
    /// Worker shutdown separately decides whether already frozen starts drain or remain for recovery.
    pub fn begin_shutdown(&self) {
        self.admission_closed
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    fn is_closed(&self) -> bool {
        self.admission_closed
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Reads current task state and verifies the discovery envelope matches its document.
    ///
    /// # Errors
    /// Returns storage, decoding, or mismatched durable-envelope errors.
    pub fn workflow(&self, id: &WorkflowId) -> Result<Option<WorkflowRecord>, RuntimeError> {
        self.guarded_read(id, |snapshot| {
            WorkflowRecord::from_snapshot(self.store.as_ref(), snapshot)
        })
    }

    fn save(
        &self,
        record: &WorkflowRecord,
        expected_generation: Option<u64>,
        admission: Option<(WorkflowCommandAcceptance, Vec<WorkflowInputBinding>)>,
    ) -> Result<WorkflowCommitOutcome, RuntimeError> {
        self.save_transition(record, expected_generation, admission, None)
    }

    fn save_transition(
        &self,
        record: &WorkflowRecord,
        expected_generation: Option<u64>,
        admission: Option<(WorkflowCommandAcceptance, Vec<WorkflowInputBinding>)>,
        method_activation: Option<milkdrift_persistence::method::MethodActivation>,
    ) -> Result<WorkflowCommitOutcome, RuntimeError> {
        let (command, input_bindings) = match admission {
            Some((command, bindings)) => (Some(command), bindings),
            None => (None, Vec::new()),
        };
        let (snapshot, closed) = project(record, ProofScope::Open)?;
        self.commit(WorkflowCommit {
            method_activation,
            project_id: if expected_generation.is_none() {
                record
                    .admission_project_guard
                    .as_ref()
                    .map(|(id, _)| id.clone())
            } else {
                None
            },
            project_guard: record.admission_project_guard.clone(),
            snapshot,
            lineage_changes: index::lineage_changes(record, closed),
            task_rows: record.tasks.changes()?,
            expected_generation,
            input_bindings,
            command,
        })
    }

    fn commit(&self, change: WorkflowCommit) -> Result<WorkflowCommitOutcome, RuntimeError> {
        let outcome = self.store.commit_workflow(change)?;
        if matches!(outcome, WorkflowCommitOutcome::Applied(_)) {
            self.notify_wake();
        }
        Ok(outcome)
    }

    fn advance_generation(&self, record: &mut WorkflowRecord) -> Result<u64, RuntimeError> {
        let prior = record.generation;
        record.generation = prior.checked_add(1).ok_or_else(|| {
            RuntimeError::InvalidTransition("workflow generation exhausted".into())
        })?;
        record.updated_at = self.clock.now()?;
        Ok(prior)
    }

    fn advance(&self, record: &mut WorkflowRecord) -> Result<u64, RuntimeError> {
        let prior = self.advance_generation(record)?;
        record.refresh_assessments()?;
        policy::request_limit_stop(record)?;
        record.refresh_goal_check();
        if self
            .store
            .workflow_header(&record.id)?
            .is_some_and(|saved| {
                saved.activity.wait_question != record.wait_question
                    || saved.activity.model_admission_wait != record.model_admission_wait
            })
        {
            record.decision_generation = record.generation;
        }
        record.state = workflow_state(record);
        Ok(prior)
    }
}

fn reserved_controls(record: &WorkflowRecord) -> Result<u32, RuntimeError> {
    u32::try_from(
        record
            .tasks
            .values()
            .filter(|task| !task.state.is_settled() && !task.stop_requested)
            .count(),
    )
    .map_err(|_| RuntimeError::InvalidTransition("task control reservation overflow".into()))
}

fn checked_document(
    record: &WorkflowRecord,
    reserved_bytes: u64,
) -> Result<serde_json::Value, RuntimeError> {
    let document = serde_json::to_value(record)?;
    let document_bytes = u64::try_from(serde_json::to_vec(&document)?.len())
        .map_err(|e| RuntimeError::InvalidTransition(e.to_string()))?;
    if document_bytes
        .checked_add(reserved_bytes)
        .is_none_or(|bytes| bytes > milkdrift_persistence::MAX_WORKFLOW_DOCUMENT_BYTES as u64)
    {
        return Err(milkdrift_persistence::PersistenceError::Bounds {
            location: "task_storage",
            reason: "workflow document cannot reserve its remaining start, observation and settlement records".into(),
        }.into());
    }
    Ok(document)
}

fn activity(
    record: &WorkflowRecord,
) -> Result<milkdrift_persistence::WorkflowActivity, RuntimeError> {
    let overflow = || RuntimeError::InvalidHistory("workflow occupancy overflow".into());
    let active = u32::try_from(active_starts(record)?).map_err(|_| overflow())?;
    let schedule = active > 0
        || (!record.held()
            && record
                .tasks
                .values()
                .any(|task| task.state == TaskState::Queued));
    let cancel = record
        .tasks
        .values()
        .any(|task| cancellation::pending_cancellation(task).is_some());
    let assess = record.needs_assessment();
    Ok(milkdrift_persistence::WorkflowActivity {
        wakes: None,
        state: serde_json::to_value(record.state)?
            .as_str()
            .ok_or_else(|| RuntimeError::InvalidHistory("invalid public workflow state".into()))?
            .to_owned(),
        created_at: record.created_at.get(),
        task_count: u32::try_from(record.tasks.len()).map_err(|_| overflow())?,
        expired_tasks: record.tasks.expired.count,
        active_starts: active,
        wait_question: record.wait_question.clone(),
        model_admission_wait: record.model_admission_wait.clone(),
        schedule,
        cancel,
        assess,
    })
}

fn active_starts(record: &WorkflowRecord) -> Result<u64, RuntimeError> {
    u64::try_from(
        record
            .tasks
            .values()
            .filter(|task| {
                task.frozen.is_some()
                    && matches!(task.state, TaskState::Running | TaskState::Uncertain)
            })
            .count(),
    )
    .map_err(|error| RuntimeError::Scheduling(error.to_string()))
}

/// Enforceable maximum aggregate output bytes of one ordinary task.
pub(crate) const TASK_OUTPUT_BYTES: u64 = milkdrift_blueprint::MAX_TASK_OUTPUT_BYTES;

fn output_contract_failure(
    definition: &milkdrift_blueprint::TaskDefinition,
    outputs: &BTreeMap<String, milkdrift_capability::ArtifactReference>,
) -> Option<String> {
    for (name, declaration) in &definition.outputs {
        let Some(reference) = outputs.get(name) else {
            if declaration.required {
                return Some(format!("required output {name} was not published"));
            }
            continue;
        };
        if let Err(reason) = declaration.validate_reference(reference) {
            return Some(format!("output {name}: {reason}"));
        }
    }
    None
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}
