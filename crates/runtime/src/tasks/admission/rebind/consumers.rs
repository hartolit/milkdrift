//! A name can occupy several slots in the same definition. Read the definition
//! once and let the blueprint count every occurrence against the final values.
use super::{TaskRuntime, WorkflowRecord, invalid};
use crate::RuntimeError;
use crate::tasks::TaskSelection;
use std::collections::BTreeSet;

impl TaskRuntime {
    pub(super) fn validate_input_consumers(
        &self,
        record: &WorkflowRecord,
        names: &BTreeSet<&str>,
    ) -> Result<(), RuntimeError> {
        let consumers =
            self.input_consumers(&record.id, record.generation, record.admitted_tasks, names)?;
        // Keep only identities across reads. These definitions supply a
        // size check and must not enter the set of writable task rows.
        for (id, expected) in consumers {
            let (rows, _) = self.select_tasks(
                &record.id,
                record.generation,
                record.admitted_tasks,
                TaskSelection::One(&id),
            )?;
            let task = rows.get(&id).ok_or_else(inconsistent)?;
            task.check_consumer(names, &expected)?;
            record.check_worker(task)?;
            task.definition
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
