//! Candidate selection reads compact projections, never the task history.
//! The guarded writer and the integrity scan both compare against the same projection.
use super::{MAX_WORKFLOW_PAGE_BYTES, WorkflowSnapshot, bounds, identity};
use crate::{error, json, schema::TASK_HEADERS};
use milkdrift_persistence::{PersistenceError, WorkflowHeader, WorkflowHeaders};
use redb::ReadableTable;

fn encoded(snapshot: &WorkflowSnapshot) -> Result<Vec<u8>, PersistenceError> {
    json::encode(
        &WorkflowHeader {
            workflow: snapshot.workflow.clone(),
            document_version: snapshot
                .document
                .get("schema_version")
                .and_then(serde_json::Value::as_u64),
            generation: snapshot.generation,
            title: snapshot.title.clone(),
            description: snapshot.description.clone(),
            updated_at: snapshot.updated_at,
            activity: snapshot.activity.clone(),
        },
        "workflow header",
    )
}

pub(super) fn decode(key: &str, bytes: &[u8]) -> Result<WorkflowHeader, PersistenceError> {
    let header: WorkflowHeader = json::decode(bytes, "workflow header")?;
    if header.workflow.as_str() != key || header.generation == 0 {
        return Err(error::corruption("workflow header identity mismatch"));
    }
    Ok(header)
}

pub(super) fn page(
    read: &redb::ReadTransaction,
    after: Option<&str>,
    limit: u16,
) -> Result<WorkflowHeaders, PersistenceError> {
    if !(1..=200).contains(&limit) {
        return Err(bounds("workflow header page must contain 1..=200 records"));
    }
    if let Some(cursor) = after {
        identity(cursor)?;
    }
    let table = read.open_table(TASK_HEADERS).map_err(error::redb)?;
    let mut items: Vec<WorkflowHeader> = Vec::new();
    let mut remaining = MAX_WORKFLOW_PAGE_BYTES;
    let mut next = None;
    for row in table.range(after.unwrap_or("")..).map_err(error::redb)? {
        let (key, value) = row.map_err(error::redb)?;
        if Some(key.value()) == after {
            continue;
        }
        if items.len() == usize::from(limit) || value.value().len() > remaining {
            let last = items
                .last()
                .ok_or_else(|| error::corruption("oversized workflow header"))?;
            next = Some(last.workflow.to_string());
            break;
        }
        remaining = remaining.saturating_sub(value.value().len());
        items.push(decode(key.value(), value.value())?);
    }
    Ok(WorkflowHeaders { items, next })
}

pub(super) fn check(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    key: &str,
    snapshot: Option<&WorkflowSnapshot>,
) -> Result<u64, PersistenceError> {
    let stored = table.get(key).map_err(error::redb)?;
    let expected = snapshot.map(encoded).transpose()?;
    if stored.as_ref().map(redb::AccessGuard::value) != expected.as_deref() {
        return Err(error::corruption(
            "workflow header differs from its accepted record",
        ));
    }
    Ok(expected.map_or(0, |row| row.len() as u64))
}

pub(super) fn replace(
    write: &redb::WriteTransaction,
    previous: Option<&WorkflowSnapshot>,
    snapshot: &WorkflowSnapshot,
    history: u64,
) -> Result<u64, PersistenceError> {
    let mut table = write.open_table(TASK_HEADERS).map_err(error::redb)?;
    let key = snapshot.workflow.as_str();
    let old_len = check(&table, key, previous)?;
    let next = encoded(snapshot)?;
    table.insert(key, next.as_slice()).map_err(error::redb)?;
    super::replace(history, old_len, next.len() as u64)
}
