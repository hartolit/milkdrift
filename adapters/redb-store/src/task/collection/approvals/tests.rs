use super::{
    ActorRef, FaultPoint, POLICY, PeerId, PersistenceError, RedbStore, TASK_RETENTION,
    WorkflowRetentionChange, WorkflowRetentionManagement, WorkflowStorageIncrease,
    WorkflowStorageLimits, add, address, check_position, json, policy, request_key,
};
use crate::{
    RedbStoreConfig, fault::FaultInjector, offline::private_test_directory, task::collection,
};
use milkdrift_persistence::{
    ClockWatermarkStore, DaemonMetadataStore, IntegrityScanRequest, PageSize, StorageAdmin,
    StorageFailureClass, TimestampMillis, WorkflowStorageManagement,
};
use redb::ReadableTable;
use std::sync::Arc;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

pub(in crate::task) fn request(
    generation: u64,
    key: &str,
    seconds: Option<u32>,
    reason: &str,
) -> TestResult<WorkflowRetentionChange> {
    Ok(WorkflowRetentionChange {
        installation: PeerId::new("installation")?,
        actor: ActorRef::new("operator")?,
        key: key.into(),
        expected_generation: generation,
        period_seconds: seconds,
        reason: reason.into(),
        canonical_request: serde_json::to_vec(&serde_json::json!({
            "daemon_id": "installation",
            "request_id": key,
            "expected_generation": generation,
            "period_seconds": seconds,
            "preview": "a".repeat(64),
            "reason": reason,
        }))?,
    })
}

fn initialize(store: &RedbStore) -> TestResult {
    store.initialize_daemon_metadata(&PeerId::new("installation")?, &Default::default())?;
    Ok(())
}

#[test]
fn exact_replay_survives_another_operators_decision_restart_and_full_capacity() -> TestResult {
    let root = private_test_directory()?;
    let limits = WorkflowStorageLimits {
        receipt_entries: 3,
        ..Default::default()
    };
    let config = || RedbStoreConfig::new(root.path()).with_workflow_limits(limits);
    let store = RedbStore::open_with_config(config())?;
    initialize(&store)?;
    let first = request(1, "key:1", None, "  hold for review  ")?;
    let off = store.set_workflow_retention(first.clone())?;
    assert_eq!(off.generation, 2);
    assert_eq!(off.previous_seconds, Some(2_592_000));
    assert_eq!(off.period_seconds, None);
    assert_eq!(off.reason, first.reason);
    assert_eq!(off.canonical_request, first.canonical_request);
    assert_eq!(
        collection::period_ms(&store.database().begin_read()?)?,
        None
    );
    let mut second = request(2, "key:1", Some(1), "reviewed")?;
    second.actor = ActorRef::new("other")?;
    assert!(
        store
            .workflow_retention_receipt(&first.installation, &second.actor, &first.key)?
            .is_none()
    );
    let on = store.set_workflow_retention(second)?;
    assert_eq!(on.generation, 3);
    assert_eq!(on.previous_seconds, None);
    assert_eq!(on.period_seconds, Some(1));
    let full = store.workflow_capacity()?;
    assert_eq!(full.generation, 1);
    assert_eq!(full.usage.receipt_entries, 2);
    assert_eq!(full.usage.reserved_receipts, 1);
    assert_eq!(full.charged_receipt_entries, 3);
    let read = store.database().begin_read()?;
    let mut bytes = 0;
    for row in read.open_table(TASK_RETENTION)?.iter()? {
        let (key, value) = row?;
        check_position(&read, key.value())?;
        if key.value() != POLICY {
            bytes = add(
                bytes,
                add(key.value().len() as u64, value.value().len() as u64)?,
            )?;
        }
    }
    assert_eq!(full.usage.receipt_bytes, bytes);
    assert_eq!(full.charged_receipt_bytes, add(bytes, 8192)?);
    drop(read);
    drop(store);

    let store = RedbStore::open_with_config(config())?;
    assert_eq!(
        collection::period_ms(&store.database().begin_read()?)?,
        Some(1000)
    );
    assert_eq!(store.set_workflow_retention(first.clone())?, off);
    assert_eq!(
        store.workflow_retention_receipt(&first.installation, &first.actor, &first.key)?,
        Some(off)
    );
    let mut preview = first.clone();
    preview.canonical_request = String::from_utf8(preview.canonical_request)?
        .replace(&"a".repeat(64), &"b".repeat(64))
        .into_bytes();
    let mut reason = first.clone();
    reason.reason = "new reason".into();
    let mut period = first.clone();
    period.period_seconds = Some(2);
    let mut generation = first.clone();
    generation.expected_generation = 3;
    for changed in [preview, reason, period, generation] {
        assert!(matches!(
            store.set_workflow_retention(changed),
            Err(PersistenceError::StorageIdempotencyConflict { .. })
        ));
    }
    assert!(matches!(
        store.set_workflow_retention(request(1, "new", None, "wait")?),
        Err(PersistenceError::StorageGenerationConflict {
            expected: 1,
            actual: 3
        })
    ));
    let next = request(3, "new", Some(315_360_000), "keep detail longer")?;
    assert!(matches!(
        store.set_workflow_retention(next.clone()),
        Err(PersistenceError::Bounds {
            location: "workflow.storage.receipt_entries",
            ..
        })
    ));
    assert!(
        store
            .workflow_retention_receipt(&first.installation, &first.actor, "new")?
            .is_none()
    );
    assert_eq!(store.workflow_capacity()?, full);

    // Both families share one account. The reserved storage increase
    // must still fit, and its own receipt consumes one of the new slots.
    let delta = WorkflowStorageLimits {
        history_bytes: 0,
        receipt_entries: 2,
        receipt_bytes: 0,
    };
    store.increase_workflow_storage(WorkflowStorageIncrease {
        installation: first.installation,
        actor: first.actor,
        key: first.key,
        expected_generation: 1,
        delta,
        reason: "room for one decision".into(),
        canonical_request: serde_json::to_vec(&serde_json::json!({
            "daemon_id": "installation", "request_id": "key:1",
            "expected_generation": 1, "delta": delta, "reason": "room for one decision",
        }))?,
    })?;
    let last = store.set_workflow_retention(next)?;
    assert_eq!(last.generation, 4);
    assert_eq!(last.previous_seconds, Some(1));
    assert_eq!(store.workflow_capacity()?.charged_receipt_entries, 5);
    Ok(())
}

