//! Each workflow advertises its first pending settlement. A protected task
//! keeps its place under a separate prefix until one of its owners releases
//! a pin. Moving between the two prefixes needs no extra storage allowance.
//! Times here are settlements, so a period change needs no index rewrite.
#![deny(clippy::arithmetic_side_effects)]

mod revisit;
mod rotation;
#[cfg(test)]
mod tests;

use super::{
    add, headers,
    references::{self, Delta, links},
    rows,
};
use crate::{
    error,
    schema::{TASK_EXPIRY_QUEUE, TASK_HEADERS},
};
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_persistence::{PersistenceError, TimestampMillis, WorkflowSnapshot};
use redb::{ReadTransaction, ReadableTable, ReadableTableMetadata, WriteTransaction};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub(super) use revisit::resume;
pub(crate) use revisit::{check_adoption, original_cursor, start_revisit};
pub(super) use rotation::{advance, oldest, select};

pub(super) struct Selection {
    pub(super) workflow: WorkflowId,
    pub(super) generation: u64,
    pub(super) task: TaskId,
    pub(super) ended_at: TimestampMillis,
    cursor: String,
    next: String,
}

type Table<'a> = redb::Table<'a, &'static str, &'static [u8]>;

// Workflow prefixes start with a decimal length. The two metadata rows
// witness the full table size and the next position in the global order.
const GLOBAL: &str = "g";
const PENDING: &str = "gd";
const PARKED: &str = "gp";
pub(crate) const CURSOR: &str = "gc";
const METADATA_ROWS: u64 = 2;

fn invalid() -> PersistenceError {
    error::corruption("task expiry queue differs from its guarded settlement order")
}

pub(crate) fn initialize(write: &WriteTransaction) -> Result<(), PersistenceError> {
    let mut table = write.open_table(TASK_EXPIRY_QUEUE).map_err(error::redb)?;
    if !table.is_empty().map_err(error::redb)? {
        return Err(invalid());
    }
    let mut metadata = links::begin(&mut table, GLOBAL, None, METADATA_ROWS)?;
    links::insert(&mut table, GLOBAL, CURSOR, "", &mut metadata)
}

fn size(table: &impl ReadableTable<&'static str, &'static [u8]>) -> Result<u64, PersistenceError> {
    let count = table.len().map_err(error::redb)?;
    links::require(table, GLOBAL, GLOBAL, &format!("{count:020}"))?;
    Ok(count)
}

fn split(suffix: &str) -> Result<(TimestampMillis, &str), PersistenceError> {
    let (digits, id) = suffix.split_at_checked(20).ok_or_else(invalid)?;
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid());
    }
    let time = digits.parse().map_err(|_| invalid())?;
    Ok((TimestampMillis::new(time), id))
}

fn ended(document: &Value) -> Result<Option<TimestampMillis>, PersistenceError> {
    document
        .get("ended_at")
        .filter(|value| !value.is_null())
        .map(|value| value.as_u64().map(TimestampMillis::new).ok_or_else(invalid))
        .transpose()
}

fn first(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    base: &str,
) -> Result<Option<(TimestampMillis, TaskId)>, PersistenceError> {
    let page = links::page(table, base, &format!("{base}d"), None, 1)?;
    let Some((suffix, payload)) = page.first() else {
        return Ok(None);
    };
    if !payload.is_empty() {
        return Err(invalid());
    }
    let (at, id) = split(suffix)?;
    Ok(Some((at, TaskId::new(id).map_err(|_| invalid())?)))
}

fn address(workflow: &WorkflowId, head: Option<&(TimestampMillis, TaskId)>) -> String {
    match head {
        Some((time, _)) => format!("{PENDING}{:020}{workflow}", time.get()),
        None => format!("{PARKED}{:020}{workflow}", 0),
    }
}

fn generation(read: &ReadTransaction, workflow: &WorkflowId) -> Result<u64, PersistenceError> {
    let table = read.open_table(TASK_HEADERS).map_err(error::redb)?;
    let key = workflow.as_str();
    let bytes = table.get(key).map_err(error::redb)?.ok_or_else(invalid)?;
    Ok(headers::decode(key, bytes.value())?.generation)
}

