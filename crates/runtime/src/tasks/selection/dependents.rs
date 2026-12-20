//! A short reverse page can end at a byte limit. Continue until an empty
//! page proves exhaustion and refuse a cursor that repeats or goes backwards.
use super::{TaskId, TaskRuntime, WorkflowId};
use crate::RuntimeError;
use crate::tasks::TaskRecord;
use milkdrift_blueprint::TaskInputBinding;
use milkdrift_persistence::WorkflowDependency;
use std::collections::{BTreeMap, BTreeSet};

const PAGE: u16 = 200;

impl TaskRuntime {
    pub(in crate::tasks) fn dependent_ids(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        count: u32,
        target: WorkflowDependency<'_>,
    ) -> Result<BTreeSet<TaskId>, RuntimeError> {
        let mut ids = BTreeSet::new();
        let mut remaining = usize::try_from(count).map_err(|_| inconsistent())?;
        loop {
            let page =
                self.store
                    .workflow_dependents(workflow, generation, target, ids.last(), PAGE)?;
            if page.is_empty() {
                return Ok(ids);
            }
            if page.len() > usize::from(PAGE) {
                return Err(inconsistent());
            }
            remaining = remaining.checked_sub(page.len()).ok_or_else(inconsistent)?;
            for id in page {
                if ids.last().is_some_and(|last| last >= &id) {
                    return Err(inconsistent());
                }
                ids.insert(id);
            }
        }
    }

    pub(in crate::tasks) fn input_consumers<'a>(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        count: u32,
        names: &BTreeSet<&'a str>,
    ) -> Result<BTreeMap<TaskId, BTreeSet<&'a str>>, RuntimeError> {
        let mut consumers = BTreeMap::<TaskId, BTreeSet<&str>>::new();
        for &name in names {
            let target = WorkflowDependency::Input(name);
            for id in self.dependent_ids(workflow, generation, count, target)? {
                consumers.entry(id).or_default().insert(name);
                if u32::try_from(consumers.len()).map_or(true, |n| n > count) {
                    return Err(inconsistent());
                }
            }
        }
        Ok(consumers)
    }
}

impl TaskRecord {
    // Check the previous definition before a mixed batch can replace it.
    // Optional slots count too, even if they have never held a value.
    pub(in crate::tasks) fn check_consumer(
        &self,
        names: &BTreeSet<&str>,
        expected: &BTreeSet<&str>,
    ) -> Result<(), RuntimeError> {
        if self.removed || self.frozen.is_some() {
            return Err(inconsistent());
        }
        self.definition.validate().map_err(|_| inconsistent())?;
        let actual: BTreeSet<_> = self
            .definition
            .inputs
            .values()
            .filter_map(|binding| match binding {
                TaskInputBinding::Supplied { name, .. } if names.contains(name.as_str()) => {
                    Some(name.as_str())
                }
                _ => None,
            })
            .collect();
        if &actual != expected {
            return Err(inconsistent());
        }
        Ok(())
    }
}

fn inconsistent() -> RuntimeError {
    RuntimeError::InvalidHistory(
        "workflow dependency index disagrees with its guarded task definitions".into(),
    )
}