#[test]
fn foreign_invalid_and_unchanged_requests_leave_no_decision() -> TestResult {
    let root = private_test_directory()?;
    let store = RedbStore::open(root.path())?;
    let valid = request(1, "key", None, "later")?;
    assert!(store.set_workflow_retention(valid.clone()).is_err());
    initialize(&store)?;
    let before = store.workflow_capacity()?;
    let foreign = PeerId::new("elsewhere")?;
    assert!(
        store
            .workflow_retention_receipt(&foreign, &valid.actor, "key")
            .is_err()
    );
    let mut wrong = valid.clone();
    wrong.installation = foreign;
    let mut mismatch = valid.clone();
    mismatch.period_seconds = Some(1);
    let mut noncanonical = valid.clone();
    noncanonical.canonical_request.push(b' ');
    let mut malformed = valid.clone();
    malformed.canonical_request = String::from_utf8(malformed.canonical_request)?
        .replace(&"a".repeat(64), &"A".repeat(64))
        .into_bytes();
    for invalid in [
        wrong,
        mismatch,
        noncanonical,
        malformed,
        request(0, "key", None, "invalid generation")?,
        request(1, "key", Some(2_592_000), "unchanged")?,
        request(1, "key", Some(0), "zero")?,
        request(1, "key", Some(315_360_001), "too long")?,
        request(1, "..", None, "invalid key")?,
        request(1, &"é".repeat(65), None, "long key")?,
        request(1, "key", None, "  ")?,
        request(1, "key", None, &"é".repeat(257))?,
        request(1, "key", None, &"\0".repeat(512))?,
    ] {
        assert!(matches!(
            store.set_workflow_retention(invalid),
            Err(PersistenceError::InvalidDocument(_))
        ));
    }
    assert!(
        store
            .workflow_retention_receipt(&valid.installation, &valid.actor, "key")?
            .is_none()
    );
    assert_eq!(store.workflow_capacity()?, before);
    let escaped = request(1, &"é".repeat(64), None, &"\"".repeat(512))?;
    let receipt = store.set_workflow_retention(escaped.clone())?;
    assert_eq!(receipt.canonical_request, escaped.canonical_request);
    assert!(store.workflow_capacity()?.usage.receipt_bytes <= 8192);
    store.observe_clock(TimestampMillis::new(u64::MAX))?;
    assert!(matches!(
        store.set_workflow_retention(request(2, "later", Some(1), "resume")?),
        Err(PersistenceError::Storage {
            class: StorageFailureClass::Unavailable,
            ..
        })
    ));
    assert_eq!(store.set_workflow_retention(escaped)?, receipt);
    assert_eq!(store.workflow_capacity()?.usage.receipt_entries, 1);
    Ok(())
}

#[test]
fn protected_bytes_cannot_fund_an_ordinary_retention_change() -> TestResult {
    let root = private_test_directory()?;
    let limits = WorkflowStorageLimits {
        receipt_bytes: 8192,
        ..Default::default()
    };
    let store = RedbStore::open_with_config(
        RedbStoreConfig::new(root.path()).with_workflow_limits(limits),
    )?;
    initialize(&store)?;
    let before = store.workflow_capacity()?;
    let change = request(1, "new", None, "review")?;
    assert!(matches!(
        store.set_workflow_retention(change.clone()),
        Err(PersistenceError::Bounds {
            location: "workflow.storage.receipt_bytes",
            ..
        })
    ));
    assert!(
        store
            .workflow_retention_receipt(&change.installation, &change.actor, "new")?
            .is_none()
    );
    assert_eq!(store.workflow_capacity()?, before);
    Ok(())
}

