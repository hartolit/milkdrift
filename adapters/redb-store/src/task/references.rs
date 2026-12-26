//! A task owns one forward key per distinct source or time. The opposite
//! key orders consumers by source, or tasks by time and identity. Changing a
//! definition can replace its current dependencies without reading any other
//! task. Only integrity inspection and offline adoption visit the entire set.
#![deny(clippy::arithmetic_side_effects)]

pub(super) mod lineages;
pub(super) mod links;
mod projection;
#[cfg(test)]
mod tests;

use super::{add, bounds, replace, retention, rows};
use crate::{
    error,
    schema::{TASK_EXPIRED, TASK_REFERENCES},
};
use milkdrift_blueprint::{MAX_TASK_INPUTS, MAX_WORKFLOW_INPUT_NAME_BYTES, TaskId, WorkflowId};
use milkdrift_capability::{InvocationRequest, MAX_DURABLE_REFERENCE_BYTES};
use milkdrift_persistence::{
    PersistenceError, TimestampMillis, WorkflowDeadline, WorkflowDependency, WorkflowSnapshot,
};
use redb::{ReadTransaction, ReadableTable, WriteTransaction};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

type Table<'a> = redb::Table<'a, &'static str, &'static [u8]>;

fn invalid() -> PersistenceError {
    error::corruption("workflow reference index disagrees with its task or ordered links")
}

// Keep the full identity for comparison even when an artifact needs a short
// lookup key. Length framing also works for IDs that contain colons.
fn dependency(target: WorkflowDependency<'_>) -> Result<(String, &str), PersistenceError> {
    match target {
        WorkflowDependency::Input(name) => {
            if name.is_empty() || name.len() > MAX_WORKFLOW_INPUT_NAME_BYTES {
                return Err(bounds("invalid supplied input identity"));
            }
            Ok((format!("i{}:{name}", name.len()), ""))
        }
        WorkflowDependency::Task(id) => Ok((format!("t{}:{id}", id.as_str().len()), "")),
        WorkflowDependency::Artifact(identity) => {
            if identity.is_empty() || identity.len() > MAX_DURABLE_REFERENCE_BYTES {
                return Err(bounds("invalid task artifact identity"));
            }
            Ok((format!("a{}", blake3::hash(identity.as_bytes())), identity))
        }
    }
}

fn time_family(kind: WorkflowDeadline) -> char {
    match kind {
        WorkflowDeadline::Lease => 'l',
        WorkflowDeadline::Settled => 's',
    }
}

fn deadline(kind: WorkflowDeadline, at: TimestampMillis) -> String {
    format!("{}{:020}", time_family(kind), at.get())
}

fn forward(base: &str, task: &TaskId) -> String {
    format!("{base}f{}:{task}", task.as_str().len())
}

fn reverse(base: &str, token: &str, task: &TaskId) -> String {
    format!("{base}r{token}{task}")
}

#[derive(Default)]
struct Targets(BTreeMap<String, String>);

#[derive(Default)]
pub(super) struct Delta {
    added: u64,
    removed: u64,
    released: BTreeSet<TaskId>,
}

impl Delta {
    fn release(&mut self, token: &str) -> Result<(), PersistenceError> {
        if token.starts_with('t') {
            let (_, id) = token.split_once(':').ok_or_else(invalid)?;
            let id = TaskId::new(id).map_err(|_| invalid())?;
            if dependency(WorkflowDependency::Task(&id))?.0 != token {
                return Err(invalid());
            }
            self.released.insert(id);
        }
        Ok(())
    }

    pub(super) fn released(&mut self) -> BTreeSet<TaskId> {
        std::mem::take(&mut self.released)
    }

    pub(super) fn include(&mut self, bytes: u64) -> Result<(), PersistenceError> {
        self.added = add(self.added, bytes)?;
        Ok(())
    }

    pub(super) fn charge(self, history: u64) -> Result<u64, PersistenceError> {
        replace(history, self.removed, self.added)
    }
}

// A task has up to 129 versions with 64 inline sources each, 256
// dependencies, two correction links, 64 names, 64 captures, 64 named
// outputs and 256 terminal references. A late peer result can have its
// own named outputs. A lease and settlement are exclusive.
const MAX_TARGETS: usize =
    129 * MAX_TASK_INPUTS + 256 + 2 + 3 * MAX_TASK_INPUTS + 64 + InvocationRequest::MAX_INPUTS + 1;

