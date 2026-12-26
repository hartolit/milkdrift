//! A terminal task can commit just before its worker loses the reply or fails
//! to release a host claim. Keep the exact dispatch pending until the host
//! confirms cleanup. Even an empty set has a checked row at this generation.

use super::{Accounting, add, bounds, headers, references, replace, rows, workspace};
use crate::{
    RedbStore, error,
    fault::FaultPoint,
    json,
    schema::{TASK_ACCOUNTING, TASK_HEADERS, TASK_SETTLEMENTS},
};
use milkdrift_blueprint::{MAX_LIVE_WORKFLOW_TASKS, TaskId, WorkflowId};
use milkdrift_capability::InvocationId;
use milkdrift_persistence::{AttemptId, PersistenceError, WorkflowSettlement, WorkflowSnapshot};
use redb::{ReadTransaction, ReadableTable, WriteTransaction};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Bound,
};

const FAMILY: &str = "workflow settlements";

#[cfg(test)]
mod tests;

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Dispatch {
    attempt: AttemptId,
    invocation: InvocationId,
}

pub(super) fn count(
    read: &ReadTransaction,
    workflow: &WorkflowId,
    generation: u64,
) -> Result<u32, PersistenceError> {
    let (pending, _) = Pending::read(read, workflow, generation)?;
    u32::try_from(pending.len()).map_err(|_| invalid())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Pending {
    workflow: WorkflowId,
    generation: u64,
    tasks: BTreeMap<TaskId, Dispatch>,
}

fn invalid() -> PersistenceError {
    error::corruption("workflow settlement index differs from its guarded dispatch")
}

fn full() -> PersistenceError {
    bounds(&format!(
        "live tasks and pending executor releases exceed {MAX_LIVE_WORKFLOW_TASKS} slots. Finish executor cleanup before adding work"
    ))
}

// Task rows keep the settlement time and state. The immutable start owns
// the attempt and invocation. A queued or uncertain start has no end time.
fn settled(
    workflow: &WorkflowId,
    task: &TaskId,
    document: &Value,
) -> Result<Option<Dispatch>, PersistenceError> {
    let Some(frozen) = document.get("frozen").filter(|start| !start.is_null()) else {
        return Ok(None);
    };
    let terminal = matches!(
        document.get("state").and_then(Value::as_str),
        Some("completed" | "stopped" | "failed")
    );
    let Some(end) = document.get("ended_at").filter(|value| !value.is_null()) else {
        return if terminal { Err(invalid()) } else { Ok(None) };
    };
    let dispatch = frozen.get("dispatch").ok_or_else(invalid)?;
    if !terminal
        || !end.is_u64()
        || document.get("version").is_none()
        || dispatch.get("run").and_then(Value::as_str) != Some(workflow.as_str())
        || dispatch.get("node").and_then(Value::as_str) != Some(task.as_str())
    {
        return Err(invalid());
    }
    let id = |pointer| {
        dispatch
            .pointer(pointer)
            .and_then(Value::as_str)
            .ok_or_else(invalid)
    };
    Ok(Some(Dispatch {
        attempt: AttemptId::new(id("/attempt")?).map_err(|_| invalid())?,
        invocation: InvocationId::new(id("/request/invocation")?).map_err(|_| invalid())?,
    }))
}

impl Pending {
    fn empty(snapshot: &WorkflowSnapshot) -> Self {
        Self {
            workflow: snapshot.workflow.clone(),
            generation: snapshot.generation,
            tasks: BTreeMap::new(),
        }
    }

    fn validate(&self) -> Result<(), PersistenceError> {
        let mut attempts = BTreeSet::new();
        let mut invocations = BTreeSet::new();
        if self.generation == 0
            || self.tasks.len() as u64 > u64::from(MAX_LIVE_WORKFLOW_TASKS)
            || self.tasks.values().any(|dispatch| {
                !attempts.insert(&dispatch.attempt) || !invocations.insert(&dispatch.invocation)
            })
        {
            return Err(invalid());
        }
        Ok(())
    }

    // Every unfinished task may need cleanup, even if it stops before
    // entry. Settlement transfers its slot to the pending set until the
    // executor replies. Older entry lists also include closed producers.
    fn require_room(&self, snapshot: &WorkflowSnapshot) -> Result<(), PersistenceError> {
        let unentered = workspace::checked_unentered_count(snapshot)?;
        let live = add(unentered, snapshot.open_outputs.len() as u64)?;
        if add(live, self.tasks.len() as u64)? > u64::from(MAX_LIVE_WORKFLOW_TASKS) {
            return Err(full());
        }
        Ok(())
    }

    pub(super) fn len(&self) -> usize {
        self.tasks.len()
    }

    pub(super) fn decode(
        bytes: &[u8],
        workflow: &WorkflowId,
        generation: u64,
    ) -> Result<Self, PersistenceError> {
        let pending: Self = json::decode(bytes, FAMILY)?;
        if pending.workflow != *workflow || pending.generation != generation {
            return Err(invalid());
        }
        pending.validate()?;
        Ok(pending)
    }

    pub(super) fn contains(&self, task: &TaskId) -> bool {
        self.tasks.contains_key(task)
    }

    pub(super) fn read(
        read: &ReadTransaction,
        workflow: &WorkflowId,
        generation: u64,
    ) -> Result<(Self, u64), PersistenceError> {
        let table = read.open_table(TASK_SETTLEMENTS).map_err(error::redb)?;
        let bytes = table
            .get(workflow.as_str())
            .map_err(error::redb)?
            .ok_or_else(invalid)?;
        Ok((
            Self::decode(bytes.value(), workflow, generation)?,
            bytes.value().len() as u64,
        ))
    }

    pub(super) fn begin(
        write: &WriteTransaction,
        old: Option<&WorkflowSnapshot>,
        next: &WorkflowSnapshot,
    ) -> Result<Self, PersistenceError> {
        let table = write.open_table(TASK_SETTLEMENTS).map_err(error::redb)?;
        let prior = table.get(next.workflow.as_str()).map_err(error::redb)?;
        match (old, prior) {
            (None, None) => Ok(Self::empty(next)),
            (Some(old), Some(bytes)) => {
                let mut pending = Self::decode(bytes.value(), &old.workflow, old.generation)?;
                pending.require_room(old).map_err(|_| invalid())?;
                pending.generation = next.generation;
                Ok(pending)
            }
            _ => Err(invalid()),
        }
    }

    pub(super) fn observe(
        &mut self,
        task: &TaskId,
        previous: Option<&Value>,
        next: &Value,
    ) -> Result<(), PersistenceError> {
        let dispatch = settled(&self.workflow, task, next)?;
        if let Some(old) =
            previous.filter(|row| row.get("ended_at").is_some_and(|end| !end.is_null()))
        {
            // A correction may update other fields after cleanup. Never recreate
            // an acknowledged obligation or allow a task to settle twice.
            if old.get("ended_at") != next.get("ended_at")
                || old.get("state") != next.get("state")
                || old.get("frozen").is_some_and(|start| !start.is_null()) != dispatch.is_some()
                || self
                    .tasks
                    .get(task)
                    .is_some_and(|saved| Some(saved) != dispatch.as_ref())
            {
                return Err(invalid());
            }
        } else if self.tasks.contains_key(task) {
            return Err(invalid());
        } else if let Some(dispatch) = dispatch {
            if self.tasks.len() as u64 >= u64::from(MAX_LIVE_WORKFLOW_TASKS) {
                return Err(full());
            }
            self.tasks.insert(task.clone(), dispatch);
        }
        Ok(())
    }

    pub(super) fn save(
        &self,
        write: &WriteTransaction,
        history: u64,
        snapshot: &WorkflowSnapshot,
    ) -> Result<u64, PersistenceError> {
        self.require_room(snapshot)?;
        self.persist(write, history)
    }

    fn persist(&self, write: &WriteTransaction, history: u64) -> Result<u64, PersistenceError> {
        self.validate()?;
        let bytes = json::encode(self, FAMILY)?;
        let mut table = write.open_table(TASK_SETTLEMENTS).map_err(error::redb)?;
        let prior = table
            .insert(self.workflow.as_str(), bytes.as_slice())
            .map_err(error::redb)?;
        let old = prior.map_or(0, |row| row.value().len() as u64);
        replace(history, old, bytes.len() as u64)
    }

    fn dispatch(
        &self,
        read: &ReadTransaction,
        task: &TaskId,
    ) -> Result<Dispatch, PersistenceError> {
        let Some(document) = rows::get(read, &self.workflow, self.generation, task)? else {
            // A lost acknowledgement can be retried after collection. A
            // pending release, however, must still have its full dispatch.
            if self.contains(task) {
                return Err(invalid());
            }
            let compact = super::retention::get(read, &self.workflow, self.generation, task)?
                .ok_or_else(invalid)?;
            let field = |key| {
                compact
                    .pointer(key)
                    .and_then(Value::as_str)
                    .ok_or_else(invalid)
            };
            return Ok(Dispatch {
                attempt: AttemptId::new(field("/start/attempt")?).map_err(|_| invalid())?,
                invocation: InvocationId::new(field("/start/invocation")?)
                    .map_err(|_| invalid())?,
            });
        };
        let actual = settled(&self.workflow, task, &document)?.ok_or_else(invalid)?;
        if self.tasks.get(task).is_some_and(|saved| *saved != actual) {
            return Err(invalid());
        }
        Ok(actual)
    }
}

pub(super) fn page(
    read: &ReadTransaction,
    workflow: &WorkflowId,
    generation: u64,
    after: Option<&TaskId>,
    limit: u16,
) -> Result<Vec<WorkflowSettlement>, PersistenceError> {
    if !(1..=200).contains(&limit) {
        return Err(bounds("settlement page must contain 1..=200 records"));
    }
    rows::guard(read, workflow, generation)?;
    let (pending, _) = Pending::read(read, workflow, generation)?;
    let range = (
        after.map_or(Bound::Unbounded, Bound::Excluded),
        Bound::Unbounded,
    );
    Ok(pending
        .tasks
        .range::<TaskId, _>(range)
        .take(usize::from(limit))
        .map(|(task, dispatch)| WorkflowSettlement {
            workflow: workflow.clone(),
            task: task.clone(),
            attempt: dispatch.attempt.clone(),
            invocation: dispatch.invocation.clone(),
        })
        .collect())
}

pub(super) fn acknowledge(
    store: &RedbStore,
    settlement: &WorkflowSettlement,
) -> Result<(), PersistenceError> {
    // Take the writer first. The evidence and the row to update must belong
    // to the same committed generation, even if a later edit already won.
    let write = store.database().begin_write().map_err(error::redb)?;
    let read = store.database().begin_read().map_err(error::redb)?;
    let workflow = &settlement.workflow;
    let heads = read.open_table(TASK_HEADERS).map_err(error::redb)?;
    let header = heads
        .get(workflow.as_str())
        .map_err(error::redb)?
        .ok_or_else(invalid)?;
    let generation = headers::decode(workflow.as_str(), header.value())?.generation;
    let (mut pending, _) = Pending::read(&read, workflow, generation)?;
    let actual = pending.dispatch(&read, &settlement.task)?;
    if actual.attempt != settlement.attempt || actual.invocation != settlement.invocation {
        return Err(invalid());
    }
    if pending.tasks.remove(&settlement.task).is_none() {
        return Ok(());
    }
    let mut table = write.open_table(TASK_ACCOUNTING).map_err(error::redb)?;
    let mut totals: Accounting = json::decode(
        table
            .get("global")
            .map_err(error::redb)?
            .ok_or_else(invalid)?
            .value(),
        "task accounting",
    )?;
    totals.verified_load(
        &read
            .open_table(crate::schema::METADATA)
            .map_err(error::redb)?,
    )?;
    let history = pending.persist(&write, totals.history_bytes)?;
    super::wakes::released(&write, workflow, generation, pending.tasks.len())?;
    super::expiry_queue::rearm(&write, workflow, generation, &settlement.task)?;
    if history >= totals.history_bytes {
        return Err(invalid());
    }
    totals.history_bytes = history;
    totals.acknowledge_release()?;
    totals.write_load_check(&write)?;
    table
        .insert(
            "global",
            json::encode(&totals, "task accounting")?.as_slice(),
        )
        .map_err(error::redb)?;
    drop(table);
    store.faults.check(FaultPoint::BeforeSettlementAckCommit)?;
    write.commit().map_err(error::redb)?;
    store.faults.check(FaultPoint::AfterSettlementAckCommit)
}

pub(super) fn check(
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<u64, PersistenceError> {
    let (pending, bytes) = Pending::read(read, &snapshot.workflow, snapshot.generation)?;
    pending.require_room(snapshot).map_err(|_| invalid())?;
    for task in pending.tasks.keys() {
        pending.dispatch(read, task)?;
    }
    Ok(bytes)
}

// Earlier formats have no durable cleanup acknowledgments. Repeat the
// idempotent host release for every exact settled dispatch after activation.
fn historical(
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<Pending, PersistenceError> {
    let mut pending = Pending::empty(snapshot);
    references::visit(read, snapshot, |task, document| {
        pending.observe(task, None, document)
    })?;
    pending.require_room(snapshot).map_err(|_| invalid())?;
    Ok(pending)
}

pub(super) fn backfill(
    write: &WriteTransaction,
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<u64, PersistenceError> {
    historical(read, snapshot)?.persist(write, 0)
}

pub(super) fn check_backfill(
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<u64, PersistenceError> {
    let (pending, bytes) = Pending::read(read, &snapshot.workflow, snapshot.generation)?;
    if historical(read, snapshot)?.tasks != pending.tasks {
        return Err(invalid());
    }
    Ok(bytes)
}
