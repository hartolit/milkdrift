//! A manager changes the retained storage allowance for the installation.
//! Each generation stores its own approval and the charge up to its predecessor.
//! The second address recovers the generation by installation, actor and key.
//! Ordinary writes check the head and its predecessor without walking old requests.
#![deny(clippy::arithmetic_side_effects)]

use super::{ACTION_RECEIPT_BYTES, Accounting, add, references::links};
use crate::{
    RedbStore, daemon, error,
    fault::FaultPoint,
    json,
    schema::{DAEMON_METADATA, METADATA, TASK_ACCOUNTING, TASK_RECEIPTS, TASK_STORAGE_APPROVALS},
};
use milkdrift_authority::ActorRef;
use milkdrift_capability::PeerId;
use milkdrift_persistence::{
    PersistenceError, WorkflowStorageIncrease, WorkflowStorageLimits, WorkflowStorageManagement,
    WorkflowStorageReceipt,
};
use redb::{ReadTransaction, ReadableTable, ReadableTableMetadata, WriteTransaction};
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

const HEAD: &str = "r";
const FAMILY: &str = "workflow storage approval";

#[derive(Clone, Copy)]
pub(super) struct Account {
    pub(super) generation: u64,
    pub(super) limits: WorkflowStorageLimits,
    pub(super) receipt_bytes: u64,
    retention_entries: u64,
}

impl Account {
    pub(super) fn initial(limits: WorkflowStorageLimits) -> Self {
        Self {
            generation: 1,
            limits,
            receipt_bytes: 0,
            retention_entries: 0,
        }
    }

    pub(super) fn entries(self) -> Result<u64, PersistenceError> {
        add(
            self.generation.checked_sub(1).ok_or_else(damaged)?,
            self.retention_entries,
        )
    }

    // Include the other approval ledger only at capacity checks. Each
    // storage increase still chains to the previous storage decision alone.
    pub(super) fn with_retention(
        mut self,
        table: &impl ReadableTable<&'static str, &'static [u8]>,
    ) -> Result<Self, PersistenceError> {
        let (entries, bytes) = super::collection::charge(table)?;
        self.receipt_bytes = add(self.receipt_bytes, bytes)?;
        self.retention_entries = entries;
        Ok(self)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    receipt: WorkflowStorageReceipt,
    // The port accepts only exact canonical JSON. Embedding it as JSON
    // retains those bytes without encoding every byte as a decimal number.
    request: serde_json::Value,
    previous_bytes: u64,
}

fn damaged() -> PersistenceError {
    error::corruption("storage approvals disagree with the installation, index or running balance")
}

fn valid_limits(limits: WorkflowStorageLimits) -> bool {
    let max = WorkflowStorageLimits::MAXIMUM;
    (1..=max.history_bytes).contains(&limits.history_bytes)
        && (ACTION_RECEIPT_BYTES..=max.receipt_bytes).contains(&limits.receipt_bytes)
        && (1..=max.receipt_entries).contains(&limits.receipt_entries)
}

pub(crate) fn validate_limits(limits: WorkflowStorageLimits) -> Result<(), PersistenceError> {
    if !valid_limits(limits) {
        return Err(PersistenceError::Bounds {
            location: "workflow_storage_limits",
            reason: "use positive limits within the installation maximums and reserve at least 8192 receipt bytes".into(),
        });
    }
    Ok(())
}

fn increased(
    previous: WorkflowStorageLimits,
    delta: WorkflowStorageLimits,
) -> Option<WorkflowStorageLimits> {
    let next = WorkflowStorageLimits {
        history_bytes: previous.history_bytes.checked_add(delta.history_bytes)?,
        receipt_bytes: previous.receipt_bytes.checked_add(delta.receipt_bytes)?,
        receipt_entries: previous
            .receipt_entries
            .checked_add(delta.receipt_entries)?,
    };
    (next != previous && valid_limits(previous) && valid_limits(next)).then_some(next)
}

fn request_key(installation: &PeerId, actor: &ActorRef, key: &str) -> String {
    format!(
        "{HEAD}{}:{installation}{}:{actor}{}:{key}:",
        installation.as_str().len(),
        actor.as_str().len(),
        key.len()
    )
}

fn address(generation: u64) -> String {
    format!("g{generation:020}")
}

fn current_generation(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
) -> Result<u64, PersistenceError> {
    // Each acceptance adds exactly two positions. A fixed-size marker
    // binds this count to the first scoped lookup key, even at generation 1.
    let rows = table.len().map_err(error::redb)?;
    if rows.is_multiple_of(2) {
        return Err(damaged());
    }
    let generation = add(rows / 2, 1)?;
    links::require(table, HEAD, HEAD, &format!("{generation:020}"))?;
    Ok(generation)
}

pub(super) fn initialize(write: &WriteTransaction) -> Result<(), PersistenceError> {
    let mut table = write
        .open_table(TASK_STORAGE_APPROVALS)
        .map_err(error::redb)?;
    if !table.is_empty().map_err(error::redb)? {
        return Err(damaged());
    }
    links::begin(&mut table, HEAD, None, 1)?;
    Ok(())
}

impl Approval {
    fn key(&self) -> String {
        let r = &self.receipt;
        format!(
            "{}{:020}",
            request_key(&r.installation, &r.actor, &r.key),
            r.generation
        )
    }

