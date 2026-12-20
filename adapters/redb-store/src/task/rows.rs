//! Address one task under a guarded workflow generation. Missing changes leave
//! existing rows untouched, including retained stopped and withdrawn tasks.
use super::{MAX_WORKFLOW_PAGE_BYTES, WorkflowSnapshot, add, bounds, headers, replace};
use crate::{
    error, json,
    schema::{TASK_HEADERS, TASK_ROWS},
};
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_persistence::{MAX_WORKFLOW_DOCUMENT_BYTES, PersistenceError, StoredTaskPage};
use redb::ReadableTable;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    workflow: WorkflowId,
    task: TaskId,
    generation: u64,
    document: serde_json::Value,
}

fn prefix(workflow: &WorkflowId) -> String {
    format!("{}:{workflow}", workflow.as_str().len())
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

pub(super) fn get(
    read: &redb::ReadTransaction,
    workflow: &WorkflowId,
    generation: u64,
    task: &TaskId,
) -> Result<Option<serde_json::Value>, PersistenceError> {
    guard(read, workflow, generation)?;
    let table = read.open_table(TASK_ROWS).map_err(error::redb)?;
    let key = format!("{}{task}", prefix(workflow));
    table
        .get(key.as_str())
        .map_err(error::redb)?
        .map(|value| row(value.value(), workflow, generation, task.as_str()).map(|r| r.document))
        .transpose()
}

pub(super) fn guard(
    read: &redb::ReadTransaction,
    workflow: &WorkflowId,
    generation: u64,
) -> Result<(), PersistenceError> {
    let heads = read.open_table(TASK_HEADERS).map_err(error::redb)?;
    let actual = heads
        .get(workflow.as_str())
        .map_err(error::redb)?
        .map(|value| {
            headers::decode(workflow.as_str(), value.value()).map(|header| header.generation)
        })
        .transpose()?;
    if actual != Some(generation) {
        return Err(PersistenceError::WorkflowGenerationConflict {
            workflow: workflow.clone(),
            expected: Some(generation),
            actual,
        });
    }
    Ok(())
}

pub(super) fn page(
    read: &redb::ReadTransaction,
    workflow: &WorkflowId,
    generation: u64,
    after: Option<&TaskId>,
    limit: u16,
) -> Result<StoredTaskPage, PersistenceError> {
    if !(1..=200).contains(&limit) {
        return Err(bounds("task page must contain 1..=200 records"));
    }
    guard(read, workflow, generation)?;
    let table = read.open_table(TASK_ROWS).map_err(error::redb)?;
    let prefix = prefix(workflow);
    let start = format!("{prefix}{}", after.map_or("", TaskId::as_str));
    let mut items: Vec<(TaskId, serde_json::Value)> = Vec::new();
    let mut next = None;
    let mut remaining = MAX_WORKFLOW_PAGE_BYTES;
    for entry in table.range(start.as_str()..).map_err(error::redb)? {
        let (key, bytes) = entry.map_err(error::redb)?;
        let Some(id) = key.value().strip_prefix(&prefix) else {
            break;
        };
        if after.is_some_and(|after| after.as_str() == id) {
            continue;
        }
        if items.len() == usize::from(limit) || !items.is_empty() && bytes.value().len() > remaining
        {
            next = items.last().map(|(id, _)| id.clone());
            break;
        }
        remaining = remaining.saturating_sub(bytes.value().len());
        let saved = row(bytes.value(), workflow, generation, id)?;
        items.push((saved.task, saved.document));
    }
    Ok(StoredTaskPage { items, next })
}

pub(super) fn apply(
    write: &redb::WriteTransaction,
    old: Option<&WorkflowSnapshot>,
    snapshot: &mut WorkflowSnapshot,
    changes: BTreeMap<TaskId, serde_json::Value>,
) -> Result<(), PersistenceError> {
    let mut table = write.open_table(TASK_ROWS).map_err(error::redb)?;
    let mut bytes = old.map_or(0, |row| row.task_bytes);
    let mut count = old.map_or(0, |row| row.activity.task_count);
    let prefix = prefix(&snapshot.workflow);
    for (task, document) in changes {
        if document.get("id").and_then(serde_json::Value::as_str) != Some(task.as_str()) {
            return Err(bounds("task row does not match the addressed identity"));
        }
        let key = format!("{prefix}{task}");
        let prior = table.get(key.as_str()).map_err(error::redb)?;
        let old_len = if let Some(value) = &prior {
            let previous = row(
                value.value(),
                &snapshot.workflow,
                old.map_or(0, |row| row.generation),
                task.as_str(),
            )?;
            if previous.document == document {
                continue;
            }
            value.value().len() as u64
        } else {
            count = count
                .checked_add(1)
                .ok_or_else(|| bounds("workflow task count overflow"))?;
            0
        };
        drop(prior);
        let value = json::encode(
            &Row {
                workflow: snapshot.workflow.clone(),
                task,
                generation: snapshot.generation,
                document,
            },
            "workflow task row",
        )?;
        bytes = replace(bytes, old_len, value.len() as u64)?;
        table
            .insert(key.as_str(), value.as_slice())
            .map_err(error::redb)?;
    }
    if count != snapshot.activity.task_count || count > 4096 {
        return Err(bounds("workflow task count differs from accepted rows"));
    }
    let core = serde_json::to_vec(&snapshot.document)?.len() as u64;
    if add(add(bytes, core)?, snapshot.reserved_bytes)? > MAX_WORKFLOW_DOCUMENT_BYTES as u64 {
        return Err(bounds(
            "task rows and future records exceed the workflow byte limit",
        ));
    }
    snapshot.task_bytes = bytes;
    Ok(())
}

pub(super) fn check(
    read: &redb::ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<(), PersistenceError> {
    let table = read.open_table(TASK_ROWS).map_err(error::redb)?;
    let prefix = prefix(&snapshot.workflow);
    let mut count = 0;
    let mut total = 0;
    for entry in table.range(prefix.as_str()..).map_err(error::redb)? {
        let (key, bytes) = entry.map_err(error::redb)?;
        let Some(id) = key.value().strip_prefix(&prefix) else {
            break;
        };
        count = add(count, 1)?;
        total = add(total, bytes.value().len() as u64)?;
        if count > u64::from(snapshot.activity.task_count) || total > snapshot.task_bytes {
            return Err(error::corruption("unexpected task row"));
        }
        row(bytes.value(), &snapshot.workflow, snapshot.generation, id)?;
    }
    if count != u64::from(snapshot.activity.task_count) || total != snapshot.task_bytes {
        return Err(error::corruption("workflow task row inventory mismatch"));
    }
    Ok(())
}
