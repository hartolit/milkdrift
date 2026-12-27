//! Offline checks for task documents and their reassembled evidence.
//! Reading a historical planner never submits its response.
mod admissions;
mod graph;
mod reports;

use std::collections::BTreeMap;

use super::{
    ProofScope, TASK_OUTPUT_BYTES, WorkflowLayout, WorkflowRecord, WorkflowTasks, capacity, index,
};
use crate::RuntimeError;
use milkdrift_blueprint::{MAX_WORKFLOW_INPUTS, TaskId, WorkflowAccount, WorkflowLimits};
use milkdrift_persistence::{
    LegacyWorkflowSnapshot, WorkflowImport, WorkflowIndexUpgrade, WorkflowInputBinding,
    WorkflowReader, WorkflowSnapshot,
};
use serde::Deserialize;

impl WorkflowRecord {
    // Older versions only recorded the current policy. That exact policy
    // bounds future edits until an independent actor renews the account.
    pub(super) fn adopt_account(document: &mut serde_json::Value) -> Result<(), RuntimeError> {
        let fields = document.as_object_mut().ok_or_else(|| {
            RuntimeError::InvalidHistory("workflow metadata must be an object".into())
        })?;
        if fields.contains_key("account") || fields.contains_key("authority_generation") {
            return Err(RuntimeError::InvalidHistory(
                "historical workflow unexpectedly contains a renewal account".into(),
            ));
        }
        let limits = WorkflowLimits::deserialize(fields.get("limits").ok_or_else(|| {
            RuntimeError::InvalidHistory("historical workflow is missing its limits".into())
        })?)?;
        let account = WorkflowAccount::initial(&limits).map_err(|error| {
            RuntimeError::InvalidHistory(format!("invalid historical workflow limits: {error}"))
        })?;
        fields.insert("account".into(), serde_json::to_value(account)?);
        Ok(())
    }

    fn projection_record(
        store: &dyn WorkflowReader,
        snapshot: &mut WorkflowSnapshot,
    ) -> Result<Self, RuntimeError> {
        if snapshot.activity.expired_tasks != 0 {
            return Err(RuntimeError::InvalidHistory(
                "historical task layouts cannot contain expired rows".into(),
            ));
        }
        // The source generation can still have embedded decisions. No
        // addressed decision or origin is available until the copy commits.
        let tasks = WorkflowTasks::read(store, snapshot)?;
        let record =
            Self::read_envelope(store, snapshot, WorkflowLayout::EmbeddedAdmissions(tasks))?;
        record.check_graph(snapshot, ProofScope::Historical)?;
        Ok(record)
    }

