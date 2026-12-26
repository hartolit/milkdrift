//! A private copy can contain a prefix of converted workflows after a crash.
//! Keep the proof and running account in the same commit as each workflow.
//! Recheck that prefix in source order before using any of its totals.
#![deny(clippy::arithmetic_side_effects)]

use super::{check_initial_account, stored_task_digest};
use crate::{
    error, json,
    schema::{
        TASK_CLOSED_LINEAGES, TASK_EXPIRED, TASK_EXPIRY_QUEUE, TASK_FACTS, TASK_HEADERS,
        TASK_INPUTS, TASK_ROWS, TASK_WORKFLOWS,
    },
    task::{Accounting, headers, read_inputs, rows::prefix, validate_snapshot},
};
use milkdrift_blueprint::{TaskInputValue, WorkflowId};
use milkdrift_persistence::{PersistenceError, WorkflowSnapshot};
use redb::{
    Database, ReadTransaction, ReadableTable, ReadableTableMetadata, TableDefinition,
    WriteTransaction,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[cfg(test)]
mod tests;

type Table = TableDefinition<'static, &'static str, &'static [u8]>;
type Rows<'a> = (blake3::Hash, &'a BTreeMap<String, TaskInputValue>);

pub(in crate::task) enum Source<'a> {
    Projection(Rows<'a>),
    Index(&'a [u8]),
}

const FAMILY: &str = "offline task checkpoint";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::task) enum Phase {
    Projection,
    Index,
}

impl Phase {
    fn table(self) -> Table {
        match self {
            Self::Projection => TableDefinition::new("milkdrift.offline.projection.v1"),
            Self::Index => TableDefinition::new("milkdrift.offline.index.v1"),
        }
    }

    fn count(self, read: &ReadTransaction) -> Result<Option<u64>, PersistenceError> {
        match read.open_table(self.table()) {
            Ok(table) => table.len().map(Some).map_err(error::redb),
            Err(redb::TableError::TableDoesNotExist(_)) => Ok(None),
            Err(cause) => Err(error::redb(cause)),
        }
    }
}

