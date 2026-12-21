use super::{
    FaultPoint, PeerId, PersistenceError, RedbStore, TASK_STORAGE_APPROVALS,
    WorkflowStorageIncrease, WorkflowStorageLimits, WorkflowStorageManagement, address,
    request_key,
};
use crate::{
    RedbStoreConfig,
    fault::FaultInjector,
    offline::{BackupProducer, OfflineStore, private_test_directory},
    store::DATABASE_FILENAME,
};
use milkdrift_authority::ActorRef;
use milkdrift_persistence::{
    DaemonMetadataStore, IntegrityScanRequest, PageSize, StorageAdmin, WorkflowStore,
};
use redb::ReadableTable;
use std::sync::Arc;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const EMPTY: WorkflowStorageLimits = WorkflowStorageLimits {
    history_bytes: 0,
    receipt_bytes: 0,
    receipt_entries: 0,
};

const EXTEND: WorkflowStorageLimits = WorkflowStorageLimits {
    history_bytes: 100,
    receipt_bytes: 8192,
    receipt_entries: 1,
};

fn request(
    generation: u64,
    key: &str,
    delta: WorkflowStorageLimits,
    reason: &str,
) -> TestResult<WorkflowStorageIncrease> {
    Ok(WorkflowStorageIncrease {
        actor: ActorRef::new("manager")?,
        installation: PeerId::new("installation")?,
        expected_generation: generation,
        key: key.into(),
        delta,
        reason: reason.into(),
        canonical_request: serde_json::to_vec(&serde_json::json!({
            "daemon_id": "installation",
            "request_id": key,
            "delta": delta,
            "expected_generation": generation,
            "reason": reason,
        }))?,
    })
}

fn initialize(store: &RedbStore) -> TestResult {
    store.initialize_daemon_metadata(&PeerId::new("installation")?, &Default::default())?;
    Ok(())
}

#[test]
fn each_approval_funds_its_successor_and_replay_uses_the_original_balance() -> TestResult {
    let root = private_test_directory()?;
    let limits = WorkflowStorageLimits {
        history_bytes: 10,
        receipt_bytes: 8192,
        receipt_entries: 1,
    };
    let store = RedbStore::open_with_config(
        RedbStoreConfig::new(root.path()).with_workflow_limits(limits),
    )?;
    initialize(&store)?;
    let empty = store.workflow_capacity()?;
    assert_eq!(empty.generation, 1);
    assert_eq!(empty.usage.reserved_receipts, 1);
    assert_eq!(empty.charged_receipt_entries, 1);
    assert_eq!(empty.charged_receipt_bytes, 8192);
    for delta in [
        WorkflowStorageLimits {
            receipt_entries: 0,
            ..EXTEND
        },
        WorkflowStorageLimits {
            receipt_bytes: 0,
            ..EXTEND
        },
    ] {
        assert!(matches!(
            store.increase_workflow_storage(request(1, "key", delta, "new work")?),
            Err(PersistenceError::Bounds {
                location: "workflow.storage.successor",
                ..
            })
        ));
        assert_eq!(store.workflow_capacity()?, empty);
    }

    let first = request(1, "key", EXTEND, "  more reports  ")?;
    let approved = store.increase_workflow_storage(first.clone())?;
    assert_eq!(approved.generation, 2);
    assert_eq!(approved.reason, "  more reports  ");
    assert_eq!(approved.previous, limits);
    let mut second = request(2, "key", EXTEND, "review")?;
    second.actor = ActorRef::new("other")?;
    assert!(
        store
            .workflow_storage_receipt(&first.installation, &second.actor, "key")?
            .is_none()
    );
    let next = store.increase_workflow_storage(second)?;
    assert_eq!(next.previous, approved.limits);
    let before = store.workflow_capacity()?;
    assert_eq!(before.usage.receipt_entries, 2);
    assert_eq!(before.usage.reserved_receipts, 1);
    assert_eq!(before.charged_receipt_entries, 3);
    assert_eq!(before.limits.history_bytes, 210);
    assert_eq!(before.limits.receipt_bytes, 24576);
    assert_eq!(before.limits.receipt_entries, 3);
    assert_eq!(before.usage.active, empty.usage.active);
    let table = store
        .database()
        .begin_read()?
        .open_table(TASK_STORAGE_APPROVALS)?;
    let mut actual = 0;
    for row in table.iter()? {
        let (key, bytes) = row?;
        if key.value() != super::HEAD {
            actual += key.value().len() + bytes.value().len();
        }
    }
    assert_eq!(actual as u64, before.usage.receipt_bytes);
    assert_eq!(
        before.charged_receipt_bytes,
        before.usage.receipt_bytes + 8192
    );
    drop(table);
    drop(store);

    let reopened = RedbStore::open(root.path())?;
    assert_eq!(reopened.workflow_capacity()?, before);
    assert_eq!(reopened.increase_workflow_storage(first.clone())?, approved);
    assert_eq!(
        reopened.workflow_storage_receipt(&first.installation, &first.actor, "key")?,
        Some(approved)
    );
    assert!(matches!(
        reopened.increase_workflow_storage(request(1, "key", EXTEND, "more reports")?),
        Err(PersistenceError::StorageIdempotencyConflict { .. })
    ));
    assert!(matches!(
        reopened.increase_workflow_storage(request(1, "fresh", EXTEND, "more")?),
        Err(PersistenceError::StorageGenerationConflict {
            expected: 1,
            actual: 3
        })
    ));
    assert_eq!(reopened.workflow_capacity()?, before);
    Ok(())
}

