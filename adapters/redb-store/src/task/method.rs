//! An editable library and outstanding uses share a single catalog revision.
//! Only the workflow writer can consume a use. Once consumed, neither the
//! original receipt nor a local edit depends on today's library.
#![deny(clippy::arithmetic_side_effects)]

mod activation;
mod integrity;
mod parameters;

pub(super) use activation::{activate, guard_revision, release};
pub(crate) use integrity::validate;
pub(super) use parameters::guard_bindings;

use super::{add, expiry_queue, headers, receipt_key, references, rows};
use crate::{
    RedbStore, error,
    fault::FaultPoint,
    json,
    schema::{METHOD_CATALOG, METHOD_OPERATIONS, TASK_HEADERS, TASK_RECEIPTS},
};
use milkdrift_authority::ActorRef;
use milkdrift_blueprint::{TaskId, WorkflowId, method};
use milkdrift_persistence::{
    MAX_WORKFLOW_REQUEST_BYTES, PersistenceError, StorageFailureClass,
    method::{
        MAX_METHOD_CATALOG_BYTES, MAX_METHOD_HISTORY_BYTES, MAX_METHOD_OPERATIONS,
        MAX_METHOD_QUEUE_BYTES, MAX_METHOD_USES, MAX_METHODS, MethodActivation, MethodCatalog,
        MethodMutation, MethodOperation, MethodRecord, MethodStore, MethodUse,
    },
};
use redb::{ReadTransaction, ReadableTable, ReadableTableMetadata, WriteTransaction};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const LIBRARY: &str = "templates";
const WAITING: &str = "use:";
const ACCOUNT: &str = "history";
type Table<'a> = redb::Table<'a, &'static str, &'static [u8]>;
type Uses = BTreeMap<String, MethodUse>;

fn invalid() -> PersistenceError {
    error::corruption("method catalog, receipt history or task origins disagree")
}

fn bounds(reason: impl Into<String>) -> PersistenceError {
    PersistenceError::Bounds {
        location: "method",
        reason: reason.into(),
    }
}

fn full(reason: &str) -> PersistenceError {
    PersistenceError::Storage {
        class: StorageFailureClass::ResourceExhausted,
        message: reason.into(),
    }
}

fn charge(key: &str, bytes: &[u8]) -> Result<u64, PersistenceError> {
    add(key.len() as u64, bytes.len() as u64)
}

// A retired identity cannot become a different template or a second use.
// The workflow's receipt survives collection of the last local task.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Closed {
    Removed,
    Activated { generation: u64 },
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    revision: u64,
    operations: u64,
    bytes: u64,
    closed: BTreeMap<String, Closed>,
}

impl History {
    fn load(
        table: &impl ReadableTable<&'static str, &'static [u8]>,
    ) -> Result<Self, PersistenceError> {
        if table.is_empty().map_err(error::redb)? {
            return Ok(Self::default());
        }
        let row = table
            .get(ACCOUNT)
            .map_err(error::redb)?
            .ok_or_else(invalid)?;
        let saved: Self = json::decode(row.value(), "method history")?;
        if table.len().map_err(error::redb)? > add(2, MAX_METHOD_USES as u64)?
            || !(1..=MAX_METHOD_OPERATIONS as u64).contains(&saved.operations)
            || saved.closed.len() as u64 > saved.operations
            || add(saved.bytes, charge(ACCOUNT, row.value())?)? > MAX_METHOD_HISTORY_BYTES
        {
            return Err(invalid());
        }
        Ok(saved)
    }

    fn save(&self, table: &mut Table<'_>) -> Result<(), PersistenceError> {
        let bytes = json::encode(self, "method history")?;
        if add(self.bytes, charge(ACCOUNT, &bytes)?)? > MAX_METHOD_HISTORY_BYTES {
            return Err(full(
                "method receipts and retained copies fill the history allowance",
            ));
        }
        table
            .insert(ACCOUNT, bytes.as_slice())
            .map_err(error::redb)?;
        Ok(())
    }

    fn append(
        &mut self,
        table: &mut Table<'_>,
        key: &str,
        bytes: &[u8],
    ) -> Result<(), PersistenceError> {
        self.bytes = add(self.bytes, charge(key, bytes)?)?;
        if self.bytes > MAX_METHOD_HISTORY_BYTES {
            return Err(full(
                "method receipts and retained copies fill the history allowance",
            ));
        }
        if table.insert(key, bytes).map_err(error::redb)?.is_some() {
            return Err(invalid());
        }
        Ok(())
    }
}

fn queue_key(actor: &str, id: &str) -> Result<String, PersistenceError> {
    Ok(format!("{WAITING}{}", receipt_key(actor, id)?))
}

