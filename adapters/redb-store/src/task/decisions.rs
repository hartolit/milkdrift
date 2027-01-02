//! A generation can change the workflow controls and several proposals together.
//! Keep the control delta followed by one fact per changed source, in source order.
//! The head binds this sequence to the controls and open proposals in the workflow.
//! Closed proposals remain addressable without reading the earlier decisions.
#![deny(clippy::arithmetic_side_effects)]

use super::{add, bounds, rows};
use crate::{
    error, json,
    schema::{TASK_ADMISSIONS, TASK_DECISIONS, TASK_ROWS},
};
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_persistence::{
    MAX_RECENT_WORKFLOW_ACCEPTANCES, PersistenceError, WorkflowCommandAcceptance, WorkflowSnapshot,
};
use redb::{ReadableTable, ReadableTableMetadata, WriteTransaction};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

mod admissions;
mod assessment;
mod binding;
mod integrity;
mod operations;
mod steering;
pub(super) use admissions::read;
pub(crate) use assessment::check_earlier_operations;
pub(super) use integrity::{check, check_backfill, check_owner, check_owners};
pub(super) use operations::{check_entry_count, transition as check_operations};
pub(super) use steering::inherit;

const CONTROL_FIELDS: [&str; 11] = [
    "authority_generation",
    "account",
    "pause",
    "wait_question",
    "model_admission_wait",
    "finish_when_settled",
    "goal_check",
    "limits",
    "steering",
    "recent_acceptances",
    "feedback_basis",
];
type Controls = BTreeMap<String, Value>;
type Table<'a> = redb::Table<'a, &'static str, &'static [u8]>;

fn invalid() -> PersistenceError {
    error::corruption("workflow decisions differ from their history or current projection")
}

#[derive(Default, Serialize, PartialEq)]
struct Projection {
    controls: Controls,
    admissions: BTreeMap<TaskId, Value>,
}

impl Projection {
    fn from_snapshot(snapshot: &WorkflowSnapshot) -> Result<Option<Self>, PersistenceError> {
        let document = &snapshot.document;
        let versioned = document.get("schema_version").and_then(Value::as_u64) == Some(8);
        if versioned != document.get("recent_acceptances").is_some()
            || document
                .get("steering")
                .is_some_and(|value| !versioned || !value.is_object())
        {
            return Err(invalid());
        }
        let mut controls = CONTROL_FIELDS
            .iter()
            .filter_map(|&name| document.get(name).map(|v| (name.to_owned(), v.clone())))
            .collect::<Controls>();
        binding::project(document, &mut controls)?;
        assessment::project(snapshot, &mut controls)?;
        operations::project(document, &mut controls)?;
        // Sparse storage fixtures can have no runtime decisions at all.
        if controls.is_empty() && document.get("admissions").is_none() {
            return Ok(None);
        }
        let mut admissions = BTreeMap::new();
        if let Some(value) = document.get("admissions") {
            let map = value.as_object().ok_or_else(invalid)?;
            if u32::try_from(map.len()).map_or(true, |len| {
                len > milkdrift_blueprint::MAX_LIVE_WORKFLOW_TASKS
            }) {
                return Err(bounds("too many workflow admissions"));
            }
            for (id, value) in map {
                admissions.insert(TaskId::new(id).map_err(|_| invalid())?, value.clone());
            }
        }
        Ok(Some(Self {
            controls,
            admissions,
        }))
    }

    // A copy of physical 30–33 has an original head with no account.
    // Accept that head only for the exact policy already approved at
    // cutover. The first subsequent write records the account alongside
    // its other changes, without editing any historical decision.
    fn at_head(
        snapshot: &WorkflowSnapshot,
        saved: Option<&Head>,
    ) -> Result<Option<Self>, PersistenceError> {
        let Some(mut projection) = Self::from_snapshot(snapshot)? else {
            return if saved.is_none() {
                Ok(None)
            } else {
                Err(invalid())
            };
        };
        let saved = saved.ok_or_else(invalid)?;
        if saved.owner != snapshot.owner_actor {
            return Err(invalid());
        }
        if saved.current != projection.digest()? {
            let account = projection.controls.remove("account").ok_or_else(invalid)?;
            let limits = projection.controls.get("limits").ok_or_else(invalid)?;
            let limits = serde_json::from_value(limits.clone()).map_err(|_| invalid())?;
            let initial =
                milkdrift_blueprint::WorkflowAccount::initial(&limits).map_err(|_| invalid())?;
            if serde_json::to_value(initial)? != account || saved.current != projection.digest()? {
                return Err(invalid());
            }
        }
        Ok(Some(projection))
    }