pub(in crate::task) fn has_progress(read: &ReadTransaction) -> Result<bool, PersistenceError> {
    Ok(Phase::Projection.count(read)?.is_some() || Phase::Index.count(read)?.is_some())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint<A> {
    workflow: WorkflowId,
    previous: Option<String>,
    snapshot: String,
    before_index: Option<String>,
    proofs: String,
    indexes: Option<[String; 6]>,
    rows: Option<String>,
    totals: A,
    original_output: u64,
}

pub(in crate::task) struct Progress {
    phase: Phase,
    remaining: u64,
    indexing_started: bool,
    key: String,
    previous: Option<String>,
    pending: bool,
}

impl Progress {
    pub(in crate::task) fn load(db: &Database, phase: Phase) -> Result<Self, PersistenceError> {
        let read = db.begin_read().map_err(error::redb)?;
        let remaining = match phase.count(&read)? {
            None => 0,
            Some(0) => return Err(invalid()),
            Some(count) => count,
        };
        Ok(Self {
            phase,
            remaining,
            indexing_started: phase == Phase::Projection && Phase::Index.count(&read)?.is_some(),
            key: String::new(),
            previous: None,
            pending: false,
        })
    }

    pub(in crate::task) fn restore(
        &mut self,
        db: &Database,
        key: &str,
        totals: &mut Accounting,
        original_output: &mut u64,
    ) -> Result<bool, PersistenceError> {
        if self.pending || self.key.as_str() >= key {
            return Err(invalid());
        }
        key.clone_into(&mut self.key);
        if self.remaining == 0 {
            // Indexing only starts once all required projections have committed.
            if self.indexing_started {
                return Err(invalid());
            }
            self.pending = true;
            return Ok(false);
        }
        let read = db.begin_read().map_err(error::redb)?;
        let pages = read.open_table(self.phase.table()).map_err(error::redb)?;
        let page = pages.get(key).map_err(error::redb)?.ok_or_else(invalid)?;
        let saved: Checkpoint<Accounting> = json::decode(page.value(), FAMILY)?;
        if saved.workflow.as_str() != key || saved.previous != self.previous {
            return Err(invalid());
        }
        saved.verify(&read, self.phase, totals)?;
        self.previous = Some(digest(page.value()));
        self.remaining = self.remaining.checked_sub(1).ok_or_else(invalid)?;
        *totals = saved.totals;
        *original_output = saved.original_output;
        Ok(true)
    }

    pub(in crate::task) fn record(
        &mut self,
        write: &WriteTransaction,
        key: &str,
        bytes: &[u8],
        totals: &Accounting,
        original_output: u64,
        source: Source<'_>,
    ) -> Result<(), PersistenceError> {
        if !self.pending || key != self.key {
            return Err(invalid());
        }
        let workflow = WorkflowId::new(key).map_err(|_| invalid())?;
        let (rows, before_index) = match (self.phase, source) {
            (Phase::Projection, Source::Projection(approved)) => {
                let table = write.open_table(TASK_ROWS).map_err(error::redb)?;
                (Some(row_digest(&table, &workflow, approved)?), None)
            }
            (Phase::Index, Source::Index(bytes)) => (None, Some(digest(bytes))),
            _ => return Err(invalid()),
        };
        let checkpoint = Checkpoint {
            workflow,
            previous: self.previous.take(),
            snapshot: digest(bytes),
            before_index,
            proofs: range_digest(
                &write
                    .open_table(crate::schema::TASK_PROOFS)
                    .map_err(error::redb)?,
                key,
            )?,
            indexes: if self.phase == Phase::Index {
                Some(index_digests(|table| {
                    range_digest(&write.open_table(table).map_err(error::redb)?, key)
                })?)
            } else {
                None
            },
            rows,
            totals,
            original_output,
        };
        let page = json::encode(&checkpoint, FAMILY)?;
        let mut table = write.open_table(self.phase.table()).map_err(error::redb)?;
        if table
            .insert(key, page.as_slice())
            .map_err(error::redb)?
            .is_some()
        {
            return Err(invalid());
        }
        self.previous = Some(digest(&page));
        self.pending = false;
        Ok(())
    }

    pub(in crate::task) fn finish(self) -> Result<(), PersistenceError> {
        if self.remaining != 0 || self.pending {
            return Err(invalid());
        }
        Ok(())
    }

    pub(in crate::task) fn clear(write: &WriteTransaction) -> Result<(), PersistenceError> {
        for phase in [Phase::Projection, Phase::Index] {
            write.delete_table(phase.table()).map_err(error::redb)?;
        }
        Ok(())
    }
}

impl Checkpoint<Accounting> {
    fn verify(
        &self,
        read: &ReadTransaction,
        phase: Phase,
        previous: &Accounting,
    ) -> Result<(), PersistenceError> {
        let key = self.workflow.as_str();
        if self.proofs
            != range_digest(
                &read
                    .open_table(crate::schema::TASK_PROOFS)
                    .map_err(error::redb)?,
                key,
            )?
        {
            return Err(invalid());
        }
        let workflows = read.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
        let row = workflows
            .get(key)
            .map_err(error::redb)?
            .ok_or_else(invalid)?;
        let mut snapshot: WorkflowSnapshot = json::decode(row.value(), "task workflow")?;
        if snapshot.workflow.as_str() != key
            || (phase == Phase::Projection) != self.rows.is_some()
            || (phase == Phase::Index) != self.before_index.is_some()
            || (phase == Phase::Index) != self.indexes.is_some()
        {
            return Err(invalid());
        }
        let source_version = if phase == Phase::Index {
            Some(
                read.open_table(crate::schema::METADATA)
                    .map_err(error::redb)?
                    .get(crate::schema::SCHEMA_VERSION_KEY)
                    .map_err(error::redb)?
                    .ok_or_else(invalid)?
                    .value(),
            )
        } else {
            // Inline and addressed projections always predate account adoption.
            None
        };
        if source_version.is_some_and(|version| version >= 34) {
            super::check_account(&snapshot.document)?;
        } else {
            check_initial_account(&snapshot.document)?;
        }
        // Indexing can replace the index and its reserves and move closed
        // decisions out of metadata. Bind both exact byte strings in that
        // same commit. A retry must match each end of the transformation.
        let current = digest(row.value());
        let mut rows_rechecked = false;
        if self.snapshot != current {
            if phase != Phase::Projection {
                return Err(invalid());
            }
            let indexes = read.open_table(Phase::Index.table()).map_err(error::redb)?;
            let index = indexes.get(key).map_err(error::redb)?.ok_or_else(invalid)?;
            let indexed: Self = json::decode(index.value(), FAMILY)?;
            if indexed.workflow != self.workflow
                || indexed.before_index.as_ref() != Some(&self.snapshot)
                || indexed.snapshot != current
            {
                return Err(invalid());
            }
            // Physical 26 can gain a planner hold only after the split
            // checkpoint. The index commit binds the resulting rows and
            // the immutable records the split already verified.
            if read
                .open_table(crate::schema::METADATA)
                .map_err(error::redb)?
                .get(crate::schema::SCHEMA_VERSION_KEY)
                .map_err(error::redb)?
                .ok_or_else(invalid)?
                .value()
                == 26
            {
                indexed.check_indexes(read)?;
                rows_rechecked = true;
            }
            snapshot = crate::task::decisions::check_backfill(read, &snapshot)?;
            snapshot = crate::task::proofs::expand(read, &snapshot)?;
        }
        if let Some(version) = source_version {
            headers::check(
                &read.open_table(TASK_HEADERS).map_err(error::redb)?,
                key,
                Some(&snapshot),
            )?;

            crate::task::proofs::expand(read, &snapshot)?;

            crate::task::references::check(read, &snapshot)?;
            crate::task::retention::check(read, &snapshot)?;
            crate::task::expiry_queue::check(read, &snapshot)?;
            crate::task::references::lineages::check(read, &snapshot)?;
            self.check_indexes(read)?;
            crate::task::inputs::pins::check(read, &snapshot.workflow)?;
            if version < 30 {
                crate::task::decisions::check_backfill(read, &snapshot)?;
            } else {
                crate::task::decisions::check(read, &snapshot)?;
            }
            if version < 29 {
                crate::task::settlements::check_backfill(read, &snapshot)?;
            } else {
                crate::task::settlements::check(read, &snapshot)?;
            }
            if version < 35 {
                crate::task::wakes::check_backfill(read, &snapshot)?;
            } else {
                crate::task::wakes::check(read, &snapshot)?;
            }
            // The aggregate is only published when the last checkpoint has
            // committed. Rebuild its prefix in order before trusting it here.
            let charge = crate::task::active::stored(read, &snapshot)?;
            let prior = if self.previous.is_none() {
                Default::default()
            } else {
                previous.active_load()?
            };
            if prior.checked_add(charge).ok_or_else(invalid)? != self.totals.active_load()? {
                return Err(invalid());
            }
        }
        if let Some(expected) = &self.rows {
            if !rows_rechecked {
                let tasks = stored_task_digest(read, &snapshot)?;
                let inputs = read_inputs(read, &snapshot)?;
                let table = read.open_table(TASK_ROWS).map_err(error::redb)?;
                if row_digest(&table, &snapshot.workflow, (tasks, &inputs))? != *expected {
                    return Err(invalid());
                }
            }
            validate_snapshot(read, key, snapshot)?;
        }
        Ok(())
    }

    fn check_indexes(&self, read: &ReadTransaction) -> Result<(), PersistenceError> {
        let indexes = index_digests(|table| {
            range_digest(
                &read.open_table(table).map_err(error::redb)?,
                self.workflow.as_str(),
            )
        })?;
        if self.indexes.as_ref() != Some(&indexes) {
            return Err(invalid());
        }
        Ok(())
    }
}

// A later workflow can change neighboring global links. The individual
// workflow's counts, compact evidence and queue must stay byte-for-byte
// identical, even if a different row set has the same total charge.
fn index_digests(
    mut digest: impl FnMut(Table) -> Result<String, PersistenceError>,
) -> Result<[String; 6], PersistenceError> {
    Ok([
        digest(TASK_CLOSED_LINEAGES)?,
        digest(TASK_EXPIRED)?,
        digest(TASK_EXPIRY_QUEUE)?,
        digest(TASK_ROWS)?,
        digest(TASK_FACTS)?,
        digest(TASK_INPUTS)?,
    ])
}

pub(super) fn require_untouched_rows(
    source: &ReadTransaction,
    staged: &ReadTransaction,
    workflow: &str,
) -> Result<(), PersistenceError> {
    let before = source.open_table(TASK_ROWS).map_err(error::redb)?;
    let after = staged.open_table(TASK_ROWS).map_err(error::redb)?;
    if range_digest(&before, workflow)? != range_digest(&after, workflow)? {
        return Err(error::corruption(
            "untouched task evidence differs from the original generation",
        ));
    }
    Ok(())
}

fn range_digest(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    workflow: &str,
) -> Result<String, PersistenceError> {
    let prefix = format!("{}:{workflow}", workflow.len());
    let mut hash = blake3::Hasher::new();
    for row in table.range(prefix.as_str()..).map_err(error::redb)? {
        let (key, value) = row.map_err(error::redb)?;
        if !key.value().starts_with(&prefix) {
            break;
        }
        crate::schema::frame(&mut hash, key.value().as_bytes());
        crate::schema::frame(&mut hash, value.value());
    }
    Ok(hash.finalize().to_string())
}

fn digest(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

// The approved documents omit each task row's generation. Bind the exact
// stored bytes too, so another valid generation cannot pass on retry.
fn row_digest(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    workflow: &WorkflowId,
    (tasks, inputs): Rows<'_>,
) -> Result<String, PersistenceError> {
    let mut hash = blake3::Hasher::new();
    hash.update(tasks.as_bytes());
    let prefix = prefix(workflow);
    for row in table.range(prefix.as_str()..).map_err(error::redb)? {
        let (key, bytes) = row.map_err(error::redb)?;
        if !key.value().starts_with(&prefix) {
            break;
        }
        hash.update(b"row");
        for field in [key.value().as_bytes(), bytes.value()] {
            hash.update(&(field.len() as u64).to_be_bytes());
            hash.update(field);
        }
    }
    hash.update(b"inputs");
    serde_json::to_writer(&mut hash, inputs)?;
    Ok(hash.finalize().to_hex().to_string())
}

fn invalid() -> PersistenceError {
    error::corruption("conversion checkpoint differs from the ordered workflow prefix")
}
