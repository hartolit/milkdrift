//! A generation addresses the accepted period and its running receipt
//! charge. The linked index addresses that same decision by actor and key.
//! A negative lookup must prove the gap before accepting a new decision.
#![deny(clippy::arithmetic_side_effects)]

use super::{POLICY, policy, require_room};
use crate::{
    RedbStore, clock, daemon, error,
    fault::FaultPoint,
    json,
    schema::{DAEMON_METADATA, TASK_RETENTION},
    task::{ACTION_RECEIPT_BYTES, add, references::links},
};
use milkdrift_authority::ActorRef;
use milkdrift_capability::PeerId;
use milkdrift_persistence::{
    PersistenceError, WorkflowRetentionChange, WorkflowRetentionManagement,
    WorkflowRetentionReceipt, WorkflowStorageIncrease, WorkflowStorageLimits,
};
use redb::{ReadTransaction, ReadableTable};
use serde::{Deserialize, Serialize};

#[cfg(test)]
pub(in crate::task) mod tests;

const HEAD: &str = "r";
const FAMILY: &str = "workflow retention approval";
const VERSION: u8 = 1;

fn damaged() -> PersistenceError {
    error::corruption("retention policy, approvals and receipt charges disagree")
}

fn address(generation: u64) -> String {
    format!("g{generation:020}")
}

// Each ledger belongs to a single installation. Framing the actor makes
// the remainder an exact key even when either string contains a colon.
fn request_key(actor: &ActorRef, key: &str) -> String {
    format!("{HEAD}{}:{actor}{key}", actor.as_str().len())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::task) struct Ledger {
    version: u8,
    installation: Option<PeerId>,
    entries: u32,
    bytes: u64,
}

impl Default for Ledger {
    fn default() -> Self {
        Self {
            version: VERSION,
            installation: None,
            entries: 0,
            bytes: 0,
        }
    }
}

impl Ledger {
    pub(in crate::task) fn initial(&self) -> bool {
        self.version == VERSION
            && self.installation.is_none()
            && self.entries == 0
            && self.bytes == 0
    }

    pub(in crate::task) fn generation(&self) -> u64 {
        // A u32 receipt count always has a successor in u64.
        u64::from(self.entries).strict_add(1)
    }

    pub(in crate::task) fn charge(&self) -> (u64, u64) {
        (u64::from(self.entries), self.bytes)
    }

    pub(in crate::task) fn require_target(
        &self,
        installation: Option<&PeerId>,
    ) -> Result<(), PersistenceError> {
        if !self.initial() && self.installation.as_ref() != installation {
            return Err(damaged());
        }
        Ok(())
    }

    pub(in crate::task) fn check(
        &self,
        table: &impl ReadableTable<&'static str, &'static [u8]>,
        period: Option<u32>,
    ) -> Result<(), PersistenceError> {
        let rows = table.len().map_err(error::redb)?;
        if self.initial() {
            return if rows == 1 { Ok(()) } else { Err(damaged()) };
        }
        // The first approval adds the index head. Thereafter the table
        // contains the policy, head and two positions per decision.
        let generation = self.generation();
        let maximum = WorkflowStorageLimits::MAXIMUM;
        if self.version != VERSION
            || self.entries == 0
            || self.entries > maximum.receipt_entries
            || self.bytes > maximum.receipt_bytes
            || rows != add(generation, generation)?
        {
            return Err(damaged());
        }
        links::require(table, HEAD, HEAD, &format!("{generation:020}"))?;
        let (current, bytes) = self.load(table, generation)?;
        if current.receipt.period_seconds != period || bytes != self.bytes {
            return Err(damaged());
        }
        Ok(())
    }

    fn load(
        &self,
        table: &impl ReadableTable<&'static str, &'static [u8]>,
        generation: u64,
    ) -> Result<(Approval, u64), PersistenceError> {
        if !(2..=self.generation()).contains(&generation) {
            return Err(damaged());
        }
        let row = table
            .get(address(generation).as_str())
            .map_err(error::redb)?
            .ok_or_else(damaged)?;
        let bytes = row.value();
        if bytes.len() as u64 > ACTION_RECEIPT_BYTES {
            return Err(damaged());
        }
        let saved: Approval = json::decode(bytes, FAMILY)?;
        if saved.receipt.generation != generation
            || self.installation.as_ref() != Some(&saved.receipt.installation)
        {
            return Err(damaged());
        }
        saved.validate().map_err(|_| damaged())?;
        let identity = saved.identity(bytes);
        links::require(table, HEAD, &saved.key(), &identity)?;
        let total = saved.total(bytes.len(), &identity).map_err(|_| damaged())?;
        if total > self.bytes
            || (generation == 2
                && (saved.previous_bytes != 0
                    || !matches!(
                        saved.receipt.previous_seconds,
                        None | Some(super::INITIAL_SECONDS)
                    )))
        {
            return Err(damaged());
        }
        Ok((saved, total))
    }

