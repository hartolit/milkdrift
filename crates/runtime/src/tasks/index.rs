//! Scheduling reads the live identities and their unsatisfied predicates. Execution
//! still checks each selected row and its producers before freezing a start.
//! New tasks can extend an accepted graph using their direct producers.
//! Edits of existing definitions and corrective lineages rebuild the index.
#![deny(clippy::arithmetic_side_effects)]

mod obligations;

use super::{
    TASK_OUTPUT_BYTES, TaskId, TaskInputValue, TaskRecord, TaskState, WorkflowId, WorkflowRecord,
    WorkflowSnapshot, activity, capacity, checked_document, entered_invocations, inputs::Readiness,
    managed_executions, output_reservations, policy, reserved_controls,
};
use crate::RuntimeError;
use milkdrift_capability::InvocationId;
use milkdrift_persistence::WorkflowManagedExecution;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

use obligations::Settled;
pub(super) use obligations::{outstanding_failures, workflow_state};

/// Every save from a single selection is relative to the same original
/// generation. A tick may commit several starts, including an intervening
/// clock observation. Never add those deltas to an already updated total.
#[derive(Clone, Debug)]
pub(super) struct Baseline {
    index: WorkIndex,
    entered: Vec<InvocationId>,
    managed: Vec<WorkflowManagedExecution>,
    omitted: u32,
    reserved: u64,
}

impl Baseline {
    pub(super) fn assessable(&self, id: &TaskId) -> bool {
        self.index.pending.contains(id)
    }

