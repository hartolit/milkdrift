//! Runtime charges a task until settlement. Storage then holds a smaller
//! reservation for the executor release until the matching acknowledgment.
//! Both changes take the same writer as the task or the acknowledgment.
#![deny(clippy::arithmetic_side_effects)]

use super::{Accounting, WorkflowSnapshot, add, bounds, workspace};
use crate::{
    error,
    schema::{ACTIVE_WORKFLOW_CHECK_KEY, METADATA, TASK_SETTLEMENTS},
};
use milkdrift_persistence::{PersistenceError, WorkflowLoad};
use redb::{ReadTransaction, ReadableTable, WriteTransaction};

#[cfg(test)]
mod tests;

fn overflow() -> PersistenceError {
    bounds("active workflow accounting overflow")
}

fn underflow() -> PersistenceError {
    error::corruption("active workflow accounting underflow")
}

fn releases(count: u64) -> Result<WorkflowLoad, PersistenceError> {
    Ok(WorkflowLoad {
        reservations: count,
        bytes: WorkflowLoad::RELEASE_BYTES
            .checked_mul(count)
            .ok_or_else(overflow)?,
        ..WorkflowLoad::default()
    })
}

// Output commitments include every waiting task, even before a start
// exists. A producer stays in this inventory after publishing its last
// byte and only leaves it on settlement.
pub(super) fn projection(snapshot: &WorkflowSnapshot) -> Result<WorkflowLoad, PersistenceError> {
    let Some(load) = snapshot.load else {
        if snapshot.document.get("schema_version").is_some() {
            return Err(PersistenceError::InvalidDocument(
                "missing active workflow load".into(),
            ));
        }
        return Ok(WorkflowLoad::default());
    };
    let live = add(
        workspace::checked_unentered_count(snapshot)?,
        snapshot.open_outputs.len() as u64,
    )?;
    let indexed = snapshot
        .work_index
        .as_ref()
        .and_then(|index| index.pointer("/0/live"));
    if load.reservations != live
        || indexed.is_some_and(|field| {
            field
                .as_object()
                .is_none_or(|tasks| tasks.len() as u64 != live)
        })
        || u64::from(snapshot.activity.active_starts) > live
        || load.rows < live
        || load.bytes < releases(live)?.bytes
    {
        return Err(PersistenceError::InvalidDocument(
            "active workflow load disagrees with live task reservations".into(),
        ));
    }
    Ok(load)
}

pub(super) fn contribution(
    snapshot: &WorkflowSnapshot,
    pending: u64,
) -> Result<WorkflowLoad, PersistenceError> {
    projection(snapshot)?
        .checked_add(releases(pending)?)
        .ok_or_else(overflow)
}

pub(super) fn stored(
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<WorkflowLoad, PersistenceError> {
    let pending = super::wakes::pending(
        &read.open_table(TASK_SETTLEMENTS).map_err(error::redb)?,
        snapshot,
    )?;
    contribution(snapshot, u64::from(pending))
}

// An older accounting row still has a valid envelope checksum. A separate
// metadata word catches such a substitution without scanning all workflows.
// Only an offline inventory can check the sum against every contribution.
fn fingerprint(load: WorkflowLoad) -> Result<u64, PersistenceError> {
    let mut hash = blake3::Hasher::new_derive_key("milkdrift.redb.active-workflow-load.v1");
    for value in [
        load.rows,
        load.edges,
        load.checks,
        load.reservations,
        load.bytes,
    ] {
        hash.update(&value.to_be_bytes());
    }
    let digest = hash.finalize();
    let word = digest.as_bytes().first_chunk().ok_or_else(underflow)?;
    Ok(u64::from_be_bytes(*word))
}

impl Accounting {
    pub(super) fn active_load(&self) -> Result<WorkflowLoad, PersistenceError> {
        self.active
            .ok_or_else(|| error::corruption("missing active workflow accounting"))
    }

    pub(super) fn verified_load(
        &self,
        metadata: &impl ReadableTable<&'static str, u64>,
    ) -> Result<WorkflowLoad, PersistenceError> {
        let load = self.active_load()?;
        let expected = fingerprint(load)?;
        if metadata
            .get(ACTIVE_WORKFLOW_CHECK_KEY)
            .map_err(error::redb)?
            .is_none_or(|word| word.value() != expected)
        {
            return Err(error::corruption(
                "active workflow accounting differs from metadata",
            ));
        }
        Ok(load)
    }

    pub(super) fn write_load_check(
        &self,
        write: &WriteTransaction,
    ) -> Result<(), PersistenceError> {
        write
            .open_table(METADATA)
            .map_err(error::redb)?
            .insert(ACTIVE_WORKFLOW_CHECK_KEY, fingerprint(self.active_load()?)?)
            .map_err(error::redb)?;
        Ok(())
    }

    pub(super) fn replace_load(
        &mut self,
        remove: WorkflowLoad,
        insert: WorkflowLoad,
        limits: WorkflowLoad,
    ) -> Result<(), PersistenceError> {
        let prior = self.active_load()?;
        let other = prior.checked_sub(remove).ok_or_else(underflow)?;
        let current = other.checked_add(insert).ok_or_else(overflow)?;
        current.require_room(prior, limits)?;
        self.active = Some(current);
        Ok(())
    }

    pub(super) fn acknowledge_release(&mut self) -> Result<(), PersistenceError> {
        self.active = Some(
            self.active_load()?
                .checked_sub(releases(1)?)
                .ok_or_else(underflow)?,
        );
        Ok(())
    }
}
