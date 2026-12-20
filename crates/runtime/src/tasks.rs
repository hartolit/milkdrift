//! The daemon-owned ordinary task state machine and its durable execution boundary.

mod account;
mod admission;
mod cancellation;
mod capacity;
mod dispatch;
mod duration;
mod effects;
mod inputs;
mod legacy;
mod model_actions;
mod policy;
mod recovery;
mod reports;
mod rows;
pub use rows::WorkflowTasks;
mod scheduling;
mod steps;
mod window;
mod worker;

pub use window::{TaskRows, TaskSelection, TaskWindow};

pub use model_actions::{ModelAdmission, ModelAdmissionStatus, ModelResponseSource};
pub use steps::{StepAccount, StepEntry, StepKind, StepRequest};

use crate::{BoundaryClock, ExecutionDispatch, IdGenerator, RuntimeError, TaskExecutor};
use milkdrift_authority::{AuthorityBudget, AuthorityEvaluator, ExecutionAuthorityBasis};
use milkdrift_blueprint::{TaskDefinition, TaskId, TaskInputValue, WorkflowId, WorkflowLimits};
use milkdrift_capability::{InvocationEvent, InvocationTerminal};
use milkdrift_persistence::{
    TimestampMillis, WorkflowCommandAcceptance, WorkflowCommit, WorkflowCommitOutcome,
    WorkflowInputBinding, WorkflowReader, WorkflowSnapshot, WorkflowStore,
};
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
    /// Every retained task has proven stopped.
    Stopped,
}

/// Exact instructions, bytes and selected generation accepted before any external entry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrozenTaskStart {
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
    /// Last edit, initial start or wait change. Redispatch preserves this generation.
    pub decision_generation: u64,
    /// Durable model response admissions, keyed by their unique source task.
    pub admissions: BTreeMap<TaskId, ModelAdmission>,
    /// Accepted model batches, including automatic feedback task batches.
    pub admitted_model_batches: u32,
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
    /// Cumulative workflow policy accepted at creation.
    pub limits: WorkflowLimits,
    /// Explicit initial or later request to finish after all obligations settle.
    pub finish_when_settled: bool,
    /// Only an authorized resume naming this generation can release the pause.
    pub pause: Option<WorkflowPause>,
    /// Policy or diagnostic hold, independent of any explicit pause.
    pub wait_question: Option<String>,
    /// Rejected model source that owns this diagnostic wait; explicit and policy waits have none.
    pub model_admission_wait: Option<TaskId>,
    /// Task facts, including removed obligations and failed attempts.
    #[serde(default, skip_serializing)]
    pub tasks: WorkflowTasks,
    /// Frozen authority lineage rechecked against revocation before each entry.
    pub execution_authority: ExecutionAuthorityBasis,
    /// Cumulative tasks ever admitted, unaffected by removal or restart.
    pub admitted_tasks: u32,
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
    Current(WorkflowTasks),
}

impl WorkflowRecord {
    fn held(&self) -> bool {
        self.pause.is_some() || self.wait_question.is_some()
    }