fn dequeue(table: &mut Table<'_>, entry: &MethodUse) -> Result<(), PersistenceError> {
    let key = queue_key(entry.actor.as_str(), &entry.id)?;
    if table.remove(key.as_str()).map_err(error::redb)?.is_none() {
        return Err(invalid());
    }
    Ok(())
}

fn catalog_room(queue_bytes: u64, library_bytes: usize) -> Result<(), PersistenceError> {
    if queue_bytes > MAX_METHOD_QUEUE_BYTES as u64 {
        return Err(full("queued method uses fill the waiting byte allowance"));
    }
    if add(queue_bytes, library_bytes as u64)? > MAX_METHOD_CATALOG_BYTES as u64 {
        return Err(full(
            "method templates and queued uses fill the catalog byte allowance",
        ));
    }
    Ok(())
}

// Keep each waiting use at the key reserved for its activation. Ordinary
// commands check just one address and expiry skips the library entirely.
fn waiting(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    library_bytes: usize,
) -> Result<Uses, PersistenceError> {
    let mut queued = Uses::new();
    let mut consumed = 0;
    for row in table.range(WAITING..).map_err(error::redb)? {
        let (key, bytes) = row.map_err(error::redb)?;
        consumed = add(consumed, charge(key.value(), bytes.value())?)?;
        catalog_room(consumed, library_bytes).map_err(|_| invalid())?;
        let entry: MethodUse = json::decode(bytes.value(), "queued method use")?;
        if queued.len() >= MAX_METHOD_USES
            || key.value() != queue_key(entry.actor.as_str(), &entry.id)?
            || queued.insert(entry.id.clone(), entry).is_some()
        {
            return Err(invalid());
        }
    }
    Ok(queued)
}

pub(super) fn pinned(
    read: &ReadTransaction,
    workflow: &WorkflowId,
    task: &TaskId,
) -> Result<bool, PersistenceError> {
    let queue = waiting(&read.open_table(METHOD_CATALOG).map_err(error::redb)?, 0)?;
    Ok(queue
        .values()
        .any(|entry| &entry.workflow == workflow && entry.prerequisites.contains_key(task)))
}

fn catalog(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
) -> Result<(MethodCatalog, History), PersistenceError> {
    let history = History::load(table)?;
    if history.operations == 0 {
        return Ok((MethodCatalog::default(), history));
    }
    let bytes = table
        .get(LIBRARY)
        .map_err(error::redb)?
        .ok_or_else(invalid)?;
    let saved = MethodCatalog {
        revision: history.revision,
        templates: json::decode(bytes.value(), "method library")?,
        queued: waiting(table, bytes.value().len())?,
    };
    if saved.templates.len() > MAX_METHODS
        || table.len().map_err(error::redb)? != add(2, saved.queued.len() as u64)?
    {
        return Err(invalid());
    }
    Ok((saved, history))
}

fn save(
    table: &mut Table<'_>,
    catalog: &MethodCatalog,
    history: &mut History,
) -> Result<(), PersistenceError> {
    let library = json::encode(&catalog.templates, "method library")?;
    let mut consumed = 0;
    for row in table.range(WAITING..).map_err(error::redb)? {
        let (key, value) = row.map_err(error::redb)?;
        consumed = add(consumed, charge(key.value(), value.value())?)?;
    }
    catalog_room(consumed, library.len())?;
    history.revision = add(catalog.revision, 1)?;
    history.save(table)?;
    table
        .insert(LIBRARY, library.as_slice())
        .map_err(error::redb)?;
    Ok(())
}

impl MethodStore for RedbStore {
    fn method_catalog(&self) -> Result<MethodCatalog, PersistenceError> {
        let read = self.database().begin_read().map_err(error::redb)?;
        Ok(catalog(&read.open_table(METHOD_CATALOG).map_err(error::redb)?)?.0)
    }

    fn method_operation(
        &self,
        actor: &ActorRef,
        key: &str,
    ) -> Result<Option<MethodOperation>, PersistenceError> {
        let key = receipt_key(actor.as_str(), key)?;
        let read = self.database().begin_read().map_err(error::redb)?;
        let receipts = read.open_table(METHOD_OPERATIONS).map_err(error::redb)?;
        operation(&receipts, &key)
    }

    fn method_origin(
        &self,
        workflow: &WorkflowId,
        task: &TaskId,
    ) -> Result<Option<MethodActivation>, PersistenceError> {
        let read = self.database().begin_read().map_err(error::redb)?;
        activation::origin(&read, workflow, task)
    }