    fn account(&self, encoded_len: usize, digest: &str) -> Result<Account, PersistenceError> {
        let generation = self.receipt.generation;
        let bytes = add(
            add(encoded_len as u64, address(generation).len() as u64)?,
            links::charge(&self.key(), digest)?,
        )?;
        if bytes > ACTION_RECEIPT_BYTES {
            return Err(PersistenceError::InvalidDocument(
                "storage approval and lookup exceed the reserved receipt size".into(),
            ));
        }
        Ok(Account {
            generation,
            limits: self.receipt.limits,
            receipt_bytes: add(self.previous_bytes, bytes)?,
            retention_entries: 0,
        })
    }

    fn load(
        table: &impl ReadableTable<&'static str, &'static [u8]>,
        installation: &PeerId,
        generation: u64,
    ) -> Result<(Self, Account), PersistenceError> {
        let row = table
            .get(address(generation).as_str())
            .map_err(error::redb)?
            .ok_or_else(damaged)?;
        let bytes = row.value();
        if generation < 2 || bytes.len() as u64 > ACTION_RECEIPT_BYTES {
            return Err(damaged());
        }
        let saved: Self = json::decode(bytes, FAMILY)?;
        let r = &saved.receipt;
        if &r.installation != installation
            || r.generation != generation
            || increased(r.previous, r.delta) != Some(r.limits)
        {
            return Err(damaged());
        }
        let digest = blake3::hash(bytes).to_string();
        links::require(table, HEAD, &saved.key(), &digest)?;
        WorkflowStorageIncrease {
            installation: r.installation.clone(),
            actor: r.actor.clone(),
            key: r.key.clone(),
            expected_generation: generation.checked_sub(1).ok_or_else(damaged)?,
            delta: r.delta,
            reason: r.reason.clone(),
            canonical_request: serde_json::to_vec(&saved.request)?,
        }
        .validate()
        .map_err(|_| damaged())?;
        let account = saved.account(bytes.len(), &digest).map_err(|_| damaged())?;
        if add(account.receipt_bytes, ACTION_RECEIPT_BYTES)? > account.limits.receipt_bytes
            || account.generation > u64::from(account.limits.receipt_entries)
        {
            return Err(damaged());
        }
        Ok((saved, account))
    }

