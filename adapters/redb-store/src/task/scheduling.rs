//! A turn pays for each selected row and for all the metadata needed to
//! trust it. Keep charges made before a later step in that read ran out
//! of space. The caller resumes from the last fully restored row.

use super::{current_snapshot, headers};
use crate::{
    error,
    schema::{TASK_HEADERS, TASK_WORKFLOWS},
};
use milkdrift_blueprint::WorkflowId;
use milkdrift_persistence::{
    PersistenceError, SchedulingBudget,
    SchedulingRead::{self, Exhausted, Ready},
    WorkflowSnapshot,
};
use redb::{ReadTransaction, ReadableTable};

pub(super) enum Read<'a> {
    Ordinary,
    Legacy,
    Scheduling(&'a mut SchedulingBudget),
}

impl Read<'_> {
    pub(super) fn charge(&mut self, rows: usize, bytes: u64) -> bool {
        match self {
            Self::Ordinary | Self::Legacy => true,
            Self::Scheduling(budget) => budget.charge(rows, bytes),
        }
    }

    // Missing point lookups still consume a selection. The header, proof
    // and path claim used to verify a selection consume only bytes.
    pub(super) fn get<T>(
        &mut self,
        table: &impl ReadableTable<&'static str, &'static [u8]>,
        key: &str,
        rows: usize,
        decode: impl FnOnce(&[u8]) -> Result<T, PersistenceError>,
    ) -> Result<SchedulingRead<Option<T>>, PersistenceError> {
        let value = table.get(key).map_err(error::redb)?;
        let bytes = value.as_ref().map(redb::AccessGuard::value);
        if !self.charge(rows, bytes.map_or(0, |v| v.len() as u64)) {
            return Ok(Exhausted);
        }
        bytes.map(decode).transpose().map(Ready)
    }

    pub(super) fn guard(
        &mut self,
        read: &ReadTransaction,
        workflow: &WorkflowId,
        generation: u64,
    ) -> Result<SchedulingRead<()>, PersistenceError> {
        let heads = read.open_table(TASK_HEADERS).map_err(error::redb)?;
        let key = workflow.as_str();
        let Ready(actual) = self.get(&heads, key, 0, |bytes| {
            headers::decode(key, bytes).map(|header| header.generation)
        })?
        else {
            return Ok(Exhausted);
        };
        if actual != Some(generation) {
            return Err(PersistenceError::WorkflowGenerationConflict {
                workflow: workflow.clone(),
                expected: Some(generation),
                actual,
            });
        }
        Ok(Ready(()))
    }
}

pub(super) fn snapshot(
    read: &ReadTransaction,
    workflow: &WorkflowId,
    budget: &mut SchedulingBudget,
) -> Result<SchedulingRead<Option<WorkflowSnapshot>>, PersistenceError> {
    let table = read.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
    Read::Scheduling(budget).get(&table, workflow.as_str(), 1, |bytes| {
        let snapshot = current_snapshot(bytes)?;
        if snapshot.workflow != *workflow || snapshot.generation == 0 {
            return Err(error::corruption(
                "task snapshot identity/generation mismatch",
            ));
        }
        Ok(snapshot)
    })
}

// Ordinary reads have no turn budget. Keep their original return types
// and never translate an interrupted read into absence.
pub(super) fn complete<T>(result: SchedulingRead<T>) -> Result<T, PersistenceError> {
    match result {
        Ready(value) => Ok(value),
        Exhausted => Err(super::bounds(
            "unexpected scheduling limit on an ordinary read",
        )),
    }
}
