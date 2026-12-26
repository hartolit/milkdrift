//! A candidate can have more direct producers than fit in one scheduling
//! turn. Keep a read-only prefix for one generation. Only a complete
//! selection can acquire a baseline and make a guarded change.
use crate::RuntimeError;
use crate::tasks::{
    TaskId, TaskInputValue, TaskRuntime, TaskState, WorkflowLayout, WorkflowRecord,
    WorkflowSnapshot, WorkflowStore, WorkflowTasks, index::WorkIndex,
    model_actions::AUTHORING_TASKS,
};
use milkdrift_persistence::{
    PersistenceError, SchedulingBudget, SchedulingRead, StoredTaskPage, TimestampMillis,
    WorkflowWake, WorkflowWakeReason,
};
use std::collections::BTreeMap;

pub(in crate::tasks) struct PartialSelection {
    pub(in crate::tasks) wake: WorkflowWake,
    // Keep an early resource retry eligible while its reads span turns.
    through: TimestampMillis,
    rows: WorkflowTasks,
    inputs: BTreeMap<String, TaskInputValue>,
    context_after: Option<TaskId>,
    context_count: usize,
    // A proposed page has no authority until its generation commits.
    fanout: Option<WorkIndex>,
}

pub(in crate::tasks) struct Selected {
    pub(in crate::tasks) record: WorkflowRecord,
    pub(in crate::tasks) candidates: Vec<TaskId>,
    pub(in crate::tasks) advanced_fanout: bool,
}

struct Reads<'a> {
    store: &'a dyn WorkflowStore,
    snapshot: &'a WorkflowSnapshot,
    budget: &'a mut SchedulingBudget,
}

impl Reads<'_> {
    fn task(&mut self, rows: &mut WorkflowTasks, id: &TaskId) -> Result<bool, RuntimeError> {
        if rows.contains_key(id) {
            return Ok(true);
        }
        let SchedulingRead::Ready(value) = self.store.scheduling_task(
            &self.snapshot.workflow,
            self.snapshot.generation,
            id,
            self.budget,
        )?
        else {
            return Ok(false);
        };
        let value = value.ok_or_else(|| {
            RuntimeError::InvalidHistory(
                "selected task is missing at the guarded generation".into(),
            )
        })?;
        self.include(
            rows,
            StoredTaskPage {
                items: vec![(id.clone(), value)],
                next: None,
            },
        )?;
        Ok(true)
    }

    fn include(&self, rows: &mut WorkflowTasks, page: StoredTaskPage) -> Result<(), RuntimeError> {
        let count = self.snapshot.activity.task_count;
        let mut selected = WorkflowTasks::default();
        selected.append_page(page, count)?;
        rows.include(selected, count)
    }
}

impl PartialSelection {
    pub(in crate::tasks) fn early(&self) -> bool {
        self.through.get() == u64::MAX
    }

    fn new(wake: &WorkflowWake, through: TimestampMillis) -> Self {
        Self {
            wake: wake.clone(),
            through,
            rows: WorkflowTasks::default(),
            inputs: BTreeMap::new(),
            context_after: None,
            context_count: 0,
            fanout: None,
        }
    }

    fn advance_fanout(
        &mut self,
        reads: &mut Reads<'_>,
        index: &WorkIndex,
    ) -> Result<bool, RuntimeError> {
        if self.fanout.is_some() || index.fanout_source().is_none() {
            return Ok(true);
        }
        let mut proposed = index.clone();
        // One producer and a batch of descendants, or several shorter
        // ranges for a join. Even an obsolete destination costs one visit.
        let mut left = 1 + milkdrift_blueprint::MAX_TASK_BATCH_ACTIONS;
        let mut advanced = false;
        while left >= 2 && reads.budget.rows() >= 2 {
            let Some(source) = proposed.fanout_source() else {
                break;
            };
            if !reads.task(&mut self.rows, source)? {
                break;
            }
            let source = self.rows.get(source).ok_or_else(invalid_slice)?;
            left = left.checked_sub(1).ok_or_else(invalid_slice)?;
            let edges = proposed.resume_fanout(source, left.min(reads.budget.rows()))?;
            if !reads.budget.charge(edges, 0) {
                return Err(invalid_slice());
            }
            left = left.checked_sub(edges).ok_or_else(invalid_slice)?;
            advanced = true;
        }
        if advanced {
            self.fanout = Some(proposed);
        }
        Ok(advanced)
    }