#[test]
fn foreign_invalid_and_overflowing_increases_leave_no_charge_or_request() -> TestResult {
    let root = private_test_directory()?;
    let store = RedbStore::open(root.path())?;
    let before = store.workflow_capacity()?;
    let valid = request(1, "key", EXTEND, "add room")?;
    assert!(store.increase_workflow_storage(valid.clone()).is_err());
    initialize(&store)?;
    let foreign = PeerId::new("foreign")?;
    let mut wrong = valid.clone();
    wrong.installation = foreign.clone();
    assert!(store.increase_workflow_storage(wrong).is_err());
    assert!(
        store
            .workflow_storage_receipt(&foreign, &valid.actor, "key")
            .is_err()
    );
    let mut changed = valid.clone();
    changed.canonical_request.push(b' ');
    let max = WorkflowStorageLimits::MAXIMUM;
    for invalid in [
        changed,
        request(1, "key", EMPTY, "no change")?,
        request(
            1,
            "key",
            WorkflowStorageLimits {
                history_bytes: max.history_bytes,
                ..EMPTY
            },
            "too much",
        )?,
        request(
            1,
            "key",
            WorkflowStorageLimits {
                receipt_bytes: max.receipt_bytes,
                ..EMPTY
            },
            "too much",
        )?,
        request(
            1,
            "key",
            WorkflowStorageLimits {
                receipt_entries: max.receipt_entries,
                ..EMPTY
            },
            "too much",
        )?,
        request(
            1,
            "key",
            WorkflowStorageLimits {
                receipt_entries: u32::MAX,
                ..EMPTY
            },
            "overflow",
        )?,
        request(
            1,
            "key",
            WorkflowStorageLimits {
                history_bytes: u64::MAX,
                ..EMPTY
            },
            "overflow",
        )?,
        request(1, "key", EXTEND, "  ")?,
        request(1, "key", EXTEND, &"\0".repeat(512))?,
        request(1, "key", EXTEND, &"é".repeat(257))?,
        request(1, "..", EXTEND, "bad key")?,
        request(1, &"é".repeat(65), EXTEND, "long key")?,
    ] {
        assert!(matches!(
            store.increase_workflow_storage(invalid),
            Err(PersistenceError::InvalidDocument(_))
        ));
    }
    assert!(
        store
            .workflow_storage_receipt(&valid.installation, &valid.actor, "key")?
            .is_none()
    );
    assert_eq!(store.workflow_capacity()?, before);
    let escaped = request(1, &"é".repeat(64), EXTEND, &"\"".repeat(512))?;
    let approved = store.increase_workflow_storage(escaped.clone())?;
    assert_eq!(approved.reason, escaped.reason);
    assert!(store.workflow_storage_usage()?.receipt_bytes <= 8192);
    assert_eq!(store.increase_workflow_storage(escaped)?, approved);
    Ok(())
}

struct Interrupt(FaultPoint);

impl FaultInjector for Interrupt {
    fn check(&self, point: FaultPoint) -> Result<(), PersistenceError> {
        if self.0 == point {
            return Err(PersistenceError::Corruption("storage interruption".into()));
        }
        Ok(())
    }
}

#[test]
fn interrupted_management_reopens_with_one_complete_decision_or_no_change() -> TestResult {
    for (point, committed) in [
        (FaultPoint::BeforeCommandCommit, false),
        (FaultPoint::AfterCommandCommit, true),
    ] {
        let root = private_test_directory()?;
        let mut config = RedbStoreConfig::new(root.path());
        config.faults = Arc::new(Interrupt(point));
        let store = RedbStore::open_with_config(config)?;
        initialize(&store)?;
        let first = request(1, "retry", EXTEND, "protect accepted work")?;
        let before = store.workflow_capacity()?;
        assert!(matches!(
            store.increase_workflow_storage(first.clone()),
            Err(PersistenceError::Corruption(message)) if message == "storage interruption"
        ));
        drop(store);
        let store = RedbStore::open(root.path())?;
        let recovered =
            store.workflow_storage_receipt(&first.installation, &first.actor, "retry")?;
        assert_eq!(recovered.is_some(), committed);
        let after = store.workflow_capacity()?;
        assert_eq!(after.generation, 1 + u64::from(committed));
        if !committed {
            assert_eq!(before, after);
        }
        let accepted = store.increase_workflow_storage(first.clone())?;
        assert_eq!(store.increase_workflow_storage(first)?, accepted);
        assert_eq!(accepted.generation, 2);
        assert_eq!(store.workflow_storage_usage()?.receipt_entries, 1);
        if let Some(recovered) = recovered {
            assert_eq!(accepted, recovered);
            assert_eq!(store.workflow_capacity()?, after);
        }
    }
    Ok(())
}