    fn mutate_method(
        &self,
        revision: u64,
        request: MethodOperation,
        mutation: MethodMutation,
    ) -> Result<MethodOperation, PersistenceError> {
        let key = receipt_key(request.actor.as_str(), &request.key)?;
        let write = self.database().begin_write().map_err(error::redb)?;
        let mut receipts = write.open_table(METHOD_OPERATIONS).map_err(error::redb)?;
        if let Some(saved) = operation(&receipts, &key)? {
            if saved.canonical_request != request.canonical_request {
                return Err(PersistenceError::MethodConflict);
            }
            return Ok(saved);
        }
        validate_operation(&request)?;
        let mut table = write.open_table(METHOD_CATALOG).map_err(error::redb)?;
        let (mut current, mut history) = catalog(&table)?;
        if receipts.len().map_err(error::redb)? != history.operations {
            return Err(invalid());
        }
        if current.revision != revision || history.closed.contains_key(&request.id) {
            return Err(PersistenceError::MethodConflict);
        }
        if history.operations >= MAX_METHOD_OPERATIONS as u64 {
            return Err(full(
                "method receipt slots are full. Existing receipts remain available",
            ));
        }
        if let (Some(workflow), Some(generation)) = (&request.workflow, request.workflow_generation)
        {
            let heads = write.open_table(TASK_HEADERS).map_err(error::redb)?;
            let row = heads
                .get(workflow.as_str())
                .map_err(error::redb)?
                .ok_or(PersistenceError::MethodConflict)?;
            if headers::decode(workflow.as_str(), row.value())?.generation != generation {
                return Err(PersistenceError::MethodConflict);
            }
        }
        apply(
            &write,
            &mut table,
            &request,
            mutation,
            &mut current,
            &mut history,
        )?;
        let bytes = json::encode(&request, "method operation")?;
        history.operations = add(history.operations, 1)?;
        history.append(&mut receipts, &key, &bytes)?;
        save(&mut table, &current, &mut history)?;
        drop(table);
        drop(receipts);
        self.faults.check(FaultPoint::BeforeCommandCommit)?;
        write.commit().map_err(error::redb)?;
        self.faults.check(FaultPoint::AfterCommandCommit)?;
        Ok(request)
    }
}