fn update(
    table: &mut Table<'_>,
    base: &str,
    task: &TaskId,
    Targets(mut next): Targets,
    delta: &mut Delta,
) -> Result<(), PersistenceError> {
    let prefix = forward(base, task);
    let prior = links::page(table, base, &prefix, None, MAX_TARGETS + 1)?;
    if prior.len() > MAX_TARGETS {
        return Err(invalid());
    }
    for (token, identity) in prior {
        let opposite = reverse(base, &token, task);
        if let Some(retained) = next.remove(&token) {
            if retained != identity {
                return Err(invalid());
            }
            links::require(table, base, &opposite, "")?;
        } else {
            delta.release(&token)?;
            links::delete(table, base, &opposite, "", delta)?;
            links::delete(table, base, &format!("{prefix}{token}"), &identity, delta)?;
        }
    }
    for (token, identity) in next {
        links::insert(table, base, &format!("{prefix}{token}"), &identity, delta)?;
        links::insert(table, base, &reverse(base, &token, task), "", delta)?;
    }
    Ok(())
}

// Never attach a new consumer to an expired identity. Reuse the projection
// that drives the actual index update, including adopted corrections and
// optional output bindings, so the two checks cannot disagree.
fn require_sources(
    expired: &impl ReadableTable<&'static str, &'static [u8]>,
    workflow: &WorkflowId,
    targets: &Targets,
) -> Result<(), PersistenceError> {
    for token in targets.0.keys().filter(|key| key.starts_with('t')) {
        let (_, source) = token.split_once(':').ok_or_else(invalid)?;
        retention::require_available(expired, workflow, source)?;
    }
    Ok(())
}

pub(super) fn apply(
    write: &WriteTransaction,
    old: Option<&WorkflowSnapshot>,
    next: &WorkflowSnapshot,
    changes: &BTreeMap<TaskId, Value>,
) -> Result<Delta, PersistenceError> {
    rows::require_count(next)?;
    if u32::try_from(changes.len()).map_or(true, |count| count > next.activity.task_count) {
        return Err(bounds("more changed tasks than retained task rows"));
    }
    let base = rows::prefix(&next.workflow);
    let mut table = write.open_table(TASK_REFERENCES).map_err(error::redb)?;
    let mut delta = links::begin(
        &mut table,
        &base,
        old.map(|s| s.generation),
        next.generation,
    )?;
    let expired = (next.activity.expired_tasks != 0 && !changes.is_empty())
        .then(|| write.open_table(TASK_EXPIRED).map_err(error::redb))
        .transpose()?;
    for (task, document) in changes {
        let targets = Targets::project(document)?;
        if let Some(expired) = &expired {
            require_sources(expired, &next.workflow, &targets)?;
        }
        update(&mut table, &base, task, targets, &mut delta)?;
    }
    Ok(delta)
}

// Every retained consumer holds its producers, even after settlement.
// Releasing only a leaf therefore also protects a transitive chain.
fn releasable(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    base: &str,
    task: &TaskId,
    document: &Value,
) -> Result<Option<Targets>, PersistenceError> {
    let (token, _) = dependency(WorkflowDependency::Task(task))?;
    let consumers = format!("{base}r{token}");
    if !links::page(table, base, &consumers, None, 1)?.is_empty() {
        return Ok(None);
    }
    let targets = Targets::project(document)?;
    if targets.0.keys().any(|key| key.starts_with(['a', 'h', 'l'])) {
        return Ok(None);
    }
    let prefix = forward(base, task);
    let stored = links::page(table, base, &prefix, None, MAX_TARGETS + 1)?;
    if !targets.0.keys().any(|key| key.starts_with('s'))
        || stored
            .iter()
            .map(|(key, value)| (key, value))
            .ne(targets.0.iter())
    {
        return Err(invalid());
    }
    Ok(Some(targets))
}

