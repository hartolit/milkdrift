//! One retained-history allowance covers task facts, pending writes and artifact content.

use super::{Accounting, WorkflowSnapshot, add, bounds, replace};
use super::{management, proofs};
use crate::{error, json, schema::TASK_ACCOUNTING};
use milkdrift_persistence::PersistenceError;
use milkdrift_workspace::{ArtifactMetadata, ArtifactOwner, CausalReference};
use redb::{ReadableTable, ReadableTableMetadata};

pub(super) fn require_capacity(
    write: &redb::WriteTransaction,
    accounting: &Accounting,
    account: management::Account,
) -> Result<(), PersistenceError> {
    require_history_capacity(write, accounting, account.limits.history_bytes)?;
    require_receipts(accounting, accounting.reserved_receipts, account)
}

pub(super) fn require_receipts(
    accounting: &Accounting,
    reserved: u64,
    account: management::Account,
) -> Result<(), PersistenceError> {
    let charges = accounting.receipt_charges(reserved, account)?;
    if charges.charged_bytes > account.limits.receipt_bytes {
        return Err(PersistenceError::Bounds {
            location: "workflow.storage.receipt_bytes",
            reason: "retained requests and protected control receipts fill the byte allowance"
                .into(),
        });
    }
    if charges.charged_entries > u64::from(account.limits.receipt_entries) {
        return Err(PersistenceError::Bounds {
            location: "workflow.storage.receipt_entries",
            reason: "retained requests and protected controls fill the receipt slots".into(),
        });
    }
    Ok(())
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskOutputUsage {
    limit: u64,
    bytes: u64,
    count: u64,
}

// A late publication still counts against its invocation ceiling, but cannot draw
// on output promised to another task. An abort must check this again at release.
fn output_owner(
    write: &redb::WriteTransaction,
    owner: &ArtifactOwner,
    metadata: &ArtifactMetadata,
    limit: u64,
) -> Result<(String, u64), PersistenceError> {
    let Some(run) = owner.run() else {
        return Err(bounds("task output has no workflow owner"));
    };
    let CausalReference::Invocation { invocation } = metadata.provenance().producer() else {
        return Err(bounds("task output has no invocation producer"));
    };
    let producer = proofs::entry(write, run.as_str(), invocation)?
        .ok_or_else(|| bounds("task output workflow is absent"))?;
    let credit = match producer.output_limit {
        Some(ceiling) if ceiling != limit => {
            return Err(bounds("task output ceiling differs from its reservation"));
        }
        Some(_) => metadata.reference().size_bytes(),
        None => 0,
    };
    Ok((proofs::key(run.as_str(), invocation), credit))
}

fn reserve_task_output(
    write: &redb::WriteTransaction,
    owner: &ArtifactOwner,
    metadata: &ArtifactMetadata,
    limit: Option<u64>,
) -> Result<u64, PersistenceError> {
    // Only new publications reserve space here. A replay must keep the
    // original request, including an older writer's absent limit.
    let Some(limit) = limit else {
        if owner.run().is_some()
            && matches!(
                metadata.provenance().producer(),
                CausalReference::Invocation { .. }
            )
        {
            return Err(bounds("task output requires its invocation ceiling"));
        }
        return Ok(0);
    };
    // A settled invocation can publish its first output after its open
    // credit has gone away. The task-wide ceiling still applies.
    if limit > milkdrift_blueprint::MAX_TASK_OUTPUT_BYTES {
        return Err(bounds("task output ceiling exceeds the per-task maximum"));
    }
    let (key, credit) = output_owner(write, owner, metadata, limit)?;
    if let (Some(run), CausalReference::Invocation { invocation }) =
        (owner.run(), metadata.provenance().producer())
    {
        let workflow = milkdrift_blueprint::WorkflowId::new(run.as_str())
            .map_err(|_| bounds("task output workflow identity is invalid"))?;
        if super::retention::expired_invocation(write, &workflow, invocation)? {
            return Err(bounds(
                "the task detail needed for a new publication has expired",
            ));
        }
    }
    let mut table = write
        .open_table(crate::schema::TASK_OUTPUT_USAGE)
        .map_err(error::redb)?;
    let producers_before = table.len().map_err(error::redb)?;
    let mut usage: TaskOutputUsage = table
        .get(key.as_str())
        .map_err(error::redb)?
        .map(|value| json::decode(value.value(), "task output usage"))
        .transpose()?
        .unwrap_or(TaskOutputUsage {
            limit,
            bytes: 0,
            count: 0,
        });
    if usage.limit != limit {
        return Err(bounds(
            "task output ceiling changed after first publication",
        ));
    }
    usage.bytes = add(usage.bytes, metadata.reference().size_bytes())?;
    usage.count = add(usage.count, 1)?;
    if usage.bytes > limit || usage.count > 64 {
        return Err(bounds("task cumulative output allowance exhausted"));
    }
    let bytes = json::encode(&usage, "task output usage")?;
    table
        .insert(key.as_str(), bytes.as_slice())
        .map_err(error::redb)?;
    super::collection::record_growth(
        write,
        super::collection::Pins::Outputs,
        producers_before,
        table.len().map_err(error::redb)?,
    )?;
    Ok(credit)
}

fn release_task_output(
    write: &redb::WriteTransaction,
    owner: &ArtifactOwner,
    metadata: &ArtifactMetadata,
    limit: Option<u64>,
) -> Result<u64, PersistenceError> {
    let Some(limit) = limit else {
        return Ok(0);
    };
    let (key, credit) = output_owner(write, owner, metadata, limit)?;
    let mut table = write
        .open_table(crate::schema::TASK_OUTPUT_USAGE)
        .map_err(error::redb)?;
    let mut usage: TaskOutputUsage = table
        .get(key.as_str())
        .map_err(error::redb)?
        .map(|value| json::decode(value.value(), "task output usage"))
        .transpose()?
        .ok_or_else(|| error::corruption("task output reservation disappeared"))?;
    if usage.limit != limit {
        return Err(error::corruption("task output release ceiling mismatch"));
    }
    usage.bytes = replace(usage.bytes, metadata.reference().size_bytes(), 0)?;
    usage.count = replace(usage.count, 1, 0)?;
    let bytes = json::encode(&usage, "task output usage")?;
    table
        .insert(key.as_str(), bytes.as_slice())
        .map_err(error::redb)?;
    Ok(credit)
}

pub(super) fn remaining_output(
    write: &redb::WriteTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<u64, PersistenceError> {
    let usage = write
        .open_table(crate::schema::TASK_OUTPUT_USAGE)
        .map_err(error::redb)?;
    remaining_output_in(&usage, snapshot)
}

pub(super) fn remaining_output_in(
    usage: &impl ReadableTable<&'static str, &'static [u8]>,
    snapshot: &WorkflowSnapshot,
) -> Result<u64, PersistenceError> {
    Ok(remaining_in(usage, snapshot)?.0)
}

pub(super) fn remaining_in(
    usage: &impl ReadableTable<&'static str, &'static [u8]>,
    snapshot: &WorkflowSnapshot,
) -> Result<(u64, u64), PersistenceError> {
    let mut remaining = snapshot.unentered_output_bytes;
    let mut entered_slots = 0;
    for (invocation, limit) in &snapshot.open_outputs {
        if *limit == 0 || !snapshot.entered_invocations.contains(invocation) {
            return Err(bounds(
                "open task output requires a ceiling and entry evidence",
            ));
        }
        let key = proofs::key(snapshot.workflow.as_str(), invocation);
        let used = match usage.get(key.as_str()).map_err(error::redb)? {
            Some(row) => {
                let item: TaskOutputUsage = json::decode(row.value(), "task output usage")?;
                if item.limit != *limit || item.count > 64 {
                    return Err(error::corruption(
                        "task output contradicts its frozen allowance",
                    ));
                }
                entered_slots = add(entered_slots, replace(64, item.count, 0)?)?;
                item.bytes
            }
            None => {
                entered_slots = add(entered_slots, 64)?;
                0
            }
        };
        remaining = add(remaining, replace(*limit, used, 0)?)?;
    }
    Ok((remaining, entered_slots))
}

pub(super) struct ReceiptCharges {
    bytes: u64,
    entries: u64,
    reserved: u64,
    protected_bytes: u64,
    pub(super) charged_bytes: u64,
    pub(super) charged_entries: u64,
}

impl Accounting {
    // Use the writer's charge calculation for the inspector too. A pending
    // publication has already drawn down the remaining output reservation.
    fn history_charges(&self, committed: u64) -> Result<(u64, u64), PersistenceError> {
        let protected = add(
            add(self.reserved_bytes, self.artifact_reserved_bytes)?,
            self.pending_artifact_bytes,
        )?;
        Ok((
            add(add(self.history_bytes, committed)?, protected)?,
            protected,
        ))
    }

    pub(super) fn receipt_charges(
        &self,
        reserved: u64,
        account: management::Account,
    ) -> Result<ReceiptCharges, PersistenceError> {
        // Workflow actions release only their own reservations. Even an
        // empty store protects the next installation-wide increase.
        let reserved = add(reserved, 1)?;
        let bytes = add(self.receipt_bytes, account.receipt_bytes)?;
        let entries = add(self.receipt_entries, account.entries()?)?;
        let protected_bytes = reserved
            .checked_mul(super::ACTION_RECEIPT_BYTES)
            .ok_or_else(|| bounds("reserved action capacity overflow"))?;
        Ok(ReceiptCharges {
            bytes,
            entries,
            reserved,
            protected_bytes,
            charged_bytes: add(bytes, protected_bytes)?,
            charged_entries: add(entries, reserved)?,
        })
    }
}

impl crate::RedbStore {
    /// Observe the balances used for admission in a single read transaction.
    /// This does not reserve space. Require detailed daemon health authority
    /// before disclosing the observation to a client.
    ///
    /// # Errors
    /// Returns unavailable or corrupt accounting failures.
    pub fn workflow_capacity(
        &self,
    ) -> Result<milkdrift_persistence::WorkflowStorageCapacity, PersistenceError> {
        let read = self.database().begin_read().map_err(error::redb)?;
        let a = super::read_accounting(&read)?;
        let account = management::read(&read, self.workflow_limits)?.with_retention(
            &read
                .open_table(crate::schema::TASK_RETENTION)
                .map_err(error::redb)?,
        )?;
        let receipts = a.receipt_charges(a.reserved_receipts, account)?;
        let artifacts = read
            .open_table(crate::schema::ARTIFACT_ACCOUNTING)
            .map_err(error::redb)?;
        let a_bytes = artifacts
            .get(crate::artifact::GLOBAL_ARTIFACT_BYTES_KEY)
            .map_err(error::redb)?
            .ok_or_else(|| error::corruption("artifact accounting missing"))?;
        let artifact: crate::artifact::ArtifactAccountingRecord =
            json::decode(a_bytes.value(), "artifact accounting")?;
        let usage = milkdrift_persistence::WorkflowStorageUsage {
            active: a.active_load()?,
            history_bytes: a.history_bytes,
            receipt_bytes: receipts.bytes,
            receipt_entries: receipts.entries,
            reserved_bytes: a.reserved_bytes,
            reserved_receipts: receipts.reserved,
            artifact_reserved_bytes: a.artifact_reserved_bytes,
            pending_artifact_bytes: a.pending_artifact_bytes,
            artifact_content_bytes: artifact.committed_content_bytes,
        };
        let (charged_history_bytes, protected_history_bytes) =
            a.history_charges(usage.artifact_content_bytes)?;
        Ok(milkdrift_persistence::WorkflowStorageCapacity {
            usage,
            generation: account.generation,
            limits: account.limits,
            charged_history_bytes,
            protected_history_bytes,
            charged_receipt_bytes: receipts.charged_bytes,
            protected_receipt_bytes: receipts.protected_bytes,
            charged_receipt_entries: receipts.charged_entries,
        })
    }
}

pub(super) fn require_history_capacity(
    write: &redb::WriteTransaction,
    accounting: &Accounting,
    limit: u64,
) -> Result<(), PersistenceError> {
    let physical = crate::artifact::validate_artifact_state(write)?.committed_content_bytes;
    let (used, _) = accounting.history_charges(physical)?;
    if used > limit {
        return Err(PersistenceError::Bounds {
            location: "workflow.storage.history_bytes",
            reason: "retained history, artifacts and accepted work reservations fill the storage allowance".into(),
        });
    }
    Ok(())
}

fn update(
    write: &redb::WriteTransaction,
    change: impl FnOnce(&mut Accounting) -> Result<(), PersistenceError>,
    limit: Option<u64>,
) -> Result<(), PersistenceError> {
    let mut table = write.open_table(TASK_ACCOUNTING).map_err(error::redb)?;
    let mut accounting: Accounting = table
        .get("global")
        .map_err(error::redb)?
        .map(|value| json::decode(value.value(), "task accounting"))
        .transpose()?
        .ok_or_else(|| error::corruption("task accounting is missing"))?;
    accounting.verified_load(
        &write
            .open_table(crate::schema::METADATA)
            .map_err(error::redb)?,
    )?;
    change(&mut accounting)?;
    if let Some(limit) = limit {
        require_history_capacity(write, &accounting, limit)?;
    }
    let bytes = json::encode(&accounting, "task accounting")?;
    table
        .insert("global", bytes.as_slice())
        .map_err(error::redb)?;
    Ok(())
}

/// Charge pending bytes before creating a temporary file; output reservations cover their owner.
pub(crate) fn begin_artifact(
    write: &redb::WriteTransaction,
    owner: &ArtifactOwner,
    metadata: &ArtifactMetadata,
    ceiling: Option<u64>,
    configured: milkdrift_persistence::WorkflowStorageLimits,
) -> Result<(), PersistenceError> {
    let bytes = metadata.reference().size_bytes();
    let credit = reserve_task_output(write, owner, metadata, ceiling)?;
    let account = management::for_write(write, configured)?;
    update(
        write,
        |accounting| {
            accounting.pending_artifact_bytes = add(accounting.pending_artifact_bytes, bytes)?;
            accounting.artifact_reserved_bytes =
                replace(accounting.artifact_reserved_bytes, credit, 0)?;
            Ok(())
        },
        Some(account.limits.history_bytes),
    )
}

/// The existing artifact accounting now owns committed bytes; never charge the same write twice.
pub(crate) fn commit_artifact(
    write: &redb::WriteTransaction,
    bytes: u64,
) -> Result<(), PersistenceError> {
    update(
        write,
        |accounting| {
            accounting.pending_artifact_bytes =
                replace(accounting.pending_artifact_bytes, bytes, 0)?;
            Ok(())
        },
        None,
    )
}

/// Aborting releases pending bytes and restores any still-promised output reservation.
pub(crate) fn release_artifact(
    write: &redb::WriteTransaction,
    owner: &ArtifactOwner,
    metadata: &ArtifactMetadata,
    ceiling: Option<u64>,
) -> Result<(), PersistenceError> {
    let bytes = metadata.reference().size_bytes();
    let restored = release_task_output(write, owner, metadata, ceiling)?;
    update(
        write,
        |accounting| {
            accounting.pending_artifact_bytes =
                replace(accounting.pending_artifact_bytes, bytes, 0)?;
            accounting.artifact_reserved_bytes = add(accounting.artifact_reserved_bytes, restored)?;
            Ok(())
        },
        None,
    )
}

pub(crate) fn validate_output_usage(bytes: &[u8]) -> Result<(), PersistenceError> {
    let usage: TaskOutputUsage = json::decode(bytes, "task output usage")?;
    if usage.limit == 0 || usage.bytes > usage.limit || usage.count > 64 {
        return Err(error::corruption(
            "task output usage exceeds frozen allowance",
        ));
    }
    Ok(())
}