// A generation change must not bless a lost or stale global entry.
fn guarded(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    workflow: &WorkflowId,
    generation: u64,
) -> Result<String, PersistenceError> {
    let base = rows::prefix(workflow);
    links::require(table, &base, &base, &format!("{generation:020}"))?;
    let key = address(workflow, first(table, &base)?.as_ref());
    links::require(table, GLOBAL, &key, "")?;
    Ok(key)
}

fn update(
    write: &WriteTransaction,
    workflow: &WorkflowId,
    previous: Option<u64>,
    generation: u64,
    edit: impl FnOnce(&mut Table<'_>, &str, &mut Delta) -> Result<(), PersistenceError>,
) -> Result<Delta, PersistenceError> {
    let mut table = write.open_table(TASK_EXPIRY_QUEUE).map_err(error::redb)?;
    let before = size(&table)?;
    let prior = previous
        .map(|old| guarded(&table, workflow, old))
        .transpose()?;
    let base = rows::prefix(workflow);
    let mut delta = if previous == Some(generation) {
        Delta::default()
    } else {
        links::begin(&mut table, &base, previous, generation)?
    };
    edit(&mut table, &base, &mut delta)?;
    let next = address(workflow, first(&table, &base)?.as_ref());
    if prior.as_ref() != Some(&next) {
        if let Some(key) = prior {
            links::delete(&mut table, GLOBAL, &key, "", &mut delta)?;
        }
        links::insert(&mut table, GLOBAL, &next, "", &mut delta)?;
    }
    let after = table.len().map_err(error::redb)?;
    if before != after {
        links::begin(&mut table, GLOBAL, Some(before), after)?;
    }
    Ok(delta)
}

struct Slot {
    pending: String,
    parked: String,
}

impl Slot {
    fn new(base: &str, task: &TaskId, at: TimestampMillis) -> Self {
        Self {
            pending: format!("{base}d{:020}{task}", at.get()),
            parked: format!("{base}p{:020}{task}", at.get()),
        }
    }

    fn current(
        &self,
        table: &impl ReadableTable<&'static str, &'static [u8]>,
        base: &str,
    ) -> Result<Option<&str>, PersistenceError> {
        let pending = links::lookup(table, base, &self.pending)?;
        let parked = links::lookup(table, base, &self.parked)?;
        match (pending.as_deref(), parked.as_deref()) {
            (Some(""), None) => Ok(Some(&self.pending)),
            (None, Some("")) => Ok(Some(&self.parked)),
            (None, None) => Ok(None),
            _ => Err(invalid()),
        }
    }

    fn schedule(
        &self,
        table: &mut Table<'_>,
        base: &str,
        delta: &mut Delta,
        can_insert: bool,
    ) -> Result<(), PersistenceError> {
        match self.current(table, base)? {
            Some(key) if key == self.pending => return Ok(()),
            Some(key) => links::delete(table, base, key, "", delta)?,
            None if !can_insert => return Err(invalid()),
            None => {}
        }
        links::insert(table, base, &self.pending, "", delta)
    }
}

pub(super) fn apply(
    write: &WriteTransaction,
    old: Option<&WorkflowSnapshot>,
    next: &WorkflowSnapshot,
    changes: &BTreeMap<TaskId, Value>,
    rearm: &BTreeSet<TaskId>,
    expired: Option<(&TaskId, TimestampMillis)>,
) -> Result<Delta, PersistenceError> {
    let workflow = &next.workflow;
    update(
        write,
        workflow,
        old.map(|snapshot| snapshot.generation),
        next.generation,
        |table, base, delta| {
            for (task, document) in changes {
                if let Some(at) = ended(document)? {
                    Slot::new(base, task, at).schedule(table, base, delta, true)?;
                }
            }
            for task in rearm {
                if !changes.contains_key(task)
                    && let Some(at) = references::settled_at(write, workflow, task)?
                {
                    Slot::new(base, task, at).schedule(table, base, delta, false)?;
                }
            }
            if let Some((task, at)) = expired {
                let slot = Slot::new(base, task, at);
                let key = slot.current(table, base)?.ok_or_else(invalid)?;
                links::delete(table, base, key, "", delta)?;
            }
            Ok(())
        },
    )
}

// An acknowledged executor release keeps the same generation. Both the
// task and its workflow move between equal-width keys, even at capacity.
pub(super) fn rearm(
    write: &WriteTransaction,
    workflow: &WorkflowId,
    generation: u64,
    task: &TaskId,
) -> Result<(), PersistenceError> {
    let at = references::settled_at(write, workflow, task)?.ok_or_else(invalid)?;
    update(
        write,
        workflow,
        Some(generation),
        generation,
        |table, base, delta| Slot::new(base, task, at).schedule(table, base, delta, false),
    )?;
    Ok(())
}

pub(super) fn backfill(
    write: &WriteTransaction,
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<u64, PersistenceError> {
    update(
        write,
        &snapshot.workflow,
        None,
        snapshot.generation,
        |table, base, delta| {
            references::visit(read, snapshot, |task, document| {
                if let Some(at) = ended(document)? {
                    let slot = Slot::new(base, task, at);
                    links::insert(table, base, &slot.pending, "", delta)?;
                }
                Ok(())
            })
        },
    )?
    .charge(0)
}

pub(super) fn check(
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<u64, PersistenceError> {
    let table = read.open_table(TASK_EXPIRY_QUEUE).map_err(error::redb)?;
    size(&table)?;
    rotation::cursor(&table)?;
    let base = rows::prefix(&snapshot.workflow);
    let key = guarded(&table, &snapshot.workflow, snapshot.generation)?;
    let mut expected = links::charge(&base, &format!("{:020}", snapshot.generation))?;
    references::visit(read, snapshot, |task, document| {
        if let Some(at) = ended(document)? {
            let slot = Slot::new(&base, task, at);
            let actual = slot.current(&table, &base)?.ok_or_else(invalid)?;
            expected = add(expected, links::charge(actual, "")?)?;
        }
        Ok(())
    })?;
    // Every required key was checked above. A larger inventory would hide
    // an extra settlement or a second position for the same task.
    let mut actual = 0;
    for row in table.range(base.as_str()..).map_err(error::redb)? {
        let (key, value) = row.map_err(error::redb)?;
        if !key.value().starts_with(&base) {
            break;
        }
        actual = add(
            actual,
            add(key.value().len() as u64, value.value().len() as u64)?,
        )?;
        if actual > expected {
            return Err(invalid());
        }
    }
    if actual != expected {
        return Err(invalid());
    }
    add(expected, links::charge(&key, "")?)
}

pub(crate) fn check_owner(read: &ReadTransaction, key: &str) -> Result<(), PersistenceError> {
    if !key.starts_with(GLOBAL) {
        return super::validate_index_owner(read, key);
    }
    let table = read.open_table(TASK_EXPIRY_QUEUE).map_err(error::redb)?;
    if key == GLOBAL || key == CURSOR {
        size(&table)?;
        rotation::cursor(&table)?;
        return Ok(());
    }
    let suffix = key
        .strip_prefix(PENDING)
        .or_else(|| key.strip_prefix(PARKED))
        .ok_or_else(invalid)?;
    let (_, id) = split(suffix)?;
    let workflow = WorkflowId::new(id).map_err(|_| invalid())?;
    if guarded(&table, &workflow, generation(read, &workflow)?)? != key {
        return Err(invalid());
    }
    Ok(())
}

pub(crate) fn validate(read: &ReadTransaction) -> Result<(), PersistenceError> {
    let table = read.open_table(TASK_EXPIRY_QUEUE).map_err(error::redb)?;
    let count = size(&table)?;
    let workflows = read
        .open_table(TASK_HEADERS)
        .map_err(error::redb)?
        .len()
        .map_err(error::redb)?;
    if count < add(add(workflows, workflows)?, METADATA_ROWS)? {
        return Err(invalid());
    }
    rotation::cursor(&table)?;
    // Validate the active head now. The parked prefix has no work to
    // schedule, so opening the store need not decode an idle header.
    if let Some((suffix, _)) = links::page(&table, GLOBAL, PENDING, None, 1)?.first() {
        check_owner(read, &format!("{PENDING}{suffix}"))?;
    }
    if let Some((suffix, value)) = links::page(&table, GLOBAL, PARKED, None, 1)?.first() {
        let (at, id) = split(suffix)?;
        let workflow = WorkflowId::new(id).map_err(|_| invalid())?;
        if !value.is_empty() || at.get() != 0 || first(&table, &rows::prefix(&workflow))?.is_some()
        {
            return Err(invalid());
        }
    }
    Ok(())
}
