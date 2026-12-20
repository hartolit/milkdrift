//! The normal reader checks the saved decisions against the model tasks.
//! Adoption also has to recover each original command acceptance.
use super::WorkflowRecord;
use crate::RuntimeError;
use crate::tasks::admission::command_result;
use milkdrift_persistence::WorkflowReader;

pub(super) fn check(
    record: &WorkflowRecord,
    store: &dyn WorkflowReader,
) -> Result<(), RuntimeError> {
    for entry in record.admissions.values() {
        let Some(key) = &entry.receipt_key else {
            continue;
        };
        let receipt = store
            .workflow_receipt(&record.owner_actor, key)?
            .ok_or_else(invalid)?;
        let acceptance = receipt.acceptance;
        if receipt.workflow != record.id
            || receipt.generation <= entry.expected_generation
            || receipt.generation > record.generation
            || acceptance.actor != record.owner_actor
            || acceptance.key != *key
            || acceptance.reserved_action.is_some()
            || acceptance.result != command_result(&record.id, receipt.generation, &entry.aliases)
        {
            return Err(invalid());
        }
    }
    Ok(())
}

fn invalid() -> RuntimeError {
    RuntimeError::InvalidHistory("model decision differs from its source or receipt".into())
}