    /// Reconstruct the stopped source's index and the current projection
    /// from the same task evidence. The offline converter compares the old
    /// bytes before charging the new reservations. Queue positions and
    /// pending retries survive wherever the source actually recorded them.
    /// Pass the stopped source's physical version. From physical 36 the
    /// source already reserves scheduling and proposal space. Physical 37
    /// adds the active charge. From physical 38 each closed corrective
    /// root has a stored failure count that must agree with the tasks.
    /// Physical 40 supplies just the open proofs in the workflow. Read
    /// compact settlements separately to recover their original spending
    /// and check their individual closed counts.
    /// Directions from physical 42 through 48 also need their original
    /// permissions and review evidence checked before they can be used again.
    ///
    /// # Errors
    /// Refuses inconsistent historical reservations, old evidence or queue metadata.
    pub fn upgrade_work_index(
        store: &dyn WorkflowReader,
        mut snapshot: WorkflowSnapshot,
        physical: u32,
    ) -> Result<WorkflowIndexUpgrade, RuntimeError> {
        if !matches!(physical, 19 | 20 | 25..=48)
            || snapshot.document.get("operations").is_some()
            || snapshot.document.get("detached_reviews").is_some()
            || physical < 44
                && (snapshot.document.get("assessment").is_some()
                    || snapshot.document.get("feedback_basis").is_some()
                    || snapshot
                        .work_index
                        .as_ref()
                        .is_some_and(|index| index.pointer("/0/assessment_due").is_some()))
            || physical < 42
                && (snapshot.document.get("steering").is_some()
                    || snapshot.document.get("recent_acceptances").is_some())
            || snapshot.load.is_some() != (physical >= 37)
            || physical >= 28 && snapshot.work_index.is_none()
        {
            return Err(RuntimeError::InvalidHistory(
                "unsupported source format for work index conversion".into(),
            ));
        }
        let mut record = if physical >= 40 {
            Self::read_graph(store, &mut snapshot, WorkflowLayout::Stopped)?
        } else {
            Self::projection_record(store, &mut snapshot)?
        };
        if record.tasks.values().any(|t| {
            t.inherited_direction.is_some()
                || physical < 48 && !t.directions.is_empty()
                || physical < 44 && t.frozen.as_ref().is_some_and(|s| s.assessment)
        }) {
            return Err(RuntimeError::InvalidHistory(
                "historical task contains a later direction or review".into(),
            ));
        }
        if physical < 43
            && record
                .tasks
                .values()
                .any(|t| t.frozen.as_ref().is_some_and(|s| s.peer.is_some()))
        {
            return Err(RuntimeError::InvalidHistory(
                "legacy task contains peer binding evidence".into(),
            ));
        }
        let reservations = if physical >= 36 {
            (
                index::remaining_for_check(&record, &snapshot, physical >= 38)?,
                capacity::controls(&record)?,
            )
        } else {
            (
                capacity::remaining_for_format(&record, true)?,
                super::reserved_controls(&record)?,
            )
        };
        if (snapshot.reserved_bytes, snapshot.reserved_receipts) != reservations {
            return Err(RuntimeError::InvalidHistory(
                "historical reservations differ from outstanding work".into(),
            ));
        }
        let rebuilt = index::reconstruct(&record, &snapshot)?;
        let previous = if physical >= 38 {
            // These sources already have exact closed counts. A missing row
            // cannot be silently repaired from the retained task inventory.
            if snapshot.load != Some(rebuilt.load) {
                return Err(RuntimeError::InvalidHistory(
                    "prior active charge differs from the accepted tasks".into(),
                ));
            }
            record.check_closed_lineages(store, &rebuilt.closed_lineages)?;
            Some(rebuilt.work_index.clone())
        } else if snapshot.work_index.is_none() {
            None
        } else if record.schema_version == 6 {
            Some(index::derive_historical(&record)?)
        } else {
            Some(index::reconstruct_previous(&record, &snapshot, physical)?)
        };
        if previous != snapshot.work_index {
            return Err(RuntimeError::InvalidHistory(
                "historical work index differs from the accepted task evidence".into(),
            ));
        }
        // Validate the old selection before parking pending and future replies.
        // Never reinterpret an earlier planner grant as ongoing review authority.
        let hold_planners = if physical < 44 {
            record.planners_to_hold().cloned().collect()
        } else {
            std::collections::BTreeSet::new()
        };
        for id in &hold_planners {
            record
                .tasks
                .get_mut(id)
                .ok_or_else(|| RuntimeError::InvalidHistory("planner absent".into()))?
                .legacy_planner = true;
        }
        let operations = if record.steering.is_some() {
            // Older versions kept closed admissions in a separate index.
            // They identify reviewer children, but must not be added back
            // to the current proposal list or counted as open obligations.
            let current = record.admissions.clone();
            if physical >= 44 {
                record.read_decisions(store)?;
            }
            record.adopt_operations(store)?;
            record.admissions = current;
            (!record.operations.is_empty())
                .then(|| serde_json::to_value(&record.operations))
                .transpose()?
        } else {
            None
        };
        let inherited = record.bind_inherited_direction()?;
        let rebuilt = if hold_planners.is_empty() && !inherited {
            rebuilt
        } else {
            index::reconstruct(&record, &snapshot)?
        };
        if physical < 44 {
            snapshot.activity.assess = false;
        }
        snapshot.work_index = Some(rebuilt.work_index);
        snapshot.load = Some(rebuilt.load);
        Ok(WorkflowIndexUpgrade {
            operations,
            hold_planners,
            load: rebuilt.load,
            closed_lineages: rebuilt.closed_lineages,
            previous,
            reserved_bytes: index::remaining_for_check(&record, &snapshot, true)?,
            reserved_receipts: capacity::controls(&record)?,
            work_index: snapshot.work_index,
        })
    }