struct Interrupt(FaultPoint);

impl FaultInjector for Interrupt {
    fn check(&self, point: FaultPoint) -> Result<(), PersistenceError> {
        if self.0 == point {
            return Err(PersistenceError::Corruption(
                "retention interruption".into(),
            ));
        }
        Ok(())
    }
}

#[test]
fn policy_and_receipt_reopen_together_on_both_sides_of_commit() -> TestResult {
    for (point, committed) in [
        (FaultPoint::BeforeCommandCommit, false),
        (FaultPoint::AfterCommandCommit, true),
    ] {
        let root = private_test_directory()?;
        let mut config = RedbStoreConfig::new(root.path());
        config.faults = Arc::new(Interrupt(point));
        let store = RedbStore::open_with_config(config)?;
        initialize(&store)?;
        let change = request(1, "lost", Some(15), "reviewed")?;
        assert!(matches!(
            store.set_workflow_retention(change.clone()),
            Err(PersistenceError::Corruption(message)) if message == "retention interruption"
        ));
        drop(store);
        let store = RedbStore::open(root.path())?;
        let recovered =
            store.workflow_retention_receipt(&change.installation, &change.actor, "lost")?;
        assert_eq!(recovered.is_some(), committed);
        let read = store.database().begin_read()?;
        assert_eq!(
            collection::period_ms(&read)?,
            Some(if committed { 15_000 } else { 2_592_000_000 })
        );
        drop(read);
        assert_eq!(
            store.workflow_capacity()?.usage.receipt_entries,
            u64::from(committed)
        );
        let accepted = store.set_workflow_retention(change.clone())?;
        assert_eq!(accepted.generation, 2);
        assert_eq!(store.set_workflow_retention(change)?, accepted);
        if let Some(recovered) = recovered {
            assert_eq!(recovered, accepted);
        }
        assert_eq!(store.workflow_capacity()?.usage.receipt_entries, 1);
    }
    Ok(())
}

#[test]
fn moving_an_older_key_cannot_free_it_or_escape_paged_inspection() -> TestResult {
    let root = private_test_directory()?;
    let store = RedbStore::open(root.path())?;
    initialize(&store)?;
    for (generation, key, period) in [(1, "b", 1), (2, "a", 2), (3, "d", 3), (4, "e", 4)] {
        store.set_workflow_retention(request(generation, key, Some(period), "reviewed")?)?;
    }
    let change = request(5, "b", None, "different")?;
    let before = store.workflow_capacity()?;
    let write = store.database().begin_write()?;
    let mut table = write.open_table(TASK_RETENTION)?;
    let removed = table
        .remove(request_key(&change.actor, "b").as_str())?
        .ok_or("missing request index")?
        .value()
        .to_vec();
    table.insert(request_key(&change.actor, "c").as_str(), removed.as_slice())?;
    drop(table);
    write.commit()?;
    assert!(
        store
            .workflow_retention_receipt(&change.installation, &change.actor, "b")
            .is_err()
    );
    assert!(store.set_workflow_retention(change).is_err());
    assert_eq!(store.workflow_capacity()?, before);
    assert!(check_position(&store.database().begin_read()?, &address(2)).is_err());
    let mut cursor = None;
    let mut failures = 0;
    for _ in 0..64 {
        let page = store.scan_integrity(IntegrityScanRequest {
            cursor,
            limit: PageSize::new(1)?,
            verify_artifact_content: false,
        })?;
        failures = add(failures, page.failures.len() as u64)?;
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert!(cursor.is_none());
    assert!(failures >= 2);
    Ok(())
}

#[test]
fn invalid_policy_ledger_or_extra_position_blocks_new_approvals_and_open() -> TestResult {
    for case in ["bytes", "version", "target", "pins", "extra"] {
        let root = private_test_directory()?;
        let store = RedbStore::open(root.path())?;
        initialize(&store)?;
        store.set_workflow_retention(request(1, "first", None, "review")?)?;
        let write = store.database().begin_write()?;
        let mut table = write.open_table(TASK_RETENTION)?;
        let mut saved = policy(&table)?;
        match case {
            "bytes" => saved.ledger.bytes = add(saved.ledger.bytes, 1)?,
            "version" => saved.ledger.version = 2,
            "target" => saved.ledger.installation = Some(PeerId::new("other")?),
            "pins" => saved.outputs = 1,
            _ => {
                table.insert("unknown", b"unrecognized".as_slice())?;
            }
        }
        table.insert(POLICY, json::encode(&saved, collection::FAMILY)?.as_slice())?;
        drop(table);
        write.commit()?;
        assert!(
            store
                .set_workflow_retention(request(2, "new", Some(1), "resume")?)
                .is_err()
        );
        drop(store);
        assert!(RedbStore::open(root.path()).is_err());
    }
    Ok(())
}