    fn authoring(&mut self, reads: &mut Reads<'_>) -> Result<bool, RuntimeError> {
        let count =
            usize::try_from(reads.snapshot.activity.task_count).map_err(|_| invalid_slice())?;
        let target = count.min(usize::from(AUTHORING_TASKS));
        while self.context_count < target {
            let limit = target
                .checked_sub(self.context_count)
                .ok_or_else(invalid_slice)?;
            let SchedulingRead::Ready(page) = reads.store.scheduling_page(
                &reads.snapshot.workflow,
                reads.snapshot.generation,
                self.context_after.as_ref(),
                u16::try_from(limit).map_err(|_| invalid_slice())?,
                reads.budget,
            )?
            else {
                return Ok(false);
            };
            if page.items.is_empty()
                || page.items.len() > limit
                || page.items.first().is_some_and(|(id, _)| {
                    self.context_after.as_ref().is_some_and(|after| id <= after)
                })
            {
                return Err(invalid_slice());
            }
            self.context_count = self
                .context_count
                .checked_add(page.items.len())
                .ok_or_else(invalid_slice)?;
            if self.context_count < target && page.next.is_none() {
                return Err(invalid_slice());
            }
            self.context_after.clone_from(&page.next);
            reads.include(&mut self.rows, page)?;
        }
        Ok(true)
    }

    fn read_inputs(&mut self, reads: &mut Reads<'_>) -> Result<bool, RuntimeError> {
        let heads = &reads.snapshot.input_heads;
        while self.inputs.len() < heads.len() {
            let after = self.inputs.last_key_value().map(|(name, _)| name.as_str());
            let SchedulingRead::Ready(page) =
                reads
                    .store
                    .scheduling_inputs(reads.snapshot, after, reads.budget)?
            else {
                return Ok(false);
            };
            if page.is_empty()
                || page
                    .keys()
                    .ne(heads.keys().skip(self.inputs.len()).take(page.len()))
            {
                return Err(invalid_slice());
            }
            self.inputs.extend(page);
        }
        if self.inputs.keys().ne(heads.keys()) {
            return Err(invalid_slice());
        }
        Ok(true)
    }

