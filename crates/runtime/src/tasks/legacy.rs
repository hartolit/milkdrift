//! Offline checks for task documents from before per-invocation accounting.
//! Reading a historical planner never submits its response.
use super::{TASK_OUTPUT_BYTES, WorkflowRecord, entered_invocations, managed_executions};
use crate::RuntimeError;
use milkdrift_persistence::LegacyWorkflowSnapshot;

impl WorkflowRecord {
    /// Project a historical record using the same writer as current commands.
    /// The caller must independently verify the private destination before activation.
    ///
    /// # Errors
    /// Refuses inconsistent historical facts and insufficient record capacity.
    pub fn project_legacy(
        snapshot: LegacyWorkflowSnapshot,
    ) -> Result<milkdrift_persistence::WorkflowImport, RuntimeError> {
        let record = Self::inspect_legacy(snapshot)?;
        Ok(milkdrift_persistence::WorkflowImport {
            snapshot: super::project(&record)?,
            task_rows: record
                .tasks
                .iter()
                .map(|(id, task)| Ok((id.clone(), serde_json::to_value(task)?)))
                .collect::<Result<_, RuntimeError>>()?,
        })
    }

    /// Verify a historical task envelope on a stopped, privately copied generation.
    /// The returned record is for inspection. It carries no authority to activate
    /// the copy, execute a task or resume a model admission.
    ///
    /// # Errors
    /// Refuses unsupported documents, contradictory identity, versions, reservations,
    /// entry evidence and frozen managed execution facts.
    pub fn inspect_legacy(snapshot: LegacyWorkflowSnapshot) -> Result<Self, RuntimeError> {
        if snapshot
            .document
            .get("tasks")
            .and_then(serde_json::Value::as_object)
            .is_some_and(|tasks| {
                tasks
                    .values()
                    .any(|task| task.get("legacy_planner").is_some())
            })
        {
            return Err(RuntimeError::InvalidHistory(
                "legacy source unexpectedly contains conversion facts".into(),
            ));
        }
        let step_accounts = snapshot
            .document
            .get("schema_version")
            .and_then(serde_json::Value::as_u64)
            == Some(4);
        let mut record = Self::read_document(snapshot.document, None)?;
        let invalid = || {
            RuntimeError::InvalidHistory(
                "legacy workflow contradicts its accepted task evidence".into(),
            )
        };
        let tasks = &record.tasks;
        if record.id != snapshot.workflow
            || record.generation != snapshot.generation
            || record.generation == 0
            || record.decision_generation > record.generation
            || record.title != snapshot.title
            || record.description != snapshot.description
            || record.updated_at != snapshot.updated_at
            || record.owner_actor != snapshot.owner_actor
            || u32::try_from(tasks.len()).ok() != Some(record.admitted_tasks)
            || record.admitted_tasks > record.limits.tasks
            || record.limits.tasks > 4096
            || entered_invocations(&record) != snapshot.entered_invocations
            || managed_executions(&record) != snapshot.managed_executions
        {
            return Err(invalid());
        }
        let mut producers = std::collections::BTreeSet::new();
        let mut pending = false;
        let mut stops = 0u32;
        for (id, task) in tasks {
            if id != &task.id
                || usize::try_from(task.version).ok()
                    != task.previous_definitions.len().checked_add(1)
                || task.previous_definitions.len() > 128
            {
                return Err(invalid());
            }
            if let Some(start) = &task.frozen
                && (start.accepted_generation == 0
                    || start.accepted_generation > record.generation
                    || start.dispatch.run().as_str() != record.id.as_str()
                    || start.dispatch.node().as_str() != id.as_str()
                    || !producers.insert(start.dispatch.request().invocation()))
            {
                return Err(invalid());
            }
            if !task.state.is_settled() {
                pending = true;
                stops = stops
                    .checked_add(u32::from(!task.stop_requested))
                    .ok_or_else(invalid)?;
            }
        }
        // Verify the original lifetime reservation before replacing it. The
        // new writer must not infer the old balance from current live tasks.
        let expected = if pending {
            u64::from(record.admitted_tasks)
                .checked_mul(TASK_OUTPUT_BYTES)
                .ok_or_else(invalid)?
        } else {
            0
        };
        if snapshot.artifact_capacity != expected
            || snapshot.reserved_receipts != stops
            || snapshot.reserved_bytes
                != super::capacity::remaining_for_format(&record, step_accounts)?
        {
            return Err(invalid());
        }
        let planners: Vec<_> = tasks
            .iter()
            .filter(|(id, task)| {
                task.definition.actions.is_some()
                    || record.admissions.contains_key(*id)
                    || task
                        .frozen
                        .as_ref()
                        .is_some_and(|start| start.definition.actions.is_some())
            })
            .map(|(id, _)| id.clone())
            .collect();
        if record.admissions.keys().any(|id| !tasks.contains_key(id)) {
            return Err(invalid());
        }
        for id in planners {
            record
                .tasks
                .get_mut(&id)
                .ok_or_else(invalid)?
                .legacy_planner = true;
        }
        Ok(record)
    }
}
