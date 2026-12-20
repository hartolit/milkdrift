//! An uploaded file can be replaced twice before any consumer starts.
//! Preserve the exact binding behind each artifact reference. The input
//! head identifies current use separately from historical ownership.
use super::{WorkflowInputPosition, decode};
use crate::{
    error,
    schema::{TASK_INPUT_PINS, TASK_INPUTS},
    task::{add, rows},
};
use milkdrift_blueprint::{TaskInputValue, WorkflowId};
use milkdrift_persistence::PersistenceError;
use redb::{ReadTransaction, WriteTransaction};

fn artifact(value: &TaskInputValue) -> Option<&str> {
    match value {
        TaskInputValue::TextFile {
            source_artifact, ..
        } => source_artifact.as_deref(),
        TaskInputValue::Artifact { reference } => Some(reference.identity()),
        TaskInputValue::Absent | TaskInputValue::Text { .. } | TaskInputValue::Json { .. } => None,
    }
}

fn key(workflow: &WorkflowId, id: &str, position: WorkflowInputPosition) -> String {
    // Artifact identities can fill a whole scan cursor by themselves. Retain
    // the complete identity in the value and validate it against the binding.
    format!(
        "{}{}:{:020}:{:05}",
        rows::prefix(workflow),
        blake3::hash(id.as_bytes()),
        position.generation,
        position.ordinal
    )
}

fn invalid() -> PersistenceError {
    error::corruption("supplied artifact link differs from its accepted binding")
}

pub(super) fn insert(
    write: &WriteTransaction,
    workflow: &WorkflowId,
    position: WorkflowInputPosition,
    value: &TaskInputValue,
) -> Result<u64, PersistenceError> {
    let Some(id) = artifact(value) else {
        return Ok(0);
    };
    let address = key(workflow, id, position);
    if write
        .open_table(TASK_INPUT_PINS)
        .map_err(error::redb)?
        .insert(address.as_str(), id.as_bytes())
        .map_err(error::redb)?
        .is_some()
    {
        return Err(invalid());
    }
    add(address.len() as u64, id.len() as u64)
}

fn inventory(
    read: &ReadTransaction,
    workflow: &WorkflowId,
    mut visit: impl FnMut(WorkflowInputPosition, &TaskInputValue) -> Result<u64, PersistenceError>,
) -> Result<u64, PersistenceError> {
    let prefix = format!("{}:", rows::prefix(workflow));
    let table = read.open_table(TASK_INPUTS).map_err(error::redb)?;
    let mut total = 0;
    for entry in table.range(prefix.as_str()..).map_err(error::redb)? {
        let (address, bytes) = entry.map_err(error::redb)?;
        if !address.value().starts_with(&prefix) {
            break;
        }
        let row = decode(address.value(), bytes.value())?;
        if row.workflow != *workflow {
            return Err(invalid());
        }
        total = add(total, visit(row.position, &row.binding.value)?)?;
    }
    Ok(total)
}

pub(in crate::task) fn backfill(
    write: &WriteTransaction,
    read: &ReadTransaction,
    workflow: &WorkflowId,
) -> Result<u64, PersistenceError> {
    drop(write.open_table(TASK_INPUT_PINS).map_err(error::redb)?);
    inventory(read, workflow, |position, value| {
        insert(write, workflow, position, value)
    })
}

pub(in crate::task) fn check(
    read: &ReadTransaction,
    workflow: &WorkflowId,
) -> Result<u64, PersistenceError> {
    let pins = read.open_table(TASK_INPUT_PINS).map_err(error::redb)?;
    let expected = inventory(read, workflow, |position, value| {
        let Some(id) = artifact(value) else {
            return Ok(0);
        };
        let address = key(workflow, id, position);
        let pin = pins
            .get(address.as_str())
            .map_err(error::redb)?
            .ok_or_else(invalid)?;
        if pin.value() != id.as_bytes() {
            return Err(invalid());
        }
        add(address.len() as u64, id.len() as u64)
    })?;
    let prefix = rows::prefix(workflow);
    let mut actual = 0;
    for entry in pins.range(prefix.as_str()..).map_err(error::redb)? {
        let (address, bytes) = entry.map_err(error::redb)?;
        if !address.value().starts_with(&prefix) {
            break;
        }
        actual = add(
            actual,
            add(address.value().len() as u64, bytes.value().len() as u64)?,
        )?;
    }
    if expected != actual {
        return Err(invalid());
    }
    Ok(actual)
}
