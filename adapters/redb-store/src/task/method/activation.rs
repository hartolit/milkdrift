//! A use and its new tasks must win the same transaction. Each retained
//! member points to one shared immutable snapshot, even after local edits.
use super::{Closed, History, bounds, catalog, charge, invalid, parameters::Origin, rearm, save};
use crate::{
    error, json,
    schema::{
        METHOD_ACTIVATIONS, METHOD_CATALOG, METHOD_ORIGINS, TASK_HEADERS, TASK_RECEIPTS, TASK_ROWS,
    },
    task::{checked_receipt, receipt_key, rows},
};
use milkdrift_blueprint::{TaskId, WorkflowId, method};
use milkdrift_persistence::{
    PersistenceError, WorkflowCommandAcceptance, WorkflowCommit, method::MethodActivation,
};
use redb::{ReadTransaction, ReadableTable, WriteTransaction};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn source_digests(saved: &MethodActivation) -> Result<BTreeMap<String, String>, PersistenceError> {
    saved
        .sources
        .iter()
        .map(|(id, source)| {
            let content = serde_json::to_vec(source)?;
            Ok((id.clone(), blake3::hash(&content).to_string()))
        })
        .collect()
}

fn snapshot(bytes: &[u8]) -> Result<MethodActivation, PersistenceError> {
    let (digests, saved): (BTreeMap<String, String>, MethodActivation) =
        json::decode(bytes, "method activation")?;
    if source_digests(&saved)? != digests {
        return Err(invalid());
    }
    Ok(saved)
}

fn verify_result(
    saved: &MethodActivation,
    command: &WorkflowCommandAcceptance,
) -> Result<(), PersistenceError> {
    let entry = &saved.selection;
    if entry.actor.as_str() != command.actor
        || command.key != saved.receipt_key
        || saved.receipt_key != entry.id
        || command.reserved_action.is_some()
        || command.result.get("aliases") != Some(&serde_json::to_value(&saved.aliases)?)
        || command.result.get("method")
            != Some(&json!({
                "use_id":entry.id,"version":entry.version,"exports":saved.exports
            }))
    {
        return Err(bounds(
            "method acceptance must include the exact use, assigned aliases and exports",
        ));
    }
    Ok(())
}

pub(super) fn lookup(
    read: &ReadTransaction,
    id: &str,
) -> Result<Option<MethodActivation>, PersistenceError> {
    let table = read.open_table(METHOD_ACTIVATIONS).map_err(error::redb)?;
    let Some(bytes) = table.get(id).map_err(error::redb)? else {
        return Ok(None);
    };
    let saved = snapshot(bytes.value())?;
    let key = receipt_key(saved.selection.actor.as_str(), id)?;
    let receipts = read.open_table(TASK_RECEIPTS).map_err(error::redb)?;
    let row = receipts
        .get(key.as_str())
        .map_err(error::redb)?
        .ok_or_else(invalid)?;
    let headers = read.open_table(TASK_HEADERS).map_err(error::redb)?;
    let receipt = checked_receipt(&headers, &key, row.value())?;
    if saved.selection.workflow != receipt.workflow || saved.generation != receipt.generation {
        return Err(invalid());
    }
    verify_result(&saved, &receipt.acceptance).map_err(|_| invalid())?;
    Ok(Some(saved))
}

pub(super) fn link(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    key: &str,
) -> Result<Option<String>, PersistenceError> {
    Ok(Origin::lookup(table, key)?.map(|origin| origin.id))
}

pub(super) fn origin(
    read: &ReadTransaction,
    workflow: &WorkflowId,
    task: &TaskId,
) -> Result<Option<MethodActivation>, PersistenceError> {
    let key = format!("{}{task}", rows::prefix(workflow));
    let links = read.open_table(METHOD_ORIGINS).map_err(error::redb)?;
    let Some(id) = link(&links, &key)? else {
        return Ok(None);
    };
    let saved = lookup(read, &id)?.ok_or_else(invalid)?;
    if &saved.selection.workflow != workflow || !saved.aliases.values().any(|id| id == task) {
        return Err(invalid());
    }
    Ok(Some(saved))
}

