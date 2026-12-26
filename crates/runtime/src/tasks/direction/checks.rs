//! A protected verifier is defined by the exact producing tasks and
//! bindings, not the label an editor gives to a replacement.
use super::{Steering, TaskInputBinding, TaskState, WorkflowRecord, invalid};
use crate::RuntimeError;
use milkdrift_blueprint::{ProtectedCheck, TaskInputValue};
use std::collections::BTreeSet;

impl Steering {
    pub(super) fn check_carried_inputs(
        record: &WorkflowRecord,
        task: &crate::TaskRecord,
    ) -> Result<(), RuntimeError> {
        if let Some(start) = &task.frozen {
            for (slot, binding) in &start.definition.inputs {
                if let TaskInputBinding::Supplied { name, .. } = binding
                    && start.inputs.get(slot)
                        != Some(record.inputs.get(name).unwrap_or(&TaskInputValue::Absent))
                {
                    return Err(invalid(
                        "a supplied input changed after this start froze; hold the task and submit new work",
                    ));
                }
            }
        }
        Ok(())
    }

    pub(super) fn protect(&mut self, record: &WorkflowRecord) -> Result<(), RuntimeError> {
        self.protected.clear();
        self.bindings.clear();
        let mut pending = BTreeSet::new();
        for check in &self.checks {
            let verifier = record
                .tasks
                .get(&check.verifier)
                .ok_or_else(|| invalid("the verifier is unavailable"))?;
            let definition = &verifier.definition;
            if !self.permits(&check.verifier)
                || !definition.tools.is_empty()
                || !definition.paths.is_empty()
                || definition.inputs.is_empty()
                || definition.dependencies.iter().any(|id| {
                    definition.predicate(id) != milkdrift_blueprint::DependencyPredicate::Success
                })
                || definition.inputs.values().any(|binding| {
                    !matches!(
                        binding,
                        TaskInputBinding::TaskOutput {
                            optional: false,
                            ..
                        }
                    )
                })
                || !definition.outputs.get(&check.output).is_some_and(|output| {
                    output.required
                        && output.media_type.as_deref() == Some("text/plain")
                        && u64::try_from(check.positive.len())
                            .is_ok_and(|bytes| bytes <= output.max_bytes)
                })
            {
                return Err(invalid(
                    "select a permitted verifier with required named task outputs as inputs, a required text verdict and no tools or paths",
                ));
            }
            pending.insert(check.verifier.clone());
        }
        while let Some(id) = pending.pop_first() {
            if !self.protected.insert(id.clone()) {
                continue;
            }
            let task = record
                .tasks
                .get(&id)
                .ok_or_else(|| invalid("missing protected source"))?;
            self.check_task(task)?;
            Self::check_carried_inputs(record, task)?;
            let definition = &task.definition;
            if definition.corrective_of.is_some()
                || task.adopted_correction.is_some()
                || self.operation(definition)?.allow_writes
                || !definition.tools.is_empty()
                || definition.paths.iter().any(|p| p.write)
            {
                return Err(invalid(
                    "a protected source cannot include a correction, tools or a writer",
                ));
            }
            pending.extend(definition.dependencies.iter().cloned());
            for binding in definition.inputs.values() {
                if let TaskInputBinding::Supplied { name, .. } = binding
                    && !record.inputs.contains_key(name)
                {
                    return Err(invalid("supply the source before protecting its value"));
                }
            }
        }
        self.pin_carried_inputs(record);
        Ok(())
    }

    pub(super) fn pin_carried_inputs(&mut self, record: &WorkflowRecord) {
        // A carried task must not be changed indirectly by a later edit.
        self.bindings.clear();
        for id in self.carried.union(&self.protected) {
            if let Some(task) = record.tasks.get(id) {
                for input in task.definition.inputs.values() {
                    if let TaskInputBinding::Supplied { name, .. } = input {
                        self.bindings.insert(name.clone());
                    }
                }
            }
        }
    }

    pub(super) fn evidence_digest(
        &self,
        record: &WorkflowRecord,
        check: &ProtectedCheck,
    ) -> Result<String, RuntimeError> {
        if !self.permits(&check.verifier) {
            return Err(invalid("the verifier is held outside this direction"));
        }
        let task = record
            .tasks
            .get(&check.verifier)
            .ok_or_else(|| invalid("missing verifier"))?;
        let start = task
            .frozen
            .as_ref()
            .filter(|start| start.entered && task.state == TaskState::Completed)
            .ok_or_else(|| invalid("wait for a successful verifier result"))?;
        self.check_task(task)?;
        let verdict = task
            .result
            .as_ref()
            .and_then(|r| r.outputs.get(&check.output))
            .ok_or_else(|| invalid("the verifier did not publish the required verdict"))?;
        if verdict.media_type() != Some("text/plain")
            || verdict.size_bytes() != u64::try_from(check.positive.len()).ok()
            || verdict.digest() != blake3::hash(check.positive.as_bytes()).to_hex().as_str()
        {
            return Err(invalid(
                "the verifier did not return the required positive verdict",
            ));
        }
        let mut sources = BTreeSet::new();
        for (slot, binding) in &start.definition.inputs {
            let TaskInputBinding::TaskOutput {
                task: source,
                output,
                optional: false,
            } = binding
            else {
                return Err(invalid(
                    "each verification input needs an exact named source",
                ));
            };
            let producer = record
                .tasks
                .get(source)
                .filter(|row| {
                    row.state == TaskState::Completed
                        && row.adopted_correction.is_none()
                        && self.permits(source)
                })
                .ok_or_else(|| invalid("an evidence source has not succeeded in this direction"))?;
            let reference = producer
                .result
                .as_ref()
                .and_then(|r| r.outputs.get(output))
                .ok_or_else(|| invalid("a required publication is unavailable"))?;
            if !matches!(start.inputs.get(slot),Some(TaskInputValue::Artifact{reference:actual}) if actual==reference)
                || !sources.insert(reference.identity())
            {
                return Err(invalid(
                    "verifier inputs must be distinct and match the original publications",
                ));
            }
        }
        let bytes = serde_json::to_vec(&(
            &record.id,
            self.version,
            check,
            task.version,
            start.accepted_generation,
            start.dispatch.resolution().digest(),
            &start.inputs,
            verdict,
        ))?;
        Ok(blake3::hash(&bytes).to_string())
    }
}