    fn checked(
        table: &impl ReadableTable<&'static str, &'static [u8]>,
        installation: &PeerId,
        generation: u64,
    ) -> Result<(Self, Account), PersistenceError> {
        let (saved, account) = Self::load(table, installation, generation)?;
        if generation == 2 {
            if saved.previous_bytes != 0 {
                return Err(damaged());
            }
        } else {
            let previous = generation.checked_sub(1).ok_or_else(damaged)?;
            let (_, prior) = Self::load(table, installation, previous)?;
            if prior.receipt_bytes != saved.previous_bytes || prior.limits != saved.receipt.previous
            {
                return Err(damaged());
            }
        }
        Ok((saved, account))
    }
}

fn account(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    installation: Option<&PeerId>,
    configured: WorkflowStorageLimits,
) -> Result<Account, PersistenceError> {
    match current_generation(table)? {
        1 => Ok(Account::initial(configured)),
        generation => Approval::checked(table, installation.ok_or_else(damaged)?, generation)
            .map(|(_, account)| account),
    }
}

pub(super) fn read(
    read: &ReadTransaction,
    configured: WorkflowStorageLimits,
) -> Result<Account, PersistenceError> {
    let metadata =
        daemon::current_metadata(&read.open_table(DAEMON_METADATA).map_err(error::redb)?)?;
    account(
        &read
            .open_table(TASK_STORAGE_APPROVALS)
            .map_err(error::redb)?,
        metadata.as_ref().map(|m| &m.installation),
        configured,
    )
}

pub(super) fn for_write(
    write: &WriteTransaction,
    configured: WorkflowStorageLimits,
) -> Result<Account, PersistenceError> {
    let metadata =
        daemon::current_metadata(&write.open_table(DAEMON_METADATA).map_err(error::redb)?)?;
    account(
        &write
            .open_table(TASK_STORAGE_APPROVALS)
            .map_err(error::redb)?,
        metadata.as_ref().map(|m| &m.installation),
        configured,
    )?
    .with_retention(
        &write
            .open_table(crate::schema::TASK_RETENTION)
            .map_err(error::redb)?,
    )
}

// Each scan position checks both addresses. A malformed position cannot
// stand in for an older receipt just because the row count still matches.
pub(crate) fn check_position(read: &ReadTransaction, key: &str) -> Result<(), PersistenceError> {
    let table = read
        .open_table(TASK_STORAGE_APPROVALS)
        .map_err(error::redb)?;
    let current = current_generation(&table)?;
    if key == HEAD {
        return Ok(());
    }
    let generation = key
        .strip_prefix('g')
        .or_else(|| key.rsplit_once(':').map(|(_, suffix)| suffix))
        .ok_or_else(damaged)?
        .parse::<u64>()
        .map_err(|_| damaged())?;
    if generation > current {
        return Err(damaged());
    }
    let metadata =
        daemon::current_metadata(&read.open_table(DAEMON_METADATA).map_err(error::redb)?)?
            .ok_or_else(damaged)?;
    let (saved, _) = Approval::checked(&table, &metadata.installation, generation)?;
    if key != address(generation) && key != saved.key() {
        return Err(damaged());
    }
    Ok(())
}

fn lookup(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    installation: &PeerId,
    key: &str,
) -> Result<Option<Approval>, PersistenceError> {
    let current = current_generation(table)?;
    // A missing address permits a new command. Verify the preceding link
    // even on a miss, so moving one old key cannot make it available again.
    let rows = links::page(table, HEAD, key, None, 2)?;
    let position = match rows.as_slice() {
        [] => return Ok(None),
        [(suffix, _)] => suffix,
        _ => return Err(damaged()),
    };
    let generation = position.parse::<u64>().map_err(|_| damaged())?;
    if generation > current {
        return Err(damaged());
    }
    let (saved, _) = Approval::checked(table, installation, generation)?;
    if saved.key() != format!("{key}{position}") {
        return Err(damaged());
    }
    Ok(Some(saved))
}

fn require_target(
    metadata: &impl ReadableTable<&'static str, &'static [u8]>,
    expected: &PeerId,
) -> Result<(), PersistenceError> {
    let saved = daemon::current_metadata(metadata)?
        .ok_or_else(|| PersistenceError::InvalidDocument("daemon metadata is required".into()))?;
    daemon::require_installation(&saved.installation, expected)
}

impl WorkflowStorageManagement for RedbStore {
    fn workflow_storage_receipt(
        &self,
        installation: &PeerId,
        actor: &ActorRef,
        key: &str,
    ) -> Result<Option<WorkflowStorageReceipt>, PersistenceError> {
        WorkflowStorageIncrease::validate_key(key)?;
        let read = self.database().begin_read().map_err(error::redb)?;
        require_target(
            &read.open_table(DAEMON_METADATA).map_err(error::redb)?,
            installation,
        )?;
        let table = read
            .open_table(TASK_STORAGE_APPROVALS)
            .map_err(error::redb)?;
        Ok(
            lookup(&table, installation, &request_key(installation, actor, key))?
                .map(|saved| saved.receipt),
        )
    }

