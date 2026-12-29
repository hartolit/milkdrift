//! A model response can need review long after its task settles. Only an
//! acceptance, a repair or a dismissal moves it out of the active workflow.
use super::{
    ModelAdmission, ModelAdmissionStatus, TaskId, TaskRecord, TaskState, WorkflowRecord,
    model_actions::{REASON_BYTES, admission_key},
};
use crate::RuntimeError;
use milkdrift_blueprint::{MAX_LIVE_WORKFLOW_TASKS, MAX_TASK_BATCH_ACTIONS};
use milkdrift_persistence::{WorkflowAdmissionSelection, WorkflowReader};
use std::collections::{BTreeMap, BTreeSet};

impl WorkflowRecord {
    pub(super) fn check_active_admissions(&self) -> Result<(), RuntimeError> {
        // Current envelopes contain only open proposals. Archived decisions
        // join them later on detail reads and can span many renewals.
        if u32::try_from(self.admissions.len())
            .ok()
            .is_none_or(|count| {
                count > MAX_LIVE_WORKFLOW_TASKS || u64::from(count) > self.admitted_tasks
            })
        {
            return Err(invalid());
        }
        if self.admissions.values().any(|entry| {
            !entry.status.blocks_completion()
                || entry.receipt_key.is_some()
                || !entry.aliases.is_empty()
        }) || self.model_admission_wait.as_ref().is_some_and(|id| {
            self.wait_question.is_none()
                || self
                    .admissions
                    .get(id)
                    .is_none_or(|entry| entry.status != ModelAdmissionStatus::Rejected)
        }) {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn read_task_decisions(
        &mut self,
        store: &dyn WorkflowReader,
        task_count: u32,
        task: &TaskId,
    ) -> Result<(), RuntimeError> {
        let rows = store.workflow_admissions(
            &self.id,
            self.generation,
            WorkflowAdmissionSelection::One(task),
        )?;
        if rows.len() > 2 || rows.len() == 2 && !rows.contains_key(task) {
            return Err(invalid());
        }
        self.include_decisions(store, rows, task_count, Some(task))
    }

    // The byte cap can cut a page short. Fill the requested window or
    // continue to an empty page for a complete read.
    pub(super) fn read_decision_pages(
        &mut self,
        store: &dyn WorkflowReader,
        task_count: u32,
        after: Option<&TaskId>,
        mut remaining: Option<u16>,
    ) -> Result<(), RuntimeError> {
        let mut after = after.cloned();
        loop {
            let limit = remaining.unwrap_or(200);
            let rows = store.workflow_admissions(
                &self.id,
                self.generation,
                WorkflowAdmissionSelection::Page {
                    after: after.as_ref(),
                    limit,
                },
            )?;
            let Some(first) = rows.keys().next() else {
                return Ok(());
            };
            if rows.len() > usize::from(limit) || after.as_ref().is_some_and(|id| first <= id) {
                return Err(invalid());
            }
            after = rows.keys().next_back().cloned();
            let count = u16::try_from(rows.len()).map_err(|_| invalid())?;
            self.include_decisions(store, rows, task_count, None)?;
            if let Some(left) = &mut remaining {
                *left = left.checked_sub(count).ok_or_else(invalid)?;
                if *left == 0 {
                    return Ok(());
                }
            }
        }
    }

    fn include_decisions(
        &mut self,
        store: &dyn WorkflowReader,
        rows: BTreeMap<TaskId, serde_json::Value>,
        task_count: u32,
        selected: Option<&TaskId>,
    ) -> Result<(), RuntimeError> {
        if self
            .admissions
            .len()
            .checked_add(rows.len())
            .and_then(|total| u32::try_from(total).ok())
            .is_none_or(|total| total > task_count)
        {
            return Err(invalid());
        }
        for (source, value) in rows {
            let entry: ModelAdmission = serde_json::from_value(value).map_err(|_| invalid())?;
            if entry.status.blocks_completion()
                || !(1..=self.generation).contains(&entry.expected_generation)
                || entry.aliases.len() > MAX_TASK_BATCH_ACTIONS
                || entry.aliases.values().any(|target| *target == source)
                || selected.is_some_and(|task| {
                    *task != source && !entry.aliases.values().any(|id| id == task)
                })
            {
                return Err(invalid());
            }
            if entry.status == ModelAdmissionStatus::Dismissed {
                if entry.receipt_key.is_some() || !entry.aliases.is_empty() {
                    return Err(invalid());
                }
            } else if let Some(key) = entry
                .receipt_key
                .as_deref()
                .filter(|key| key.starts_with("use:"))
            {
                // A delegated activation has one receipt for both the method and
                // the review. Check its actual source before following the link.
                let receipt = store
                    .workflow_receipt(&self.owner_actor, key)?
                    .ok_or_else(invalid)?;
                let result = &receipt.acceptance.result;
                if receipt.workflow != self.id
                    || entry.status != ModelAdmissionStatus::Accepted
                    || result
                        .get("review_source")
                        .and_then(serde_json::Value::as_str)
                        != Some(source.as_str())
                    || result
                        .pointer("/method/use_id")
                        .and_then(serde_json::Value::as_str)
                        != Some(key)
                    || result.get("aliases") != Some(&serde_json::to_value(&entry.aliases)?)
                {
                    return Err(invalid());
                }
            } else {
                let key = admission_key(
                    &self.id,
                    &source,
                    entry.status == ModelAdmissionStatus::Repaired,
                );
                if entry.receipt_key.as_deref() != Some(&key) {
                    return Err(invalid());
                }
            }
            if self.admissions.insert(source, entry).is_some() {
                return Err(invalid());
            }
        }
        Ok(())
    }

    pub(super) fn read_decisions(
        &mut self,
        store: &dyn WorkflowReader,
    ) -> Result<(), RuntimeError> {
        let task_count = u32::try_from(self.tasks.len()).map_err(|_| invalid())?;
        self.read_decision_pages(store, task_count, None, None)?;
        for task in self.tasks.values() {
            self.check_decision(task)?;
        }
        let mut accepted = 0_u64;
        let mut allocated = BTreeSet::new();
        for (id, entry) in &self.admissions {
            if !self.tasks.contains_key(id)
                || entry
                    .aliases
                    .values()
                    .any(|target| !self.tasks.contains_key(target) || !allocated.insert(target))
            {
                return Err(invalid());
            }
            if entry.receipt_key.is_some() {
                accepted = accepted.checked_add(1).ok_or_else(invalid)?;
            }
        }
        if accepted != self.admitted_model_batches {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn check_decision(&self, task: &TaskRecord) -> Result<(), RuntimeError> {
        let planner = task
            .frozen
            .as_ref()
            .filter(|start| start.definition.actions.is_some());
        let response = planner.and_then(|start| {
            start
                .reports
                .iter()
                .filter_map(|report| report.kind().output())
                .find_map(|(name, reference)| (name == "model_response").then_some(reference))
                .or_else(|| {
                    start
                        .peer
                        .as_ref()?
                        .resolution
                        .as_ref()?
                        .result
                        .as_ref()?
                        .outputs
                        .get("model_response")
                })
        });
        let published =
            planner.filter(|_| response.is_some() || task.state == TaskState::Completed);
        let (start, entry) = match (published, self.admissions.get(&task.id)) {
            (None, None) => return Ok(()),
            (Some(start), Some(entry)) => (start, entry),
            _ => return Err(invalid()),
        };
        if entry.expected_generation != start.accepted_generation
            || entry.response.as_ref() != response
            || entry
                .reason
                .as_ref()
                .is_some_and(|reason| reason.len() > REASON_BYTES)
            || entry.status != ModelAdmissionStatus::Pending && !task.state.is_settled()
            || (entry.repair_allowed || entry.receipt_key.is_some())
                && task.state != TaskState::Completed
        {
            return Err(invalid());
        }
        use ModelAdmissionStatus::{Accepted, Dismissed, Pending, Rejected, Repaired};
        let valid = match entry.status {
            Pending | Accepted => entry.reason.is_none() && !entry.repair_allowed,
            Rejected => entry.reason.is_some(),
            Repaired => entry.reason.is_some() && entry.repair_allowed,
            Dismissed => {
                entry.reason.is_some()
                    || (task.legacy_planner || start.assessment) && !entry.repair_allowed
            }
        };
        if !valid {
            return Err(invalid());
        }
        Ok(())
    }
}

fn invalid() -> RuntimeError {
    RuntimeError::InvalidHistory("model decision differs from its guarded source or receipt".into())
}
