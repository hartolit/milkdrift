//! Existing definitions cannot refer to fresh identities. A batch that only
//! adds work needs its own graph and the producers it names, not their ancestors.

use super::{MAX_TASK_BATCH_ACTIONS, TaskChange, TaskId, TaskRuntime, WorkflowRecord, invalid};
use crate::RuntimeError;
use milkdrift_blueprint::validate_task_additions;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn predecessors(changes: &[TaskChange]) -> Option<BTreeSet<&TaskId>> {
    if !(1..=MAX_TASK_BATCH_ACTIONS).contains(&changes.len()) {
        return None;
    }
    let aliases = changes
        .iter()
        .map(|change| match change {
            TaskChange::Add { alias, .. } => Some(alias),
            _ => None,
        })
        .collect::<Option<BTreeSet<_>>>()?;
    let mut existing = BTreeSet::new();
    for change in changes {
        let TaskChange::Add { definition, .. } = change else {
            return None;
        };
        // Extending an older corrective lineage can reopen its failure account.
        // Rebuild that account with the complete edit checks. Only inspect
        // dependencies of bounded definitions with explicit producer links.
        if definition
            .corrective_of
            .as_ref()
            .is_some_and(|id| !aliases.contains(id))
            || definition.validate().is_err()
        {
            return None;
        }
        existing.extend(
            definition
                .dependencies
                .iter()
                .filter(|id| !aliases.contains(*id)),
        );
    }
    Some(existing)
}

pub(super) fn validate(
    record: &WorkflowRecord,
    aliases: &BTreeMap<TaskId, TaskId>,
) -> Result<(), RuntimeError> {
    let mut definitions = BTreeMap::new();
    for id in aliases.values() {
        let task = record
            .tasks
            .get(id)
            .ok_or_else(|| invalid("missing newly allocated task"))?;
        if definitions
            .insert(id.clone(), task.definition.clone())
            .is_some()
        {
            return Err(invalid("duplicate allocated task identity"));
        }
    }
    validate_task_additions(
        &definitions,
        &record.limits,
        |id| {
            record
                .tasks
                .get(id)
                .filter(|task| !task.removed && !definitions.contains_key(id))
                .map(|task| &task.definition)
        },
        |id, name| record.tasks.get(id)?.effective_result()?.outputs.get(name),
    )
    .map_err(invalid)?;
    for definition in definitions.values() {
        definition
            .validate_supplied_inputs(&record.inputs)
            .map_err(invalid)?;
    }
    Ok(())
}

impl TaskRuntime {
    pub(super) fn task_exists(
        &self,
        record: &WorkflowRecord,
        id: &TaskId,
    ) -> Result<bool, RuntimeError> {
        if record.tasks.contains_key(id) {
            return Ok(true);
        }
        let Some(prior) = record.tasks.baseline.as_ref() else {
            return Ok(false);
        };
        Ok(self
            .store
            .workflow_task(&record.id, record.generation, id)?
            .is_some()
            || prior.has_expired()
                && self
                    .store
                    .workflow_expired_task(&record.id, record.generation, id)?
                    .is_some())
    }
}
