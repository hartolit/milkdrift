//! Scheduling reads the live identities and their unsatisfied predicates. Execution
//! still checks each selected row and its producers before freezing a start.
//! Edits can rebuild affected readiness and corrective accounts while retaining
//! obligations outside their guarded selection.
#![deny(clippy::arithmetic_side_effects)]

mod closed;
mod fanout;
mod historical;
mod load;
mod obligations;
mod queue;
mod window;

use super::{
    ModelAdmission, ProofScope, TASK_OUTPUT_BYTES, TaskId, TaskInputValue, TaskRecord, TaskState,
    WorkflowId, WorkflowRecord, WorkflowSnapshot, activity, capacity, checked_document,
    inputs::Readiness, policy, reserved_controls,
};
use crate::RuntimeError;
use milkdrift_blueprint::MAX_LIVE_WORKFLOW_TASKS;
use milkdrift_capability::InvocationId;
use milkdrift_persistence::{PersistenceError, WorkflowActivity, WorkflowLoad};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound;

pub(super) use closed::{lineage_changes, select_origins};
pub(super) use historical::{derive_historical, reconstruct_previous};
use obligations::Settled;
pub(super) use obligations::{outstanding_failures, prepare_edit, workflow_state};
pub use window::WorkflowCapacity;

/// Every save from a single selection is relative to the same original
/// generation. A tick may commit several starts, including an intervening
/// clock observation. Never add those deltas to an already updated total.
#[derive(Clone, Debug)]
pub(super) struct Baseline {
    index: WorkIndex,
    // The metadata and selected rows came from this same generation.
    // A task is released only after the last runtime pin disappears.
    pins: BTreeSet<TaskId>,
    generation: u64,
    // Selected rows whose original lineage and settlement are still in the
    // index. An edit takes affected rows out before processing the batch.
    covered: BTreeSet<TaskId>,
    // Settled roots on selected correction paths. An outstanding root had
    // no separate proof. A closed root can have an explicit zero count.
    settled_origins: BTreeMap<TaskId, Option<u32>>,
    omitted: u32,
    pub(super) omitted_planners: u32,
    reserved: u64,
}