    fn increase_workflow_storage(
        &self,
        increase: WorkflowStorageIncrease,
    ) -> Result<WorkflowStorageReceipt, PersistenceError> {
        WorkflowStorageIncrease::validate_key(&increase.key)?;
        let write = self.database().begin_write().map_err(error::redb)?;
        require_target(
            &write.open_table(DAEMON_METADATA).map_err(error::redb)?,
            &increase.installation,
        )?;
        let mut table = write
            .open_table(TASK_STORAGE_APPROVALS)
            .map_err(error::redb)?;
        let key = request_key(&increase.installation, &increase.actor, &increase.key);
        if let Some(saved) = lookup(&table, &increase.installation, &key)? {
            if serde_json::to_vec(&saved.request)? != increase.canonical_request {
                return Err(PersistenceError::StorageIdempotencyConflict {
                    actor: increase.actor,
                    key: increase.key,
                });
            }
            return Ok(saved.receipt);
        }
        increase.validate()?;
        let previous = account(&table, Some(&increase.installation), self.workflow_limits)?;
        if previous.generation != increase.expected_generation {
            return Err(PersistenceError::StorageGenerationConflict {
                expected: increase.expected_generation,
                actual: previous.generation,
            });
        }
        let limits = increased(previous.limits, increase.delta).ok_or_else(|| {
            PersistenceError::InvalidDocument(
                "increase one or more limits within the installation maximums".into(),
            )
        })?;
        let generation = add(previous.generation, 1)?;
        let approval = Approval {
            previous_bytes: previous.receipt_bytes,
            request: serde_json::from_slice(&increase.canonical_request)?,
            receipt: WorkflowStorageReceipt {
                installation: increase.installation,
                actor: increase.actor,
                key: increase.key,
                previous: previous.limits,
                delta: increase.delta,
                reason: increase.reason,
                limits,
                generation,
            },
        };
        let bytes = json::encode(&approval, FAMILY)?;
        let digest = blake3::hash(&bytes).to_string();
        let next = approval.account(bytes.len(), &digest)?.with_retention(
            &write
                .open_table(crate::schema::TASK_RETENTION)
                .map_err(error::redb)?,
        )?;
        match require_successor(&write, next) {
            Err(PersistenceError::Bounds {
                location: "workflow.storage.receipt_entries" | "workflow.storage.receipt_bytes" | "workflow.storage.history_bytes",
                ..
            }) => return Err(PersistenceError::Bounds {
                location: "workflow.storage.successor",
                reason: "cover retained work and this receipt, then leave one slot and 8192 bytes for the next increase".into(),
            }),
            result => result?,
        }
        let mut delta = links::begin(&mut table, HEAD, Some(previous.generation), generation)?;
        links::insert(&mut table, HEAD, &approval.key(), &digest, &mut delta)?;
        if table
            .insert(address(generation).as_str(), bytes.as_slice())
            .map_err(error::redb)?
            .is_some()
        {
            return Err(damaged());
        }
        drop(table);
        self.faults.check(FaultPoint::BeforeCommandCommit)?;
        write.commit().map_err(error::redb)?;
        self.faults.check(FaultPoint::AfterCommandCommit)?;
        Ok(approval.receipt)
    }
}

pub(super) fn require_successor(
    write: &WriteTransaction,
    next: Account,
) -> Result<(), PersistenceError> {
    let table = write.open_table(TASK_ACCOUNTING).map_err(error::redb)?;
    let bytes = table
        .get("global")
        .map_err(error::redb)?
        .ok_or_else(damaged)?;
    let totals: Accounting = json::decode(bytes.value(), "task accounting")?;
    totals.verified_load(&write.open_table(METADATA).map_err(error::redb)?)?;
    if totals.receipt_entries
        != write
            .open_table(TASK_RECEIPTS)
            .map_err(error::redb)?
            .len()
            .map_err(error::redb)?
    {
        return Err(damaged());
    }
    super::require_capacity(write, &totals, next)
}
