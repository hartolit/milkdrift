//! Offline historical checks. Read each prior row under its original size
//! limit and verify the corresponding counters without collecting history.
use super::{Accounting, add, read_receipt};
use crate::{
    error, json,
    schema::{TASK_ACCOUNTING, TASK_RECEIPTS, TASK_WORKFLOWS},
};
use milkdrift_persistence::{LegacyWorkflowSnapshot, PersistenceError};
use redb::ReadableTable;

pub(crate) fn inspect(
    read: &redb::ReadTransaction,
    mut verify: impl FnMut(LegacyWorkflowSnapshot) -> Result<(), PersistenceError>,
) -> Result<(u64, u64), PersistenceError> {
    let accounts = read.open_table(TASK_ACCOUNTING).map_err(error::redb)?;
    let global = accounts
        .get("global")
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("missing legacy task accounting"))?;
    let account: Accounting = json::decode(global.value(), "task accounting")?;
    let workflows = read.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
    let mut count = 0;
    let mut history = 0;
    let mut remaining = 0;
    let mut stops = 0;
    for row in workflows.iter().map_err(error::redb)? {
        let (key, value) = row.map_err(error::redb)?;
        let saved: LegacyWorkflowSnapshot = json::decode(value.value(), "task workflow")?;
        if saved.workflow.as_str() != key.value() {
            return Err(error::corruption("legacy task workflow identity mismatch"));
        }
        count = add(count, 1)?;
        history = add(history, value.value().len() as u64)?;
        remaining = add(remaining, saved.reserved_bytes)?;
        stops = add(stops, u64::from(saved.reserved_receipts))?;
        verify(saved)?;
    }
    if history != account.history_bytes
        || remaining != account.reserved_bytes
        || stops != account.reserved_receipts
    {
        return Err(error::corruption(
            "legacy workflow rows differ from retained accounting",
        ));
    }
    let receipts = read.open_table(TASK_RECEIPTS).map_err(error::redb)?;
    let mut accepted = 0;
    let mut replay_bytes = 0;
    for row in receipts.iter().map_err(error::redb)? {
        let (key, value) = row.map_err(error::redb)?;
        let receipt = read_receipt(key.value(), value.value())?;
        if workflows
            .get(receipt.workflow.as_str())
            .map_err(error::redb)?
            .is_none()
        {
            return Err(error::corruption("legacy receipt lost its workflow"));
        }
        accepted = add(accepted, 1)?;
        replay_bytes = add(replay_bytes, value.value().len() as u64)?;
    }
    if accepted != account.receipt_entries || replay_bytes != account.receipt_bytes {
        return Err(error::corruption(
            "legacy receipts differ from retained accounting",
        ));
    }
    Ok((count, accepted))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RedbStore, offline::LegacyCopy, schema};
    use milkdrift_blueprint::WorkflowId;
    use milkdrift_persistence::{
        TimestampMillis, WorkflowCommandAcceptance, WorkflowCommandReceipt,
    };

    #[test]
    fn legacy_reader_checks_envelope_and_counts_and_preserves_a_rejected_source()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let scratch = crate::offline::private_test_directory()?;
        let db_path = root.path().join("milkdrift.redb");
        drop(RedbStore::open(root.path())?);
        let db = redb::Database::open(&db_path)?;
        let write = db.begin_write()?;
        assert!(write.delete_table(schema::TASK_HEADERS)?);
        assert!(write.delete_table(schema::TASK_PROOFS)?);
        assert!(write.delete_table(schema::TASK_ROWS)?);
        write
            .open_table(schema::METADATA)?
            .insert(schema::SCHEMA_VERSION_KEY, 20)?;
        write
            .open_table(schema::METADATA)?
            .insert(schema::INTERNAL_DOCUMENT_FORMAT_VERSION_KEY, 22)?;
        let workflow = WorkflowId::new("one")?;
        let snapshot = LegacyWorkflowSnapshot {
            workflow: workflow.clone(),
            generation: 1,
            title: "prior".into(),
            description: String::new(),
            owner_actor: "actor".into(),
            updated_at: TimestampMillis::new(1),
            document: serde_json::json!({"schema_version":4}),
            entered_invocations: vec![],
            managed_executions: vec![],
            artifact_capacity: 0,
            reserved_bytes: 0,
            reserved_receipts: 0,
        };
        let row = json::encode(&snapshot, "task workflow")?;
        write
            .open_table(TASK_WORKFLOWS)?
            .insert("one", row.as_slice())?;
        let receipt = WorkflowCommandReceipt {
            workflow,
            generation: 1,
            acceptance: WorkflowCommandAcceptance {
                actor: "actor".into(),
                key: "create".into(),
                reserved_action: None,
                canonical_request: b"{}".to_vec(),
                result: serde_json::json!({"saved":true}),
            },
        };
        let replay = json::encode(&receipt, "task receipt")?;
        write
            .open_table(TASK_RECEIPTS)?
            .insert("5:actorcreate", replay.as_slice())?;
        let totals = Accounting {
            history_bytes: row.len() as u64,
            receipt_bytes: replay.len() as u64,
            receipt_entries: 1,
            ..Accounting::default()
        };
        let bytes = json::encode(&totals, "task accounting")?;
        write
            .open_table(TASK_ACCOUNTING)?
            .insert("global", bytes.as_slice())?;
        write.commit()?;
        drop(db);
        let before = std::fs::read(&db_path)?;
        let (digest, workflows, receipts) =
            LegacyCopy::inspect_tasks(root.path(), scratch.path(), |actual| {
                assert_eq!(actual, snapshot);
                Ok(())
            })?;
        assert_eq!((workflows, receipts), (1, 1));
        assert_eq!(digest, blake3::hash(&before).to_hex().as_str());
        assert!(
            LegacyCopy::inspect_tasks(root.path(), scratch.path(), |_| Err(error::corruption(
                "invalid runtime evidence"
            )))
            .is_err()
        );
        assert_eq!(std::fs::read(&db_path)?, before);
        let db = redb::Database::open(&db_path)?;
        let write = db.begin_write()?;
        write.open_table(TASK_RECEIPTS)?.remove("5:actorcreate")?;
        write.commit()?;
        drop(db);
        let damaged = std::fs::read(&db_path)?;
        assert!(LegacyCopy::inspect_tasks(root.path(), scratch.path(), |_| Ok(())).is_err());
        assert_eq!(damaged, std::fs::read(&db_path)?);
        assert_eq!(std::fs::read_dir(scratch.path())?.count(), 0);
        Ok(())
    }
}
