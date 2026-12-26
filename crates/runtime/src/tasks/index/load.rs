//! A live task owns enough room for every stage up to settlement. Keep the
//! charge with its work item so a partial transition can carry forward the
//! exact cost of queued definitions it never reads. Progress, delay, input
//! replacement and uncertainty cannot require a new allocation from this pool.

use super::{
    RuntimeError, Stage, TASK_OUTPUT_BYTES, TaskRecord, WorkIndex, WorkflowRecord, capacity,
    inconsistent,
};
use milkdrift_persistence::WorkflowLoad;
use serde::{Deserialize, Serialize};

// A producer's cursor holds three 128-byte identities and a turn. An input
// predicate can hold two such names and a terminal state. Pay for both until
// the consumer leaves the live set, even when its source has already settled.
const EDGE: u64 = 512;
const CHECK: u64 = 512;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TaskCharge {
    edges: u64,
    checks: u64,
    bytes: u64,
}

fn count(value: usize) -> Result<u64, RuntimeError> {
    u64::try_from(value).map_err(|_| inconsistent())
}

fn sum(values: impl IntoIterator<Item = u64>) -> Result<u64, RuntimeError> {
    values.into_iter().try_fold(0_u64, |total, n| {
        total.checked_add(n).ok_or_else(inconsistent)
    })
}

fn encoded(value: &impl Serialize) -> Result<u64, RuntimeError> {
    count(serde_json::to_vec(value)?.len())
}

impl TaskCharge {
    pub(super) fn for_task(task: &TaskRecord, stage: &Stage) -> Result<Self, RuntimeError> {
        let definition = &task.definition;
        let edges = sum([
            count(definition.dependencies.len())?,
            u64::from(definition.corrective_of.is_some()),
        ])?;
        // A supplied value can change and a satisfied dependency can still
        // supply a named input. Each declared slot has its own check.
        let checks = sum([
            edges,
            count(definition.inputs.len())?,
            count(definition.outputs.len())?,
            u64::from(definition.required),
            u64::from(definition.actions.is_some()),
        ])?;
        let future = match stage {
            Stage::Queued { reserved, .. } => *reserved,
            Stage::Frozen { .. } => capacity::queued_reservation(task, true)?,
        };
        // A point read still restores prior versions. Count their encoded
        // lengths separately to avoid allocating the whole history again.
        let definitions = task
            .previous_definitions
            .iter()
            .try_fold(encoded(definition)?, |bytes, previous| {
                sum([bytes, encoded(previous)?, 1])
            })?;
        let bytes = sum([
            definitions,
            if task.directions.is_empty() {
                0
            } else {
                encoded(&task.directions)?
            },
            future,
            if task.frozen.as_ref().is_some_and(|s| s.peer.is_some()) {
                crate::tasks::peer::RESERVE
            } else {
                0
            },
            TASK_OUTPUT_BYTES,
            WorkflowLoad::RELEASE_BYTES,
            capacity::scheduling::REASON,
            capacity::scheduling::ENTRY,
            capacity::scheduling::POSITION,
            edges.checked_mul(EDGE).ok_or_else(inconsistent)?,
            checks.checked_mul(CHECK).ok_or_else(inconsistent)?,
            if definition.actions.is_some() {
                capacity::PLANNER
            } else {
                0
            },
        ])?;
        Ok(Self {
            edges,
            checks,
            bytes,
        })
    }

    fn load(self) -> WorkflowLoad {
        WorkflowLoad {
            rows: 1,
            edges: self.edges,
            checks: self.checks,
            reservations: 1,
            bytes: self.bytes,
        }
    }
}

impl WorkIndex {
    pub(super) fn load(&self, record: &WorkflowRecord) -> Result<WorkflowLoad, RuntimeError> {
        let mut load = WorkflowLoad::default();
        for work in self.live.values() {
            let charge = work.charge.ok_or_else(inconsistent)?;
            load = load.checked_add(charge.load()).ok_or_else(inconsistent)?;
        }
        // A planner's row and check transfer to its proposal on settlement.
        // Likewise, an unmet requirement takes over its live task's check.
        let reviews = count(self.settled_sources(&record.admissions))?;
        let unmet = u64::from(self.settled.unmet_count()?);
        let assessments = count(
            record
                .assessment
                .values()
                .filter(|p| p.source.is_some() || p.status() != "disabled")
                .count(),
        )?;
        if load.rows == 0 && reviews == 0 && unmet == 0 && assessments == 0 && !record.held() {
            return Ok(load);
        }
        // One workflow slot can park a later policy hold even after the last
        // task settles. Both activity copies, the wait and a simultaneous
        // pause can contain escaped diagnostics. The remaining fixed space
        // covers counters, queue positions and account metadata.
        let header = encoded(&(
            &record.id,
            &record.title,
            &record.description,
            &record.owner_actor,
        ))?;
        let checks = sum([reviews, unmet, assessments])?;
        let bytes = sum([
            header,
            header,
            encoded(&record.execution_authority)?,
            assessments
                .checked_mul(192 * 1024)
                .ok_or_else(inconsistent)?,
            4 * capacity::scheduling::REASON + 16 * 1024,
            checks.checked_mul(CHECK).ok_or_else(inconsistent)?,
            reviews
                .checked_mul(capacity::PLANNER)
                .ok_or_else(inconsistent)?,
        ])?;
        load.checked_add(WorkflowLoad {
            rows: sum([1, reviews])?,
            checks,
            bytes,
            ..WorkflowLoad::default()
        })
        .ok_or_else(inconsistent)
    }
}