    fn read_document(
        document: serde_json::Value,
        layout: WorkflowLayout,
    ) -> Result<Self, RuntimeError> {
        let version = document
            .get("schema_version")
            .and_then(serde_json::Value::as_u64);
        let supported = match layout {
            WorkflowLayout::EmbeddedTasks => matches!(version, Some(3 | 4)),
            WorkflowLayout::EmbeddedInputs => version == Some(5),
            WorkflowLayout::Current(_) => version == Some(u64::from(duration::SCHEMA_VERSION)),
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
        if document.get("inputs").is_some() == matches!(layout, WorkflowLayout::Current(_)) {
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
        let mut record: Self = serde_json::from_value(document)?;
        if let WorkflowLayout::Current(rows) = layout {
            record.tasks = rows;
        } else {
            record.check_cutover()?;
            record.schema_version = duration::SCHEMA_VERSION;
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
            || self.admitted_tasks != snapshot.activity.task_count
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
        tasks: WorkflowTasks,
    ) -> Result<Self, RuntimeError> {
        let mut record =
            Self::read_document(snapshot.document.take(), WorkflowLayout::Current(tasks))?;
        record.check_envelope(snapshot)?;
        record.inputs = store.workflow_inputs(&record.id, record.generation)?;
        if record.inputs.keys().ne(snapshot.input_heads.keys()) {
            return Err(RuntimeError::InvalidHistory(
                "workflow inputs differ from the selected generation's names".into(),
            ));
        }
        Ok(record)
    }

    /// Check the persisted envelope and interpret supported versions without changing storage.
    ///
    /// # Errors
    /// Refuses inconsistent envelopes, unsupported versions and malformed timing or pause facts.
    pub fn from_snapshot(
        store: &dyn WorkflowReader,
        mut snapshot: WorkflowSnapshot,
    ) -> Result<Self, RuntimeError> {
        let tasks = WorkflowTasks::read(store, &snapshot)?;
        let record = Self::read_envelope(store, &mut snapshot, tasks)?;
        let (unentered, outputs) = output_reservations(&record)?;
        if activity(&record)? != snapshot.activity
            || unentered != snapshot.unentered_output_bytes
            || outputs != snapshot.open_outputs
            || entered_invocations(&record) != snapshot.entered_invocations
            || managed_executions(&record) != snapshot.managed_executions
        {
            return Err(RuntimeError::InvalidHistory(
                "task workflow envelope or pause differs from its durable document".into(),
            ));
        }
        Ok(record)
    }
}

/// One ordinary scheduler. The daemon supplies bounded workers; this service owns no thread.
pub struct TaskRuntime {
    store: Arc<dyn WorkflowStore>,
    executor: Arc<dyn TaskExecutor>,
    authority: Arc<dyn AuthorityEvaluator>,
    clock: Arc<dyn BoundaryClock>,
    ids: Arc<dyn IdGenerator>,
    gate: Mutex<()>,
    cursor: Mutex<SchedulingCursor>,
    cancellation_cursor: Mutex<cancellation::CancellationCursor>,
    maximum_active_tasks: u32,
    active_tasks: Mutex<Option<u64>>,
    executing: Mutex<BTreeSet<milkdrift_capability::InvocationId>>,
    failed_executions: Mutex<VecDeque<FailedExecution>>,
    admission_closed: std::sync::atomic::AtomicBool,
}

#[derive(Default)]
struct SchedulingCursor {
    after: Option<String>,
    round: usize,
    pending: Vec<ExecutionDispatch>,
}

struct FailedExecution {
    dispatch: ExecutionDispatch,
    non_entry_proven: bool,
}

impl TaskRuntime {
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
            executor,
            authority,
            clock,
            ids,
            gate: Mutex::new(()),
            cursor: Mutex::new(SchedulingCursor::default()),
            cancellation_cursor: Mutex::default(),
            maximum_active_tasks: 32,
            active_tasks: Mutex::new(None),
            executing: Mutex::new(BTreeSet::new()),
            failed_executions: Mutex::new(VecDeque::new()),
            admission_closed: std::sync::atomic::AtomicBool::new(false),
        }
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

    fn active_task_count(&self) -> Result<u64, RuntimeError> {
        let mut active = self
            .active_tasks
            .lock()
            .map_err(|_| RuntimeError::Scheduling("task occupancy lock unavailable".into()))?;
        if let Some(count) = *active {
            return Ok(count);
        }
        let mut count = 0_u64;
        let mut cursor = None;
        loop {
            let page = self.store.workflow_headers(cursor.as_deref(), 200)?;
            for snapshot in page.items {
                count = count
                    .checked_add(u64::from(snapshot.activity.active_starts))
                    .ok_or_else(|| {
                        RuntimeError::Scheduling("global task occupancy overflow".into())
                    })?;
            }
            cursor = page.next;
            if cursor.is_none() {
                break;
            }
        }
        *active = Some(count);
        Ok(count)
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

    fn require_workflow(&self, id: &WorkflowId) -> Result<WorkflowRecord, RuntimeError> {
        self.workflow(id)?
            .ok_or_else(|| RuntimeError::InvalidCommand("workflow does not exist".into()))
    }

    fn save(
        &self,
        record: &WorkflowRecord,
        expected_generation: Option<u64>,
        admission: Option<(WorkflowCommandAcceptance, Vec<WorkflowInputBinding>)>,
    ) -> Result<WorkflowCommitOutcome, RuntimeError> {
        let (command, input_bindings) = match admission {
            Some((command, bindings)) => (Some(command), bindings),
            None => (None, Vec::new()),
        };
        self.commit(WorkflowCommit {
            snapshot: project(record)?,
            task_rows: record.tasks.changes()?,
            expected_generation,
            input_bindings,
            command,
        })
    }

    fn commit(&self, change: WorkflowCommit) -> Result<WorkflowCommitOutcome, RuntimeError> {
        // This count caches dispatched/unresolved starts, rebuilt from the same store on reopen.
        // Keeping it under the transition gate avoids rescanning every workflow on each worker poll.
        let mut active = self
            .active_tasks
            .lock()
            .map_err(|_| RuntimeError::Scheduling("task occupancy lock unavailable".into()))?;
        let next_active = (*active)
            .map(|count| {
                let prior = self
                    .store
                    .workflow_header(&change.snapshot.workflow)?
                    .map_or(0, |header| u64::from(header.activity.active_starts));
                count
                    .checked_sub(prior)
                    .and_then(|count| {
                        count.checked_add(u64::from(change.snapshot.activity.active_starts))
                    })
                    .ok_or_else(|| {
                        RuntimeError::Scheduling(
                            "global task occupancy contradicts durable starts".into(),
                        )
                    })
            })
            .transpose()?;
        let outcome = match self.store.commit_workflow(change) {
            Ok(outcome) => outcome,
            Err(error) => {
                // The durable commit may have succeeded before its reply failed. Rebuild from
                // the store rather than carrying a stale concurrency count into the next tick.
                *active = None;
                return Err(error.into());
            }
        };
        if matches!(outcome, WorkflowCommitOutcome::Applied(_)) {
            *active = next_active;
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
        policy::request_limit_stop(record)?;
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
        return Err(RuntimeError::InvalidTransition("workflow document cannot reserve its remaining start, observation and settlement records".into()));
    }
    Ok(document)
}

fn project(record: &WorkflowRecord) -> Result<WorkflowSnapshot, RuntimeError> {
    let (unentered_output_bytes, open_outputs) = output_reservations(record)?;
    let reserved_bytes = capacity::remaining(record)?;
    Ok(WorkflowSnapshot {
        input_heads: BTreeMap::new(),
        task_bytes: 0,
        workflow: record.id.clone(),
        generation: record.generation,
        title: record.title.clone(),
        description: record.description.clone(),
        owner_actor: record.owner_actor.clone(),
        updated_at: record.updated_at,
        document: checked_document(record, reserved_bytes)?,
        reserved_bytes,
        reserved_receipts: reserved_controls(record)?,
        entered_invocations: entered_invocations(record),
        managed_executions: managed_executions(record),
        activity: activity(record)?,
        unentered_output_bytes,
        open_outputs,
    })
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
        state: serde_json::to_value(record.state)?
            .as_str()
            .ok_or_else(|| RuntimeError::InvalidHistory("invalid public workflow state".into()))?
            .to_owned(),
        created_at: record.created_at.get(),
        task_count: u32::try_from(record.tasks.len()).map_err(|_| overflow())?,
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

fn managed_executions(
    record: &WorkflowRecord,
) -> Vec<milkdrift_persistence::WorkflowManagedExecution> {
    record
        .tasks
        .values()
        .filter_map(|task| {
            let frozen = task.frozen.as_ref()?;
            let selection = frozen.dispatch.resolution();
            if !selection
                .descriptor_extensions()
                .keys()
                .any(|key| key.as_str() == milkdrift_capability::managed::MANAGED_BINDING_EXTENSION)
            {
                return None;
            }
            Some(milkdrift_persistence::WorkflowManagedExecution {
                task: task.id.clone(),
                invocation: frozen.dispatch.request().invocation().clone(),
                accepted_generation: frozen.accepted_generation,
                selection: selection.clone(),
                entered: frozen.entered,
                settled: task.state.is_settled(),
            })
        })
        .collect()
}

fn output_reservations(
    record: &WorkflowRecord,
) -> Result<(u64, BTreeMap<milkdrift_capability::InvocationId, u64>), RuntimeError> {
    let mut unentered = 0u64;
    let mut outputs = BTreeMap::new();
    for task in record
        .tasks
        .values()
        .filter(|task| !task.state.is_settled())
    {
        if let Some(start) = task.frozen.as_ref().filter(|start| start.entered) {
            let id = start.dispatch.request().invocation().clone();
            if outputs.insert(id, TASK_OUTPUT_BYTES).is_some() {
                return Err(RuntimeError::InvalidHistory(
                    "multiple obligations share one output invocation".into(),
                ));
            }
        } else {
            unentered = unentered.checked_add(TASK_OUTPUT_BYTES).ok_or_else(|| {
                RuntimeError::InvalidTransition("artifact reservation overflow".into())
            })?;
        }
    }
    Ok((unentered, outputs))
}

fn entered_invocations(record: &WorkflowRecord) -> Vec<milkdrift_capability::InvocationId> {
    let mut invocations: Vec<_> = record
        .tasks
        .values()
        .filter_map(|task| task.frozen.as_ref())
        .filter(|start| start.entered)
        .map(|start| start.dispatch.request().invocation().clone())
        .collect();
    invocations.sort();
    invocations.dedup();
    invocations
}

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

fn workflow_state(workflow: &WorkflowRecord) -> WorkflowState {
    let active = workflow
        .tasks
        .values()
        .any(|task| task.state == TaskState::Running);
    let uncertain = workflow
        .tasks
        .values()
        .any(|task| task.state == TaskState::Uncertain);
    let unsettled = workflow.tasks.values().any(|task| !task.state.is_settled());
    let obligations_met = workflow
        .tasks
        .values()
        .filter(|task| task.definition.required && !task.removed)
        .all(|task| {
            task.state == TaskState::Completed
                || task
                    .adopted_correction
                    .as_ref()
                    .and_then(|id| workflow.tasks.get(id))
                    .is_some_and(|correction| correction.state == TaskState::Completed)
        });
    if active {
        WorkflowState::Running
    } else if !unsettled
        && obligations_met
        && workflow.finish_when_settled
        && !workflow.held()
        && !workflow
            .admissions
            .values()
            .any(|admission| admission.status.blocks_completion())
    {
        WorkflowState::Completed
    } else if uncertain
        || (!obligations_met
            && workflow
                .tasks
                .values()
                .any(|task| task.state == TaskState::Failed))
    {
        WorkflowState::Blocked
    } else if !workflow.tasks.is_empty()
        && workflow
            .tasks
            .values()
            .all(|task| task.state == TaskState::Stopped)
    {
        WorkflowState::Stopped
    } else {
        WorkflowState::Waiting
    }
}