// Reuse the blueprint traversal to verify a closed set of sources, not
// merely that every source the caller chose to include still exists.
pub(super) fn verify_expansion(
    saved: &MethodActivation,
) -> Result<method::MethodExpansion, PersistenceError> {
    let entry = &saved.selection;
    let expanded = method::expand(
        &entry.method_id,
        |id| saved.sources.get(id).map(|p| &p.template),
        &entry.bindings,
    )
    .map_err(|reason| bounds(reason.to_string()))?;
    if expanded.interface != entry.interface
        || expanded.sources.len() != saved.sources.len()
        || expanded.tasks.len() != saved.aliases.len()
        || saved.aliases.values().collect::<BTreeSet<_>>().len() != saved.aliases.len()
        || expanded
            .tasks
            .iter()
            .any(|task| !saved.aliases.contains_key(&task.alias))
        || expanded.exports.len() != saved.exports.len()
    {
        return Err(bounds(
            "method activation requires all sources and exactly one new task per alias",
        ));
    }
    for (name, original) in &expanded.exports {
        if saved.exports.get(name).is_none_or(|export| {
            saved.aliases.get(&original.task) != Some(&export.task)
                || original.output != export.output
        }) {
            return Err(bounds(
                "method export must name its assigned producer and output",
            ));
        }
    }
    Ok(expanded)
}

pub(in crate::task) fn activate(
    write: &WriteTransaction,
    commit: &WorkflowCommit,
    saved: &MethodActivation,
) -> Result<(), PersistenceError> {
    let entry = &saved.selection;
    let generation = commit
        .expected_generation
        .ok_or(PersistenceError::MethodConflict)?;
    let command = commit
        .command
        .as_ref()
        .ok_or_else(|| bounds("method activation requires a workflow receipt"))?;
    verify_result(saved, command)?;
    let mut table = write.open_table(METHOD_CATALOG).map_err(error::redb)?;
    let (mut current, mut history) = catalog(&table)?;
    if entry.workflow != commit.snapshot.workflow
        || saved.generation != commit.snapshot.generation
        || current.revision != saved.revision
        || current.queued.remove(&entry.id).as_ref() != Some(entry)
        || saved
            .sources
            .iter()
            .any(|(id, source)| current.templates.get(id) != Some(source))
        || history.closed.contains_key(&entry.id)
    {
        return Err(PersistenceError::MethodConflict);
    }
    let expanded = verify_expansion(saved)?;
    let tasks = write.open_table(TASK_ROWS).map_err(error::redb)?;
    let base = rows::prefix(&entry.workflow);
    let mut origins = write.open_table(METHOD_ORIGINS).map_err(error::redb)?;
    let mut snapshots = write.open_table(METHOD_ACTIVATIONS).map_err(error::redb)?;
    for added in expanded.tasks {
        let task = saved.aliases.get(&added.alias).ok_or_else(invalid)?;
        let key = format!("{base}{task}");
        let document = commit
            .task_rows
            .get(task)
            .ok_or_else(|| bounds("missing task from method activation"))?;
        if tasks.get(key.as_str()).map_err(error::redb)?.is_some()
            || document.get("removed") == Some(&Value::Bool(true))
            || document.get("version").and_then(Value::as_u64) != Some(1)
            || document
                .pointer("/definition/instructions")
                .and_then(Value::as_str)
                != Some(added.definition.instructions.as_str())
            || document.pointer("/definition/outputs")
                != Some(&serde_json::to_value(&added.definition.outputs)?)
        {
            return Err(bounds(
                "each new method task must keep its selected instructions and reviewed outputs",
            ));
        }
        let bytes = json::encode(
            &Origin::initial(&key, &entry.id, &added.definition, document)?,
            "method origin",
        )?;
        history.append(&mut origins, &key, &bytes)?;
    }
    // Ordinary admission can also advance clocks on older tasks. No other
    // fresh identity may enter the workflow under this activation receipt.
    for task in commit.task_rows.keys() {
        if !saved.aliases.values().any(|id| id == task)
            && tasks
                .get(format!("{base}{task}").as_str())
                .map_err(error::redb)?
                .is_none()
        {
            return Err(bounds("unmapped task in method activation"));
        }
    }
    let bytes = json::encode(&(source_digests(saved)?, saved), "method activation")?;
    history.append(&mut snapshots, &entry.id, &bytes)?;
    history.closed.insert(
        entry.id.clone(),
        Closed::Activated {
            generation: saved.generation,
        },
    );
    super::dequeue(&mut table, entry)?;
    rearm(write, entry, generation, &current.queued)?;
    save(&mut table, &current, &mut history)
}

