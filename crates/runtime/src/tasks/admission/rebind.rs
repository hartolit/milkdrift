//! A replacement that fits every existing slot cannot invalidate an accepted
//! task's input budget. Definitions, published outputs and policy stay fixed.
use super::super::{WorkflowLayout, WorkflowTasks, checked_document};
use super::{
    MAX_TASK_BATCH_ACTIONS, TaskBatch, TaskChange, TaskRuntime, WorkflowId, WorkflowRecord,
    bind_input, invalid,
};
use crate::RuntimeError;
use milkdrift_persistence::{WorkflowInputBinding, WorkflowInputPosition, WorkflowSnapshot};
use std::collections::BTreeMap;

impl TaskRuntime {
    // Called under the admission gate, after authorization, replay and shutdown
    // checks. None leaves the batch to the full graph and policy checks.
    pub(super) fn prepare_rebinding(
        &self,
        workflow: &WorkflowId,
        batch: &TaskBatch,
    ) -> Result<Option<(WorkflowSnapshot, Vec<WorkflowInputBinding>)>, RuntimeError> {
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
            if snapshot.generation != batch.expected_generation
                || !accepted_inputs(
                    &snapshot.input_heads,
                    replacements.iter().map(|(name, _)| name.as_str()),
                )
            {
                return Ok(None);
            }
            let mut record = WorkflowRecord::read_envelope(
                self.store.as_ref(),
                &mut snapshot,
                WorkflowLayout::Current(WorkflowTasks::default()),
            )?;
            if record.decision_generation > batch.expected_generation {
                return Ok(None);
            }
            // Validate every intermediate value in command order. Only the
            // last value of each existing name can reach a future consumer.
            let mut final_values = BTreeMap::new();
            let mut bindings = Vec::with_capacity(replacements.len());
            for &(name, value) in &replacements {
                bind_input(
                    &mut final_values,
                    &mut bindings,
                    name.clone(),
                    value.clone(),
                )?;
            }
            // A definition can use one name in several slots and ignore a
            // different name whose value shrank. Compare each name separately.
            for (name, value) in &final_values {
                let old = record.inputs.get(name).ok_or_else(|| {
                    RuntimeError::InvalidHistory("accepted input lost its value".into())
                })?;
                if value.rendered_bytes().map_err(invalid)?
                    > old.rendered_bytes().map_err(invalid)?
                {
                    return Ok(None);
                }
            }
            let previous_decision = record.decision_generation;
            self.advance_generation(&mut record)?;
            record.decision_generation = record.generation;
            record.inputs.extend(final_values);
            super::super::index::rebind(
                &mut snapshot,
                &record.inputs,
                previous_decision,
                record.decision_generation,
            )?;
            // Keep the accepted activity, proofs and reservations. Recomputing
            // any of them from an empty task selection would discard obligations.
            snapshot.generation = record.generation;
            snapshot.updated_at = record.updated_at;
            snapshot.document = checked_document(&record, snapshot.reserved_bytes)?;
            snapshot.input_heads.clear();
            snapshot.task_bytes = 0;
            Ok(Some((snapshot, bindings)))
        })
        .map(Option::flatten)
    }
}

// A cutover observation alone cannot establish that current policy has run.
// The first edit may still have to install a hold independent of a legacy pause.
fn accepted_inputs<'a>(
    heads: &BTreeMap<String, WorkflowInputPosition>,
    mut names: impl Iterator<Item = &'a str>,
) -> bool {
    heads.values().any(|head| !head.cutover) && names.all(|name| heads.contains_key(name))
}

#[test]
fn cutover_observations_require_full_admission_before_rebinding() {
    let observed = WorkflowInputPosition {
        generation: 7,
        ordinal: 0,
        cutover: true,
    };
    let mut heads = BTreeMap::from([("prior".to_owned(), observed)]);
    assert!(!accepted_inputs(&heads, ["prior"].into_iter()));
    heads.insert(
        "later".into(),
        WorkflowInputPosition {
            generation: 8,
            cutover: false,
            ..observed
        },
    );
    assert!(accepted_inputs(&heads, ["prior", "later"].into_iter()));
    assert!(!accepted_inputs(&heads, ["later", "new"].into_iter()));
}
