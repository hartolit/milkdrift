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
        remaining: usize,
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
    fanout_reads: usize,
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
        remaining: usize,
    ) -> Result<(WorkflowRecord, Vec<TaskId>, usize), RuntimeError> {
        self.transition(
            id,
            Selection::Schedule {
                through,
                maximum,
                remaining,
            },
        )
        .map(|selection| {
            (
                selection.record,
                selection.candidates,
                selection.fanout_reads,
            )
        })
    }

    fn transition(
        &self,
        id: &WorkflowId,
        selection: Selection<'_>,
    ) -> Result<Transition, RuntimeError> {
        self.guarded_read(id, |mut snapshot| {
            let mut index = WorkIndex::read(&snapshot)?;
            let mut record = WorkflowRecord::read_document(
                snapshot.document.take(),
                WorkflowLayout::Current(WorkflowTasks::default()),
            )?;
            record.check_envelope(&snapshot)?;
            let mut rows = WorkflowTasks::default();
            let mut before_page = None;
            let mut fanout_reads = 0;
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
                Selection::Schedule {
                    through,
                    maximum,
                    remaining,
                } if maximum != 0
                    && !record.held()
                    && snapshot.activity.active_starts < record.concurrency() =>
                {
                    if index.fanout_source().is_some() {
                        before_page = Some(index.clone());
                        fanout_reads =
                            self.resume_dependencies(&snapshot, &mut index, &mut rows, remaining)?;
                    }
                    let slots = remaining
                        .checked_sub(fanout_reads)
                        .ok_or_else(invalid_slice)?;
                    index.candidates(through, maximum.min(slots))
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
            if let Some(prior) = before_page {
                // Validate the generation we actually read before installing
                // a proposed page. The next guarded save commits its cursor.
                prior.attach(&mut record, &snapshot)?;
                record.accept_fanout(index)?;
            } else {
                index.attach(&mut record, &snapshot)?;
            }
            if matches!(selection, Selection::Edit(..)) {
                super::index::prepare_edit(&mut record, &expanded.recount)?;
            }
            Ok(Transition {
                record,
                candidates,
                fanout_reads,
                expanded,
            })
        })?
        .ok_or_else(|| RuntimeError::InvalidCommand("workflow does not exist".into()))
    }

    fn resume_dependencies(
        &self,
        snapshot: &WorkflowSnapshot,
        index: &mut WorkIndex,
        rows: &mut WorkflowTasks,
        remaining: usize,
    ) -> Result<usize, RuntimeError> {
        // One source and an ordinary batch of descendants, or several
        // smaller ranges for a join. Charge even stale destinations.
        let budget = remaining.min(1 + milkdrift_blueprint::MAX_TASK_BATCH_ACTIONS);
        let mut left = budget;
        while left >= 2 {
            let Some(source) = index.fanout_source() else {
                break;
            };
            self.select_one(snapshot, rows, source)?;
            let source = rows.get(source).ok_or_else(invalid_slice)?;
            left = left.checked_sub(1).ok_or_else(invalid_slice)?;
            let edges = index.resume_fanout(source, left)?;
            left = left.checked_sub(edges).ok_or_else(invalid_slice)?;
        }
        budget.checked_sub(left).ok_or_else(invalid_slice)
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

fn invalid_slice() -> RuntimeError {
    RuntimeError::InvalidHistory("invalid dependency scheduling slice".into())
}
