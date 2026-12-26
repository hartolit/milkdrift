//! Verify each compact row once and retain only the totals needed to
//! reconstruct the work index and check spending. A collected root cannot
//! acquire a new descendant, so it always has its own closed count.
use super::{
    CompactTask, MAX_EXPIRED_TASK_BYTES, RuntimeError, Start, TaskState, TerminalStatus,
    WorkflowRecord, admission, invalid,
};
use milkdrift_persistence::{MAX_WORKFLOW_DOCUMENT_BYTES, WorkflowReader};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::tasks) struct Expired {
    pub(in crate::tasks) count: u64,
    pub(in crate::tasks) failures: u64,
    pub(in crate::tasks) non_stopped: bool,
    pub(in crate::tasks) elapsed_ms: u64,
    pub(in crate::tasks) charged_ms: u64,
    pub(in crate::tasks) entered: u64,
}

impl WorkflowRecord {
    pub(in crate::tasks) fn read_expired(
        &mut self,
        store: &dyn WorkflowReader,
        expected: u64,
    ) -> Result<(), RuntimeError> {
        if expected == 0 {
            return Ok(());
        }
        let mut invocations = BTreeSet::new();
        let mut starts = BTreeSet::new();
        for start in self.tasks.values().filter_map(|task| task.frozen.as_ref()) {
            invocations.insert(start.dispatch.request().invocation().clone());
            starts.insert(start.accepted_generation);
        }
        let mut bytes = MAX_WORKFLOW_DOCUMENT_BYTES;
        let mut totals = Expired::default();
        let mut after = None;
        loop {
            let page =
                store.workflow_expired_tasks(&self.id, self.generation, after.as_ref(), 200)?;
            if !(1..=200).contains(&page.items.len()) {
                return Err(invalid());
            }
            for (id, value) in page.items {
                let size = serde_json::to_vec(&value)?.len();
                if size > MAX_EXPIRED_TASK_BYTES
                    || totals.count >= expected
                    || after.as_ref().is_some_and(|last| last >= &id)
                    || self.tasks.contains_key(&id)
                    || self.admissions.contains_key(&id)
                {
                    return Err(invalid());
                }
                bytes = bytes.checked_sub(size).ok_or_else(invalid)?;
                let compact: CompactTask = serde_json::from_value(value)?;
                let failures = u32::from(compact.state == TaskState::Failed);
                if compact.id != id
                    || store.workflow_closed_lineage(&self.id, self.generation, &id)? != failures
                {
                    return Err(invalid());
                }
                compact.check(self)?;
                totals.include(&compact)?;
                if let Some(start) = compact.start
                    && (!invocations.insert(start.invocation)
                        || !starts.insert(start.accepted_generation))
                {
                    return Err(invalid());
                }
                after = Some(id);
            }
            if page.next.is_none() {
                break;
            }
            if page.next != after || totals.count >= expected {
                return Err(invalid());
            }
        }
        if totals.count != expected {
            return Err(invalid());
        }
        self.tasks.expired = totals;
        Ok(())
    }
}

impl Expired {
    fn include(&mut self, task: &CompactTask) -> Result<(), RuntimeError> {
        self.count = self.count.checked_add(1).ok_or_else(invalid)?;
        self.non_stopped |= task.state != TaskState::Stopped;
        self.failures = self
            .failures
            .checked_add(u64::from(task.state == TaskState::Failed))
            .ok_or_else(invalid)?;
        if let Some(start) = &task.start
            && let Some(clock) = &start.clock
        {
            let elapsed = clock
                .accounted_at
                .get()
                .checked_sub(clock.started_at.get())
                .ok_or_else(invalid)?;
            self.elapsed_ms = self.elapsed_ms.checked_add(elapsed).ok_or_else(invalid)?;
            self.charged_ms = self
                .charged_ms
                .checked_add(start.charged_ms)
                .ok_or_else(invalid)?;
            self.entered = self.entered.checked_add(1).ok_or_else(invalid)?;
        }
        Ok(())
    }
}

impl CompactTask {
    pub(super) fn check(&self, record: &WorkflowRecord) -> Result<(), RuntimeError> {
        if !(2..=record.generation).contains(&self.generation)
            || self.created_at < record.created_at
            || self.created_at > self.ended_at
            || self.ended_at > record.updated_at
            || self.ended_at > self.cutoff
            || self.cutoff > self.expired_at
            || self.version == 0
            || usize::try_from(self.version)
                .map_or(true, |v| v > admission::MAX_PREVIOUS_DEFINITIONS + 1)
            || self.digest.len() != 64
            || !self
                .digest
                .bytes()
                .all(|n| matches!(n, b'0'..=b'9' | b'a'..=b'f'))
            || !self.state.is_settled()
            || self.removed && (self.start.is_some() || self.state != TaskState::Stopped)
            || self.required && !self.removed && self.state != TaskState::Completed
        {
            return Err(invalid());
        }
        match &self.start {
            Some(start) => start.check(self, record),
            None if self.state == TaskState::Completed => Err(invalid()),
            None => Ok(()),
        }
    }
}

impl Start {
    fn check(&self, task: &CompactTask, record: &WorkflowRecord) -> Result<(), RuntimeError> {
        if !(2..=record.decision_generation).contains(&self.accepted_generation)
            || self.accepted_generation >= task.generation
            || !(task.created_at..=task.ended_at).contains(&self.started_at)
            || self.entered != self.clock.is_some()
            || self.entered != self.terminal.is_some()
        {
            return Err(invalid());
        }
        let Some(clock) = &self.clock else {
            return if self.charged_ms == 0 && task.state != TaskState::Completed {
                Ok(())
            } else {
                Err(invalid())
            };
        };
        // A successful invocation can still fail its required output contract.
        let matches = match self.terminal.ok_or_else(invalid)? {
            TerminalStatus::Success => {
                matches!(task.state, TaskState::Completed | TaskState::Failed)
            }
            TerminalStatus::Failure | TerminalStatus::Rejected => task.state == TaskState::Failed,
            TerminalStatus::Cancelled => task.state == TaskState::Stopped,
            TerminalStatus::Uncertain => false,
        };
        if !matches
            || !(self.started_at..=task.ended_at).contains(&clock.started_at)
            || clock.accounted_at != task.ended_at
            || self.charged_ms < clock.maximum_ms
        {
            return Err(invalid());
        }
        Ok(())
    }
}
