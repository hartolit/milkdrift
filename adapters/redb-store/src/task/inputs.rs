//! A binding's address records its place in the accepted request, even when a
//! later action in that request replaces it. Only the latest addresses travel
//! with the workflow. Earlier values remain in individually checked rows.
#![deny(clippy::arithmetic_side_effects)]

use super::{Accounting, WorkflowSnapshot, add, bounds, read_receipt};
use crate::{
    error, json,
    schema::{TASK_ACCOUNTING, TASK_INPUTS, TASK_RECEIPTS, TASK_WORKFLOWS},
};
use milkdrift_blueprint::{
    MAX_TASK_BATCH_ACTIONS, MAX_WORKFLOW_INPUTS, TaskInputValue, WorkflowId,
};
use milkdrift_persistence::{PersistenceError, WorkflowInputBinding, WorkflowInputPosition};
use redb::{ReadTransaction, ReadableTable, ReadableTableMetadata, WriteTransaction};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub(super) mod pins;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    workflow: WorkflowId,
    position: WorkflowInputPosition,
    binding: WorkflowInputBinding,
    previous: Option<WorkflowInputPosition>,
    receipt: Option<String>,
}

fn key(workflow: &WorkflowId, position: WorkflowInputPosition) -> String {
    // Imported and accepted values must never occupy the same position.
    format!(
        "{}:{workflow}:{:020}:{:05}",
        workflow.as_str().len(),
        position.generation,
        position.ordinal
    )
}

fn ordered_by_name(position: WorkflowInputPosition) -> bool {
    position.cutover || position.generation == 1
}

fn decode(address: &str, bytes: &[u8]) -> Result<Row, PersistenceError> {
    let row: Row = json::decode(bytes, "workflow input")?;
    let position = row.position;
    let ordered = ordered_by_name(position);
    if key(&row.workflow, position) != address
        || position.generation == 0
        || position.cutover != row.receipt.is_none()
        || usize::from(position.ordinal)
            >= if ordered {
                MAX_WORKFLOW_INPUTS
            } else {
                MAX_TASK_BATCH_ACTIONS
            }
        || row.previous.is_some_and(|prior| {
            ordered || (prior.generation, prior.ordinal) >= (position.generation, position.ordinal)
        })
        || row.binding.validate().is_err()
    {
        return Err(error::corruption("invalid workflow input or position"));
    }
    Ok(row)
}

fn get(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    workflow: &WorkflowId,
    position: WorkflowInputPosition,
) -> Result<Option<Row>, PersistenceError> {
    let address = key(workflow, position);
    table
        .get(address.as_str())
        .map_err(error::redb)?
        .map(|value| decode(&address, value.value()))
        .transpose()
        .map(|row| row.filter(|row| row.position == position))
}

fn value(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    workflow: &WorkflowId,
    position: WorkflowInputPosition,
    name: &str,
) -> Result<TaskInputValue, PersistenceError> {
    get(table, workflow, position)?
        .filter(|row| row.binding.name == name)
        .map(|row| row.binding.value)
        .ok_or_else(|| error::corruption("missing or mismatched workflow input"))
}

pub(super) fn snapshot(
    read: &ReadTransaction,
    workflow: &WorkflowId,
) -> Result<WorkflowSnapshot, PersistenceError> {
    let table = read.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
    let bytes = table
        .get(workflow.as_str())
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("workflow input lost its owner"))?;
    let snapshot: WorkflowSnapshot = json::decode(bytes.value(), "task workflow")?;
    if snapshot.workflow != *workflow || snapshot.input_heads.len() > MAX_WORKFLOW_INPUTS {
        return Err(error::corruption("invalid workflow input owner"));
    }
    Ok(snapshot)
}