    /// Check the index projection against a complete invocation inventory.
    /// A version 6 document carrying its original index uses its historical
    /// lineage counts. Use [Self::upgrade_work_index] for offline replacement.
    ///
    /// # Errors
    /// Refuses a generation conflict or inconsistent task evidence.
    pub fn project_work_index(
        store: &dyn WorkflowReader,
        mut snapshot: WorkflowSnapshot,
    ) -> Result<Option<serde_json::Value>, RuntimeError> {
        let record = Self::projection_record(store, &mut snapshot)?;
        if record.schema_version == 6 && snapshot.work_index.is_some() {
            super::index::derive_historical(&record).map(Some)
        } else {
            super::index::reconstruct(&record, &snapshot).map(|rebuilt| Some(rebuilt.work_index))
        }
    }

    /// Verify a workflow after reopening a staged conversion. This checks both
    /// previously embedded tasks and stores that already had separate task rows.
    /// It never resumes work or asks an executor to repeat an observation.
    ///
    /// # Errors
    /// Refuses missing or inconsistent task evidence, resource accounts, model
    /// decisions and their receipts. A failure prevents accepting the projection.
    pub fn verify_import(
        store: &dyn WorkflowReader,
        mut snapshot: WorkflowSnapshot,
    ) -> Result<(), RuntimeError> {
        let reservations = (snapshot.reserved_bytes, snapshot.reserved_receipts);
        let mut record = Self::read_graph(store, &mut snapshot, WorkflowLayout::Current)?;
        record.read_decisions(store)?;
        record.check_cutover()?;
        record.check_inventory()?;
        if reservations
            != (
                index::remaining_for_check(&record, &snapshot, true)?,
                capacity::controls(&record)?,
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
        admissions::check(&record, store)?;
        record.check_work_index(store, &snapshot)
    }

    fn check_inventory(&self) -> Result<(), RuntimeError> {
        let mut producers = std::collections::BTreeSet::new();
        let mut starts = std::collections::BTreeSet::new();
        for (id, task) in &self.tasks {
            task.check_history(id)?;
            if let Some(start) = &task.frozen
                && (start.assessment
                    && (self.assessment.is_empty()
                        || start.definition.actions.is_none()
                        || task.legacy_planner
                        || !task.state.is_settled() && self.assessment_for(id).is_none())
                    || start.accepted_generation == 0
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

    /// Project a version 5 workflow with all its task rows on a private copy.
    /// Supplied values are observations at cutover. Earlier bindings are unknown.
    /// Preserve existing task evidence and hold even future replies from planners
    /// already queued or frozen when the old owner stopped.
    /// The caller must still verify the reopened copy with [Self::verify_import].
    ///
    /// # Errors
    /// Refuses inconsistent metadata, supplied values, task rows or activity.
    pub fn project_addressed(
        mut snapshot: WorkflowSnapshot,
        mut task_rows: BTreeMap<TaskId, serde_json::Value>,
    ) -> Result<WorkflowImport, RuntimeError> {
        if !snapshot.input_heads.is_empty()
            || snapshot.work_index.is_some()
            || snapshot.load.is_some()
            || snapshot.activity.expired_tasks != 0
        {
            return Err(RuntimeError::InvalidHistory(
                "version 5 cannot already have input history, a work index or active charges"
                    .into(),
            ));
        }
        let mut record =
            Self::read_document(snapshot.document.clone(), WorkflowLayout::EmbeddedInputs)?;
        record.check_envelope(&snapshot)?;
        if u32::try_from(task_rows.len()).ok() != Some(snapshot.activity.task_count) {
            return Err(RuntimeError::InvalidHistory(
                "version 5 task rows differ from the admitted count".into(),
            ));
        }
        for (id, value) in &task_rows {
            record
                .tasks
                .insert(id.clone(), super::TaskRecord::deserialize(value)?);
        }
        record.check_inventory()?;
        record.tasks.check_starts(record.updated_at, false)?;
        // A new hold suppresses automatic assessment. Check the original flag
        // before clearing it so conversion cannot hide inconsistent activity.
        record.check_graph(&snapshot, ProofScope::Historical)?;
        let planners: Vec<_> = record.planners_to_hold().cloned().collect();
        for id in &planners {
            let fields = task_rows
                .get_mut(id)
                .and_then(serde_json::Value::as_object_mut)
                .ok_or_else(|| RuntimeError::InvalidHistory("planner row missing".into()))?;
            if fields.contains_key("legacy_planner") {
                return Err(RuntimeError::InvalidHistory(
                    "planner row explicitly contradicts the required hold".into(),
                ));
            }
            fields.insert("legacy_planner".into(), true.into());
            record
                .tasks
                .get_mut(id)
                .ok_or_else(|| RuntimeError::InvalidHistory("planner row missing".into()))?
                .legacy_planner = true;
        }
        snapshot.work_index = Some(index::reconstruct_previous(&record, &snapshot, 25)?);
        snapshot.activity.assess = false;
        let fields = snapshot.document.as_object_mut().ok_or_else(|| {
            RuntimeError::InvalidHistory("workflow metadata must be an object".into())
        })?;
        fields.remove("inputs");
        fields.insert("schema_version".into(), record.schema_version.into());
        fields.insert("account".into(), serde_json::to_value(record.account)?);
        Ok(WorkflowImport {
            snapshot,
            inputs: record.inputs,
            task_rows,
        })
    }

    pub(super) fn check_cutover(&self) -> Result<(), RuntimeError> {
        if self.generation == 0
            || self.created_at > self.updated_at
            || self.decision_generation == 0
            || self.decision_generation > self.generation
        {
            return Err(RuntimeError::InvalidHistory(
                "legacy workflow contradicts its accepted generation or timestamps".into(),
            ));
        }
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
    ) -> Result<WorkflowImport, RuntimeError> {
        let record = Self::inspect_legacy(snapshot)?;
        // The intermediate layout is the same as other pre-wake sources.
        // Storage builds the conservative first wake only after checking
        // all task rows, releases and invocation proofs on the private copy.
        let (mut snapshot, _) = super::project(&record, ProofScope::Historical)?;
        snapshot.activity.wakes = None;
        Ok(WorkflowImport {
            snapshot,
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
        let proofs = ProofScope::Historical.project(&record)?;
        if record.id != snapshot.workflow
            || record.generation != snapshot.generation
            || record.title != snapshot.title
            || record.description != snapshot.description
            || record.updated_at != snapshot.updated_at
            || record.owner_actor != snapshot.owner_actor
            || u64::try_from(tasks.len()).ok() != Some(record.admitted_tasks)
            || proofs.entered != snapshot.entered_invocations
            || proofs.managed != snapshot.managed_executions
        {
            return Err(invalid());
        }
        record.check_inventory()?;
        let pending = tasks.values().any(|task| !task.state.is_settled());
        // Verify the original lifetime reservation before replacing it. The
        // new writer must not infer the old balance from current live tasks.
        let expected = if pending {
            record
                .admitted_tasks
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
        let planners: Vec<_> = record.planners_to_hold().cloned().collect();
        for id in planners {
            record
                .tasks
                .get_mut(&id)
                .ok_or_else(invalid)?
                .legacy_planner = true;
        }
        Ok(record)
    }

    fn planners_to_hold(&self) -> impl Iterator<Item = &TaskId> {
        self.tasks.iter().filter_map(|(id, task)| {
            let planner = task.definition.actions.is_some()
                || self.admissions.contains_key(id)
                || task
                    .frozen
                    .as_ref()
                    .is_some_and(|start| start.definition.actions.is_some());
            (planner && !task.legacy_planner).then_some(id)
        })
    }
}