// The first definition already has an immutable address. Compare only
// published contracts against it, allowing changes to the local approach.
pub(in crate::task) fn guard_revision(
    write: &WriteTransaction,
    key: &str,
    snapshot: &milkdrift_persistence::WorkflowSnapshot,
    task: &TaskId,
    document: &Value,
) -> Result<(), PersistenceError> {
    let mut links = write.open_table(METHOD_ORIGINS).map_err(error::redb)?;
    let Some(origin) = Origin::lookup(&links, key)? else {
        return Ok(());
    };
    let table = write.open_table(METHOD_ACTIVATIONS).map_err(error::redb)?;
    let bytes = table
        .get(origin.id.as_str())
        .map_err(error::redb)?
        .ok_or_else(invalid)?;
    let saved = self::snapshot(bytes.value())?;
    if saved.selection.workflow != snapshot.workflow
        || saved.selection.id != origin.id
        || !saved.aliases.values().any(|id| id == task)
    {
        return Err(invalid());
    }
    for export in saved.exports.values().filter(|export| &export.task == task) {
        let original = document
            .pointer("/previous_definitions/0/outputs")
            .and_then(|outputs| outputs.get(&export.output));
        let next = document
            .pointer("/definition/outputs")
            .and_then(|outputs| outputs.get(&export.output));
        if original.is_none()
            || original != next
            || document.get("removed") == Some(&Value::Bool(true))
        {
            return Err(bounds(
                "keep the original producer and output declaration for this method export",
            ));
        }
    }
    origin.revise(write, &mut links, snapshot, document)
}

// The last retained member releases the shared snapshot. Queue closures
// and workflow receipts remain available for exact recovery.
pub(in crate::task) fn release(
    write: &WriteTransaction,
    workflow: &WorkflowId,
    task: &TaskId,
) -> Result<(), PersistenceError> {
    let base = rows::prefix(workflow);
    let key = format!("{base}{task}");
    let mut origins = write.open_table(METHOD_ORIGINS).map_err(error::redb)?;
    let Some(bytes) = origins.remove(key.as_str()).map_err(error::redb)? else {
        return Ok(());
    };
    let id = Origin::decode(&key, bytes.value())?.id;
    let mut table = write.open_table(METHOD_CATALOG).map_err(error::redb)?;
    let mut history = History::load(&table)?;
    history.bytes = history
        .bytes
        .checked_sub(charge(&key, bytes.value())?)
        .ok_or_else(invalid)?;
    drop(bytes);
    let mut snapshots = write.open_table(METHOD_ACTIVATIONS).map_err(error::redb)?;
    let row = snapshots
        .get(id.as_str())
        .map_err(error::redb)?
        .ok_or_else(invalid)?;
    let saved = snapshot(row.value())?;
    if &saved.selection.workflow != workflow
        || saved.selection.id != id
        || !saved.aliases.values().any(|id| id == task)
    {
        return Err(invalid());
    }
    let tasks = write.open_table(TASK_ROWS).map_err(error::redb)?;
    let mut remaining = false;
    for member in saved.aliases.values() {
        let key = format!("{base}{member}");
        let retained = tasks.get(key.as_str()).map_err(error::redb)?.is_some();
        if link(&origins, &key)?.as_ref() != retained.then_some(&id) {
            return Err(invalid());
        }
        remaining |= retained;
    }
    if !remaining {
        history.bytes = history
            .bytes
            .checked_sub(charge(&id, row.value())?)
            .ok_or_else(invalid)?;
        drop(row);
        snapshots.remove(id.as_str()).map_err(error::redb)?;
    }
    history.save(&mut table)
}