pub(crate) fn read_inputs(
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<BTreeMap<String, TaskInputValue>, PersistenceError> {
    if snapshot.input_heads.len() > MAX_WORKFLOW_INPUTS {
        return Err(error::corruption("too many current workflow inputs"));
    }
    let table = read.open_table(TASK_INPUTS).map_err(error::redb)?;
    let mut inputs = BTreeMap::new();
    for (name, &position) in &snapshot.input_heads {
        if position.generation > snapshot.generation {
            return Err(error::corruption("workflow input from a later generation"));
        }
        inputs.insert(
            name.clone(),
            value(&table, &snapshot.workflow, position, name)?,
        );
    }
    Ok(inputs)
}

pub(super) fn apply(
    write: &WriteTransaction,
    old: Option<&WorkflowSnapshot>,
    snapshot: &mut WorkflowSnapshot,
    bindings: Vec<WorkflowInputBinding>,
    receipt: Option<&str>,
) -> Result<u64, PersistenceError> {
    if !snapshot.input_heads.is_empty()
        && old.is_none_or(|old| old.input_heads != snapshot.input_heads)
    {
        return Err(bounds(
            "workflow input addresses cannot be supplied by a caller",
        ));
    }
    if let Some(old) = old {
        if old.workflow != snapshot.workflow
            || old.input_heads.len() > MAX_WORKFLOW_INPUTS
            || old
                .input_heads
                .values()
                .any(|position| position.generation > old.generation)
        {
            return Err(error::corruption("inconsistent workflow input addresses"));
        }
        snapshot.input_heads.clone_from(&old.input_heads);
        if bindings.len() > MAX_TASK_BATCH_ACTIONS {
            return Err(bounds("too many input bindings in a workflow edit"));
        }
    }
    if bindings.is_empty() {
        return Ok(0);
    }
    let receipt = receipt
        .ok_or_else(|| bounds("workflow input changes require an ordinary command receipt"))?;
    append(write, snapshot, bindings.into_iter(), Some(receipt))
}

/// Record only observed values at the cutover generation. Old receipt bytes
/// cannot prove when these particular values were originally installed.
pub(crate) fn import_inputs(
    write: &WriteTransaction,
    snapshot: &mut WorkflowSnapshot,
    inputs: &BTreeMap<String, TaskInputValue>,
) -> Result<u64, PersistenceError> {
    if !snapshot.input_heads.is_empty() {
        return Err(error::corruption(
            "legacy workflow already has input positions",
        ));
    }
    let bindings = inputs.iter().map(|(name, value)| WorkflowInputBinding {
        name: name.clone(),
        value: value.clone(),
    });
    append(write, snapshot, bindings, None)
}

fn append(
    write: &WriteTransaction,
    snapshot: &mut WorkflowSnapshot,
    bindings: impl ExactSizeIterator<Item = WorkflowInputBinding>,
    receipt: Option<&str>,
) -> Result<u64, PersistenceError> {
    if snapshot.generation == 0 || bindings.len() > MAX_WORKFLOW_INPUTS {
        return Err(bounds("invalid workflow input generation or count"));
    }
    let mut table = write.open_table(TASK_INPUTS).map_err(error::redb)?;
    let mut added = 0;
    for (index, binding) in bindings.enumerate() {
        binding.validate()?;
        let position = WorkflowInputPosition {
            generation: snapshot.generation,
            ordinal: u16::try_from(index).map_err(|_| bounds("workflow input ordinal overflow"))?,
            cutover: receipt.is_none(),
        };
        if ordered_by_name(position)
            && snapshot
                .input_heads
                .last_key_value()
                .is_some_and(|(last, _)| last >= &binding.name)
        {
            return Err(bounds(
                "initial workflow inputs require unique names in ascending order",
            ));
        }
        let previous = snapshot.input_heads.insert(binding.name.clone(), position);
        if snapshot.input_heads.len() > MAX_WORKFLOW_INPUTS {
            return Err(bounds("too many named workflow inputs"));
        }
        if let Some(prior) = previous {
            value(&table, &snapshot.workflow, prior, &binding.name)?;
        }
        // Conversion builds all links together after staging the input rows.
        if !position.cutover {
            added = add(
                added,
                pins::insert(write, &snapshot.workflow, position, &binding.value)?,
            )?;
        }
        let address = key(&snapshot.workflow, position);
        let bytes = json::encode(
            &Row {
                workflow: snapshot.workflow.clone(),
                position,
                binding,
                previous,
                receipt: receipt.map(str::to_owned),
            },
            "workflow input",
        )?;
        if table
            .insert(address.as_str(), bytes.as_slice())
            .map_err(error::redb)?
            .is_some()
        {
            return Err(error::corruption("workflow input position already exists"));
        }
        added = add(added, add(address.len() as u64, bytes.len() as u64)?)?;
    }
    Ok(added)
}

pub(crate) fn validate_input_count(read: &ReadTransaction) -> Result<(), PersistenceError> {
    let table = read.open_table(TASK_ACCOUNTING).map_err(error::redb)?;
    let bytes = table
        .get("global")
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("task accounting is missing"))?;
    let accounting: Accounting = json::decode(bytes.value(), "task accounting")?;
    if read
        .open_table(TASK_INPUTS)
        .map_err(error::redb)?
        .len()
        .map_err(error::redb)?
        != accounting.input_count
    {
        return Err(error::corruption(
            "workflow input count differs from accounting",
        ));
    }
    Ok(())
}

