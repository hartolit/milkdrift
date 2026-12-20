//! An execution transition needs every open clock, even when it changes just
//! one invocation. Resolve all addresses at a single workflow generation and
//! keep the unselected obligations in the baseline for the guarded write.
mod dependents;
mod edits;

use super::{
    TaskId, TaskRuntime, TaskSelection, TaskState, WorkflowId, WorkflowLayout, WorkflowRecord,
    WorkflowSnapshot, WorkflowTasks, index::WorkIndex, model_actions::AUTHORING_TASKS,
};
use crate::RuntimeError;
use milkdrift_blueprint::TaskChange;
use milkdrift_persistence::TimestampMillis;
use std::collections::BTreeSet;

enum Selection<'a> {
    Attempt(&'a TaskId),
    Control(Option<&'a TaskId>),
    Addition(Option<&'a TaskId>, &'a BTreeSet<&'a TaskId>),
    Edit(Option<&'a TaskId>, &'a [TaskChange]),
    Schedule {
        through: TimestampMillis,
        maximum: usize,
    },
}

#[derive(Default)]
pub(super) struct EditGraph {
    pub(super) subjects: BTreeSet<TaskId>,
    pub(super) boundary: BTreeSet<TaskId>,
    // Only moved lineages and newly adopted results change earlier accounts.
    recount: BTreeSet<TaskId>,
}

struct Transition {
    record: WorkflowRecord,
    candidates: Vec<TaskId>,
    expanded: EditGraph,
}

impl TaskRuntime {
    pub(super) fn edit_workflow(
        &self,
        id: &WorkflowId,
        source: Option<&TaskId>,
        changes: &[TaskChange],
    ) -> Result<(WorkflowRecord, EditGraph), RuntimeError> {
        self.transition(id, Selection::Edit(source, changes))
            .map(|selection| (selection.record, selection.expanded))
    }

    pub(super) fn attempt_workflow(
        &self,
        id: &WorkflowId,
        task: &TaskId,
    ) -> Result<WorkflowRecord, RuntimeError> {
        self.transition(id, Selection::Attempt(task))
            .map(|selection| selection.record)
    }

    pub(super) fn control_workflow(
        &self,
        id: &WorkflowId,
        task: Option<&TaskId>,
    ) -> Result<WorkflowRecord, RuntimeError> {
        self.transition(id, Selection::Control(task))
            .map(|selection| selection.record)
    }

    pub(super) fn addition_workflow(
        &self,
        id: &WorkflowId,
        source: Option<&TaskId>,
        previous: &BTreeSet<&TaskId>,
    ) -> Result<WorkflowRecord, RuntimeError> {
        self.transition(id, Selection::Addition(source, previous))
            .map(|selection| selection.record)
    }

    pub(super) fn scheduled_workflow(
        &self,
        id: &WorkflowId,
        through: TimestampMillis,
        maximum: usize,
    ) -> Result<(WorkflowRecord, Vec<TaskId>), RuntimeError> {
        self.transition(id, Selection::Schedule { through, maximum })
            .map(|selection| (selection.record, selection.candidates))
    }

    fn transition(
        &self,
        id: &WorkflowId,
        selection: Selection<'_>,
    ) -> Result<Transition, RuntimeError> {
        self.guarded_read(id, |mut snapshot| {
            let index = WorkIndex::read(&snapshot)?;
            let mut record = WorkflowRecord::read_document(
                snapshot.document.take(),
                WorkflowLayout::Current(WorkflowTasks::default()),
            )?;
            record.check_envelope(&snapshot)?;
            let mut rows = WorkflowTasks::default();
            let candidates = match selection {
                Selection::Attempt(task) => {
                    // A concurrent stop may already have settled this task. Its
                    // worker still needs to check the exact proof for cleanup.
                    self.select_one(&snapshot, &mut rows, task)?;
                    Vec::new()
                }
                Selection::Control(task)
                | Selection::Addition(task, _)
                | Selection::Edit(task, _) => {
                    // A client can name an absent task. Keep the ordinary
                    // command's generation and existence checks in order.
                    if let Some(task) = task {
                        self.select_if_present(&snapshot, &mut rows, task)?;
                    }
                    Vec::new()
                }
                Selection::Schedule { through, maximum }
                    if maximum != 0
                        && !record.held()
                        && snapshot.activity.active_starts < record.concurrency() =>
                {
                    index.candidates(through, maximum)
                }
                Selection::Schedule { .. } => Vec::new(),
            };
            for task in index.open().chain(&candidates) {
                self.select_one(&snapshot, &mut rows, task)?;
            }
            if let Selection::Addition(_, previous) = selection {
                for &id in previous {
                    self.select_if_present(&snapshot, &mut rows, id)?;
                }
            }
            let expanded = if let Selection::Edit(_, changes) = selection {
                self.select_edit(&snapshot, &mut rows, changes)?
            } else {
                EditGraph::default()
            };
            if !candidates.is_empty() {
                self.select_sources(&snapshot, &mut rows, &candidates)?;
            }
            rows.check_starts(record.updated_at, false)?;
            record.tasks = rows;
            // An attempt keeps captured bytes. Reading replacements cannot
            // help us account its clock or accept the next observation.
            if matches!(selection, Selection::Addition(..) | Selection::Edit(..))
                || record
                    .tasks
                    .values()
                    .any(|task| task.state == TaskState::Queued && task.frozen.is_none())
            {
                record.read_inputs(self.store.as_ref(), &snapshot)?;
            }
            for task in record.tasks.values() {
                record.check_worker(task)?;
            }
            index.attach(&mut record, &snapshot)?;
            if matches!(selection, Selection::Edit(..)) {
                super::index::prepare_edit(&mut record, &expanded.recount)?;
            }
            Ok(Transition {
                record,
                candidates,
                expanded,
            })
        })?
        .ok_or_else(|| RuntimeError::InvalidCommand("workflow does not exist".into()))
    }

    pub(super) fn select_one(
        &self,
        snapshot: &WorkflowSnapshot,
        rows: &mut WorkflowTasks,
        id: &TaskId,
    ) -> Result<(), RuntimeError> {
        self.select_if_present(snapshot, rows, id)?;
        if !rows.contains_key(id) {
            return Err(RuntimeError::InvalidHistory(
                "selected task is missing at the guarded generation".into(),
            ));
        }
        Ok(())
    }

    fn select_if_present(
        &self,
        snapshot: &WorkflowSnapshot,
        rows: &mut WorkflowTasks,
        id: &TaskId,
    ) -> Result<(), RuntimeError> {
        if rows.contains_key(id) {
            return Ok(());
        }
        let count = snapshot.activity.task_count;
        let (one, _) = self.select_tasks(
            &snapshot.workflow,
            snapshot.generation,
            count,
            TaskSelection::One(id),
        )?;
        rows.include(one, count)
    }

    fn select_sources(
        &self,
        snapshot: &WorkflowSnapshot,
        rows: &mut WorkflowTasks,
        candidates: &[TaskId],
    ) -> Result<(), RuntimeError> {
        let mut sources = BTreeSet::new();
        let mut planner = false;
        for id in candidates {
            let task = rows
                .get(id)
                .filter(|task| task.state == TaskState::Queued)
                .ok_or_else(|| {
                    RuntimeError::InvalidHistory("indexed candidate is not queued".into())
                })?;
            if task.frozen.is_some() {
                // A proven-unentered start keeps its original bytes and context.
                continue;
            }
            let definition = &task.definition;
            definition
                .validate()
                .map_err(|error| RuntimeError::InvalidHistory(error.to_string()))?;
            sources.extend(
                definition
                    .dependencies
                    .iter()
                    .chain(&definition.corrective_of)
                    .cloned(),
            );
            planner |= definition.actions.is_some();
        }
        if planner {
            // Authoring shows the first tasks by identity, independent of which
            // ones are ready. Storage may cut a page short at its byte limit.
            let count = snapshot.activity.task_count;
            let mut remaining = AUTHORING_TASKS;
            let mut cursor = None;
            while remaining != 0 {
                let (page, next) = self.select_tasks(
                    &snapshot.workflow,
                    snapshot.generation,
                    count,
                    TaskSelection::Page {
                        after: cursor.as_ref(),
                        limit: remaining,
                    },
                )?;
                remaining = u16::try_from(page.len())
                    .ok()
                    .and_then(|len| remaining.checked_sub(len))
                    .ok_or_else(|| RuntimeError::InvalidHistory("oversized planner page".into()))?;
                rows.include(page, count)?;
                if next.is_none() {
                    break;
                }
                cursor = next;
            }
        }
        for source in sources {
            self.select_one(snapshot, rows, &source)?;
        }
        Ok(())
    }
}
