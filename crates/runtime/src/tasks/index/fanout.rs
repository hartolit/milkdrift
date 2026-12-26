//! A producer leaves the live map at settlement. Keep its unresolved
//! consumers blocked until the scheduler reaches them in identity order.
//! Only the live index contains these predicates. The storage reference
//! index also includes historical consumers and completed corrections.
use super::{
    Readiness, RuntimeError, Stage, TaskId, TaskRecord, WorkIndex, WorkflowRecord,
    WorkflowSnapshot, inconsistent,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Fanout {
    generation: u64,
    pages: BTreeMap<TaskId, Page>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    // Both endpoints are inclusive. An intervening removal can leave
    // either endpoint outside the live map without changing the range.
    next: TaskId,
    through: TaskId,
    // Oldest unserved producer first, then stable source identity.
    turn: u64,
}

impl Page {
    fn covers(&self, consumer: &TaskId) -> bool {
        &self.next <= consumer && consumer <= &self.through
    }
}

// Cursor updates and unrelated edits can cross a decimal boundary even
// when no task row grows. A generation and a turn are both positive.
fn counter_credit(value: u64) -> Result<u64, RuntimeError> {
    let digits = value.checked_ilog10().ok_or_else(inconsistent)?;
    u64::MAX
        .ilog10()
        .checked_sub(digits)
        .map(u64::from)
        .ok_or_else(inconsistent)
}

impl WorkIndex {
    // After an intervening stop even a terminal consumer can be the
    // inclusive endpoint needed to resume a pending page.
    pub(super) fn fanout_references(&self, task: &TaskId) -> bool {
        self.fanout.as_ref().is_some_and(|fanout| {
            fanout.pages.contains_key(task)
                || fanout
                    .pages
                    .values()
                    .any(|page| &page.next == task || &page.through == task)
        })
    }

    // A changed definition always sees current evidence, even if it
    // reattaches to the same producer within an older page's range.
    pub(super) fn deferred(&self, task: &TaskRecord, source: &TaskId) -> bool {
        let Some(Stage::Queued {
            version, readiness, ..
        }) = self.live.get(&task.id).map(|work| &work.stage)
        else {
            return false;
        };
        *version == task.version
            && (self.live.contains_key(source) || self.covers(source, &task.id))
            && readiness.waiting_on().any(|id| id == source)
    }

    fn covers(&self, source: &TaskId, consumer: &TaskId) -> bool {
        self.fanout
            .as_ref()
            .and_then(|fanout| fanout.pages.get(source))
            .is_some_and(|page| page.covers(consumer))
    }

    pub(super) fn check_fanout(&self, snapshot: &WorkflowSnapshot) -> Result<(), RuntimeError> {
        if let Some(fanout) = &self.fanout
            && (snapshot.activity.wakes.is_none()
                || fanout.generation != snapshot.generation
                || fanout.pages.is_empty()
                || u32::try_from(fanout.pages.len()).map_or(true, |n| n > self.settled.count)
                || fanout.pages.iter().any(|(source, page)| {
                    self.live.contains_key(source)
                        || page.next > page.through
                        || !(1..=fanout.generation).contains(&page.turn)
                }))
        {
            return Err(inconsistent());
        }
        for (id, work) in &self.live {
            if let Stage::Queued { readiness, .. } = &work.stage
                && readiness
                    .waiting_on()
                    .any(|source| !self.live.contains_key(source) && !self.covers(source, id))
            {
                return Err(inconsistent());
            }
        }
        Ok(())
    }

    pub(super) fn restore_fanout(
        &mut self,
        record: &WorkflowRecord,
        prior: &Self,
    ) -> Result<(), RuntimeError> {
        let Some(fanout) = &prior.fanout else {
            return Ok(());
        };
        for (id, page) in &fanout.pages {
            if record
                .tasks
                .get(id)
                .is_none_or(|task| !task.state.is_settled())
                || !record.tasks.contains_key(&page.next)
                || !record.tasks.contains_key(&page.through)
            {
                return Err(inconsistent());
            }
        }
        for (id, work) in &mut self.live {
            if let Stage::Queued { readiness, .. } = &mut work.stage {
                let task = record.tasks.get(id).ok_or_else(inconsistent)?;
                *readiness = Readiness::indexed(&record.tasks, &record.inputs, task, |source| {
                    prior.deferred(task, source)
                })
                .map_err(RuntimeError::InvalidHistory)?;
            }
        }
        self.fanout = Some(fanout.clone());
        Ok(())
    }

    // Only a live-to-terminal transition can create a page. An adopted
    // correction changes named definitions, never the source's outcome.
    pub(super) fn queue_settlements(&mut self, record: &WorkflowRecord) {
        let Some(prior) = record.tasks.baseline.as_deref() else {
            return;
        };
        self.fanout.clone_from(&prior.index.fanout);
        self.guard_pages(record.generation);
        let settled: BTreeSet<_> = record
            .tasks
            .values()
            .filter(|task| task.state.is_settled() && prior.index.live.contains_key(&task.id))
            .map(|task| &task.id)
            .collect();
        let revised = self.fanout.is_some()
            && record.tasks.values().any(|task| {
                matches!(prior.index.live.get(&task.id).map(|work| &work.stage),
                Some(Stage::Queued { version, .. }) if *version != task.version)
            });
        if settled.is_empty() && !revised {
            return;
        }
        // Find endpoints as part of the active projection. No consumer
        // history or reverse pages are read on the terminal/stop path.
        // A stop or revision can also retire the last unread edge while
        // the workflow is held, before the next page has a chance to run.
        let mut retired: BTreeSet<_> = prior
            .index
            .fanout
            .iter()
            .flat_map(|fanout| fanout.pages.keys())
            .collect();
        for (consumer, work) in &self.live {
            let Stage::Queued { readiness, .. } = &work.stage else {
                continue;
            };
            for source in readiness.waiting_on() {
                retired.remove(source);
                if !settled.contains(source) {
                    continue;
                }
                let fanout = self.fanout.get_or_insert_with(|| Fanout {
                    generation: record.generation,
                    pages: BTreeMap::new(),
                });
                fanout
                    .pages
                    .entry(source.clone())
                    .and_modify(|page| page.through.clone_from(consumer))
                    .or_insert_with(|| Page {
                        next: consumer.clone(),
                        through: consumer.clone(),
                        turn: record.generation,
                    });
            }
        }
        if let Some(fanout) = &mut self.fanout {
            for source in retired {
                fanout.pages.remove(source);
            }
            if fanout.pages.is_empty() {
                self.fanout = None;
            }
        }
    }

    pub(super) fn guard_pages(&mut self, generation: u64) {
        if let Some(fanout) = &mut self.fanout {
            fanout.generation = generation;
        }
    }

    pub(super) fn cursor_credit(&self) -> Result<u64, RuntimeError> {
        let Some(fanout) = &self.fanout else {
            return Ok(0);
        };
        // The next identity can grow to the full 128 ASCII bytes of a
        // TaskId. The producer and upper endpoint are already charged.
        let initial = counter_credit(fanout.generation)?;
        fanout.pages.values().try_fold(initial, |sum, page| {
            let turn = counter_credit(page.turn)?;
            128_usize
                .checked_sub(page.next.as_str().len())
                .and_then(|n| u64::try_from(n).ok())
                .and_then(|bytes| sum.checked_add(bytes))
                .and_then(|bytes| bytes.checked_add(turn))
                .ok_or_else(inconsistent)
        })
    }

    pub(in crate::tasks) fn fanout_source(&self) -> Option<&TaskId> {
        self.fanout
            .as_ref()?
            .pages
            .iter()
            .min_by_key(|(_, page)| page.turn)
            .map(|(id, _)| id)
    }

    pub(in crate::tasks) fn resume_fanout(
        &mut self,
        source: &TaskRecord,
        maximum: usize,
    ) -> Result<usize, RuntimeError> {
        if !source.state.is_settled() || maximum == 0 {
            return Err(inconsistent());
        }
        let fanout = self.fanout.as_mut().ok_or_else(inconsistent)?;
        let generation = fanout.generation.checked_add(1).ok_or_else(inconsistent)?;
        let page = fanout.pages.get_mut(&source.id).ok_or_else(inconsistent)?;
        let mut range = self
            .live
            .range_mut(page.next.clone()..=page.through.clone());
        let mut inspected = 0_usize;
        for (_, work) in range.by_ref().take(maximum) {
            inspected = inspected.checked_add(1).ok_or_else(inconsistent)?;
            if let Stage::Queued { readiness, .. } = &mut work.stage
                && readiness.waiting_on().any(|id| id == &source.id)
            {
                readiness.settle(source);
                work.inherit_position(None, generation);
            }
        }
        if let Some((next, _)) = range.next() {
            page.next.clone_from(next);
            page.turn = generation;
        } else {
            fanout.pages.remove(&source.id);
            if fanout.pages.is_empty() {
                self.fanout = None;
            }
        }
        Ok(inspected)
    }
}