    // Verify each transition independently during paged inspection or
    // recovery. Ordinary policy reads only need the latest decision.
    fn checked(
        &self,
        table: &impl ReadableTable<&'static str, &'static [u8]>,
        generation: u64,
    ) -> Result<WorkflowRetentionReceipt, PersistenceError> {
        let (saved, _) = self.load(table, generation)?;
        if generation > 2 {
            let previous = generation.checked_sub(1).ok_or_else(damaged)?;
            let (prior, bytes) = self.load(table, previous)?;
            if saved.previous_bytes != bytes
                || saved.receipt.previous_seconds != prior.receipt.period_seconds
            {
                return Err(damaged());
            }
        }
        Ok(saved.receipt)
    }

    fn lookup(
        &self,
        table: &impl ReadableTable<&'static str, &'static [u8]>,
        key: &str,
    ) -> Result<Option<WorkflowRetentionReceipt>, PersistenceError> {
        if self.initial() {
            return Ok(None);
        }
        let Some(identity) = links::lookup(table, HEAD, key)? else {
            return Ok(None);
        };
        let (position, _) = identity.split_once(':').ok_or_else(damaged)?;
        let generation = position.parse().map_err(|_| damaged())?;
        let receipt = self.checked(table, generation)?;
        if request_key(&receipt.actor, &receipt.key) != key {
            return Err(damaged());
        }
        Ok(Some(receipt))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    receipt: WorkflowRetentionReceipt,
    previous_bytes: u64,
}

impl Approval {
    fn key(&self) -> String {
        request_key(&self.receipt.actor, &self.receipt.key)
    }

    fn identity(&self, encoded: &[u8]) -> String {
        format!("{}:{}", self.receipt.generation, blake3::hash(encoded))
    }

    fn total(&self, len: usize, identity: &str) -> Result<u64, PersistenceError> {
        let generation = self.receipt.generation;
        let mut bytes = add(
            add(len as u64, address(generation).len() as u64)?,
            links::charge(&self.key(), identity)?,
        )?;
        if generation == 2 {
            bytes = add(bytes, links::charge(HEAD, &format!("{generation:020}"))?)?;
        }
        if bytes > ACTION_RECEIPT_BYTES {
            return Err(PersistenceError::InvalidDocument(
                "retention receipt and index exceed 8192 bytes".into(),
            ));
        }
        add(self.previous_bytes, bytes)
    }

    fn validate(&self) -> Result<(), PersistenceError> {
        let r = &self.receipt;
        WorkflowStorageIncrease::validate_key(&r.key)?;
        if r.period_seconds == r.previous_seconds
            || [r.period_seconds, r.previous_seconds]
                .into_iter()
                .flatten()
                .any(|seconds| {
                    !(1..=WorkflowRetentionChange::MAX_PERIOD_SECONDS).contains(&seconds)
                })
        {
            return Err(PersistenceError::InvalidDocument(format!(
                "choose a different period of 1 to {} seconds or disable collection",
                WorkflowRetentionChange::MAX_PERIOD_SECONDS,
            )));
        }
        if r.reason.trim().is_empty() || r.reason.len() > 512 {
            return Err(PersistenceError::InvalidDocument(
                "give a nonblank retention reason of up to 512 bytes".into(),
            ));
        }
        let invalid = || {
            PersistenceError::InvalidDocument(
                "use up to 2048 canonical bytes matching the previewed retention change".into(),
            )
        };
        if r.canonical_request.len() > 2048 {
            return Err(invalid());
        }
        let request: serde_json::Value =
            serde_json::from_slice(&r.canonical_request).map_err(|_| invalid())?;
        // Only the daemon can verify the signature. Preserve the exact
        // token so a different preview can never stand in for this one.
        let preview = request
            .get("preview")
            .and_then(serde_json::Value::as_str)
            .filter(|s| s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            .ok_or_else(invalid)?;
        let expected = serde_json::json!({
            "request_id": r.key,
            "daemon_id": r.installation.as_str(),
            "expected_generation": r.generation.checked_sub(1).ok_or_else(invalid)?,
            "period_seconds": r.period_seconds,
            "reason": r.reason,
            "preview": preview,
        });
        if serde_json::to_vec(&expected)? != r.canonical_request {
            return Err(invalid());
        }
        Ok(())
    }
}

pub(crate) fn check_position(read: &ReadTransaction, key: &str) -> Result<(), PersistenceError> {
    if key == POLICY {
        return super::validate(read);
    }
    let table = read.open_table(TASK_RETENTION).map_err(error::redb)?;
    let ledger = policy(&table)?.ledger;
    let metadata =
        daemon::current_metadata(&read.open_table(DAEMON_METADATA).map_err(error::redb)?)?;
    ledger.require_target(metadata.as_ref().map(|m| &m.installation))?;
    if key == HEAD && !ledger.initial() {
        return Ok(());
    }
    if let Some(position) = key.strip_prefix('g') {
        let generation = position.parse().map_err(|_| damaged())?;
        if address(generation) != key {
            return Err(damaged());
        }
        ledger.checked(&table, generation)?;
    } else if key.starts_with(HEAD) && key != HEAD {
        ledger.lookup(&table, key)?.ok_or_else(damaged)?;
    } else {
        return Err(damaged());
    }
    Ok(())
}

fn require_installation(
    metadata: &impl ReadableTable<&'static str, &'static [u8]>,
    installation: &PeerId,
) -> Result<(), PersistenceError> {
    let saved = daemon::current_metadata(metadata)?
        .ok_or_else(|| PersistenceError::InvalidDocument("daemon metadata is required".into()))?;
    daemon::require_installation(&saved.installation, installation)
}

impl WorkflowRetentionManagement for RedbStore {
    fn workflow_retention_receipt(
        &self,
        installation: &PeerId,
        actor: &ActorRef,
        key: &str,
    ) -> Result<Option<WorkflowRetentionReceipt>, PersistenceError> {
        WorkflowStorageIncrease::validate_key(key)?;
        let read = self.database().begin_read().map_err(error::redb)?;
        require_installation(
            &read.open_table(DAEMON_METADATA).map_err(error::redb)?,
            installation,
        )?;
        let table = read.open_table(TASK_RETENTION).map_err(error::redb)?;
        let ledger = policy(&table)?.ledger;
        ledger.require_target(Some(installation))?;
        ledger.lookup(&table, &request_key(actor, key))
    }

