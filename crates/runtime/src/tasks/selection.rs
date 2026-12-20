//! An execution transition needs every open clock, even when it changes just
//! one invocation. Resolve all addresses at a single workflow generation and
//! keep the unselected obligations in the baseline for the guarded write.
mod dependents;
mod edits;
mod slice;

pub(super) use slice::PartialSelection;

use super::{
    TaskId, TaskRuntime, TaskSelection, TaskState, WorkflowId, WorkflowLayout, WorkflowRecord,
    WorkflowSnapshot, WorkflowTasks, index::WorkIndex,
};
use crate::RuntimeError;
use milkdrift_blueprint::TaskChange;
use std::collections::BTreeSet;

enum Selection<'a> {
    Attempt(&'a TaskId),
    Control(Option<&'a TaskId>),
    Addition(Option<&'a TaskId>, &'a BTreeSet<&'a TaskId>),
    Edit(Option<&'a TaskId>, &'a [TaskChange]),
}

#[derive(Default)]
pub(super) struct EditGraph {
    pub(super) subjects: BTreeSet<TaskId>,
    pub(super) boundary: BTreeSet<TaskId>,
    // Only moved lineages and newly adopted results change earlier accounts.
    recount: BTreeSet<TaskId>,
    settled_origins: BTreeSet<TaskId>,
}

struct Transition {
    record: WorkflowRecord,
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
            match selection {
                Selection::Attempt(task) => {
                    // A concurrent stop may already have settled this task. Its
                    // worker still needs to check the exact proof for cleanup.
                    self.select_one(&snapshot, &mut rows, task)?;
                }
                Selection::Control(task)
                | Selection::Addition(task, _)
                | Selection::Edit(task, _) => {
                    // A client can name an absent task. Keep the ordinary
                    // command's generation and existence checks in order.
                    if let Some(task) = task {
                        self.select_if_present(&snapshot, &mut rows, task)?;
                    }
                }
            }
            for task in index.open() {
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
                super::index::select_origins(
                    &mut record,
                    self.store.as_ref(),
                    &expanded.settled_origins,
                )?;
                super::index::prepare_edit(&mut record, &expanded.recount)?;
            }
            Ok(Transition { record, expanded })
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
}