    // The first input edit loads only open attempts for the policy check.
    // Every queued definition remains in the baseline for this one commit.
    pub(super) fn rebind_inputs(&mut self, inputs: &BTreeMap<String, TaskInputValue>) {
        self.index.rebind_inputs(inputs);
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WorkIndex {
    live: BTreeMap<TaskId, Work>,
    settled: Settled,
    pub(super) pending: BTreeSet<TaskId>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Work {
    /// Omit the identity when the task itself begins its corrective lineage.
    #[serde(skip_serializing_if = "Option::is_none")]
    root: Option<TaskId>,
    stage: Stage,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Stage {
    Queued {
        version: u64,
        required: bool,
        reserved: u64,
        readiness: Readiness,
        // A stale explanation deserves one visit even for a blocked task.
        // Keep the diagnostic itself exclusively on the task row.
        #[serde(skip_serializing_if = "Option::is_none")]
        reason_digest: Option<String>,
    },
    Frozen {
        invocation: InvocationId,
        state: TaskState,
        stop_requested: bool,
        accounted_at: Option<u64>,
    },
}

impl WorkIndex {
    pub(super) fn read(snapshot: &WorkflowSnapshot) -> Result<Self, RuntimeError> {
        let decision = snapshot
            .document
            .get("decision_generation")
            .and_then(Value::as_u64)
            .ok_or_else(inconsistent)?;
        Self::at_decision(snapshot, decision)
    }

    fn at_decision(snapshot: &WorkflowSnapshot, decision: u64) -> Result<Self, RuntimeError> {
        let value = snapshot.work_index.as_ref().ok_or_else(inconsistent)?;
        let (index, digest): (Self, String) =
            Deserialize::deserialize(value).map_err(|_| inconsistent())?;
        if !(1..=snapshot.generation).contains(&decision)
            || digest != index.digest(&snapshot.workflow, decision)?
            || u32::try_from(index.live.len())
                .ok()
                .and_then(|count| count.checked_add(index.settled.count))
                != Some(snapshot.activity.task_count)
            || index.pending.is_empty() && snapshot.activity.assess
        {
            return Err(inconsistent());
        }
        Ok(index)
    }

    // Detect a stale or damaged index before trusting even the absence of a
    // candidate. Binding to the decision also covers same-size queue edits.
    fn digest(&self, id: &WorkflowId, decision: u64) -> Result<String, RuntimeError> {
        Ok(blake3::hash(&serde_json::to_vec(&(id, decision, self))?).to_string())
    }

    fn encode(&self, id: &WorkflowId, decision: u64) -> Result<Value, RuntimeError> {
        Ok(serde_json::to_value((self, self.digest(id, decision)?))?)
    }

    pub(super) fn open(&self) -> impl Iterator<Item = &TaskId> {
        self.live
            .iter()
            .filter_map(|(id, work)| matches!(work.stage, Stage::Frozen { .. }).then_some(id))
    }

    fn rebind_inputs(&mut self, inputs: &BTreeMap<String, TaskInputValue>) {
        for work in self.live.values_mut() {
            if let Stage::Queued { readiness, .. } = &mut work.stage {
                readiness.rebind(inputs);
            }
        }
    }

    pub(super) fn candidates(&self, round: usize, maximum: usize) -> Vec<TaskId> {
        let mut ready = Vec::new();
        let mut explain = Vec::new();
        for (id, work) in &self.live {
            match &work.stage {
                Stage::Frozen {
                    state,
                    stop_requested,
                    ..
                } => {
                    if *state == TaskState::Queued && !stop_requested {
                        ready.push(id);
                    }
                }
                Stage::Queued {
                    readiness,
                    reason_digest,
                    ..
                } => match readiness.reason() {
                    None => ready.push(id),
                    Some(reason) => {
                        if reason_digest.as_ref() != Some(&reason_hash(&reason)) {
                            explain.push(id);
                        }
                    }
                },
            }
        }
        for ids in [&mut ready, &mut explain] {
            if let Some(offset) = round.checked_rem(ids.len()) {
                ids.rotate_left(offset);
            }
        }
        ready
            .into_iter()
            .chain(explain)
            .take(maximum)
            .cloned()
            .collect()
    }

    pub(super) fn attach(
        self,
        record: &mut WorkflowRecord,
        snapshot: &WorkflowSnapshot,
    ) -> Result<(), RuntimeError> {
        let mut omitted = 0_u32;
        let mut reserved = 0_u64;
        for (id, work) in &self.live {
            if !record.tasks.contains_key(id) {
                let Stage::Queued {
                    reserved: bytes, ..
                } = work.stage
                else {
                    return Err(inconsistent());
                };
                omitted = omitted.checked_add(1).ok_or_else(inconsistent)?;
                reserved = reserved.checked_add(bytes).ok_or_else(inconsistent)?;
            }
        }
        let mut selected = BTreeSet::new();
        for task in record.tasks.values() {
            if self.live.contains_key(&task.id) == task.state.is_settled() {
                return Err(inconsistent());
            }
            if let Some(frozen) = &task.frozen
                && !selected.insert(frozen.dispatch.request().invocation())
            {
                return Err(inconsistent());
            }
        }
        let entered = snapshot
            .entered_invocations
            .iter()
            .filter(|id| !selected.contains(*id))
            .cloned()
            .collect();
        let managed = snapshot
            .managed_executions
            .iter()
            .filter(|proof| {
                !record.tasks.contains_key(&proof.task) && !selected.contains(&proof.invocation)
            })
            .cloned()
            .collect();
        record.tasks.baseline = Some(Box::new(Baseline {
            index: self,
            entered,
            managed,
            omitted,
            reserved,
        }));
        // Replacing the selected contributions with the exact rows just
        // loaded must reproduce every total and proof for this generation.
        let checked = project(record)?;
        if checked.work_index != snapshot.work_index
            || checked.activity != snapshot.activity
            || checked.reserved_bytes != snapshot.reserved_bytes
            || checked.reserved_receipts != snapshot.reserved_receipts
            || checked.entered_invocations != snapshot.entered_invocations
            || checked.managed_executions != snapshot.managed_executions
            || checked.unentered_output_bytes != snapshot.unentered_output_bytes
            || checked.open_outputs != snapshot.open_outputs
            || workflow_state(record) != record.state
        {
            return Err(inconsistent());
        }
        Ok(())
    }
}

fn reason_hash(reason: &str) -> String {
    blake3::hash(reason.as_bytes()).to_string()
}

fn stage(
    record: &WorkflowRecord,
    task: &TaskRecord,
    prior: Option<&Work>,
) -> Result<Stage, RuntimeError> {
    if let Some(start) = &task.frozen {
        return Ok(Stage::Frozen {
            invocation: start.dispatch.request().invocation().clone(),
            state: task.state,
            stop_requested: task.stop_requested,
            accounted_at: start
                .execution_duration
                .as_ref()
                .map(|d| d.accounted_at.get()),
        });
    }
    if task.state != TaskState::Queued || task.stop_requested {
        return Err(inconsistent());
    }
    // A planner's context page can contain unrelated queued tasks. Their
    // own ancestors were deliberately not selected and cannot have changed.
    let readiness = if task
        .definition
        .dependencies
        .iter()
        .chain(&task.definition.corrective_of)
        .all(|id| record.tasks.contains_key(id))
    {
        Readiness::inspect(&record.tasks, &record.inputs, task)
            .map_err(RuntimeError::InvalidHistory)?
    } else {
        let Stage::Queued { readiness, .. } = &prior.ok_or_else(inconsistent)?.stage else {
            return Err(inconsistent());
        };
        let mut readiness = readiness.clone();
        readiness.observe(&record.tasks);
        readiness
    };
    Ok(Stage::Queued {
        version: task.version,
        required: task.definition.required,
        reserved: capacity::reservation(task, true)?,
        readiness,
        reason_digest: task.reason.as_deref().map(reason_hash),
    })
}

pub(super) fn derive(record: &WorkflowRecord) -> Result<Value, RuntimeError> {
    let baseline = record.tasks.baseline.as_deref();
    let mut live = BTreeMap::new();
    if let Some(prior) = baseline {
        for (id, work) in &prior.index.live {
            if !record.tasks.contains_key(id) {
                let mut retained = work.clone();
                let Stage::Queued { readiness, .. } = &mut retained.stage else {
                    return Err(inconsistent());
                };
                readiness.observe(&record.tasks);
                live.insert(id.clone(), retained);
            }
        }
    }
    for (id, task) in &record.tasks {
        if task.state.is_settled() {
            continue;
        }
        let prior = baseline.and_then(|baseline| baseline.index.live.get(id));
        let root = if let Some(prior) = prior {
            prior.root.clone()
        } else if task.definition.corrective_of.is_some() {
            Some(policy::lineage_root(record, id)?)
        } else {
            None
        };
        live.insert(
            id.clone(),
            Work {
                root,
                stage: stage(record, task, prior)?,
            },
        );
    }
    let settled = Settled::from_record(record)?;
    if u32::try_from(live.len())
        .ok()
        .and_then(|count| count.checked_add(settled.count))
        != Some(record.admitted_tasks)
    {
        return Err(inconsistent());
    }
    WorkIndex {
        live,
        settled,
        pending: record.assessment_candidates().cloned().collect(),
    }
    .encode(&record.id, record.decision_generation)
}

pub(super) fn rebind(
    snapshot: &mut WorkflowSnapshot,
    inputs: &BTreeMap<String, TaskInputValue>,
    previous_decision: u64,
    next_decision: u64,
) -> Result<(), RuntimeError> {
    let mut index = WorkIndex::at_decision(snapshot, previous_decision)?;
    index.rebind_inputs(inputs);
    snapshot.work_index = Some(index.encode(&snapshot.workflow, next_decision)?);
    Ok(())
}

pub(super) fn project(record: &WorkflowRecord) -> Result<WorkflowSnapshot, RuntimeError> {
    let (mut unentered, open_outputs) = output_reservations(record)?;
    let mut reserved_bytes = capacity::remaining(record)?;
    let mut controls = reserved_controls(record)?;
    let mut entered = entered_invocations(record);
    let mut managed = managed_executions(record);
    let mut activity = activity(record)?;
    if let Some(prior) = record.tasks.baseline.as_deref() {
        unentered = u64::from(prior.omitted)
            .checked_mul(TASK_OUTPUT_BYTES)
            .and_then(|bytes| bytes.checked_add(unentered))
            .ok_or_else(inconsistent)?;
        reserved_bytes = reserved_bytes
            .checked_add(prior.reserved)
            .ok_or_else(inconsistent)?;
        controls = controls
            .checked_add(prior.omitted)
            .ok_or_else(inconsistent)?;
        activity.task_count = record.admitted_tasks;
        activity.schedule |= prior.omitted != 0 && !record.held();
        entered.extend_from_slice(&prior.entered);
        entered.sort();
        if entered.windows(2).any(|pair| pair.first() == pair.last()) {
            return Err(inconsistent());
        }
        managed.extend_from_slice(&prior.managed);
        managed.sort_by(|left, right| left.task.cmp(&right.task));
    }
    Ok(WorkflowSnapshot {
        work_index: Some(derive(record)?),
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
        reserved_receipts: controls,
        entered_invocations: entered,
        managed_executions: managed,
        activity,
        unentered_output_bytes: unentered,
        open_outputs,
    })
}

fn inconsistent() -> RuntimeError {
    RuntimeError::InvalidHistory(
        "workflow work index disagrees with its guarded task evidence".into(),
    )
}
