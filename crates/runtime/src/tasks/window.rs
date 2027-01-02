//! An authorized read can project a single task or a bounded page. Keep partial
//! results distinct from the complete records consumed by execution and edits.
use super::{
    ModelAdmission, TaskId, TaskInputValue, TaskRuntime, WorkflowAccount, WorkflowCapacity,
    WorkflowId, WorkflowLayout, WorkflowLimits, WorkflowPause, WorkflowRecord, WorkflowSnapshot,
    WorkflowTasks, index::WorkIndex,
};
use crate::RuntimeError;
use milkdrift_persistence::{PersistenceError, StoredTaskPage, WorkflowHeader};
use std::collections::BTreeMap;

/// Select a single task or an identity-ordered window within one workflow.
#[derive(Clone, Copy)]
pub enum TaskSelection<'a> {
    /// An absent task yields an empty window.
    One(&'a TaskId),
    /// Read up to 200 rows after an optional exclusive identity.
    Page {
        /// Exclusive identity from the previous page.
        after: Option<&'a TaskId>,
        /// Maximum number of rows before the byte bound.
        limit: u16,
    },
}

/// A checked selection for callers that only need task records and the compact
/// workflow header. Use a [`TaskWindow`] for the current input map and model admissions.
pub struct TaskRows {
    /// Identity, generation and totals for the whole workflow.
    pub header: WorkflowHeader,
    /// Only the tasks selected at this generation.
    pub tasks: WorkflowTasks,
    /// Exclusive continuation when another page remains.
    pub next: Option<TaskId>,
}

/// Read-only projection. Callers must check scope before reading and independently
/// authorize the artifacts referenced by tasks, inputs and model responses.
pub struct TaskWindow {
    /// The owner requires a delegated check, even on a page without the planner.
    pub require_project_check: bool,
    /// The checked planner left no workers and cannot receive further feedback.
    pub checked_goal_needs_restart: bool,
    /// Ongoing review budgets and decisions, independent of the task page.
    pub assessment: BTreeMap<String, super::Assessment>,
    /// Current direction, protected evidence requirements and manual decisions.
    pub steering: Option<super::Steering>,
    pub(super) recent: std::collections::VecDeque<super::recent::Acceptance>,
    /// Workflow identity, totals and current public state.
    pub header: WorkflowHeader,
    /// Full workflow commitments and waits, independent of the selected tasks.
    pub capacity: WorkflowCapacity,
    /// Original execution actor for the daemon's renewal eligibility check.
    pub owner_actor: String,
    /// Current exact basis for prospective grant review.
    pub execution_authority: milkdrift_authority::ExecutionAuthorityBasis,
    /// Previously reserved maxima that a proposed grant must cover.
    pub committed_allowance: milkdrift_authority::AuthorityBudget,
    /// Only the tasks selected at this generation.
    pub tasks: WorkflowTasks,
    /// Last returned identity when the requested page has a continuation.
    pub next: Option<TaskId>,
    /// Current inputs available to queued tasks.
    pub inputs: BTreeMap<String, TaskInputValue>,
    /// Current policy limits.
    pub limits: WorkflowLimits,
    /// Authorized cumulative ceilings and the revision a renewal must name.
    pub account: WorkflowAccount,
    /// Currency of prior monetary reservations, if any. Renewal must match it exactly.
    pub spending_currency: Option<String>,
    /// User pause, independent of policy waits.
    pub pause: Option<WorkflowPause>,
    /// Cumulative admissions including removed tasks.
    pub admitted_tasks: u64,
    /// Cumulative accepted model batches.
    pub admitted_model_batches: u64,
    /// Current rejection count.
    pub rejected_responses: u32,
    /// Cumulative elapsed execution.
    pub active_execution_ms: u64,
    /// Decisions for the selected sources or their origin.
    pub admissions: BTreeMap<TaskId, ModelAdmission>,
}

impl TaskRuntime {
    pub(super) fn guarded_read<T>(
        &self,
        id: &WorkflowId,
        read: impl Fn(WorkflowSnapshot) -> Result<T, RuntimeError>,
    ) -> Result<Option<T>, RuntimeError> {
        consistent_read(None, || {
            let Some(snapshot) = self.store.workflow(id)? else {
                return Ok(None);
            };
            if &snapshot.workflow != id {
                return Err(RuntimeError::InvalidHistory(
                    "workflow identity mismatch".into(),
                ));
            }
            read(snapshot).map(Some)
        })
    }