/// Check one historical row and its immediate links. The admin cursor bounds
/// progress even for a name that has been rebound many times.
pub(crate) fn validate_input_row(
    read: &ReadTransaction,
    address: &str,
    bytes: &[u8],
) -> Result<(), PersistenceError> {
    let row = decode(address, bytes)?;
    let position = row.position;
    let current = snapshot(read, &row.workflow)?;
    let head = current
        .input_heads
        .get(&row.binding.name)
        .ok_or_else(|| error::corruption("workflow input has no current address"))?;
    if head.generation > current.generation
        || (head.generation, head.ordinal) < (position.generation, position.ordinal)
        || (head.cutover && head != &position)
    {
        return Err(error::corruption(
            "workflow input is newer than its current address",
        ));
    }
    let table = read.open_table(TASK_INPUTS).map_err(error::redb)?;
    if let Some(prior) = row.previous {
        value(&table, &row.workflow, prior, &row.binding.name)?;
    }
    if let Some(ordinal) = position.ordinal.checked_sub(1) {
        let prior = get(
            &table,
            &row.workflow,
            WorkflowInputPosition {
                ordinal,
                ..position
            },
        )?
        .ok_or_else(|| error::corruption("workflow input ordinal gap"))?;
        if row.receipt != prior.receipt
            || (ordered_by_name(position) && prior.binding.name >= row.binding.name)
        {
            return Err(error::corruption("inconsistent workflow input sequence"));
        }
    }
    if let Some(receipt) = row.receipt {
        let receipts = read.open_table(TASK_RECEIPTS).map_err(error::redb)?;
        let saved = receipts
            .get(receipt.as_str())
            .map_err(error::redb)?
            .ok_or_else(|| error::corruption("workflow input lost its command receipt"))?;
        let saved = read_receipt(&receipt, saved.value())?;
        if saved.workflow != row.workflow
            || saved.generation != position.generation
            || saved.acceptance.reserved_action.is_some()
        {
            return Err(error::corruption(
                "workflow input has a different command receipt",
            ));
        }
    }
    Ok(())
}

#[cfg(feature = "test-admin")]
impl crate::RedbStore {
    /// Inspect one retained acceptance or cutover observation in a disposable store.
    ///
    /// # Errors
    /// Returns storage, checksum or row identity failures.
    pub fn input_binding(
        &self,
        workflow: &WorkflowId,
        position: WorkflowInputPosition,
    ) -> Result<Option<WorkflowInputBinding>, PersistenceError> {
        let read = self.database().begin_read().map_err(error::redb)?;
        let table = read.open_table(TASK_INPUTS).map_err(error::redb)?;
        Ok(get(&table, workflow, position)?.map(|row| row.binding))
    }
}
