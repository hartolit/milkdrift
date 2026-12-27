//! Address one task under a guarded workflow generation. Missing changes leave
//! existing rows untouched, including retained stopped and withdrawn tasks.
use super::{
    MAX_WORKFLOW_PAGE_BYTES, WorkflowSnapshot, add, bounds, headers, replace,
    scheduling::{Read, complete},
};
use crate::{
    error, json,
    schema::{TASK_FACTS, TASK_HEADERS, TASK_ROWS},
};
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_persistence::{
    MAX_WORKFLOW_DOCUMENT_BYTES, PersistenceError,
    SchedulingRead::{self, Exhausted, Ready},
    StoredTaskPage,
};
use redb::ReadableTable;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod facts;
mod history;
pub(super) use history::require_unattached;
mod peer;
pub(super) mod reserve;

pub(super) use milkdrift_persistence::MAX_RETAINED_TASK_ROWS;

pub(super) fn require_historical_start(
    document: &serde_json::Value,
) -> Result<(), PersistenceError> {
    if document.get("directions").is_some() {
        return Err(error::corruption(
            "unexpected historical definition direction",
        ));
    }
    if document.pointer("/frozen/assessment").is_some() {
        return Err(error::corruption("unexpected historical assessment start"));
    }
    Ok(())
}