impl Baseline {
    // A reviewer can propose adoption for one particular blocked output.
    // The guarded index already knows the affected IDs and versions. Do
    // not open a consumer's definition or expose its other dependencies.
    pub(super) fn blocked_consumers<'a>(
        &'a self,
        original: &'a TaskId,
        output: &'a str,
        direction: Option<&'a super::Steering>,
    ) -> impl Iterator<Item = (&'a TaskId, u64)> {
        self.index.live.iter().filter_map(move |(id, work)| {
            if direction.is_some_and(|s| !s.permits_indexed(id, work.direction)) {
                return None;
            }
            let Stage::Queued {
                version, readiness, ..
            } = &work.stage
            else {
                return None;
            };
            readiness
                .required_outputs()
                .any(|pair| pair == (original, output))
                .then_some((id, *version))
        })
    }

    pub(super) fn has_expired(&self) -> bool {
        self.index.settled.expired != 0
    }

    pub(super) fn assessable(&self, id: &TaskId) -> bool {
        self.index.pending.contains(id)
    }

    // A replacement may change readiness even for tasks outside this edit.
    pub(super) fn rebind_inputs(&mut self, inputs: &BTreeMap<String, TaskInputValue>) {
        self.index
            .rebind_inputs(inputs, self.generation.saturating_add(1));
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WorkIndex {
    live: BTreeMap<TaskId, Work>,
    settled: Settled,
    pub(super) pending: BTreeSet<TaskId>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    assessment_due: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    fanout: Option<fanout::Fanout>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Work {
    // A bounded projection over live tasks only. Older permissions remain
    // attached to the original decision and need no queue rewrite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    direction: Option<u64>,
    /// Omit the identity when the task itself begins its corrective lineage.
    #[serde(skip_serializing_if = "Option::is_none")]
    root: Option<TaskId>,
    stage: Stage,
    // The generation that made this task eligible. Initial and converted
    // queues share one oldest position, with ties broken by task identity.
    #[serde(skip_serializing_if = "Option::is_none")]
    ready_since: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    busy: Option<queue::Contention>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason_bytes: Option<u32>,
    // Absent only when checking an earlier physical layout.
    #[serde(skip_serializing_if = "Option::is_none")]
    charge: Option<load::TaskCharge>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Stage {
    Queued {
        version: u64,
        required: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        planner: bool,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        peer_due: Option<milkdrift_persistence::TimestampMillis>,
    },
}

fn slot_count(additional: usize, occupied: u32) -> Option<u32> {
    u32::try_from(additional)
        .ok()?
        .checked_add(occupied)
        .filter(|count| *count <= MAX_LIVE_WORKFLOW_TASKS)
}

impl WorkIndex {
    fn task_count(&self) -> Result<u32, RuntimeError> {
        slot_count(self.live.len(), 0)
            .and_then(|count| count.checked_add(self.settled.count))
            .ok_or_else(inconsistent)
    }

    fn settled_sources(&self, admissions: &BTreeMap<TaskId, ModelAdmission>) -> usize {
        admissions
            .iter()
            .filter(|(id, entry)| entry.status.blocks_completion() && !self.live.contains_key(*id))
            .count()
    }

    // Reserve room for a response before the task can start. Publication
    // and settlement can then transfer that slot to a pending proposal.
    // Even a rejection with no automatic feedback keeps its slot until closed.
    fn check_capacity(
        &self,
        admissions: &BTreeMap<TaskId, ModelAdmission>,
    ) -> Result<(), RuntimeError> {
        let live = slot_count(self.live.len(), 0).ok_or_else(|| PersistenceError::Bounds {
            location: "workflow.live",
            reason: format!("workflow exceeds the limit of {MAX_LIVE_WORKFLOW_TASKS} live tasks"),
        })?;
        if slot_count(self.settled_sources(admissions), live).is_none() {
            return Err(PersistenceError::Bounds {
                location: "workflow.admissions",
                reason: format!(
                    "live tasks and open proposals exceed the combined limit of {MAX_LIVE_WORKFLOW_TASKS}. Settle tasks or close proposals before adding work"
                ),
            }
            .into());
        }
        Ok(())
    }

    pub(super) fn read(snapshot: &WorkflowSnapshot) -> Result<Self, RuntimeError> {
        if snapshot.load.is_none() {
            return Err(inconsistent());
        }
        let decision = snapshot
            .document
            .get("decision_generation")
            .and_then(Value::as_u64)
            .ok_or_else(inconsistent)?;
        let index = Self::at_decision(snapshot, decision)?;
        index.check_outstanding()?;
        Ok(index)
    }

    fn at_decision(snapshot: &WorkflowSnapshot, decision: u64) -> Result<Self, RuntimeError> {
        let value = snapshot.work_index.as_ref().ok_or_else(inconsistent)?;
        // Check the raw map before allocating a second copy keyed by
        // TaskId. Each producer can leave at most one continuation.
        if value
            .pointer("/0/fanout/pages")
            .and_then(Value::as_object)
            .is_some_and(|pages| {
                u32::try_from(pages.len()).map_or(true, |n| n > snapshot.activity.task_count)
            })
        {
            return Err(inconsistent());
        }
        let (index, digest): (Self, String) =
            Deserialize::deserialize(value).map_err(|_| inconsistent())?;
        index.settled.check_counts()?;
        index.check_queue(snapshot)?;
        index.check_fanout(snapshot)?;
        if !(1..=snapshot.generation).contains(&decision)
            || index
                .live
                .values()
                .any(|work| work.charge.is_some() != snapshot.load.is_some())
            || digest != index_digest(&index, &snapshot.workflow, decision, snapshot.load)?
            || index.task_count()? != snapshot.activity.task_count
            || index.settled.expired != snapshot.activity.expired_tasks
            || index.pending.is_empty() && !index.assessment_due && snapshot.activity.assess
            || snapshot.activity.cancel && index.requested_stops(None).next().is_none()
        {
            return Err(inconsistent());
        }
        Ok(index)
    }

    pub(super) fn live_ids(&self) -> impl Iterator<Item = &TaskId> {
        self.live.keys()
    }

    pub(super) fn open(&self) -> impl Iterator<Item = &TaskId> {
        self.live
            .iter()
            .filter_map(|(id, work)| matches!(work.stage, Stage::Frozen { .. }).then_some(id))
    }

    // Acknowledged stops can remain open. The task row owns that evidence.
    pub(super) fn requested_stops(
        &self,
        from: Option<&TaskId>,
    ) -> impl Iterator<Item = (&TaskId, &InvocationId)> {
        let bounds = (
            from.map_or(Bound::Unbounded, Bound::Included),
            Bound::Unbounded,
        );
        self.live
            .range::<TaskId, _>(bounds)
            .filter_map(|(id, work)| match &work.stage {
                Stage::Frozen {
                    invocation,
                    stop_requested: true,
                    ..
                } => Some((id, invocation)),
                _ => None,
            })
    }

    pub(super) fn attach(
        self,
        record: &mut WorkflowRecord,
        snapshot: &WorkflowSnapshot,
    ) -> Result<(), RuntimeError> {
        let mut omitted = 0_u32;
        let mut omitted_planners = 0_u32;
        let mut reserved = 0_u64;
        for (id, work) in &self.live {
            if !record.tasks.contains_key(id) {
                let Stage::Queued {
                    reserved: bytes,
                    planner,
                    ..
                } = work.stage
                else {
                    return Err(inconsistent());
                };
                omitted = omitted.checked_add(1).ok_or_else(inconsistent)?;
                omitted_planners = omitted_planners
                    .checked_add(u32::from(planner))
                    .ok_or_else(inconsistent)?;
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
        record.tasks.baseline = Some(Box::new(Baseline {
            index: self,
            pins: record.retention_pins().cloned().collect(),
            generation: snapshot.generation,
            covered: record.tasks.keys().cloned().collect(),
            settled_origins: BTreeMap::new(),
            omitted,
            omitted_planners,
            reserved,
        }));
        // Of the live tasks, only unfrozen queued work may be absent. All
        // open invocation proofs must follow directly from the selected rows.
        let (mut checked, closed) = project(record, ProofScope::Open)?;
        if snapshot.activity.wakes.is_none() {
            let old = scheduling_credit(&checked)?;
            checked.activity.wakes = None;
            let current = scheduling_credit(&checked)?;
            adjust_credit(&mut checked, old, current)?;
        }
        if !closed.is_empty()
            || checked.work_index != snapshot.work_index
            || checked.load != snapshot.load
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

impl WorkflowRecord {
    pub(super) fn released_pins(&self) -> BTreeSet<TaskId> {
        let Some(prior) = self.tasks.baseline.as_deref() else {
            return BTreeSet::new();
        };
        let mut released = prior.pins.clone();
        for id in self.retention_pins() {
            released.remove(id);
        }
        released
    }

    pub(super) fn accept_fanout(&mut self, updated: WorkIndex) -> Result<(), RuntimeError> {
        self.tasks.baseline.as_mut().ok_or_else(inconsistent)?.index = updated;
        Ok(())
    }

    // A worker or planner has only a selection of rows. The index covers the
    // whole inventory at that generation, before any changes in this batch.
    pub(super) fn indexed_task_count(&self) -> Result<u32, RuntimeError> {
        self.tasks
            .baseline
            .as_ref()
            .ok_or_else(inconsistent)?
            .index
            .task_count()
    }
}

// Detect a stale or damaged index before trusting even the absence of a
// candidate. Binding to the decision also covers same-size queue edits.
fn index_digest(
    index: &impl Serialize,
    id: &WorkflowId,
    decision: u64,
    load: Option<WorkflowLoad>,
) -> Result<String, RuntimeError> {
    let bytes = match load {
        Some(active) => serde_json::to_vec(&(id, decision, index, active))?,
        None => serde_json::to_vec(&(id, decision, index))?,
    };
    Ok(blake3::hash(&bytes).to_string())
}

fn encode(
    index: &impl Serialize,
    id: &WorkflowId,
    decision: u64,
    load: Option<WorkflowLoad>,
) -> Result<Value, RuntimeError> {
    Ok(serde_json::to_value((
        index,
        index_digest(index, id, decision, load)?,
    ))?)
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
            peer_due: task.peer_due(),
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
        Readiness::indexed(&record.tasks, &record.inputs, task, |source| {
            record
                .tasks
                .baseline
                .as_ref()
                .is_some_and(|prior| prior.index.deferred(task, source))
        })
        .map_err(RuntimeError::InvalidHistory)?
    } else {
        let Stage::Queued {
            readiness, version, ..
        } = &prior.ok_or_else(inconsistent)?.stage
        else {
            return Err(inconsistent());
        };
        // A revision or redirect can introduce predicates absent from the
        // old readiness. It needs all direct producers before it can commit.
        if *version != task.version {
            return Err(inconsistent());
        }
        readiness.clone()
    };
    Ok(Stage::Queued {
        version: task.version,
        required: task.definition.required,
        planner: task.definition.actions.is_some(),
        reserved: capacity::reservation(task, true)?,
        readiness,
        reason_digest: task.reason.as_deref().map(reason_hash),
    })
}

pub(super) struct Reconstruction {
    pub(super) work_index: Value,
    pub(super) load: WorkflowLoad,
    pub(super) closed_lineages: BTreeMap<TaskId, u32>,
}

pub(super) fn reconstruct(
    record: &WorkflowRecord,
    snapshot: &WorkflowSnapshot,
) -> Result<Reconstruction, RuntimeError> {
    let mut index = reconstructed(record, snapshot)?;
    let closed_lineages = index.close_lineages(record)?;
    let load = index.load(record)?;
    let work_index = encode(&index, &record.id, record.decision_generation, Some(load))?;
    Ok(Reconstruction {
        work_index,
        load,
        closed_lineages,
    })
}

// Task rows prove current predicates. Only the index records when a
// predicate became true or an executor last refused capacity.
fn reconstructed(
    record: &WorkflowRecord,
    snapshot: &WorkflowSnapshot,
) -> Result<WorkIndex, RuntimeError> {
    let mut index = build(record)?;
    if snapshot.work_index.is_some()
        && snapshot.activity.wakes.is_some()
        && record.schema_version >= 7
    {
        let prior = WorkIndex::at_decision(snapshot, record.decision_generation)?;
        index.restore_fanout(record, &prior)?;
        for (id, work) in &mut index.live {
            if let Some(saved) = prior.live.get(id) {
                work.ready_since = saved.ready_since;
                work.busy = saved.busy;
            }
        }
        index.check_queue(snapshot)?;
        index.check_fanout(snapshot)?;
    }
    Ok(index)
}

pub(super) fn checked_activity(
    record: &WorkflowRecord,
    snapshot: &WorkflowSnapshot,
) -> Result<WorkflowActivity, RuntimeError> {
    let mut result = activity(record)?;
    if snapshot.activity.wakes.is_some() {
        result.wakes = Some(reconstructed(record, snapshot)?.wakes(record, result.active_starts)?);
    }
    Ok(result)
}

fn build(record: &WorkflowRecord) -> Result<WorkIndex, RuntimeError> {
    let baseline = record.tasks.baseline.as_deref();
    let mut live = BTreeMap::new();
    if let Some(prior) = baseline {
        for (id, work) in &prior.index.live {
            if !record.tasks.contains_key(id) {
                if !matches!(work.stage, Stage::Queued { .. }) {
                    return Err(inconsistent());
                }
                live.insert(id.clone(), work.clone());
            }
        }
    }
    for (id, task) in &record.tasks {
        if task.state.is_settled() {
            continue;
        }
        let prior = baseline.and_then(|baseline| baseline.index.live.get(id));
        let root = if task.definition.corrective_of.is_some() {
            Some(obligations::root(record, id)?)
        } else {
            None
        };
        let stage = stage(record, task, prior)?;
        let mut work = Work {
            direction: record.steering.as_ref().and_then(|s| s.permission(task)),
            root,
            charge: Some(load::TaskCharge::for_task(task, &stage)?),
            stage,
            ready_since: None,
            busy: None,
            reason_bytes: task
                .reason
                .as_ref()
                .map(|reason| {
                    u32::try_from(serde_json::to_vec(reason)?.len()).map_err(|_| inconsistent())
                })
                .transpose()?,
        };
        if baseline.is_some() {
            work.inherit_position(prior, record.generation);
        }
        live.insert(id.clone(), work);
    }
    let mut index = WorkIndex {
        live,
        settled: Settled::from_record(record)?,
        pending: record.assessment_candidates().cloned().collect(),
        assessment_due: record.assessment_due(),
        fanout: None,
    };
    index.queue_settlements(record);
    // This includes omitted queued tasks and sees any acceptance, repair or
    // dismissal in the batch that also adds replacement tasks.
    index.check_capacity(&record.admissions)?;
    if u64::from(index.task_count()?).checked_add(index.settled.expired)
        != Some(record.admitted_tasks)
    {
        return Err(inconsistent());
    }
    Ok(index)
}

pub(super) fn rebind(
    snapshot: &mut WorkflowSnapshot,
    record: &WorkflowRecord,
    previous_decision: u64,
) -> Result<(), RuntimeError> {
    let mut index = WorkIndex::at_decision(snapshot, previous_decision)?;
    index.check_outstanding()?;
    let prior = index.schedule_reservation(snapshot)?;
    index.rebind_inputs(&record.inputs, record.generation);
    if let Some(wakes) = &mut snapshot.activity.wakes {
        // No clock changed. The previous projection still owns the deadline.
        wakes.schedule = index.schedule(record, snapshot.activity.active_starts);
    }
    index.write_selection(record, snapshot, prior)
}

impl WorkIndex {
    pub(super) fn protects(&self, id: &TaskId) -> bool {
        self.live.contains_key(id)
            || self.pending.contains(id)
            || self.settled.lineages.contains_key(id)
            || self
                .live
                .values()
                .any(|work| work.root.as_ref() == Some(id))
            || self.fanout_references(id)
    }

    pub(super) fn expire(
        mut self,
        record: &WorkflowRecord,
        snapshot: &mut WorkflowSnapshot,
    ) -> Result<(), RuntimeError> {
        let prior = self.schedule_reservation(snapshot)?;
        // The root stays closed and retains its exact failure count.
        self.settled.count = self.settled.count.checked_sub(1).ok_or_else(inconsistent)?;
        self.settled.expired = self
            .settled
            .expired
            .checked_add(1)
            .ok_or_else(inconsistent)?;
        self.settled.check_counts()?;
        snapshot.activity.task_count = self.task_count()?;
        snapshot.activity.expired_tasks = self.settled.expired;
        self.write_selection(record, snapshot, prior)
    }

    fn schedule_reservation(&self, snapshot: &WorkflowSnapshot) -> Result<u64, RuntimeError> {
        scheduling_credit(snapshot)?
            .checked_add(self.cursor_credit()?)
            .ok_or_else(inconsistent)
    }

    // Neither a binding replacement nor the collection of a settled root
    // changes the active load. Both advance the guarded cursor generation.
    fn write_selection(
        mut self,
        record: &WorkflowRecord,
        snapshot: &mut WorkflowSnapshot,
        prior: u64,
    ) -> Result<(), RuntimeError> {
        if snapshot.load != Some(self.load(record)?) {
            return Err(inconsistent());
        }
        self.guard_pages(record.generation);
        snapshot.work_index = Some(encode(
            &self,
            &snapshot.workflow,
            record.decision_generation,
            snapshot.load,
        )?);
        let current = self.schedule_reservation(snapshot)?;
        adjust_credit(snapshot, prior, current)
    }
}

fn scheduling_credit(snapshot: &WorkflowSnapshot) -> Result<u64, RuntimeError> {
    capacity::scheduling::credit(
        snapshot.work_index.as_ref().ok_or_else(inconsistent)?,
        &snapshot.activity,
    )
}

fn adjust_credit(
    snapshot: &mut WorkflowSnapshot,
    prior: u64,
    current: u64,
) -> Result<(), RuntimeError> {
    snapshot.reserved_bytes = snapshot
        .reserved_bytes
        .checked_sub(prior)
        .and_then(|bytes| bytes.checked_add(current))
        .ok_or_else(inconsistent)?;
    Ok(())
}

pub(super) fn remaining_for_check(
    record: &WorkflowRecord,
    snapshot: &WorkflowSnapshot,
    include_lineages: bool,
) -> Result<u64, RuntimeError> {
    let index = WorkIndex::at_decision(snapshot, record.decision_generation)?;
    let credit = scheduling_credit(snapshot)?;
    let lineages = if include_lineages {
        index.lineage_credit()?
    } else {
        0
    };
    capacity::remaining(record)?
        .checked_add(index.cursor_credit()?)
        .and_then(|bytes| bytes.checked_add(lineages))
        .and_then(|bytes| bytes.checked_add(credit))
        .ok_or_else(inconsistent)
}

pub(super) fn project(
    record: &WorkflowRecord,
    scope: ProofScope,
) -> Result<(WorkflowSnapshot, BTreeMap<TaskId, u32>), RuntimeError> {
    let historical = matches!(scope, ProofScope::Historical);
    let proofs = scope.project(record)?;
    let mut unentered = proofs.unentered_bytes;
    let (mut reserved_bytes, mut controls) = if historical {
        (
            capacity::remaining_for_format(record, true)?,
            reserved_controls(record)?,
        )
    } else {
        (capacity::remaining(record)?, capacity::controls(record)?)
    };
    let mut activity = activity(record)?;
    let mut index = build(record)?;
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
        activity.task_count = index.task_count()?;
        activity.expired_tasks = index.settled.expired;
        activity.schedule |= prior.omitted != 0 && !record.held();
    }
    let (load, closed) = if historical {
        index.previous_fields(record)?;
        (None, BTreeMap::new())
    } else {
        let closed = index.close_lineages(record)?;
        activity.wakes = Some(index.wakes(record, activity.active_starts)?);
        (Some(index.load(record)?), closed)
    };
    let work_index = encode(&index, &record.id, record.decision_generation, load)?;
    if !historical {
        let credit = capacity::scheduling::credit(&work_index, &activity)?;
        let lineages = index.lineage_credit()?;
        reserved_bytes = reserved_bytes
            .checked_add(index.cursor_credit()?)
            .and_then(|bytes| bytes.checked_add(lineages))
            .and_then(|bytes| bytes.checked_add(credit))
            .ok_or_else(inconsistent)?;
    }
    let snapshot = WorkflowSnapshot {
        load,
        work_index: Some(work_index),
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
        entered_invocations: proofs.entered,
        managed_executions: proofs.managed,
        activity,
        unentered_output_bytes: unentered,
        open_outputs: proofs.open_outputs,
    };
    Ok((snapshot, closed))
}

fn inconsistent() -> RuntimeError {
    RuntimeError::InvalidHistory(
        "workflow work index disagrees with its guarded task evidence".into(),
    )
}

#[test]
fn live_limit_includes_unselected_work_but_excludes_settled_rows()
-> Result<(), Box<dyn std::error::Error>> {
    assert_eq!(slot_count(1, 4095), Some(4096));
    assert_eq!(slot_count(2, 4095), None);
    assert_eq!(slot_count(1, u32::MAX), None);

    let mut index = WorkIndex {
        live: BTreeMap::from([(
            TaskId::new("unresolved")?,
            Work {
                direction: None,
                root: None,
                charge: None,
                reason_bytes: None,
                ready_since: None,
                busy: None,
                stage: Stage::Frozen {
                    invocation: InvocationId::new("invocation")?,
                    state: TaskState::Uncertain,
                    stop_requested: true,
                    accounted_at: Some(1),
                    peer_due: None,
                },
            },
        )]),
        settled: Settled {
            count: 4096,
            ..Settled::default()
        },
        pending: BTreeSet::new(),
        assessment_due: false,
        fanout: None,
    };
    assert_eq!(index.task_count()?, 4097);
    index.settled.count = u32::MAX;
    assert!(matches!(
        index.task_count(),
        Err(RuntimeError::InvalidHistory(_))
    ));
    Ok(())
}

#[test]
fn publication_and_settlement_share_the_source_slot_until_a_decision_closes_it()
-> Result<(), Box<dyn std::error::Error>> {
    use super::ModelAdmissionStatus::{Accepted, Dismissed, Pending, Rejected, Repaired};

    let queued = Work {
        direction: None,
        root: None,
        charge: None,
        reason_bytes: None,
        ready_since: None,
        busy: None,
        stage: Stage::Queued {
            version: 1,
            required: true,
            planner: false,
            reserved: 1,
            readiness: Readiness::default(),
            reason_digest: None,
        },
    };
    let source = TaskId::new("planner")?;
    let mut index = WorkIndex {
        live: BTreeMap::from([
            (TaskId::new("waiting")?, queued.clone()),
            (
                source.clone(),
                Work {
                    direction: None,
                    root: None,
                    charge: None,
                    reason_bytes: None,
                    ready_since: None,
                    busy: None,
                    stage: Stage::Frozen {
                        invocation: InvocationId::new("planner-invocation")?,
                        state: TaskState::Uncertain,
                        stop_requested: false,
                        accounted_at: Some(1),
                        peer_due: None,
                    },
                },
            ),
        ]),
        settled: Settled {
            count: 4094,
            non_stopped: true,
            ..Settled::default()
        },
        pending: BTreeSet::new(),
        assessment_due: false,
        fanout: None,
    };
    // Test the row bound independently of the often tighter byte
    // reservation for reports and frozen inputs.
    let mut full = index.clone();
    for number in 2..4096 {
        full.live
            .insert(TaskId::new(format!("task-{number}"))?, queued.clone());
    }
    full.check_capacity(&BTreeMap::new())?;
    full.live.insert(TaskId::new("overflow")?, queued.clone());
    assert!(matches!(
        full.check_capacity(&BTreeMap::new()),
        Err(RuntimeError::Persistence(PersistenceError::Bounds {
            location: "workflow.live",
            ..
        }))
    ));
    let pending = ModelAdmission {
        response: None,
        expected_generation: 1,
        status: Pending,
        reason: None,
        repair_allowed: false,
        receipt_key: None,
        aliases: BTreeMap::new(),
    };
    let mut admissions = BTreeMap::new();
    for number in 0..4094 {
        admissions.insert(
            TaskId::new(format!("review-{number}"))?,
            ModelAdmission {
                status: Rejected,
                reason: Some("review required".into()),
                ..pending.clone()
            },
        );
    }
    // Nothing is available for automatic assessment. All 4,096 slots
    // are still occupied, both before and after the planner's response.
    index.check_capacity(&admissions)?;
    admissions.insert(source.clone(), pending);
    index.check_capacity(&admissions)?;
    index.live.remove(&source);
    index.settled.count = 4095;
    index.pending.insert(source.clone());
    index.check_capacity(&admissions)?;

    index.live.insert(TaskId::new("replacement")?, queued);
    assert!(matches!(
        index.check_capacity(&admissions),
        Err(RuntimeError::Persistence(PersistenceError::Bounds {
            location: "workflow.admissions",
            ..
        }))
    ));
    for status in [Accepted, Repaired, Dismissed] {
        admissions.get_mut(&source).ok_or("missing source")?.status = status;
        index.check_capacity(&admissions)?;
    }
    assert_eq!(index.task_count()?, 4097);
    Ok(())
}
