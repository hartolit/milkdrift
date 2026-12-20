//! Only new or larger values can invalidate a previously checked input budget.
//! Keep the accepted dependency graph and recheck each affected definition.
mod consumers;

use super::super::{ProofScope, WorkflowLayout, WorkflowTasks, checked_document, index};
use super::{
    MAX_TASK_BATCH_ACTIONS, TaskBatch, TaskChange, TaskInputValue, TaskRuntime, WorkflowId,
    WorkflowRecord, bind_input, invalid, stale_generation,
};
use crate::RuntimeError;
use milkdrift_persistence::{WorkflowCommit, WorkflowInputPosition};
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

impl TaskRuntime {
    // Called under the admission gate, after authorization, replay and shutdown
    // checks. None leaves other kinds of batches to their own admission path.
    pub(super) fn prepare_rebinding(
        &self,
        workflow: &WorkflowId,
        batch: &TaskBatch,
    ) -> Result<Option<WorkflowCommit>, RuntimeError> {
        if !(1..=MAX_TASK_BATCH_ACTIONS).contains(&batch.changes.len()) {
            return Ok(None);
        }
        let mut replacements = Vec::with_capacity(batch.changes.len());
        for change in &batch.changes {
            let TaskChange::BindInput { name, value } = change else {
                return Ok(None);
            };
            replacements.push((name, value));
        }
        self.guarded_read(workflow, |mut snapshot| {
            if snapshot.generation != batch.expected_generation {
                return Err(stale_generation(
                    batch.expected_generation,
                    snapshot.generation,
                ));
            }
            let mut rows = WorkflowTasks::default();
            let policy =
                if snapshot.activity.wakes.is_none() || needs_policy_check(&snapshot.input_heads) {
                    let index = index::WorkIndex::read(&snapshot)?;
                    for id in index.open() {
                        self.select_one(&snapshot, &mut rows, id)?;
                    }
                    Some(index)
                } else {
                    None
                };
            let mut record = WorkflowRecord::read_envelope(
                self.store.as_ref(),
                &mut snapshot,
                WorkflowLayout::Current(rows),
            )?;
            if let Some(index) = policy {
                for task in record.tasks.values() {
                    record.check_worker(task)?;
                }
                index.attach(&mut record, &snapshot)?;
            }
            // Validate in command order against the whole current map so
            // adding names cannot exceed the workflow's input count.
            let mut original = BTreeMap::new();
            let mut bindings = Vec::with_capacity(replacements.len());
            for &(name, value) in &replacements {
                if let Entry::Vacant(slot) = original.entry(name.as_str()) {
                    slot.insert(
                        record
                            .inputs
                            .get(name)
                            .map(TaskInputValue::rendered_bytes)
                            .transpose()
                            .map_err(invalid)?,
                    );
                }
                bind_input(
                    &mut record.inputs,
                    &mut bindings,
                    name.clone(),
                    value.clone(),
                )?;
            }
            // A larger intermediate value never reaches a consumer. Compare
            // each final value separately, even when other names shrank.
            let mut growing = BTreeSet::new();
            for (name, prior) in original {
                let value = record.inputs.get(name).ok_or_else(|| {
                    RuntimeError::InvalidHistory("accepted input lost its value".into())
                })?;
                let bytes = value.rendered_bytes().map_err(invalid)?;
                if prior.is_none_or(|old| bytes > old) {
                    growing.insert(name);
                }
            }
            self.validate_input_consumers(&record, snapshot.activity.task_count, &growing)?;
            if let Some(prior) = record.tasks.baseline.as_deref_mut() {
                prior.rebind_inputs(&record.inputs);
                self.advance(&mut record)?;
                record.decision_generation = record.generation;
                let (projected, closed) = index::project(&record, ProofScope::Open)?;
                if !closed.is_empty() {
                    return Err(RuntimeError::InvalidHistory(
                        "input binding unexpectedly closed a lineage".into(),
                    ));
                }
                snapshot = projected;
            } else {
                // A previous acceptance already ran the policy check. No
                // task changed, so keep all proofs and reservations intact.
                let previous_decision = record.decision_generation;
                self.advance_generation(&mut record)?;
                record.decision_generation = record.generation;
                index::rebind(&mut snapshot, &record, previous_decision)?;
                snapshot.generation = record.generation;
                snapshot.updated_at = record.updated_at;
                snapshot.document = checked_document(&record, snapshot.reserved_bytes)?;
                snapshot.input_heads.clear();
                snapshot.task_bytes = 0;
            }
            Ok(WorkflowCommit {
                lineage_changes: BTreeMap::new(),
                expected_generation: Some(batch.expected_generation),
                command: None,
                snapshot,
                input_bindings: bindings,
                task_rows: record.tasks.changes()?,
            })
        })
    }
}

// A cutover observation alone cannot establish that current policy has run.
// The first edit may still have to install a hold independent of a legacy pause.
fn needs_policy_check(heads: &BTreeMap<String, WorkflowInputPosition>) -> bool {
    heads.values().all(|head| head.cutover)
}

#[test]
fn cutover_observations_require_policy_checks_before_rebinding() {
    let observed = WorkflowInputPosition {
        generation: 7,
        ordinal: 0,
        cutover: true,
    };
    let mut heads = BTreeMap::from([("prior".to_owned(), observed)]);
    assert!(needs_policy_check(&heads));
    heads.insert(
        "later".into(),
        WorkflowInputPosition {
            generation: 8,
            cutover: false,
            ..observed
        },
    );
    assert!(!needs_policy_check(&heads));
}