    fn candidate(&mut self, reads: &mut Reads<'_>, id: &TaskId) -> Result<bool, RuntimeError> {
        if !reads.task(&mut self.rows, id)? {
            return Ok(false);
        }
        let task = self
            .rows
            .get(id)
            .filter(|row| row.state == TaskState::Queued)
            .ok_or_else(invalid_slice)?;
        if task.frozen.is_some() {
            return Ok(true);
        }
        task.definition
            .validate()
            .map_err(|error| RuntimeError::InvalidHistory(error.to_string()))?;
        let planner = task.definition.actions.is_some();
        let sources: Vec<_> = task
            .definition
            .dependencies
            .iter()
            .chain(&task.definition.corrective_of)
            .cloned()
            .collect();
        if planner && !self.authoring(reads)? {
            return Ok(false);
        }
        for source in sources {
            if !reads.task(&mut self.rows, &source)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn select(
        &mut self,
        store: &dyn WorkflowStore,
        maximum: usize,
        slots: usize,
        budget: &mut SchedulingBudget,
    ) -> Result<SchedulingRead<Option<Selected>>, RuntimeError> {
        let SchedulingRead::Ready(snapshot) =
            store.scheduling_snapshot(&self.wake.workflow, budget)?
        else {
            return Ok(SchedulingRead::Exhausted);
        };
        let mut snapshot = snapshot.ok_or_else(invalid_slice)?;
        if snapshot.workflow != self.wake.workflow {
            return Err(invalid_slice());
        }
        if snapshot.generation != self.wake.generation {
            return Ok(SchedulingRead::Ready(None));
        }
        let index = WorkIndex::read(&snapshot)?;
        let mut record = WorkflowRecord::read_document(
            snapshot.document.take(),
            WorkflowLayout::Current(WorkflowTasks::default()),
        )?;
        record.check_envelope(&snapshot)?;
        let mut reads = Reads {
            store,
            snapshot: &snapshot,
            budget,
        };
        // An unentered start may have returned to the queue. Open rows
        // therefore do not fit a bound derived from execution slots.
        for id in index.open() {
            if !reads.task(&mut self.rows, id)? {
                return Ok(SchedulingRead::Exhausted);
            }
        }
        let mut candidates = Vec::new();
        if self.wake.reason == WorkflowWakeReason::Schedule
            && !record.held()
            && snapshot.activity.active_starts < record.concurrency()
        {
            if !self.advance_fanout(&mut reads, &index)? {
                return Ok(SchedulingRead::Exhausted);
            }
            let free = record
                .concurrency()
                .checked_sub(snapshot.activity.active_starts)
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(invalid_slice)?;
            let ordered = self.fanout.as_ref().unwrap_or(&index).candidates(
                &record,
                self.through,
                maximum,
                slots.min(free),
            );
            // Read the oldest candidate's entire closure before beginning
            // its neighbor. A complete prefix can make progress immediately.
            if ordered
                .iter()
                .any(|id| self.rows.get(id).is_none_or(|task| task.frozen.is_none()))
                && !self.read_inputs(&mut reads)?
            {
                return Ok(SchedulingRead::Exhausted);
            }
            for id in ordered {
                if !self.candidate(&mut reads, &id)? {
                    if candidates.is_empty() {
                        return Ok(SchedulingRead::Exhausted);
                    }
                    break;
                }
                candidates.push(id);
            }
        }
        self.rows.check_starts(record.updated_at, false)?;
        record.tasks = std::mem::take(&mut self.rows);
        record.inputs = std::mem::take(&mut self.inputs);
        for task in record.tasks.values() {
            record.check_worker(task)?;
        }
        // Validate the generation that supplied the rows before installing
        // a proposed page. The next guarded save commits its cursor.
        index.attach(&mut record, &snapshot)?;
        let advanced_fanout = self.fanout.is_some();
        if let Some(proposed) = self.fanout.take() {
            record.accept_fanout(proposed)?;
        }
        Ok(SchedulingRead::Ready(Some(Selected {
            record,
            candidates,
            advanced_fanout,
        })))
    }
}

impl TaskRuntime {
    pub(in crate::tasks) fn scheduling_selection(
        &self,
        wake: &WorkflowWake,
        through: TimestampMillis,
        maximum: usize,
        slots: usize,
        budget: &mut SchedulingBudget,
        partial: &mut Option<PartialSelection>,
    ) -> Result<SchedulingRead<Option<Selected>>, RuntimeError> {
        let mut progress = partial
            .take()
            .filter(|saved| saved.wake == *wake)
            .unwrap_or_else(|| PartialSelection::new(wake, through));
        match progress.select(self.store.as_ref(), maximum, slots, budget) {
            Ok(SchedulingRead::Exhausted) => {
                *partial = Some(progress);
                Ok(SchedulingRead::Exhausted)
            }
            // A writer won. The durable index owns the next choice and
            // none of these old rows may contribute to it.
            Err(RuntimeError::Persistence(PersistenceError::WorkflowGenerationConflict {
                ..
            })) => Ok(SchedulingRead::Ready(None)),
            result => result,
        }
    }
}

fn invalid_slice() -> RuntimeError {
    RuntimeError::InvalidHistory("invalid dependency scheduling slice".into())
}