pub(super) fn protected(
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
    task: &TaskId,
    document: &Value,
) -> Result<bool, PersistenceError> {
    let base = guard(read, &snapshot.workflow, snapshot.generation, 1)?;
    let table = read.open_table(TASK_REFERENCES).map_err(error::redb)?;
    Ok(releasable(&table, &base, task, document)?.is_none())
}

pub(super) fn release(
    write: &WriteTransaction,
    old: &WorkflowSnapshot,
    task: &TaskId,
    document: &Value,
    delta: &mut Delta,
) -> Result<(), PersistenceError> {
    let base = rows::prefix(&old.workflow);
    let mut table = write.open_table(TASK_REFERENCES).map_err(error::redb)?;
    let generation = add(old.generation, 1)?;
    // Both generations use the same fixed-width head and keep its charge.
    links::begin(&mut table, &base, Some(old.generation), generation)?;
    let targets = releasable(&table, &base, task, document)?.ok_or_else(invalid)?;
    let prefix = forward(&base, task);
    for (token, value) in targets.0 {
        delta.release(&token)?;
        links::delete(&mut table, &base, &reverse(&base, &token, task), "", delta)?;
        links::delete(
            &mut table,
            &base,
            &format!("{prefix}{token}"),
            &value,
            delta,
        )?;
    }
    Ok(())
}

// A release can name an unsettled task. Only a settled task has a
// queue entry. Check both directions before moving it back to pending.
pub(super) fn settled_at(
    write: &WriteTransaction,
    workflow: &WorkflowId,
    task: &TaskId,
) -> Result<Option<TimestampMillis>, PersistenceError> {
    let table = write.open_table(TASK_REFERENCES).map_err(error::redb)?;
    let base = rows::prefix(workflow);
    let prefix = format!("{}s", forward(&base, task));
    let found = links::page(&table, &base, &prefix, None, 2)?;
    let [(digits, identity)] = found.as_slice() else {
        return if found.is_empty() {
            Ok(None)
        } else {
            Err(invalid())
        };
    };
    if !identity.is_empty() || digits.len() != 20 || !digits.bytes().all(|d| d.is_ascii_digit()) {
        return Err(invalid());
    }
    let at = TimestampMillis::new(digits.parse().map_err(|_| invalid())?);
    let token = deadline(WorkflowDeadline::Settled, at);
    links::require(&table, &base, &reverse(&base, &token, task), "")?;
    Ok(Some(at))
}

fn guard(
    read: &ReadTransaction,
    workflow: &WorkflowId,
    generation: u64,
    limit: u16,
) -> Result<String, PersistenceError> {
    if !(1..=200).contains(&limit) {
        return Err(bounds("task reference page requires 1..=200 records"));
    }
    rows::guard(read, workflow, generation)?;
    let base = rows::prefix(workflow);
    let table = read.open_table(TASK_REFERENCES).map_err(error::redb)?;
    links::require(&table, &base, &base, &format!("{generation:020}"))?;
    Ok(base)
}

pub(super) fn dependents(
    read: &ReadTransaction,
    workflow: &WorkflowId,
    generation: u64,
    target: WorkflowDependency<'_>,
    after: Option<&TaskId>,
    limit: u16,
) -> Result<Vec<TaskId>, PersistenceError> {
    let base = guard(read, workflow, generation, limit)?;
    let table = read.open_table(TASK_REFERENCES).map_err(error::redb)?;
    dependent_page(&table, &base, target, after, limit)
}

pub(super) fn dependent_page(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    base: &str,
    target: WorkflowDependency<'_>,
    after: Option<&TaskId>,
    limit: u16,
) -> Result<Vec<TaskId>, PersistenceError> {
    let (token, identity) = dependency(target)?;
    let prefix = format!("{base}r{token}");
    let items = links::page(
        table,
        base,
        &prefix,
        after.map(TaskId::as_str),
        usize::from(limit),
    )?;
    let mut tasks = Vec::with_capacity(items.len());
    for (suffix, payload) in items {
        if !payload.is_empty() {
            return Err(invalid());
        }
        let task = TaskId::new(suffix).map_err(|_| invalid())?;
        links::require(
            table,
            base,
            &format!("{}{token}", forward(base, &task)),
            identity,
        )?;
        tasks.push(task);
    }
    Ok(tasks)
}