fn validate_operation(request: &MethodOperation) -> Result<(), PersistenceError> {
    if request.generation == 0
        || request.workflow.is_some() != request.workflow_generation.is_some()
        || request.workflow_generation == Some(0)
        || TaskId::new(&request.id).is_err()
        || request.canonical_request.len() > MAX_WORKFLOW_REQUEST_BYTES
    {
        return Err(bounds(
            "method command needs a stable identity, bounded request and reviewed generation",
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(&request.canonical_request)?;
    if serde_json::to_vec(&value)? != request.canonical_request {
        return Err(bounds("method request must be canonical JSON"));
    }
    Ok(())
}

fn decoded_operation(key: &str, bytes: &[u8]) -> Result<MethodOperation, PersistenceError> {
    let op: MethodOperation = json::decode(bytes, "method operation")?;
    validate_operation(&op).map_err(|_| invalid())?;
    if receipt_key(op.actor.as_str(), &op.key)? != key {
        return Err(invalid());
    }
    Ok(op)
}

fn operation(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    key: &str,
) -> Result<Option<MethodOperation>, PersistenceError> {
    table
        .get(key)
        .map_err(error::redb)?
        .map(|bytes| decoded_operation(key, bytes.value()))
        .transpose()
}

fn check_record(record: &MethodRecord) -> Result<(), PersistenceError> {
    if record.generations.len() != record.template.tasks.len()
        || record.template.tasks.iter().any(|task| {
            record
                .generations
                .get(&task.alias)
                .is_none_or(|generation| *generation == 0)
        })
    {
        return Err(bounds(
            "each local method task requires its reviewed executor generation",
        ));
    }
    Ok(())
}

pub(super) fn guard_command(
    write: &WriteTransaction,
    command: &milkdrift_persistence::WorkflowCommandAcceptance,
) -> Result<(), PersistenceError> {
    if command.result.get("method").is_some() {
        return Err(bounds(
            "a method receipt must be committed with its activation",
        ));
    }
    let table = write.open_table(METHOD_CATALOG).map_err(error::redb)?;
    if table
        .get(queue_key(&command.actor, &command.key)?.as_str())
        .map_err(error::redb)?
        .is_some()
    {
        return Err(bounds(
            "this request identity is reserved for its queued method use",
        ));
    }
    Ok(())
}

fn apply(
    write: &WriteTransaction,
    table: &mut Table<'_>,
    request: &MethodOperation,
    mutation: MethodMutation,
    current: &mut MethodCatalog,
    history: &mut History,
) -> Result<(), PersistenceError> {
    let conflict = PersistenceError::MethodConflict;
    match mutation {
        MethodMutation::Save(record) => {
            let id = &request.id;
            let prior = current.templates.get(id);
            if &record.id != id
                || record.owner != request.actor
                || request.workflow.is_some()
                || record.generation != request.generation
                || current.queued.contains_key(id)
                || prior.is_some_and(|p| p.owner != request.actor)
                || add(prior.map_or(0, |p| p.generation), 1)? != request.generation
            {
                return Err(conflict);
            }
            if prior.is_none() && current.templates.len() >= MAX_METHODS {
                return Err(full("method library is full"));
            }
            check_record(&record)?;
            current.templates.insert(id.clone(), record);
            method::validate_template(id, |key| current.templates.get(key).map(|p| &p.template))
                .map_err(|reason| bounds(reason.to_string()))?;
        }
        MethodMutation::Delete(id) => {
            let prior = current
                .templates
                .get(&id)
                .ok_or(PersistenceError::MethodConflict)?;
            if id != request.id
                || prior.owner != request.actor
                || request.workflow.is_some()
                || prior.generation != request.generation
            {
                return Err(conflict);
            }
            if current.queued.values().any(|entry| entry.method_id == id)
                || current
                    .templates
                    .values()
                    .any(|item| item.template.calls.iter().any(|call| call.method_id == id))
            {
                return Err(bounds(
                    "remove or replace pending uses and saved references before deleting this method",
                ));
            }
            current.templates.remove(&id);
            history.closed.insert(id, Closed::Removed);
        }
        MethodMutation::Queue(entry) => {
            let generation = request
                .workflow_generation
                .ok_or(PersistenceError::MethodConflict)?;
            let prior = current.queued.get(&entry.id);
            if entry.id != request.id
                || entry.actor != request.actor
                || entry.version != request.generation
                || request.workflow.as_ref() != Some(&entry.workflow)
                || current.templates.contains_key(&entry.id)
                || prior.is_some_and(|p| p.actor != entry.actor || p.workflow != entry.workflow)
                || add(prior.map_or(0, |p| p.version), 1)? != entry.version
            {
                return Err(conflict);
            }
            if prior.is_none() && current.queued.len() >= MAX_METHOD_USES {
                return Err(full("method queue is full"));
            }
            let key = receipt_key(entry.actor.as_str(), &entry.id)?;
            if write
                .open_table(TASK_RECEIPTS)
                .map_err(error::redb)?
                .get(key.as_str())
                .map_err(error::redb)?
                .is_some()
            {
                return Err(bounds(
                    "the activation key already belongs to a workflow request",
                ));
            }
            let expansion = method::expand(
                &entry.method_id,
                |key| current.templates.get(key).map(|p| &p.template),
                &entry.bindings,
            )
            .map_err(|reason| bounds(reason.to_string()))?;
            if expansion.interface != entry.interface
                || entry.grant_digest.is_empty()
                || entry.envelope.is_empty()
                || entry.purpose.trim().is_empty()
                || entry.purpose.len() > 512
                || entry.prerequisites.len() > milkdrift_blueprint::MAX_TASK_BATCH_ACTIONS
            {
                return Err(bounds(
                    "review the method parameters, purpose, grant and effects before queuing",
                ));
            }
            for task in entry.prerequisites.keys() {
                if rows::prior_document(write, &entry.workflow, generation, task)?.is_none() {
                    return Err(bounds(
                        "method prerequisites must name retained tasks in this workflow",
                    ));
                }
            }
            let key = queue_key(entry.actor.as_str(), &entry.id)?;
            let bytes = json::encode(&entry, "queued method use")?;
            table
                .insert(key.as_str(), bytes.as_slice())
                .map_err(error::redb)?;
            let old = current.queued.insert(entry.id.clone(), entry);
            if let Some(old) = old {
                rearm(write, &old, generation, &current.queued)?;
            }
        }
        MethodMutation::Withdraw(id) => {
            let generation = request
                .workflow_generation
                .ok_or(PersistenceError::MethodConflict)?;
            let prior = current
                .queued
                .remove(&id)
                .ok_or(PersistenceError::MethodConflict)?;
            if id != request.id
                || prior.actor != request.actor
                || request.workflow.as_ref() != Some(&prior.workflow)
                || prior.version != request.generation
            {
                return Err(conflict);
            }
            history.closed.insert(id, Closed::Removed);
            dequeue(table, &prior)?;
            rearm(write, &prior, generation, &current.queued)?;
        }
    }
    Ok(())
}

fn rearm(
    write: &WriteTransaction,
    released: &MethodUse,
    generation: u64,
    waiting: &Uses,
) -> Result<(), PersistenceError> {
    for task in released.prerequisites.keys() {
        if !waiting.values().any(|entry| {
            entry.workflow == released.workflow && entry.prerequisites.contains_key(task)
        }) && references::settled_at(write, &released.workflow, task)?.is_some()
        {
            expiry_queue::rearm(write, &released.workflow, generation, task)?;
        }
    }
    Ok(())
}