#[test]
fn missing_index_or_rolled_back_head_blocks_management_and_preflight() -> TestResult {
    for rollback in [false, true] {
        let root = private_test_directory()?;
        let store = RedbStore::open(root.path())?;
        initialize(&store)?;
        let first = request(1, "key", EXTEND, "new work")?;
        let empty = store
            .database()
            .begin_read()?
            .open_table(TASK_STORAGE_APPROVALS)?
            .get(super::HEAD)?
            .ok_or("missing empty marker")?
            .value()
            .to_vec();
        store.increase_workflow_storage(first.clone())?;
        let write = store.database().begin_write()?;
        let mut table = write.open_table(TASK_STORAGE_APPROVALS)?;
        if rollback {
            table.insert(super::HEAD, empty.as_slice())?;
        } else {
            let key = format!(
                "{}{:020}",
                request_key(&first.installation, &first.actor, "key"),
                2
            );
            assert!(table.remove(key.as_str())?.is_some());
        }
        drop(table);
        write.commit()?;
        assert!(store.workflow_capacity().is_err());
        assert!(
            store
                .workflow_storage_receipt(&first.installation, &first.actor, "key")
                .is_err()
        );
        assert!(store.increase_workflow_storage(first).is_err());
        drop(store);
        let file = root.path().join(DATABASE_FILENAME);
        let original = std::fs::read(&file)?;
        assert!(RedbStore::open(root.path()).is_err());
        assert_eq!(std::fs::read(file)?, original);
    }
    Ok(())
}

#[test]
fn moving_an_older_key_without_changing_the_count_cannot_authorize_reuse() -> TestResult {
    let root = private_test_directory()?;
    let store = RedbStore::open(root.path())?;
    initialize(&store)?;
    for (generation, key) in [(1, "b"), (2, "a"), (3, "d"), (4, "e")] {
        store.increase_workflow_storage(request(generation, key, EXTEND, "first")?)?;
    }
    let latest = store.workflow_capacity()?;
    let change = request(5, "b", EXTEND, "changed")?;
    let write = store.database().begin_write()?;
    let mut table = write.open_table(TASK_STORAGE_APPROVALS)?;
    let key = |id| {
        format!(
            "{}{:020}",
            request_key(&change.installation, &change.actor, id),
            2
        )
    };
    let removed = table
        .remove(key("b").as_str())?
        .ok_or("lost index")?
        .value()
        .to_vec();
    table.insert(key("c").as_str(), removed.as_slice())?;
    drop(table);
    write.commit()?;
    assert!(
        store
            .workflow_storage_receipt(&change.installation, &change.actor, "b")
            .is_err()
    );
    assert!(store.increase_workflow_storage(change).is_err());
    assert_eq!(store.workflow_capacity()?, latest);
    Ok(())
}

#[test]
fn backup_and_paged_integrity_cover_older_approvals() -> TestResult {
    let parent = private_test_directory()?;
    let root = parent.path().join("source");
    let backup = parent.path().join("backup");
    let store = RedbStore::open(&root)?;
    initialize(&store)?;
    for generation in 1..=4 {
        store.increase_workflow_storage(request(
            generation,
            &format!("key-{generation}"),
            EXTEND,
            "more",
        )?)?;
    }
    drop(store);
    let offline = OfflineStore::open(&root, parent.path())?;
    let manifest = offline.backup(
        &backup,
        parent.path(),
        BackupProducer {
            version: "test".into(),
            binary_digest: "a".repeat(64),
            source_revision: "fixture".into(),
        },
    )?;
    assert_eq!(manifest.integrity_failures, 0);
    assert_eq!(
        OfflineStore::verify_backup(&backup, parent.path())?.integrity_failures,
        0
    );
    drop(offline);
    let store = RedbStore::open(&root)?;
    let write = store.database().begin_write()?;
    let mut table = write.open_table(TASK_STORAGE_APPROVALS)?;
    let old = address(2);
    let other = table
        .get(address(3).as_str())?
        .ok_or("lost approval")?
        .value()
        .to_vec();
    table.insert(old.as_str(), other.as_slice())?;
    drop(table);
    write.commit()?;
    let original = request(1, "key-1", EXTEND, "more")?;
    assert!(store.increase_workflow_storage(original).is_err());
    let mut cursor = None;
    let mut failures = 0;
    let mut checked = 0;
    for _ in 0..32 {
        let page = store.scan_integrity(IntegrityScanRequest {
            limit: PageSize::new(1)?,
            verify_artifact_content: true,
            cursor,
        })?;
        failures += page.failures.len();
        checked += page.documents_checked;
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert!(cursor.is_none());
    assert_eq!(checked, manifest.documents_checked);
    assert!(failures >= 2);
    Ok(())
}