    /// Read one task or page without loading the workflow document, input map or
    /// model admissions. The caller must authorize the workflow and any artifacts.
    /// Pass the generation of an earlier header to keep a page or point lookup
    /// on that exact version. A missing workflow returns `None` on an unpinned read.
    ///
    /// # Errors
    /// Refuses unsupported headers, invalid selected rows and stale generations.
    /// Unpinned reads retry twice if a writer advances during selection.
    pub fn task_rows(
        &self,
        id: &WorkflowId,
        generation: Option<u64>,
        selection: TaskSelection<'_>,
    ) -> Result<Option<TaskRows>, RuntimeError> {
        consistent_read(generation, || {
            let header = self.store.workflow_header(id)?;
            if header
                .as_ref()
                .is_some_and(|header| &header.workflow != id || header.generation == 0)
            {
                return Err(RuntimeError::InvalidHistory(
                    "workflow header identity or generation mismatch".into(),
                ));
            }
            let actual = header.as_ref().map(|header| header.generation);
            if generation.is_some() && actual != generation {
                return Err(PersistenceError::WorkflowGenerationConflict {
                    workflow: id.clone(),
                    expected: generation,
                    actual,
                }
                .into());
            }
            let Some(header) = header else {
                return Ok(None);
            };
            if header.document_version != Some(7)
                && header.document_version != Some(u64::from(super::duration::SCHEMA_VERSION))
            {
                return Err(RuntimeError::InvalidHistory(
                    "unsupported task workflow document schema for this storage layout".into(),
                ));
            }
            let (tasks, next) =
                self.select_tasks(id, header.generation, header.activity.task_count, selection)?;
            tasks.check_starts(header.updated_at, false)?;
            Ok(Some(TaskRows {
                header,
                tasks,
                next,
            }))
        })
    }

    /// Read a task or page and the workflow facts needed to present it.
    ///
    /// # Errors
    /// Refuses inconsistent metadata, invalid selected tasks and persistent races.
    pub fn task_window(
        &self,
        id: &WorkflowId,
        selection: TaskSelection<'_>,
    ) -> Result<Option<TaskWindow>, RuntimeError> {
        self.guarded_read(id, |snapshot| self.window(snapshot, selection))
    }

    pub(super) fn select_tasks(
        &self,
        id: &WorkflowId,
        generation: u64,
        task_count: u32,
        selection: TaskSelection<'_>,
    ) -> Result<(WorkflowTasks, Option<TaskId>), RuntimeError> {
        let page = match selection {
            TaskSelection::One(task) => StoredTaskPage {
                items: self
                    .store
                    .workflow_task(id, generation, task)?
                    .map(|value| (task.clone(), value))
                    .into_iter()
                    .collect(),
                next: None,
            },
            TaskSelection::Page { after, limit } => {
                self.store.workflow_tasks(id, generation, after, limit)?
            }
        };
        let mut tasks = WorkflowTasks::default();
        let next = tasks.append_page(page, task_count)?;
        if let TaskSelection::Page { after, limit } = selection
            && (tasks.len() > usize::from(limit)
                || tasks
                    .keys()
                    .next()
                    .is_some_and(|first| after.is_some_and(|prev| first <= prev))
                || after.is_none()
                    && next.is_none()
                    && u32::try_from(tasks.len()).ok() != Some(task_count))
        {
            return Err(RuntimeError::InvalidHistory("invalid task window".into()));
        }
        Ok((tasks, next))
    }

