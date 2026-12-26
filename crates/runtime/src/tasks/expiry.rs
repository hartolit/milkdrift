//! A collected task leaves the detail window but still counts toward the
//! original spending and outcome. Only complete verification reads the
//! compact inventory. Scheduling continues to use the guarded totals.
#![deny(clippy::arithmetic_side_effects)]

mod cancellation;
mod inventory;

use super::{
    TaskDefinition, TaskExecutionDuration, TaskId, TaskInputValue, TaskRecord, TaskRuntime,
    TaskState, WorkflowId, WorkflowLayout, WorkflowRecord, WorkflowTasks, account, admission,
    checked_document, index::WorkIndex, policy,
};
use crate::RuntimeError;
pub(super) use inventory::Expired;
use milkdrift_blueprint::TaskInputBinding;
use milkdrift_capability::{InvocationId, TerminalStatus};
use milkdrift_persistence::{
    AttemptId, MAX_EXPIRED_TASK_BYTES, PersistenceError, TimestampMillis, WorkflowExpiryCandidate,
    WorkflowExpiryProjection,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CompactTask {
    id: TaskId,
    version: u64,
    created_at: TimestampMillis,
    ended_at: TimestampMillis,
    state: TaskState,
    removed: bool,
    required: bool,
    digest: String,
    start: Option<Start>,
    generation: u64,
    cutoff: TimestampMillis,
    expired_at: TimestampMillis,
    reason: Reason,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Reason {
    Retention,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    invocation: InvocationId,
    attempt: AttemptId,
    accepted_generation: u64,
    started_at: TimestampMillis,
    entered: bool,
    terminal: Option<TerminalStatus>,
    clock: Option<TaskExecutionDuration>,
    charged_ms: u64,
}

fn project(
    candidate: WorkflowExpiryCandidate,
) -> Result<Option<WorkflowExpiryProjection>, PersistenceError> {
    WorkflowRecord::project_expiry(candidate).map_err(|error| match error {
        RuntimeError::Persistence(source) => source,
        other => PersistenceError::Corruption(other.to_string()),
    })
}

impl TaskRuntime {
    /// Inspect a proposed retention period without changing the policy.
    /// The caller must have installation-wide retention management authority.
    ///
    /// # Errors
    /// Refuses an invalid period, clock rollback or inconsistent evidence.
    pub fn preview_workflow_retention(
        &self,
        period_seconds: Option<u32>,
    ) -> Result<milkdrift_persistence::WorkflowRetentionPreview, PersistenceError> {
        self.store
            .preview_workflow_retention(period_seconds, project)
    }

    /// Visit at most one due settlement. Return true after removing detail
    /// or parking protected work. A partially read scheduler page keeps
    /// its generation until the scheduler can finish that selection.
    ///
    /// # Errors
    /// Refuses inconsistent evidence, clock rollback and storage failures.
    pub fn process_expiry(&self) -> Result<bool, RuntimeError> {
        let _guard = self.gate.lock().map_err(|_| {
            RuntimeError::InvalidTransition("task collection lock unavailable".into())
        })?;
        if self.is_closed() {
            return Ok(false);
        }
        let cursor = self
            .cursor
            .lock()
            .map_err(|_| RuntimeError::Scheduling("task cursor unavailable".into()))?;
        let preserve = [
            &cursor.partial,
            &cursor.deadline_partial,
            &cursor.recovery_partial,
        ]
        .into_iter()
        .flatten()
        .map(|part| (&part.wake.workflow, part.wake.generation))
        .collect::<Vec<_>>();
        let advanced = self.store.collect_due_workflow_task(&preserve, project)?;
        drop(cursor);
        if advanced {
            self.notify_wake();
        }
        Ok(advanced)
    }

    /// Ask storage to replace one task's detail while holding the same guard
    /// as a start or edit. A pinned or recent task stays visible and returns
    /// `false`. A successful replacement invalidates earlier selections.
    ///
    /// # Errors
    /// Refuses stale generations, damaged evidence or storage failures.
    pub fn collect_workflow_task(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        task: &TaskId,
    ) -> Result<bool, RuntimeError> {
        let _guard = self.gate.lock().map_err(|_| {
            RuntimeError::InvalidTransition("task collection lock unavailable".into())
        })?;
        if self.is_closed() {
            return Ok(false);
        }
        let collected = self
            .store
            .collect_workflow_task(workflow, generation, task, project)?;
        if collected {
            self.notify_wake();
        }
        Ok(collected)
    }
}

impl WorkflowRecord {
    // The writer holds the original row and storage references stable.
    // Runtime checks obligations and scheduler references at that generation.
    fn project_expiry(
        candidate: WorkflowExpiryCandidate,
    ) -> Result<Option<WorkflowExpiryProjection>, RuntimeError> {
        let WorkflowExpiryCandidate {
            mut snapshot,
            task: id,
            document,
            cutoff,
            expired_at,
        } = candidate;
        if cutoff > expired_at {
            return Err(invalid());
        }
        let index = WorkIndex::read(&snapshot)?;
        let mut digest = blake3::Hasher::new();
        serde_json::to_writer(&mut digest, &document)?;
        let task: TaskRecord = serde_json::from_value(document)?;
        task.check_history(&id)?;
        let rows = WorkflowTasks::initial(BTreeMap::from([(id.clone(), task)]));
        let mut record =
            Self::read_document(snapshot.document.take(), WorkflowLayout::Current(rows))?;
        record.check_envelope(&snapshot)?;
        let task = record.tasks.get(&id).ok_or_else(invalid)?;
        record.check_worker(task)?;
        let Some(ended_at) = task.ended_at else {
            return Ok(None);
        };
        if ended_at > cutoff
            || record
                .steering
                .as_ref()
                .is_some_and(|steering| steering.pins(&id))
            || expired_at < snapshot.updated_at
            || task.adopted_correction.is_some()
            || policy::unmet(&record, task)
            || record.admissions.contains_key(&id)
            || record.assessment_pin(&id)
            || index.protects(&id)
            || protected(task, &snapshot)
        {
            return Ok(None);
        }
        for definition in task.previous_definitions.iter().chain([&task.definition]) {
            definition.validate().map_err(|error| {
                RuntimeError::InvalidHistory(format!("invalid definition before expiry: {error}"))
            })?;
        }
        let start = task
            .frozen
            .as_ref()
            .map(|frozen| {
                let dispatch = &frozen.dispatch;
                Ok::<_, RuntimeError>(Start {
                    invocation: dispatch.request().invocation().clone(),
                    attempt: dispatch.attempt().clone(),
                    accepted_generation: frozen.accepted_generation,
                    started_at: task.started_at.ok_or_else(invalid)?,
                    entered: frozen.entered,
                    terminal: task.result.as_ref().map(|result| result.terminal.status()),
                    clock: frozen.execution_duration.clone(),
                    charged_ms: frozen.execution_duration.as_ref().map_or(0, |clock| {
                        account::charge_duration(dispatch, clock.maximum_ms)
                    }),
                })
            })
            .transpose()?;
        // Changing the physical inventory invalidates a reader's generation.
        // It changes neither the last authoring decision nor the work time.
        record.generation = record.generation.checked_add(1).ok_or_else(invalid)?;
        let compact = CompactTask {
            id,
            version: task.version,
            created_at: task.created_at,
            ended_at,
            state: task.state,
            removed: task.removed,
            required: task.definition.required,
            digest: digest.finalize().to_string(),
            start,
            generation: record.generation,
            cutoff,
            expired_at,
            reason: Reason::Retention,
        };
        compact.check(&record)?;
        let compact = serde_json::to_value(compact)?;
        if serde_json::to_vec(&compact)?.len() > MAX_EXPIRED_TASK_BYTES {
            // Preserve the full proof when it cannot fit a compact row.
            return Ok(None);
        }
        index.expire(&record, &mut snapshot)?;
        snapshot.generation = record.generation;
        snapshot.document = checked_document(&record, snapshot.reserved_bytes)?;
        Ok(Some(WorkflowExpiryProjection { snapshot, compact }))
    }
}

fn protected(task: &TaskRecord, snapshot: &super::WorkflowSnapshot) -> bool {
    if task.legacy_planner
        || task
            .previous_definitions
            .iter()
            .chain([&task.definition])
            .any(protected_definition)
        || task.result.as_ref().is_some_and(|result| {
            !result.outputs.is_empty() || !result.terminal.outputs().is_empty()
        })
    {
        return true;
    }
    let Some(start) = &task.frozen else {
        return false;
    };
    let invocation = start.dispatch.request().invocation();
    start
        .peer
        .as_ref()
        .is_some_and(|peer| peer.resolution.is_some() || peer.dispute.is_some())
        || start.steps.is_some()
        || start.is_managed()
        || !start.dispatch.native_path_claims().is_empty()
        || start.inputs.values().any(artifact)
        || snapshot.open_outputs.contains_key(invocation)
        || snapshot.entered_invocations.contains(invocation)
        || snapshot
            .managed_executions
            .iter()
            .any(|entry| entry.task == task.id || &entry.invocation == invocation)
}

fn protected_definition(definition: &TaskDefinition) -> bool {
    definition.actions.is_some()
        || definition.corrective_of.is_some()
        || definition
            .inputs
            .values()
            .any(|binding| matches!(binding, TaskInputBinding::Inline { value } if artifact(value)))
}

fn artifact(value: &TaskInputValue) -> bool {
    matches!(
        value,
        TaskInputValue::Artifact { .. }
            | TaskInputValue::TextFile {
                source_artifact: Some(_),
                ..
            }
    )
}

fn invalid() -> RuntimeError {
    RuntimeError::InvalidHistory("expired detail contradicts the workflow evidence".into())
}