    fn digest(&self) -> Result<String, PersistenceError> {
        Ok(digest(&serde_json::to_vec(self)?))
    }
}

// Automatic transitions and protected controls can leave the window alone.
// When it moves, retain the exact suffix and append only this acceptance.
// Replay the same rule while inspecting the append-only decision sequence.
fn check_acceptance(
    prior: &Controls,
    changed: &Controls,
    generation: u64,
    receipt: Option<&str>,
) -> Result<(), PersistenceError> {
    assessment::check_change(prior, changed, generation, receipt)?;
    if let Some(steering) = changed.get("steering")
        && (!steering.is_object() || receipt.is_none())
    {
        return Err(invalid());
    }
    let Some(value) = changed.get("recent_acceptances") else {
        return Ok(());
    };
    let previous = match prior.get("recent_acceptances") {
        Some(value) => value.as_array().ok_or_else(invalid)?.as_slice(),
        None => &[],
    };
    let (entry, retained) = value
        .as_array()
        .and_then(|entries| entries.split_last())
        .ok_or_else(invalid)?;
    let expected = match previous {
        [_, rest @ ..] if previous.len() == MAX_RECENT_WORKFLOW_ACCEPTANCES => rest,
        _ => previous,
    };
    let key = super::receipt_key(
        entry
            .get("actor")
            .and_then(Value::as_str)
            .ok_or_else(invalid)?,
        entry
            .get("key")
            .and_then(Value::as_str)
            .ok_or_else(invalid)?,
    )?;
    if previous.len() > MAX_RECENT_WORKFLOW_ACCEPTANCES
        || retained != expected
        || entry.as_object().is_none_or(|fields| fields.len() != 3)
        || entry.get("generation").and_then(Value::as_u64) != Some(generation)
        || receipt != Some(key.as_str())
    {
        return Err(invalid());
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Head {
    workflow: WorkflowId,
    owner: String,
    last: String,
    current: String,
}

// The chain and the pointer to its last record must remain byte-identical.
// Only the projection digest changes when a copy separates direction proofs.
pub(crate) fn preserve_decision(
    hash: &mut blake3::Hasher,
    key: &[u8],
    bytes: &[u8],
) -> Result<(), PersistenceError> {
    let (length, rest) = std::str::from_utf8(key)
        .map_err(|_| invalid())?
        .split_once(':')
        .ok_or_else(invalid)?;
    if length.parse::<usize>().map_err(|_| invalid())? == rest.len() {
        let saved: Head = json::decode(bytes, "workflow decision head")?;
        crate::schema::frame(
            hash,
            &serde_json::to_vec(&(saved.workflow, saved.owner, saved.last))?,
        );
    } else {
        crate::schema::frame(hash, bytes);
    }
    Ok(())
}

pub(super) fn adopt(
    write: &WriteTransaction,
    prior: &WorkflowSnapshot,
    next: &WorkflowSnapshot,
) -> Result<(), PersistenceError> {
    let mut decisions = write.open_table(TASK_DECISIONS).map_err(error::redb)?;
    let mut saved = head(&decisions, &prior.workflow, prior.generation)?.ok_or_else(invalid)?;
    Projection::at_head(prior, Some(&saved))?.ok_or_else(invalid)?;
    saved.current = Projection::from_snapshot(next)?
        .ok_or_else(invalid)?
        .digest()?;
    let value = json::encode(&saved, "workflow decision head")?;
    let previous = decisions
        .insert(rows::prefix(&prior.workflow).as_str(), value.as_slice())
        .map_err(error::redb)?
        .ok_or_else(invalid)?;
    if previous.value().len() != value.len() {
        return Err(invalid());
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    workflow: WorkflowId,
    generation: u64,
    observed: bool,
    receipt: Option<String>,
    previous: Option<String>,
    change: Change,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
enum Change {
    Controls(Controls),
    Admission { source: TaskId, value: Value },
}

fn digest(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

fn address(base: &str, generation: u64, source: Option<&TaskId>) -> String {
    format!(
        "{base}:{generation:020}:{}",
        source.map_or("", TaskId::as_str)
    )
}

impl Decision {
    fn key(&self, base: &str) -> String {
        let source = match &self.change {
            Change::Controls(_) => None,
            Change::Admission { source, .. } => Some(source),
        };
        address(base, self.generation, source)
    }

    fn decode(
        workflow: &WorkflowId,
        generation: u64,
        key: &str,
        bytes: &[u8],
    ) -> Result<Self, PersistenceError> {
        let saved: Self = json::decode(bytes, "workflow decision")?;
        if saved.workflow != *workflow
            || !(1..=generation).contains(&saved.generation)
            || saved.key(&rows::prefix(workflow)) != key
            || saved.observed && saved.receipt.is_some()
        {
            return Err(invalid());
        }
        Ok(saved)
    }
}

// The bare length-prefixed workflow key holds the only replaceable record.
// Both digests have a fixed width, so only its initial insertion is charged.
fn head(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    workflow: &WorkflowId,
    generation: u64,
) -> Result<Option<Head>, PersistenceError> {
    let base = rows::prefix(workflow);
    let start = format!("{base}:");
    let end = format!("{base};");
    let last = table
        .range(start.as_str()..end.as_str())
        .map_err(error::redb)?
        .next_back()
        .transpose()
        .map_err(error::redb)?;
    let row = table.get(base.as_str()).map_err(error::redb)?;
    match (row, last) {
        (None, None) => Ok(None),
        (Some(row), Some((key, value))) => {
            let saved: Head = json::decode(row.value(), "workflow decision head")?;
            if saved.workflow != *workflow || saved.last != digest(value.value()) {
                return Err(invalid());
            }
            Decision::decode(workflow, generation, key.value(), value.value())?;
            Ok(Some(saved))
        }
        _ => Err(invalid()),
    }
}

fn charge(key: &str, value: &[u8]) -> Result<u64, PersistenceError> {
    add(key.len() as u64, value.len() as u64)
}

fn append(table: &mut Table<'_>, key: &str, bytes: &[u8]) -> Result<u64, PersistenceError> {
    if table.insert(key, bytes).map_err(error::redb)?.is_some() {
        return Err(invalid());
    }
    charge(key, bytes)
}

pub(super) fn apply(
    write: &WriteTransaction,
    old: Option<&WorkflowSnapshot>,
    next: &mut WorkflowSnapshot,
    receipt: Option<(&str, &WorkflowCommandAcceptance)>,
) -> Result<u64, PersistenceError> {
    binding::check_change(old, next, receipt.map(|(_, command)| command))?;
    assessment::check_sources(old, next, receipt.is_some())?;
    save(write, old, next, receipt, false)
}

pub(super) fn backfill(
    write: &WriteTransaction,
    next: &mut WorkflowSnapshot,
) -> Result<u64, PersistenceError> {
    save(write, None, next, None, true)
}

fn save(
    write: &WriteTransaction,
    old: Option<&WorkflowSnapshot>,
    next: &mut WorkflowSnapshot,
    receipt: Option<(&str, &WorkflowCommandAcceptance)>,
    observed: bool,
) -> Result<u64, PersistenceError> {
    let workflow = &next.workflow;
    let base = rows::prefix(workflow);
    let generation = old.map_or(0, |row| row.generation);
    let mut decisions = write.open_table(TASK_DECISIONS).map_err(error::redb)?;
    let mut index = write.open_table(TASK_ADMISSIONS).map_err(error::redb)?;
    let saved = head(&decisions, workflow, generation)?;
    if saved
        .as_ref()
        .is_some_and(|head| head.owner != next.owner_actor)
    {
        return Err(invalid());
    }
    let prior = old
        .map(|snapshot| Projection::at_head(snapshot, saved.as_ref()))
        .transpose()?
        .flatten();
    let Some(mut current) = Projection::from_snapshot(next)? else {
        return if prior.is_some() {
            Err(invalid())
        } else {
            Ok(0)
        };
    };
    let prior = prior.unwrap_or_default();
    if old.is_some_and(|s| s.document.get("admissions").is_some())
        && next.document.get("admissions").is_none()
        || prior
            .controls
            .keys()
            .any(|name| name != operations::KEY && !current.controls.contains_key(name))
        || prior
            .admissions
            .keys()
            .any(|id| !current.admissions.contains_key(id))
    {
        return Err(bounds("workflow decisions cannot be removed"));
    }
    let mut changes = Vec::new();
    let mut controls = current.controls.clone();
    if prior.controls.contains_key(operations::KEY) && !controls.contains_key(operations::KEY) {
        controls.insert(operations::KEY.to_owned(), Value::Null);
    }
    controls.retain(|name, value| prior.controls.get(name) != Some(value));
    assessment::compact(&prior.controls, &mut controls)?;
    check_acceptance(
        &prior.controls,
        &controls,
        next.generation,
        receipt.map(|(key, _)| key),
    )?;
    steering::compact(&prior.controls, &mut controls, next.generation)?;
    if saved.is_none() || !controls.is_empty() {
        changes.push(Change::Controls(controls));
    }
    let tasks = write.open_table(TASK_ROWS).map_err(error::redb)?;
    if ["assessment", "steering"].iter().any(|name| {
        old.and_then(|snapshot| snapshot.document.get(*name)) != next.document.get(*name)
    }) {
        assessment::check_pins(&tasks, next)?;
    }
    for (source, value) in &current.admissions {
        let previous = prior.admissions.get(source);
        if previous == Some(value) {
            continue;
        }
        if let Some(archived) =
            admissions::lookup(&index, &decisions, workflow, generation, source)?
        {
            if previous.is_some() || archived != *value {
                return Err(invalid());
            }
            continue;
        }
        let status = admissions::verify(source, value, previous, next.generation, observed)?;
        status.require_tasks(&tasks, &base, source)?;
        if status.closed() && !observed {
            let (key, command) = receipt.ok_or_else(invalid)?;
            status.require_acceptance(
                &next.owner_actor,
                key,
                command,
                workflow,
                next.generation,
            )?;
        }
        changes.push(Change::Admission {
            source: source.clone(),
            value: value.clone(),
        });
    }
    current
        .admissions
        .retain(|_, value| !admissions::is_closed(value));
    if let Some(metadata) = next
        .document
        .get_mut("admissions")
        .and_then(Value::as_object_mut)
    {
        metadata.retain(|_, value| !admissions::is_closed(value));
    }
    if changes.is_empty() {
        return Ok(0);
    }
    let links_before = index.len().map_err(error::redb)?;
    let mut previous = saved.map(|h| h.last);
    let mut bytes = 0;
    for change in changes {
        let decision = Decision {
            workflow: workflow.clone(),
            generation: next.generation,
            observed,
            receipt: receipt.map(|(key, _)| key.to_owned()),
            previous,
            change,
        };
        let value = json::encode(&decision, "workflow decision")?;
        bytes = add(bytes, append(&mut decisions, &decision.key(&base), &value)?)?;
        let hash = digest(&value);
        if let Change::Admission { source, value } = &decision.change
            && admissions::is_closed(value)
        {
            bytes = add(
                bytes,
                admissions::insert(&mut index, &base, source, value, next.generation, &hash)?,
            )?;
        }
        previous = Some(hash);
    }
    if !observed {
        super::collection::record_growth(
            write,
            super::collection::Pins::Admissions,
            links_before,
            index.len().map_err(error::redb)?,
        )?;
    }
    let head = Head {
        workflow: workflow.clone(),
        owner: next.owner_actor.clone(),
        last: previous.ok_or_else(invalid)?,
        current: current.digest()?,
    };
    let value = json::encode(&head, "workflow decision head")?;
    let replaced = decisions
        .insert(base.as_str(), value.as_slice())
        .map_err(error::redb)?;
    if let Some(row) = replaced {
        if row.value().len() != value.len() {
            return Err(invalid());
        }
    } else {
        bytes = add(bytes, charge(&base, &value)?)?;
    }
    Ok(bytes)
}
