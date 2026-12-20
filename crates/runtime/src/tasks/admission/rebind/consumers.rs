//! A name can occupy several slots in the same definition. Read the definition
//! once and let the blueprint count every occurrence against the final values.
use super::{TaskRuntime, WorkflowRecord, invalid};
use crate::RuntimeError;
use crate::tasks::TaskSelection;
use milkdrift_blueprint::{TaskId, TaskInputBinding};
use milkdrift_persistence::WorkflowDependency;
use std::collections::{BTreeMap, BTreeSet};

const PAGE: u16 = 200;

impl TaskRuntime {
    pub(super) fn validate_input_consumers(
        &self,
        record: &WorkflowRecord,
        names: &BTreeSet<&str>,
    ) -> Result<(), RuntimeError> {
        // A short page may have hit a byte bound. Require strict progress
        // until an empty page proves exhaustion, even for an optional slot.
        let mut consumers = BTreeMap::<TaskId, BTreeSet<&str>>::new();
        for &name in names {
            let mut after = None;
            loop {
                let page = self.store.workflow_dependents(
                    &record.id,
                    record.generation,
                    WorkflowDependency::Input(name),
                    after.as_ref(),
                    PAGE,
                )?;
                if page.is_empty() {
                    break;
                }
                if page.len() > usize::from(PAGE) {
                    return Err(inconsistent());
                }
                for id in page {
                    if after.as_ref().is_some_and(|last| last >= &id) {
                        return Err(inconsistent());
                    }
                    after = Some(id.clone());
                    consumers.entry(id).or_default().insert(name);
                    if u32::try_from(consumers.len()).map_or(true, |n| n > record.admitted_tasks) {
                        return Err(inconsistent());
                    }
                }
            }
        }

        // Keep only identities across reads. These definitions supply a
        // size check and must not enter the set of writable task rows.
        for (id, expected) in consumers {
            let (rows, _) = self.select_tasks(
                &record.id,
                record.generation,
                record.admitted_tasks,
                TaskSelection::One(&id),
            )?;
            let task = rows
                .get(&id)
                .filter(|task| !task.removed && task.frozen.is_none())
                .ok_or_else(inconsistent)?;
            record.check_worker(task)?;
            let definition = &task.definition;
            definition.validate().map_err(|_| inconsistent())?;
            let actual: BTreeSet<_> = definition
                .inputs
                .values()
                .filter_map(|binding| match binding {
                    TaskInputBinding::Supplied { name, .. } if names.contains(name.as_str()) => {
                        Some(name.as_str())
                    }
                    _ => None,
                })
                .collect();
            if actual != expected {
                return Err(inconsistent());
            }
            definition
                .validate_supplied_inputs(&record.inputs)
                .map_err(invalid)?;
        }
        Ok(())
    }
}

fn inconsistent() -> RuntimeError {
    RuntimeError::InvalidHistory(
        "supplied input index disagrees with its guarded task definitions".into(),
    )
}
