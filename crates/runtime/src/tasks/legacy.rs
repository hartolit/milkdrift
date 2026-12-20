//! Offline checks for task documents and their reassembled evidence.
//! Reading a historical planner never submits its response.
mod admissions;
mod graph;
mod reports;

use std::collections::BTreeMap;

use super::{
    TASK_OUTPUT_BYTES, WorkflowLayout, WorkflowRecord, entered_invocations, managed_executions,
};
use crate::RuntimeError;
use milkdrift_blueprint::{MAX_WORKFLOW_INPUTS, TaskInputValue};
use milkdrift_persistence::{
    LegacyWorkflowSnapshot, WorkflowInputBinding, WorkflowReader, WorkflowSnapshot,
};

impl WorkflowRecord {
    /// Verify a workflow after reopening a staged conversion. This checks both
    /// previously embedded tasks and stores that already had separate task rows.
    /// It never resumes work or asks an executor to repeat an observation.
    ///
    /// # Errors
    /// Refuses missing or inconsistent task evidence, resource accounts, model
    /// decisions and their receipts. A failure prevents accepting the projection.
    pub fn verify_import(
        store: &dyn WorkflowReader,
        snapshot: WorkflowSnapshot,
    ) -> Result<(), RuntimeError> {
        let reservations = (snapshot.reserved_bytes, snapshot.reserved_receipts);
        let record = Self::from_snapshot(store, snapshot)?;
        record.check_cutover()?;
        record.check_inventory()?;
        if reservations
            != (
                super::capacity::remaining(&record)?,
                super::reserved_controls(&record)?,
            )
        {
            return Err(RuntimeError::InvalidHistory(
                "converted workflow reservations differ from outstanding work".into(),
            ));
        }
        if record.state != super::workflow_state(&record) {
            return Err(RuntimeError::InvalidHistory(
                "converted workflow state differs from its obligations".into(),
            ));
        }
        graph::check(&record)?;
        reports::check(&record)?;
        admissions::check(&record, store)
    }

    fn check_inventory(&self) -> Result<(), RuntimeError> {
        let mut producers = std::collections::BTreeSet::new();
        let mut starts = std::collections::BTreeSet::new();
        for (id, task) in &self.tasks {
            if id != &task.id
                || usize::try_from(task.version).ok()
                    != task.previous_definitions.len().checked_add(1)
                || task.previous_definitions.len() > super::admission::MAX_PREVIOUS_DEFINITIONS
            {
                return Err(RuntimeError::InvalidHistory(
                    "task identity or definition history is inconsistent".into(),
                ));
            }
            if let Some(start) = &task.frozen
                && (start.accepted_generation == 0
                    || start.accepted_generation > self.generation
                    || start.dispatch.run().as_str() != self.id.as_str()
                    || start.dispatch.node().as_str() != id.as_str()
                    || !producers.insert(start.dispatch.request().invocation())
                    || !starts.insert(start.accepted_generation))
            {
                return Err(RuntimeError::InvalidHistory(
                    "frozen task execution identity is inconsistent".into(),
                ));
            }
        }
        if self
            .admissions
            .keys()
            .any(|id| !self.tasks.contains_key(id))
        {
            return Err(RuntimeError::InvalidHistory(
                "model admission lost its source task".into(),
            ));
        }
        Ok(())
    }

    /// Separate current inputs from version 5 metadata on a private offline copy.
    /// The caller checks the separate task rows. Each returned value
    /// is an observation at cutover. Earlier bindings cannot be reconstructed.
    ///
    /// # Errors
    /// Leaves the document untouched if its version, metadata or supplied values
    /// are inconsistent with the source layout or destination bounds.
    pub fn upgrade_inputs(
        snapshot: &mut WorkflowSnapshot,
    ) -> Result<BTreeMap<String, TaskInputValue>, RuntimeError> {
        if !snapshot.input_heads.is_empty() {
            return Err(RuntimeError::InvalidHistory(
                "version 5 cannot already have input history".into(),
            ));
        }
        let record =
            Self::read_document(snapshot.document.clone(), WorkflowLayout::EmbeddedInputs)?;
        record.check_envelope(snapshot)?;
        let fields = snapshot.document.as_object_mut().ok_or_else(|| {
            RuntimeError::InvalidHistory("workflow metadata must be an object".into())
        })?;
        fields.remove("inputs");
        fields.insert("schema_version".into(), record.schema_version.into());
        Ok(record.inputs)
    }

    pub(super) fn check_cutover(&self) -> Result<(), RuntimeError> {
        if self.generation == 0
            || self.created_at > self.updated_at
            || self.decision_generation == 0
            || self.decision_generation > self.generation
            || self.admitted_tasks > self.limits.tasks
            || self.admitted_model_batches > self.limits.model_batches
        {
            return Err(RuntimeError::InvalidHistory(
                "legacy workflow contradicts its accepted generation or task count".into(),
            ));
        }
        self.limits
            .validate()
            .map_err(|error| RuntimeError::InvalidHistory(error.to_string()))?;
        if self.inputs.len() > MAX_WORKFLOW_INPUTS {
            return Err(RuntimeError::InvalidHistory(format!(
                "legacy workflow exceeds the limit of {MAX_WORKFLOW_INPUTS} supplied input names"
            )));
        }
        for (name, value) in &self.inputs {
            WorkflowInputBinding {
                name: name.clone(),
                value: value.clone(),
            }
            .validate()
            .map_err(|error| {
                RuntimeError::InvalidHistory(format!("invalid legacy input: {error}"))
            })?;
        }
        Ok(())
    }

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
            inputs: record.inputs,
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
        let mut record = Self::read_document(snapshot.document, WorkflowLayout::EmbeddedTasks)?;
        let invalid = || {
            RuntimeError::InvalidHistory(
                "legacy workflow contradicts its accepted task evidence".into(),
            )
        };
        let tasks = &record.tasks;
        if record.id != snapshot.workflow
            || record.generation != snapshot.generation
            || record.title != snapshot.title
            || record.description != snapshot.description
            || record.updated_at != snapshot.updated_at
            || record.owner_actor != snapshot.owner_actor
            || u32::try_from(tasks.len()).ok() != Some(record.admitted_tasks)
            || entered_invocations(&record) != snapshot.entered_invocations
            || managed_executions(&record) != snapshot.managed_executions
        {
            return Err(invalid());
        }
        record.check_inventory()?;
        let pending = tasks.values().any(|task| !task.state.is_settled());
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
            || snapshot.reserved_receipts != super::reserved_controls(&record)?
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