pub(super) fn deadlines(
    read: &ReadTransaction,
    workflow: &WorkflowId,
    generation: u64,
    selection: WorkflowDeadline,
    after: Option<&(TimestampMillis, TaskId)>,
    limit: u16,
) -> Result<Vec<(TimestampMillis, TaskId)>, PersistenceError> {
    let base = guard(read, workflow, generation, limit)?;
    let table = read.open_table(TASK_REFERENCES).map_err(error::redb)?;
    let prefix = format!("{base}r{}", time_family(selection));
    let after = after.map(|(at, task)| format!("{:020}{task}", at.get()));
    let items = links::page(&table, &base, &prefix, after.as_deref(), usize::from(limit))?;
    let mut tasks = Vec::with_capacity(items.len());
    for (suffix, payload) in items {
        let (digits, id) = suffix.split_at_checked(20).ok_or_else(invalid)?;
        if !payload.is_empty() || !digits.bytes().all(|digit| digit.is_ascii_digit()) {
            return Err(invalid());
        }
        let at = TimestampMillis::new(digits.parse().map_err(|_| invalid())?);
        let task = TaskId::new(id).map_err(|_| invalid())?;
        let key = format!("{}{}", forward(&base, &task), deadline(selection, at));
        links::require(&table, &base, &key, "")?;
        tasks.push((at, task));
    }
    Ok(tasks)
}

pub(super) fn visit(
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
    mut inspect: impl FnMut(&TaskId, &Value) -> Result<(), PersistenceError>,
) -> Result<(), PersistenceError> {
    rows::require_count(snapshot).map_err(|_| invalid())?;
    let mut remaining = snapshot.activity.task_count;
    let mut after = None;
    loop {
        let rows = rows::page(
            read,
            &snapshot.workflow,
            snapshot.generation,
            after.as_ref(),
            200,
        )?;
        for (task, document) in rows.items {
            remaining = remaining.checked_sub(1).ok_or_else(invalid)?;
            inspect(&task, &document)?;
        }
        after = rows.next;
        if after.is_none() {
            return if remaining == 0 {
                Ok(())
            } else {
                Err(invalid())
            };
        }
    }
}

pub(super) fn backfill(
    write: &WriteTransaction,
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<u64, PersistenceError> {
    let base = rows::prefix(&snapshot.workflow);
    let mut table = write.open_table(TASK_REFERENCES).map_err(error::redb)?;
    let mut delta = links::begin(&mut table, &base, None, snapshot.generation)?;
    visit(read, snapshot, |task, document| {
        update(
            &mut table,
            &base,
            task,
            Targets::project(document)?,
            &mut delta,
        )
    })?;
    delta.charge(0)
}

pub(super) fn check(
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<u64, PersistenceError> {
    let base = rows::prefix(&snapshot.workflow);
    let table = read.open_table(TASK_REFERENCES).map_err(error::redb)?;
    let generation = format!("{:020}", snapshot.generation);
    links::require(&table, &base, &base, &generation)?;
    let mut expected = links::charge(&base, &generation)?;
    let expired = (snapshot.activity.expired_tasks != 0)
        .then(|| read.open_table(TASK_EXPIRED).map_err(error::redb))
        .transpose()?;
    visit(read, snapshot, |task, document| {
        let prefix = forward(&base, task);
        let targets = Targets::project(document).map_err(|_| invalid())?;
        if let Some(expired) = &expired {
            require_sources(expired, &snapshot.workflow, &targets).map_err(|_| invalid())?;
        }
        for (token, identity) in targets.0 {
            let key = format!("{prefix}{token}");
            let opposite = reverse(&base, &token, task);
            links::require(&table, &base, &key, &identity)?;
            links::require(&table, &base, &opposite, "")?;
            expected = add(expected, links::charge(&key, &identity)?)?;
            expected = add(expected, links::charge(&opposite, "")?)?;
        }
        Ok(())
    })?;
    // Every expected key has been checked at its exact address. Any stray
    // forward or reverse link would therefore raise the physical charge.
    let mut actual = 0;
    for entry in table.range(base.as_str()..).map_err(error::redb)? {
        let (key, value) = entry.map_err(error::redb)?;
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
    Ok(actual)
}