    fn set_workflow_retention(
        &self,
        change: WorkflowRetentionChange,
    ) -> Result<WorkflowRetentionReceipt, PersistenceError> {
        WorkflowStorageIncrease::validate_key(&change.key)?;
        let write = self.database().begin_write().map_err(error::redb)?;
        require_installation(
            &write.open_table(DAEMON_METADATA).map_err(error::redb)?,
            &change.installation,
        )?;
        // Check the pin counts under the writer before changing which
        // records may become eligible. Nothing has been staged yet.
        let mut saved = super::checked_policy(&self.database().begin_read().map_err(error::redb)?)?;
        let mut table = write.open_table(TASK_RETENTION).map_err(error::redb)?;
        saved.ledger.require_target(Some(&change.installation))?;
        let key = request_key(&change.actor, &change.key);
        if let Some(receipt) = saved.ledger.lookup(&table, &key)? {
            if receipt.canonical_request != change.canonical_request
                || receipt.period_seconds != change.period_seconds
                || receipt.reason != change.reason
                || change.expected_generation.checked_add(1) != Some(receipt.generation)
            {
                return Err(PersistenceError::StorageIdempotencyConflict {
                    actor: change.actor,
                    key: change.key,
                });
            }
            return Ok(receipt);
        }
        let current = saved.ledger.generation();
        if change.expected_generation == 0 {
            return Err(PersistenceError::InvalidDocument(
                "retention generations start at one".into(),
            ));
        }
        if current != change.expected_generation {
            return Err(PersistenceError::StorageGenerationConflict {
                expected: change.expected_generation,
                actual: current,
            });
        }
        let generation = add(current, 1)?;
        let approval = Approval {
            previous_bytes: saved.ledger.bytes,
            receipt: WorkflowRetentionReceipt {
                installation: change.installation,
                actor: change.actor,
                key: change.key,
                generation,
                previous_seconds: saved.seconds(),
                period_seconds: change.period_seconds,
                reason: change.reason,
                canonical_request: change.canonical_request,
            },
        };
        approval.validate()?;
        clock::require_clock_in_transaction(&write, self.clock.now()?)?;
        let encoded = json::encode(&approval, FAMILY)?;
        let identity = approval.identity(&encoded);
        let prior = (!saved.ledger.initial()).then_some(current);
        saved.ledger.bytes = approval.total(encoded.len(), &identity)?;
        saved.ledger.entries = u32::try_from(current).map_err(|_| damaged())?;
        saved.ledger.installation = Some(approval.receipt.installation.clone());
        saved.set_seconds(approval.receipt.period_seconds);
        let mut delta = links::begin(&mut table, HEAD, prior, generation)?;
        links::insert(&mut table, HEAD, &key, &identity, &mut delta)?;
        if table
            .insert(address(generation).as_str(), encoded.as_slice())
            .map_err(error::redb)?
            .is_some()
        {
            return Err(damaged());
        }
        table
            .insert(POLICY, json::encode(&saved, super::FAMILY)?.as_slice())
            .map_err(error::redb)?;
        drop(table);
        require_room(&write, self.workflow_limits)?;
        self.faults.check(FaultPoint::BeforeCommandCommit)?;
        write.commit().map_err(error::redb)?;
        self.faults.check(FaultPoint::AfterCommandCommit)?;
        Ok(approval.receipt)
    }
}
