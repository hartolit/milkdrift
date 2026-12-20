//! Keep the set of writable task identities local to one guarded transition.
//! Read-only access is map-like. All mutation passes through the methods below.
use super::TaskRecord;
use crate::RuntimeError;
use milkdrift_blueprint::TaskId;
use milkdrift_persistence::{WorkflowSnapshot, WorkflowStore};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

/// Identity-ordered task records loaded at one accepted workflow generation.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(transparent)]
pub struct WorkflowTasks {
    rows: BTreeMap<TaskId, TaskRecord>,
    #[serde(skip)]
    changed: BTreeSet<TaskId>,
}

impl PartialEq for WorkflowTasks {
    fn eq(&self, other: &Self) -> bool {
        self.rows == other.rows
    }
}

impl std::ops::Deref for WorkflowTasks {
    type Target = BTreeMap<TaskId, TaskRecord>;
    fn deref(&self) -> &Self::Target {
        &self.rows
    }
}

impl<'a> IntoIterator for &'a WorkflowTasks {
    type Item = (&'a TaskId, &'a TaskRecord);
    type IntoIter = std::collections::btree_map::Iter<'a, TaskId, TaskRecord>;
    fn into_iter(self) -> Self::IntoIter {
        self.rows.iter()
    }
}

impl WorkflowTasks {
    pub(super) fn initial(rows: BTreeMap<TaskId, TaskRecord>) -> Self {
        Self {
            changed: rows.keys().cloned().collect(),
            rows,
        }
    }

    pub(super) fn read(
        store: &dyn WorkflowStore,
        snapshot: &WorkflowSnapshot,
    ) -> Result<Self, RuntimeError> {
        let expected = snapshot.activity.task_count;
        let mut rows = BTreeMap::new();
        let mut after = None;
        let invalid = || {
            RuntimeError::InvalidHistory(
                "workflow task inventory differs from its guarded header".into(),
            )
        };
        loop {
            let page = store.workflow_tasks(
                &snapshot.workflow,
                snapshot.generation,
                after.as_ref(),
                200,
            )?;
            for (id, value) in page.items {
                let task: TaskRecord = serde_json::from_value(value)?;
                if id != task.id || rows.len() >= 4096 || rows.insert(id, task).is_some() {
                    return Err(invalid());
                }
            }
            let Some(next) = page.next else {
                break;
            };
            if Some(&next) != rows.last_key_value().map(|(key, _)| key)
                || after.as_ref() == Some(&next)
            {
                return Err(invalid());
            }
            after = Some(next);
        }
        if u32::try_from(rows.len()).ok() != Some(expected) {
            return Err(invalid());
        }
        Ok(Self {
            rows,
            changed: BTreeSet::new(),
        })
    }

    pub(super) fn insert(&mut self, id: TaskId, value: TaskRecord) {
        self.changed.insert(id.clone());
        self.rows.insert(id, value);
    }

    pub(super) fn get_mut(&mut self, id: &TaskId) -> Option<&mut TaskRecord> {
        let task = self.rows.get_mut(id)?;
        self.changed.insert(id.clone());
        Some(task)
    }

    pub(super) fn unsettled_starts_mut(&mut self) -> impl Iterator<Item = &mut TaskRecord> {
        self.rows.iter_mut().filter_map(|(id, task)| {
            if task.state.is_settled() || task.frozen.is_none() {
                return None;
            }
            self.changed.insert(id.clone());
            Some(task)
        })
    }

    pub(super) fn changes(&self) -> Result<BTreeMap<TaskId, serde_json::Value>, RuntimeError> {
        self.changed
            .iter()
            .map(|id| {
                let task = self.rows.get(id).ok_or_else(|| {
                    RuntimeError::InvalidHistory("changed task disappeared".into())
                })?;
                Ok((id.clone(), serde_json::to_value(task)?))
            })
            .collect()
    }
}
