//! Keep the set of writable task identities local to one guarded transition.
//! Read-only access is map-like. All mutation passes through the methods below.
use super::TaskRecord;
use crate::RuntimeError;
use milkdrift_blueprint::TaskId;
use milkdrift_persistence::{StoredTaskPage, TimestampMillis, WorkflowReader, WorkflowSnapshot};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

impl TaskRecord {
    pub(super) fn check_history(&self, id: &TaskId) -> Result<(), RuntimeError> {
        if id != &self.id
            || self
                .inherited_direction
                .is_some_and(|(version, direction)| {
                    !(1..=self.version).contains(&version)
                        || direction < 2
                        || self.directions.keys().next().copied()
                            != (version < self.version).then(|| version + 1)
                })
            || usize::try_from(self.version).ok() != self.previous_definitions.len().checked_add(1)
            || self.previous_definitions.len() > super::admission::MAX_PREVIOUS_DEFINITIONS
            || self
                .directions
                .first_key_value()
                .is_some_and(|(&first, _)| {
                    first == 0
                        || self.directions.keys().copied().ne(first..=self.version)
                        || self.directions.values().any(|&v| v < 2)
                        || !self.directions.values().is_sorted()
                })
        {
            return Err(RuntimeError::InvalidHistory(
                "task identity or definition history is inconsistent".into(),
            ));
        }
        Ok(())
    }
}

/// Identity-ordered task records loaded at one accepted workflow generation.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(transparent)]
pub struct WorkflowTasks {
    rows: BTreeMap<TaskId, TaskRecord>,
    #[serde(skip)]
    changed: BTreeSet<TaskId>,
    #[serde(skip)]
    pub(super) baseline: Option<Box<super::index::Baseline>>,
    // Only a complete read rechecks the compact inventory. Guarded
    // transitions take these totals from their index baseline.
    #[serde(skip)]
    pub(super) expired: super::expiry::Expired,
}

impl PartialEq for WorkflowTasks {
    fn eq(&self, other: &Self) -> bool {
        self.rows == other.rows && self.expired == other.expired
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
    pub(super) fn check_starts(
        &self,
        updated_at: TimestampMillis,
        legacy: bool,
    ) -> Result<(), RuntimeError> {
        super::duration::check_starts(self, updated_at)?;
        for start in self.values().filter_map(|task| task.frozen.as_ref()) {
            if let Some(steps) = &start.steps {
                if legacy || !start.entered || start.dispatch.task_tools().is_empty() {
                    return Err(RuntimeError::InvalidHistory(
                        "unexpected model step account".into(),
                    ));
                }
                steps.check(&start.dispatch)?;
            }
        }
        Ok(())
    }

    pub(super) fn initial(rows: BTreeMap<TaskId, TaskRecord>) -> Self {
        Self {
            changed: rows.keys().cloned().collect(),
            rows,
            baseline: None,
            expired: super::expiry::Expired::default(),
        }
    }

    pub(super) fn append_page(
        &mut self,
        page: StoredTaskPage,
        expected: u32,
    ) -> Result<Option<TaskId>, RuntimeError> {
        let invalid = || {
            RuntimeError::InvalidHistory(
                "workflow task inventory differs from its guarded header".into(),
            )
        };
        if expected > milkdrift_persistence::MAX_RETAINED_TASK_ROWS {
            return Err(invalid());
        }
        let expected = usize::try_from(expected).map_err(|_| invalid())?;
        let count = self.len();
        let total = count.checked_add(page.items.len()).ok_or_else(invalid)?;
        if total > expected {
            return Err(invalid());
        }
        for (id, value) in page.items {
            let task: TaskRecord = serde_json::from_value(value)?;
            if id != task.id || self.last_key_value().is_some_and(|(last, _)| last >= &id) {
                return Err(invalid());
            }
            self.rows.insert(id, task);
        }
        if page.next.as_ref().is_some_and(|next| {
            self.len() == count || total >= expected || self.keys().next_back() != Some(next)
        }) {
            return Err(invalid());
        }
        Ok(page.next)
    }

    pub(super) fn read(
        store: &dyn WorkflowReader,
        snapshot: &WorkflowSnapshot,
    ) -> Result<Self, RuntimeError> {
        let expected = snapshot.activity.task_count;
        let mut rows = Self::default();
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
            after = rows.append_page(page, expected)?;
            if after.is_none() {
                break;
            }
        }
        if u32::try_from(rows.len()).ok() != Some(expected) {
            return Err(invalid());
        }
        Ok(rows)
    }

    pub(super) fn insert(&mut self, id: TaskId, value: TaskRecord) {
        self.changed.insert(id.clone());
        self.rows.insert(id, value);
    }

    // Merge overlapping selections at the same generation without treating
    // read-only producers or the planner's context as changes to commit.
    pub(super) fn include(&mut self, selected: Self, count: u32) -> Result<(), RuntimeError> {
        for (id, task) in selected.rows {
            match self.rows.entry(id) {
                std::collections::btree_map::Entry::Vacant(slot) => {
                    slot.insert(task);
                }
                std::collections::btree_map::Entry::Occupied(slot) if slot.get() == &task => {}
                std::collections::btree_map::Entry::Occupied(_) => {
                    return Err(RuntimeError::InvalidHistory(
                        "task changed within one generation".into(),
                    ));
                }
            }
        }
        if u32::try_from(self.len()).map_or(true, |total| total > count) {
            return Err(RuntimeError::InvalidHistory(
                "selected task inventory exceeds the workflow count".into(),
            ));
        }
        Ok(())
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