// Only an appended definition can acquire the direction in force at
// acceptance. history::append compares all earlier versions byte for byte.
fn check_directions(
    snapshot: &WorkflowSnapshot,
    previous: Option<&Row>,
    next: &Row,
) -> Result<(), PersistenceError> {
    use serde_json::Value;
    let invalid = || bounds("definition does not match the accepting direction");
    if previous.and_then(|row| row.document.get("inherited_direction"))
        != next.document.get("inherited_direction")
    {
        return Err(invalid());
    }
    let directions = next.document.get("directions");
    let (Some(steering), Some(version)) = (
        snapshot.document.get("steering"),
        next.document.get("version"),
    ) else {
        return if directions.is_some() {
            Err(invalid())
        } else {
            Ok(())
        };
    };
    let version = version
        .as_u64()
        .filter(|v| *v <= facts::MAX_DEFINITIONS as u64)
        .ok_or_else(invalid)?;
    let prior = previous
        .and_then(|row| row.document.get("version"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if steering.get("allowed").is_some() {
        return Err(invalid());
    }
    for index in prior.checked_add(1).ok_or_else(invalid)?..=version {
        let expected = steering
            .get("version")
            .and_then(Value::as_u64)
            .ok_or_else(invalid)?;
        if expected > snapshot.generation
            || directions
                .and_then(|proofs| proofs.get(index.to_string()))
                .and_then(Value::as_u64)
                != Some(expected)
        {
            return Err(invalid());
        }
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    workflow: WorkflowId,
    task: TaskId,
    generation: u64,
    document: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    facts: Option<history::Inventory>,
    // A pre-upgrade entry without reports cannot be distinguished from
    // a current one by dispatch bytes alone. Only an online entry here
    // can open this one-use window before the adapter starts staging.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    awaiting_peer: bool,
    // A configured process may hold a writer directory outside the file
    // tool's declared set. Bind the complete claim while the entry is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    configured_claim: Option<String>,
}

impl Row {
    fn charge(&self, encoded: usize) -> Result<u64, PersistenceError> {
        add(
            encoded as u64,
            self.facts.as_ref().map_or(0, |item| item.bytes),
        )
    }

    fn restore(
        &mut self,
        read: &redb::ReadTransaction,
        mode: &mut Read<'_>,
        page_room: Option<u64>,
    ) -> Result<SchedulingRead<u64>, PersistenceError> {
        if matches!(mode, Read::Legacy) {
            if self.facts.is_some() {
                return Err(error::corruption(
                    "unexpected task facts in an older format",
                ));
            }
            return Ok(Ready(0));
        }
        // A frozen definition appears twice in the projection. Pay for the
        // second copy and separators for up to 389 records before reading
        // any facts. Only the ordinary page target can yield to a large row.
        let expansion = match &self.facts {
            None => 0,
            Some(facts) if facts.bytes <= MAX_WORKFLOW_DOCUMENT_BYTES as u64 => {
                add(add(facts.bytes, facts.bytes)?, 1024)?
            }
            Some(_) => return Err(error::corruption("oversized task fact inventory")),
        };
        if page_room.is_some_and(|room| room < expansion) || !mode.charge(0, expansion) {
            return Ok(Exhausted);
        }
        history::restore(&read.open_table(TASK_FACTS).map_err(error::redb)?, self)?;
        match super::proofs::check_task(
            read,
            &self.workflow,
            &self.task,
            &self.document,
            self.configured_claim.as_deref(),
            mode,
        )? {
            Ready(()) => Ok(Ready(expansion)),
            Exhausted => Ok(Exhausted),
        }
    }
}

pub(super) fn prefix(workflow: &WorkflowId) -> String {
    format!("{}:{workflow}", workflow.as_str().len())
}

// The workflow scan verifies every owned sequence, including its digest.
// The reverse scan catches rows outside all those addressed ranges.
pub(crate) fn validate_fact_owner(
    read: &redb::ReadTransaction,
    key: &str,
) -> Result<(), PersistenceError> {
    fn identity(value: &str) -> Option<(&str, &str)> {
        let (size, rest) = value.split_once(':')?;
        let count = size.parse::<usize>().ok()?;
        if count.to_string() != size {
            return None;
        }
        rest.split_at_checked(count)
    }

    let invalid = || error::corruption("task fact has no matching live task");
    let (workflow, rest) = identity(key).ok_or_else(invalid)?;
    let (task, _) = identity(rest).ok_or_else(invalid)?;
    let workflow = WorkflowId::new(workflow).map_err(|_| invalid())?;
    let headers = read.open_table(TASK_HEADERS).map_err(error::redb)?;
    let header = headers
        .get(workflow.as_str())
        .map_err(error::redb)?
        .ok_or_else(invalid)?;
    let generation = headers::decode(workflow.as_str(), header.value())?.generation;
    let rows = read.open_table(TASK_ROWS).map_err(error::redb)?;
    let address = format!("{}{task}", prefix(&workflow));
    let owner = rows
        .get(address.as_str())
        .map_err(error::redb)?
        .ok_or_else(invalid)?;
    if row(owner.value(), &workflow, generation, task)?
        .facts
        .is_none()
    {
        return Err(invalid());
    }
    Ok(())
}

fn row(
    bytes: &[u8],
    workflow: &WorkflowId,
    generation: u64,
    key: &str,
) -> Result<Row, PersistenceError> {
    let saved: Row = json::decode(bytes, "workflow task row")?;
    if saved.workflow != *workflow
        || saved.generation == 0
        || saved.generation > generation
        || saved.task.as_str() != key
        || saved.document.get("id").and_then(serde_json::Value::as_str) != Some(key)
    {
        return Err(error::corruption(
            "task row identity or generation mismatch",
        ));
    }
    Ok(saved)
}

pub(super) fn checked_document(
    bytes: &[u8],
    snapshot: &WorkflowSnapshot,
    task: &TaskId,
) -> Result<serde_json::Value, PersistenceError> {
    Ok(row(
        bytes,
        &snapshot.workflow,
        snapshot.generation,
        task.as_str(),
    )?
    .document)
}

// The immutable start and dispatch are compared by history::append in
// this write transaction. Entry and settlement also need the prior state.
pub(super) fn prior_document(
    write: &redb::WriteTransaction,
    workflow: &WorkflowId,
    generation: u64,
    task: &TaskId,
) -> Result<Option<serde_json::Value>, PersistenceError> {
    let table = write.open_table(TASK_ROWS).map_err(error::redb)?;
    let address = format!("{}{task}", prefix(workflow));
    table
        .get(address.as_str())
        .map_err(error::redb)?
        .map(|value| {
            row(value.value(), workflow, generation, task.as_str()).map(|saved| saved.document)
        })
        .transpose()
}

// A policy preview needs the current charge even for protected tasks.
// Check the address before using its counters or selecting a projection.
pub(super) fn preview_charge(
    key: &str,
    bytes: &[u8],
) -> Result<(WorkflowId, TaskId, u64), PersistenceError> {
    let saved: Row = json::decode(bytes, "workflow task row")?;
    if key != format!("{}{}", prefix(&saved.workflow), saved.task)
        || saved.document.get("id").and_then(serde_json::Value::as_str) != Some(saved.task.as_str())
    {
        return Err(error::corruption("retention preview task address mismatch"));
    }
    let charge = saved.charge(bytes.len())?;
    Ok((saved.workflow, saved.task, charge))
}

pub(super) fn remove(
    write: &redb::WriteTransaction,
    old: &WorkflowSnapshot,
    task: &TaskId,
) -> Result<(serde_json::Value, u64), PersistenceError> {
    let mut table = write.open_table(TASK_ROWS).map_err(error::redb)?;
    let key = format!("{}{task}", prefix(&old.workflow));
    let bytes = table
        .remove(key.as_str())
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("collected task lost its detail row"))?;
    let mut saved = row(bytes.value(), &old.workflow, old.generation, task.as_str())?;
    let charge = saved.charge(bytes.value().len())?;
    let mut facts = write.open_table(TASK_FACTS).map_err(error::redb)?;
    history::remove(&mut facts, &mut saved)?;
    Ok((saved.document, charge))
}

pub(super) fn get(
    read: &redb::ReadTransaction,
    workflow: &WorkflowId,
    generation: u64,
    task: &TaskId,
) -> Result<Option<serde_json::Value>, PersistenceError> {
    complete(read_one(read, workflow, generation, task, Read::Ordinary)?)
}

pub(crate) fn managed_project_task(
    read: &redb::ReadTransaction,
    workflow: &WorkflowId,
    task: &TaskId,
) -> Result<serde_json::Value, PersistenceError> {
    let missing = || error::corruption("managed project lost its owning task");
    let headers = read.open_table(TASK_HEADERS).map_err(error::redb)?;
    let header = headers
        .get(workflow.as_str())
        .map_err(error::redb)?
        .ok_or_else(missing)?;
    let generation = headers::decode(workflow.as_str(), header.value())?.generation;
    get(read, workflow, generation, task)?.ok_or_else(missing)
}

pub(super) fn read_one(
    read: &redb::ReadTransaction,
    workflow: &WorkflowId,
    generation: u64,
    task: &TaskId,
    mut mode: Read<'_>,
) -> Result<SchedulingRead<Option<serde_json::Value>>, PersistenceError> {
    if let Exhausted = mode.guard(read, workflow, generation)? {
        return Ok(Exhausted);
    }
    let table = read.open_table(TASK_ROWS).map_err(error::redb)?;
    let key = format!("{}{task}", prefix(workflow));
    let mut saved = match mode.get(&table, &key, 1, |bytes| {
        row(bytes, workflow, generation, task.as_str())
    })? {
        Exhausted => return Ok(Exhausted),
        Ready(None) => return Ok(Ready(None)),
        Ready(Some(saved)) => saved,
    };
    match saved.restore(read, &mut mode, None)? {
        Ready(_) => Ok(Ready(Some(saved.document))),
        Exhausted => Ok(Exhausted),
    }
}

pub(super) fn guard(
    read: &redb::ReadTransaction,
    workflow: &WorkflowId,
    generation: u64,
) -> Result<(), PersistenceError> {
    complete(Read::Ordinary.guard(read, workflow, generation)?)
}

pub(super) fn page(
    read: &redb::ReadTransaction,
    workflow: &WorkflowId,
    generation: u64,
    after: Option<&TaskId>,
    limit: u16,
) -> Result<StoredTaskPage, PersistenceError> {
    complete(read_page(
        read,
        workflow,
        generation,
        after,
        limit,
        Read::Ordinary,
    )?)
}

pub(super) fn legacy_page(
    read: &redb::ReadTransaction,
    workflow: &WorkflowId,
    generation: u64,
    after: Option<&TaskId>,
    limit: u16,
) -> Result<StoredTaskPage, PersistenceError> {
    complete(read_page(
        read,
        workflow,
        generation,
        after,
        limit,
        Read::Legacy,
    )?)
}

fn short_page(items: Vec<(TaskId, serde_json::Value)>) -> SchedulingRead<StoredTaskPage> {
    let Some((id, _)) = items.last() else {
        return Exhausted;
    };
    let next = Some(id.clone());
    Ready(StoredTaskPage { items, next })
}

pub(super) fn read_page(
    read: &redb::ReadTransaction,
    workflow: &WorkflowId,
    generation: u64,
    after: Option<&TaskId>,
    limit: u16,
    mut mode: Read<'_>,
) -> Result<SchedulingRead<StoredTaskPage>, PersistenceError> {
    if !(1..=200).contains(&limit) {
        return Err(bounds("task page must contain 1..=200 records"));
    }
    if let Exhausted = mode.guard(read, workflow, generation)? {
        return Ok(Exhausted);
    }
    let table = read.open_table(TASK_ROWS).map_err(error::redb)?;
    let prefix = prefix(workflow);
    let start = format!("{prefix}{}", after.map_or("", TaskId::as_str));
    let mut items: Vec<(TaskId, serde_json::Value)> = Vec::new();
    let mut remaining = MAX_WORKFLOW_PAGE_BYTES as u64;
    for entry in table.range(start.as_str()..).map_err(error::redb)? {
        let (key, bytes) = entry.map_err(error::redb)?;
        let Some(id) = key.value().strip_prefix(&prefix) else {
            break;
        };
        if after.is_some_and(|after| after.as_str() == id) {
            continue;
        }
        let compact = bytes.value().len() as u64;
        if items.len() == usize::from(limit)
            || !items.is_empty() && compact > remaining
            || !mode.charge(1, compact)
        {
            return Ok(short_page(items));
        }
        let mut saved = row(bytes.value(), workflow, generation, id)?;
        remaining = remaining.saturating_sub(compact);
        let page_room = (!items.is_empty()).then_some(remaining);
        let Ready(expansion) = saved.restore(read, &mut mode, page_room)? else {
            return Ok(short_page(items));
        };
        remaining = remaining.saturating_sub(expansion);
        items.push((saved.task, saved.document));
    }
    Ok(Ready(StoredTaskPage { items, next: None }))
}

pub(super) fn commit(
    write: &redb::WriteTransaction,
    old: Option<&WorkflowSnapshot>,
    snapshot: &mut WorkflowSnapshot,
    changes: BTreeMap<TaskId, serde_json::Value>,
    pending: &mut super::settlements::Pending,
) -> Result<(reserve::Change, u64), PersistenceError> {
    write_rows(write, old, snapshot, changes, WriteKind::Online(pending))
}

// Historical imports build their cleanup index after every row is projected.
pub(super) fn apply(
    write: &redb::WriteTransaction,
    old: Option<&WorkflowSnapshot>,
    snapshot: &mut WorkflowSnapshot,
    changes: BTreeMap<TaskId, serde_json::Value>,
) -> Result<(), PersistenceError> {
    write_rows(write, old, snapshot, changes, WriteKind::Import).map(drop)
}

pub(super) fn convert(
    write: &redb::WriteTransaction,
    old: &WorkflowSnapshot,
    snapshot: &mut WorkflowSnapshot,
    changes: BTreeMap<TaskId, serde_json::Value>,
) -> Result<(), PersistenceError> {
    if u32::try_from(changes.len()).ok() != Some(old.activity.task_count) {
        return Err(error::corruption("incomplete task projection"));
    }
    write_rows(write, Some(old), snapshot, changes, WriteKind::Convert).map(drop)
}

// Add only the planner hold and the direction membership proved at
// cutover. Neither one changes the accepted definition or its generation.
pub(super) fn adopt(
    read: &redb::ReadTransaction,
    write: &redb::WriteTransaction,
    snapshot: &mut WorkflowSnapshot,
    planners: &std::collections::BTreeSet<TaskId>,
    permissions: &std::collections::BTreeSet<TaskId>,
) -> Result<(), PersistenceError> {
    let mut table = write.open_table(TASK_ROWS).map_err(error::redb)?;
    let base = prefix(&snapshot.workflow);
    for task in planners.union(permissions) {
        let address = format!("{base}{task}");
        let Some(raw) = table.get(address.as_str()).map_err(error::redb)? else {
            if !planners.contains(task)
                && super::retention::get(read, &snapshot.workflow, snapshot.generation, task)?
                    .is_some()
            {
                continue;
            }
            return Err(error::corruption("missing historical task"));
        };
        let bytes = adopted_row(
            snapshot,
            task,
            raw.value(),
            planners.contains(task),
            permissions.contains(task),
        )?;
        snapshot.task_bytes = replace(
            snapshot.task_bytes,
            raw.value().len() as u64,
            bytes.len() as u64,
        )?;
        drop(raw);
        table
            .insert(address.as_str(), bytes.as_slice())
            .map_err(error::redb)?;
    }
    Ok(())
}

pub(super) fn adopted_row(
    snapshot: &WorkflowSnapshot,
    task: &TaskId,
    bytes: &[u8],
    hold: bool,
    inherit: bool,
) -> Result<Vec<u8>, PersistenceError> {
    let mut saved = row(
        bytes,
        &snapshot.workflow,
        snapshot.generation,
        task.as_str(),
    )?;
    let fields = saved
        .document
        .as_object_mut()
        .ok_or_else(|| error::corruption("missing planner document"))?;
    if hold
        && fields
            .insert("legacy_planner".into(), true.into())
            .is_some()
    {
        return Err(error::corruption(
            "historical planner already has a review flag",
        ));
    }
    if inherit {
        let invalid = || error::corruption("invalid inherited task permission");
        let version = fields
            .get("version")
            .and_then(serde_json::Value::as_u64)
            .filter(|v| *v > 0)
            .ok_or_else(invalid)?;
        let direction = snapshot
            .document
            .pointer("/steering/version")
            .and_then(serde_json::Value::as_u64)
            .filter(|v| (2..=snapshot.generation).contains(v))
            .ok_or_else(invalid)?;
        if fields
            .insert(
                "inherited_direction".into(),
                serde_json::json!([version, direction]),
            )
            .is_some()
        {
            return Err(invalid());
        }
    }
    json::encode(&saved, "workflow task row")
}

#[cfg(test)]
pub(super) fn seed_legacy(
    write: &redb::WriteTransaction,
    snapshot: &mut WorkflowSnapshot,
    changes: BTreeMap<TaskId, serde_json::Value>,
) -> Result<(), PersistenceError> {
    write_rows(write, None, snapshot, changes, WriteKind::LegacyFixture).map(drop)
}

enum WriteKind<'a> {
    Online(&'a mut super::settlements::Pending),
    Import,
    Convert,
    #[cfg(test)]
    LegacyFixture,
}

fn write_rows(
    write: &redb::WriteTransaction,
    old: Option<&WorkflowSnapshot>,
    snapshot: &mut WorkflowSnapshot,
    changes: BTreeMap<TaskId, serde_json::Value>,
    mut kind: WriteKind<'_>,
) -> Result<(reserve::Change, u64), PersistenceError> {
    let mut reserve = reserve::Change::default();
    let mut peer_wake = peer::WakeChange::default();
    let all_tasks = u32::try_from(changes.len()).ok() == Some(snapshot.activity.task_count);
    let mut written = 0;
    let mut table = write.open_table(TASK_ROWS).map_err(error::redb)?;
    let mut history = match kind {
        WriteKind::Online(_) | WriteKind::Import | WriteKind::Convert => {
            Some(write.open_table(TASK_FACTS).map_err(error::redb)?)
        }
        #[cfg(test)]
        WriteKind::LegacyFixture => None,
    };
    let mut bytes = old.map_or(0, |row| row.task_bytes);
    let mut count = old.map_or(0, |row| row.activity.task_count);
    let prefix = prefix(&snapshot.workflow);
    for (task, document) in changes {
        if document.get("id").and_then(serde_json::Value::as_str) != Some(task.as_str()) {
            return Err(bounds("task row does not match the addressed identity"));
        }
        let key = format!("{prefix}{task}");
        let prior = table.get(key.as_str()).map_err(error::redb)?;
        let mut next = Row {
            workflow: snapshot.workflow.clone(),
            task,
            generation: snapshot.generation,
            document,
            facts: None,
            awaiting_peer: false,
            configured_claim: None,
        };
        let previous = prior
            .as_ref()
            .map(|value| {
                row(
                    value.value(),
                    &snapshot.workflow,
                    old.map_or(0, |row| row.generation),
                    next.task.as_str(),
                )
            })
            .transpose()?;
        if let WriteKind::Online(pending) = &mut kind {
            check_directions(snapshot, previous.as_ref(), &next)?;
            crate::managed::check_project_entry(
                write,
                &next.workflow,
                &next.task,
                previous.as_ref().map(|saved| &saved.document),
                &next.document,
            )?;
            if let Some(previous) = &previous
                && (previous.document.get("version") != next.document.get("version")
                    || previous.document.get("removed") != next.document.get("removed"))
            {
                super::method::guard_revision(write, &key, snapshot, &next.task, &next.document)?;
            }
            if next.document.pointer("/frozen/entered") == Some(&serde_json::Value::Bool(true))
                && matches!(
                    next.document
                        .get("state")
                        .and_then(serde_json::Value::as_str),
                    Some("running" | "uncertain")
                )
            {
                if let Some(entered) = previous.as_ref().filter(|row| {
                    row.document.pointer("/frozen/entered") == Some(&serde_json::Value::Bool(true))
                }) {
                    next.configured_claim.clone_from(&entered.configured_claim);
                    if next
                        .document
                        .pointer("/frozen/dispatch/project_binding")
                        .is_some()
                        && entered.document.pointer("/frozen/steps")
                            != next.document.pointer("/frozen/steps")
                        && super::proofs::configured_claim(write, &next.document)?
                            != next.configured_claim
                    {
                        return Err(error::corruption("project step lost its native claim"));
                    }
                } else {
                    crate::native_paths::bind_project(write, &next.document)?;
                    next.configured_claim = super::proofs::configured_claim(write, &next.document)?;
                }
            }
            peer::transition(write, previous.as_ref(), &mut next)?;
            peer_wake.observe(previous.as_ref(), &next);
            if let Some(start) = next.document.get("frozen").filter(|value| !value.is_null())
                && previous
                    .as_ref()
                    .and_then(|row| row.document.get("frozen"))
                    .is_none_or(serde_json::Value::is_null)
            {
                if let Some(basis) = snapshot.document.get("execution_authority")
                    && (start.pointer("/dispatch/execution_authority") != Some(basis)
                        || start
                            .get("accepted_generation")
                            .and_then(serde_json::Value::as_u64)
                            != Some(snapshot.generation))
                {
                    return Err(bounds(
                        "new task start differs from the current execution authority or generation",
                    ));
                }
                let review = snapshot
                    .document
                    .get("assessment")
                    .and_then(serde_json::Value::as_object)
                    .is_some_and(|checks| {
                        checks.values().any(|p| {
                            p.get("source").and_then(serde_json::Value::as_str)
                                == Some(next.task.as_str())
                        })
                    });
                if review != start.get("assessment").is_some()
                    || review
                        && next.document.get("legacy_planner")
                            == Some(&serde_json::Value::Bool(true))
                {
                    return Err(bounds(
                        "review start differs from its outstanding assessment",
                    ));
                }
            }
            reserve.observe(
                previous.as_ref().map(|saved| &saved.document),
                &next.document,
            )?;
            pending.observe(
                &next.task,
                previous.as_ref().map(|saved| &saved.document),
                &next.document,
            )?;
        } else {
            peer::require_unbound(&next)?;
            require_historical_start(&next.document)?;
        }
        if matches!(kind, WriteKind::Convert) {
            let saved = previous
                .as_ref()
                .ok_or_else(|| error::corruption("old task row disappeared"))?;
            if saved.document == next.document {
                next.generation = saved.generation;
            }
        }
        if let Some(history) = &mut history {
            history::append(history, previous.as_ref(), &mut next)?;
        }
        let old_len = if let (Some(value), Some(previous)) = (&prior, previous.as_ref()) {
            if previous.document == next.document
                && previous.facts == next.facts
                && previous.awaiting_peer == next.awaiting_peer
                && previous.configured_claim == next.configured_claim
            {
                continue;
            }
            if matches!(kind, WriteKind::Online(_))
                && previous
                    .document
                    .get("removed")
                    .and_then(serde_json::Value::as_bool)
                    == Some(true)
            {
                return Err(bounds(
                    "a withdrawn task cannot change its final definition or evidence",
                ));
            }
            previous.charge(value.value().len())?
        } else {
            count = count
                .checked_add(1)
                .ok_or_else(|| bounds("retained task row count overflow"))?;
            0
        };
        if matches!(kind, WriteKind::Online(_)) {
            if previous.as_ref().is_some_and(|row| {
                row.document.get("legacy_planner") == Some(&serde_json::Value::Bool(true))
            }) && next.document.get("legacy_planner") != Some(&serde_json::Value::Bool(true))
            {
                return Err(bounds(
                    "a planner requiring individual review cannot regain automatic authority",
                ));
            }
            reserve.observe_counters(previous.as_ref(), &next)?;
        }
        drop(prior);
        let value = json::encode(&next, "workflow task row")?;
        bytes = replace(bytes, old_len, next.charge(value.len())?)?;
        table
            .insert(key.as_str(), value.as_slice())
            .map_err(error::redb)?;
        written = add(written, 1)?;
    }
    if count != snapshot.activity.task_count {
        return Err(bounds("workflow task count differs from retained rows"));
    }
    if matches!(kind, WriteKind::Online(_)) && !peer_wake.matches(old, snapshot, all_tasks) {
        return Err(bounds("workflow peer wake differs from the changed tasks"));
    }
    snapshot.task_bytes = bytes;
    require_size(snapshot)?;
    Ok((reserve, written))
}

pub(super) fn require_count(snapshot: &WorkflowSnapshot) -> Result<(), PersistenceError> {
    if snapshot.activity.task_count > MAX_RETAINED_TASK_ROWS {
        return Err(bounds(&format!(
            "workflow exceeds the limit of {MAX_RETAINED_TASK_ROWS} retained task rows"
        )));
    }
    Ok(())
}

pub(super) fn require_size(snapshot: &WorkflowSnapshot) -> Result<(), PersistenceError> {
    require_count(snapshot)?;
    let core = serde_json::to_vec(&snapshot.document)?.len() as u64;
    let mut bytes = add(snapshot.task_bytes, core)?;
    if let Some(index) = &snapshot.work_index {
        bytes = add(bytes, serde_json::to_vec(index)?.len() as u64)?;
    }
    if add(bytes, snapshot.reserved_bytes)? > MAX_WORKFLOW_DOCUMENT_BYTES as u64 {
        return Err(bounds(
            "task rows, work index and future records exceed the workflow byte limit",
        ));
    }
    Ok(())
}

pub(super) fn check(
    read: &redb::ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<(), PersistenceError> {
    check_inventory(read, snapshot, false)
}

pub(super) fn check_legacy(
    read: &redb::ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<(), PersistenceError> {
    check_inventory(read, snapshot, true)
}

fn check_inventory(
    read: &redb::ReadTransaction,
    snapshot: &WorkflowSnapshot,
    legacy: bool,
) -> Result<(), PersistenceError> {
    let mut mode = if legacy { Read::Legacy } else { Read::Ordinary };
    let table = read.open_table(TASK_ROWS).map_err(error::redb)?;
    let prefix = prefix(&snapshot.workflow);
    let mut count = 0;
    let mut total = 0;
    let mut budget = super::workspace::budget(read, &snapshot.workflow)?;
    let mut peer_wake = peer::WakeChange::default();
    let physical = read
        .open_table(crate::schema::METADATA)
        .map_err(error::redb)?
        .get(crate::schema::SCHEMA_VERSION_KEY)
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("missing task storage format"))?
        .value();
    if physical < 48 {
        require_prior_membership(&snapshot.document, snapshot.work_index.as_ref())?;
    }
    for entry in table.range(prefix.as_str()..).map_err(error::redb)? {
        let (key, bytes) = entry.map_err(error::redb)?;
        let Some(id) = key.value().strip_prefix(&prefix) else {
            break;
        };
        count = add(count, 1)?;
        let mut saved = row(bytes.value(), &snapshot.workflow, snapshot.generation, id)?;
        if physical < 43 {
            peer::require_unbound(&saved)?;
        }
        total = add(total, saved.charge(bytes.value().len())?)?;
        if count > u64::from(snapshot.activity.task_count) || total > snapshot.task_bytes {
            return Err(error::corruption("unexpected task row"));
        }
        complete(saved.restore(read, &mut mode, None)?)?;
        if physical < 49 && saved.document.get("inherited_direction").is_some() {
            return Err(error::corruption("unexpected historical direction proof"));
        }
        if physical < 48 && saved.document.get("directions").is_some() {
            return Err(error::corruption(
                "unexpected historical definition direction",
            ));
        }
        if physical < 44 {
            require_historical_start(&saved.document)?;
        }
        peer_wake.observe(None, &saved);
        super::workspace::observe(&mut budget, &saved.document)?;
    }
    if !peer_wake.matches(None, snapshot, true) {
        return Err(error::corruption(
            "task peer wake differs from its uncertain starts",
        ));
    }
    if count != u64::from(snapshot.activity.task_count) || total != snapshot.task_bytes {
        return Err(error::corruption("workflow task row inventory mismatch"));
    }
    Ok(())
}

fn require_prior_membership(
    document: &serde_json::Value,
    work_index: Option<&serde_json::Value>,
) -> Result<(), PersistenceError> {
    if document.pointer("/steering/survivors").is_some()
        || work_index
            .and_then(|index| index.pointer("/0/live"))
            .and_then(serde_json::Value::as_object)
            .is_some_and(|live| live.values().any(|work| work.get("direction").is_some()))
    {
        return Err(error::corruption(
            "unexpected historical direction membership",
        ));
    }
    Ok(())
}

#[test]
fn earlier_formats_cannot_supply_new_membership() {
    use serde_json::json;
    let earlier = json!({"steering":{"allowed":["task"]}});
    let survivors = json!({"steering":{"survivors":{"task":1}}});
    let index = json!([{"live":{"task":{"direction":2}}},"digest"]);
    assert!(require_prior_membership(&earlier, None).is_ok());
    assert!(require_prior_membership(&survivors, None).is_err());
    assert!(require_prior_membership(&earlier, Some(&index)).is_err());
}
