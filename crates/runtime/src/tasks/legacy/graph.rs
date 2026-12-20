//! Check accepted task relationships without resolving a capability or opening a file.

use std::collections::BTreeMap;

use milkdrift_blueprint::{TaskInputBinding, TaskInputValue};

use crate::RuntimeError;
use crate::tasks::{
    FrozenTaskStart, TaskRecord, TaskState, WorkflowRecord, admission, dispatch, inputs, policy,
};

pub(super) fn check(record: &WorkflowRecord) -> Result<(), RuntimeError> {
    dispatch::check_basis(record)?;
    admission::validate_graph(record).map_err(history)?;
    for task in record.tasks.values() {
        // Earlier definitions and withdrawn tasks can name producers that have
        // since been removed. Only the current graph must still connect.
        for definition in &task.previous_definitions {
            definition.validate().map_err(history)?;
        }
        if task.removed {
            task.definition.validate().map_err(history)?;
            // Withdrawn corrections still participate in failure accounting.
            if task.definition.corrective_of.is_some() {
                policy::lineage_root(record, &task.id)?;
            }
        }
        if let Some(correction) = &task.adopted_correction {
            if !matches!(task.state, TaskState::Failed | TaskState::Stopped) {
                return Err(history(
                    "only failed or stopped work can adopt a correction",
                ));
            }
            admission::correction_result(record, task, correction).map_err(history)?;
        }
        if let Some(start) = &task.frozen {
            check_start(record, task, start)?;
        }
    }
    Ok(())
}

fn check_start(
    record: &WorkflowRecord,
    task: &TaskRecord,
    start: &FrozenTaskStart,
) -> Result<(), RuntimeError> {
    for id in task
        .definition
        .dependencies
        .iter()
        .chain(&task.definition.corrective_of)
    {
        let producer = record
            .tasks
            .get(id)
            .ok_or_else(|| history("frozen dependency missing"))?;
        if producer
            .ended_at
            .is_none_or(|ended| Some(ended) > task.started_at)
            || producer
                .frozen
                .as_ref()
                .is_some_and(|earlier| earlier.accepted_generation >= start.accepted_generation)
        {
            return Err(history("task started before its producer settled"));
        }
    }

    // A replacement may have changed the current value. Reuse the captured
    // bytes by supplied name so two slots reading one name must agree.
    let mut supplied = BTreeMap::new();
    for (slot, binding) in &task.definition.inputs {
        if let TaskInputBinding::Supplied { name, .. } = binding
            && let Some(value) = start.inputs.get(slot)
        {
            if value != &TaskInputValue::Absent && !record.inputs.contains_key(name) {
                return Err(history("previously supplied name missing at cutover"));
            }
            supplied.insert(name.clone(), value.clone());
        }
    }
    if inputs::resolve_inputs(&record.tasks, &supplied, task).map_err(history)? != start.inputs {
        return Err(history("frozen inputs differ from their accepted sources"));
    }
    dispatch::check(record, task, start)
}

fn history(reason: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::InvalidHistory(reason.to_string())
}