    fn window(
        &self,
        mut snapshot: WorkflowSnapshot,
        selection: TaskSelection<'_>,
    ) -> Result<TaskWindow, RuntimeError> {
        let index = WorkIndex::read(&snapshot)?;
        // Fetch inputs, releases and decisions before the task page. Once its transaction has checked
        // this generation, a worker can commit while the page is assembled
        // without invalidating any further lookup for the same view.
        let mut record = WorkflowRecord::read_envelope(
            self.store.as_ref(),
            &mut snapshot,
            WorkflowLayout::Current(WorkflowTasks::default()),
        )?;
        // Only current proposals are in the envelope. Older decisions
        // selected below no longer occupy a review slot.
        let pending = self
            .store
            .workflow_pending_releases(&record.id, record.generation)?;
        let capacity = index.capacity(&record, &snapshot, pending)?;
        // Source IDs are a subset of task IDs, so the same exclusive cursor
        // and limit cover the whole task window, even when the byte cap cuts it short.
        let task_count = snapshot.activity.task_count;
        match selection {
            TaskSelection::One(task) => {
                record.read_task_decisions(self.store.as_ref(), task_count, task)?;
            }
            TaskSelection::Page { after, limit } => {
                record.read_decision_pages(self.store.as_ref(), task_count, after, Some(limit))?;
            }
        }
        let (tasks, next) =
            self.select_tasks(&record.id, record.generation, task_count, selection)?;
        tasks.check_starts(record.updated_at, false)?;
        for task in tasks.values() {
            record.check_decision(task)?;
        }
        record.admissions.retain(|source, admission| {
            tasks.contains_key(source)
                || matches!(selection, TaskSelection::One(task) if admission.aliases.values().any(|id| id == task))
        });
        Ok(TaskWindow {
            assessment: record.assessment,
            require_project_check: record.goal_check.is_some(),
            checked_goal_needs_restart: record.goal_check
                == Some(super::admission::GoalCheck::NoPlan),
            steering: record.steering,
            recent: record.recent_acceptances,
            capacity,
            header: WorkflowHeader {
                workflow: record.id,
                generation: record.generation,
                title: record.title,
                description: record.description,
                document_version: Some(u64::from(record.schema_version)),
                updated_at: record.updated_at,
                activity: snapshot.activity,
            },
            owner_actor: record.owner_actor,
            execution_authority: record.execution_authority,
            committed_allowance: record.committed_allowance,
            tasks,
            next,
            limits: record.limits,
            account: record.account,
            spending_currency: record.spending_currency,
            inputs: record.inputs,
            pause: record.pause,
            admitted_tasks: record.admitted_tasks,
            admitted_model_batches: record.admitted_model_batches,
            rejected_responses: record.rejected_responses,
            active_execution_ms: record.active_execution_ms,
            admissions: record.admissions,
        })
    }
}

fn consistent_read<T>(
    generation: Option<u64>,
    read: impl Fn() -> Result<Option<T>, RuntimeError>,
) -> Result<Option<T>, RuntimeError> {
    // A writer can advance between the header and a row read. Discard the
    // partial selection, but never move a caller's explicit generation.
    let mut retries = if generation.is_some() { 0 } else { 2 };
    loop {
        match read() {
            Err(RuntimeError::Persistence(PersistenceError::WorkflowGenerationConflict {
                ..
            })) if retries > 0 => {
                retries -= 1;
            }
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PersistenceError, RuntimeError, WorkflowId, consistent_read};
    use std::cell::Cell;

    #[test]
    fn a_moving_generation_is_retried_only_for_live_reads() -> Result<(), Box<dyn std::error::Error>>
    {
        let workflow = WorkflowId::new("moving")?;
        for (generation, races, calls, succeeds) in [
            (None, 2, 3, true),
            (None, 3, 3, false),
            (Some(1), 1, 1, false),
        ] {
            let attempts = Cell::new(0_u64);
            let result = consistent_read(generation, || {
                let expected = attempts.get().saturating_add(1);
                attempts.set(expected);
                if expected <= races {
                    return Err(PersistenceError::WorkflowGenerationConflict {
                        workflow: workflow.clone(),
                        expected: Some(expected),
                        actual: Some(expected.saturating_add(1)),
                    }
                    .into());
                }
                Ok(Some(expected))
            });
            assert_eq!(attempts.get(), calls);
            if succeeds {
                assert_eq!(result?, Some(calls));
            } else {
                assert!(matches!(
                    result,
                    Err(RuntimeError::Persistence(
                        PersistenceError::WorkflowGenerationConflict { .. }
                    ))
                ));
            }
        }
        Ok(())
    }
}
