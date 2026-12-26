//! Physical 37 has inline corrective accounts. Physical 38 already charged
//! the separate root rows. Check both balances and the assignments of
//! individual failures independently of runtime's graph reconstruction.
use super::{
    Accounting, Arc, BTreeMap, DATABASE_FILENAME, Database, ENTERED, FaultPoint, Interrupt,
    LegacyCopy, PersistenceError, RedbStore, RedbStoreConfig, TASK_ACCOUNTING, TaskId, TestResult,
    TimestampMillis, WorkflowCommit, WorkflowReader, WorkflowSnapshot, WorkflowStore,
    create_with_document, current_document, error, json, previous_format, private_test_directory,
    projected, task,
};
use crate::{
    StoreClock, offline::ConversionOperation, schema::TASK_WORKFLOWS, task::references::lineages,
};
use milkdrift_persistence::{
    StorageFailureClass, WorkflowExpiryCandidate, WorkflowExpiryProjection,
    WorkflowStorageCapacity, WorkflowStorageLimits, WorkflowWakeReason,
};
use redb::ReadableTable;
use std::path::Path;

struct AtExpiry;

impl StoreClock for AtExpiry {
    fn now(&self) -> Result<TimestampMillis, PersistenceError> {
        Ok(TimestampMillis::new(3 + 30 * 24 * 60 * 60 * 1000))
    }
}

fn reached_projection(
    _: WorkflowExpiryCandidate,
) -> Result<Option<WorkflowExpiryProjection>, PersistenceError> {
    Err(PersistenceError::InvalidDocument(
        "selected for expiry".into(),
    ))
}

fn seed(root: &Path, physical: u64) -> TestResult<(WorkflowSnapshot, WorkflowStorageCapacity)> {
    let store =
        RedbStore::open_with_config(RedbStoreConfig::new(root).with_clock(Arc::new(AtExpiry)))?;
    let mut snapshot = create_with_document(&store, &task(), &current_document()?)?;
    snapshot.generation = 3;
    snapshot.updated_at = TimestampMillis::new(3);
    snapshot.activity.task_count = 3;
    snapshot.activity.schedule = true;
    snapshot.task_bytes = 0;
    snapshot.input_heads.clear();
    let mut lineage_changes = BTreeMap::new();
    snapshot.work_index = if physical == 38 {
        lineage_changes.insert(TaskId::new("left")?, Some(1));
        lineage_changes.insert(TaskId::new("right")?, Some(0));
        Some(json!([{"live":{"draft":{}},
            "settled":{"lineages":{},"closed_roots":2,"closed_failures":1}
        }]))
    } else {
        Some(json!([{"live":{"draft":{}},
            "settled":{"lineages":{"left":{"failures":1,"unmet":0}}}
        }]))
    };
    store.commit_workflow(WorkflowCommit {
        project_id: None,
        project_guard: None,
        method_activation: None,
        expected_generation: Some(2),
        snapshot: snapshot.clone(),
        released_pins: Default::default(),
        lineage_changes,
        task_rows: BTreeMap::from([
            (TaskId::new("left")?, json!({"id":"left"})),
            (
                TaskId::new("right")?,
                json!({
                    "id":"right","version":1,"definition":{"required":false},
                    "previous_definitions":[],"created_at":1,"ended_at":3,
                    "state":"stopped","removed":true,"frozen":null,"result":null
                }),
            ),
        ]),
        input_bindings: vec![],
        command: None,
    })?;
    let due = TimestampMillis::new(500);
    let page = store.workflow_wakes(WorkflowWakeReason::Schedule, due, None, 1)?;
    store.reschedule_workflow_wake(page.items.first().ok_or("lost wake")?, Some(due))?;
    let saved = store.workflow(&snapshot.workflow)?.ok_or("lost source")?;
    // At the same age the fresh policy reaches projection. Decline the
    // write so the old format retains every task for the adoption check.
    if physical == 38 {
        assert!(matches!(
            store.collect_workflow_task(&saved.workflow, 3, &TaskId::new("right")?, reached_projection),
            Err(PersistenceError::InvalidDocument(message)) if message == "selected for expiry"
        ));
    }
    let capacity = store.workflow_capacity()?;
    drop(store);
    previous_format(&Database::open(root.join(DATABASE_FILENAME))?, physical)?;
    Ok((saved, capacity))
}

#[test]
fn physical_37_resume_checks_each_closed_root_and_keeps_a_delayed_wake() -> TestResult {
    let source = private_test_directory()?;
    let scratch = private_test_directory()?;
    let destination = &scratch.path().join("converted");
    let (prior, _) = seed(source.path(), 37)?;
    let original = std::fs::read(source.path().join(DATABASE_FILENAME))?;
    let left = TaskId::new("left")?;
    let right = TaskId::new("right")?;
    let mut config = RedbStoreConfig::new(source.path());
    config.faults = Arc::new(Interrupt(FaultPoint::AfterWorkIndexCommit));
    let prepare = ConversionOperation::Prepare { destination };
    let convert = |operation: ConversionOperation<'_>| {
        LegacyCopy::convert_tasks(
            &config,
            scratch.path(),
            operation,
            |_| Err(error::corruption("unexpected inline projection")),
            |_, _| Err(error::corruption("unexpected input projection")),
            |_, saved, physical| {
                assert_eq!(physical, 37);
                assert_eq!(saved, prior);
                let mut upgrade = projected(&saved, saved.work_index.clone());
                upgrade.work_index = Some(json!([{"live":{"draft":{}},
                    "settled":{"lineages":{},"closed_roots":2,"closed_failures":1}
                }]));
                upgrade.closed_lineages = BTreeMap::from([(left.clone(), 1), (right.clone(), 0)]);
                upgrade.reserved_bytes = 519;
                Ok(upgrade)
            },
            |reader, current| {
                assert_eq!(current.generation, 3);
                assert_eq!(current.load, Some(ENTERED));
                assert_eq!(current.reserved_bytes, 519);
                assert_eq!(
                    reader.workflow_closed_lineage(&current.workflow, 3, &left)?,
                    1
                );
                assert_eq!(
                    reader.workflow_closed_lineage(&current.workflow, 3, &right)?,
                    0
                );
                Ok(())
            },
        )
    };
    assert!(matches!(
        convert(prepare),
        Err(PersistenceError::Corruption(message)) if message == "injected conversion interruption"
    ));
    // Both rows still have valid links, equal size and the same aggregate.
    // Only the checkpoint's ordered addresses distinguish the two copies.
    let assign = |a, b| -> TestResult {
        let db = Database::open(destination.join(DATABASE_FILENAME))?;
        let write = db.begin_write()?;
        let current: WorkflowSnapshot = json::decode(
            write
                .open_table(TASK_WORKFLOWS)?
                .get("waiting")?
                .ok_or("lost copy")?
                .value(),
            "task workflow",
        )?;
        lineages::apply(
            &write,
            Some(&current),
            &current,
            [(left.clone(), Some(a)), (right.clone(), Some(b))].into_iter(),
        )?;
        write.commit()?;
        Ok(())
    };
    assign(0, 1)?;
    assert!(matches!(
        convert(prepare),
        Err(PersistenceError::Storage {
            class: StorageFailureClass::Corruption,
            ..
        })
    ));
    assign(1, 0)?;
    let report = convert(prepare)?;
    let activated = convert(ConversionOperation::Activate {
        destination,
        source_digest: &report.source_database_blake3,
        destination_digest: &report.destination_database_blake3,
    })?;
    assert!(activated.activated);
    assert_eq!(
        std::fs::read(source.path().join(DATABASE_FILENAME))?,
        original
    );
    let store = RedbStore::open(destination)?;
    assert_eq!(store.workflow_storage_usage()?.active, ENTERED);
    assert_eq!(
        store.next_workflow_wake(WorkflowWakeReason::Schedule)?,
        Some(TimestampMillis::new(500))
    );
    assert_eq!(store.workflow_closed_lineage(&prior.workflow, 3, &left)?, 1);
    Ok(())
}

#[test]
fn physical_37_rejects_an_internally_consistent_balance_that_omits_a_live_task() -> TestResult {
    let root = private_test_directory()?;
    let scratch = private_test_directory()?;
    seed(root.path(), 37)?;
    let file = root.path().join(DATABASE_FILENAME);
    let db = Database::open(&file)?;
    let write = db.begin_write()?;
    let mut accounts = write.open_table(TASK_ACCOUNTING)?;
    let mut totals: Accounting = json::decode(
        accounts.get("global")?.ok_or("lost balance")?.value(),
        "task accounting",
    )?;
    assert_eq!(totals.active, Some(ENTERED));
    totals.active = Some(Default::default());
    totals.write_load_check(&write)?;
    accounts.insert(
        "global",
        json::encode(&totals, "task accounting")?.as_slice(),
    )?;
    drop(accounts);
    write.commit()?;
    drop(db);
    let original = std::fs::read(&file)?;
    let result = super::inspect(
        &RedbStoreConfig::new(root.path()),
        scratch.path(),
        |_, _| Ok(()),
    );
    assert!(matches!(
        result,
        Err(PersistenceError::Storage { class: StorageFailureClass::Corruption, message })
            if message.contains("inventory differs from accounting")
    ));
    assert_eq!(std::fs::read(&file)?, original);
    Ok(())
}

#[test]
fn physical_38_preserves_both_roots_and_refuses_a_resume_without_successor_room() -> TestResult {
    let source = private_test_directory()?;
    let scratch = private_test_directory()?;
    let destination = &scratch.path().join("converted");
    let (prior, before) = seed(source.path(), 38)?;
    let file = source.path().join(DATABASE_FILENAME);
    let original = std::fs::read(&file)?;
    let left = TaskId::new("left")?;
    let right = TaskId::new("right")?;
    let limits = WorkflowStorageLimits {
        history_bytes: before.charged_history_bytes,
        receipt_bytes: before.charged_receipt_bytes,
        receipt_entries: u32::try_from(before.charged_receipt_entries)?,
    };
    assert_eq!(limits.receipt_entries, 4);
    let mut config = RedbStoreConfig::new(source.path()).with_workflow_limits(limits);
    let convert = |config: &RedbStoreConfig, operation: ConversionOperation<'_>, swapped: bool| {
        LegacyCopy::convert_tasks(
            config,
            scratch.path(),
            operation,
            |_| Err(error::corruption("unexpected inline projection")),
            |_, _| Err(error::corruption("unexpected input projection")),
            |reader, saved, physical| {
                assert_eq!(physical, 38);
                assert_eq!(prior, saved);
                assert_eq!(
                    reader.workflow_closed_lineage(&saved.workflow, 3, &left)?,
                    1
                );
                assert_eq!(
                    reader.workflow_closed_lineage(&saved.workflow, 3, &right)?,
                    0
                );
                let mut upgrade = projected(&saved, saved.work_index.clone());
                upgrade.closed_lineages = BTreeMap::from([
                    (left.clone(), u32::from(!swapped)),
                    (right.clone(), u32::from(swapped)),
                ]);
                Ok(upgrade)
            },
            |_, current| {
                assert_eq!(current, prior);
                Ok(())
            },
        )
    };
    let prepare = ConversionOperation::Prepare { destination };
    assert!(matches!(
        convert(&config, prepare, true),
        Err(PersistenceError::Storage { class: StorageFailureClass::Corruption, message })
            if message.contains("closed lineage")
    ));
    config.faults = Arc::new(Interrupt(FaultPoint::AfterWorkIndexCommit));
    assert!(matches!(
        convert(&config, prepare, false),
        Err(PersistenceError::Corruption(message)) if message == "injected conversion interruption"
    ));
    for (reduced, expected) in [
        (
            WorkflowStorageLimits {
                receipt_entries: 3,
                ..limits
            },
            "workflow.storage.receipt_entries",
        ),
        (
            WorkflowStorageLimits {
                receipt_bytes: limits.receipt_bytes - 1,
                ..limits
            },
            "workflow.storage.receipt_bytes",
        ),
    ] {
        config.workflow_limits = reduced;
        assert!(matches!(
            convert(&config, prepare, false),
            Err(PersistenceError::Bounds { location, .. }) if location == expected
        ));
        assert!(RedbStore::open(destination).is_err());
    }
    config.workflow_limits = limits;
    let report = convert(&config, prepare, false)?;
    let activated = convert(
        &config,
        ConversionOperation::Activate {
            destination,
            source_digest: &report.source_database_blake3,
            destination_digest: &report.destination_database_blake3,
        },
        false,
    )?;
    assert!(activated.activated);
    assert_eq!(std::fs::read(&file)?, original);
    let store = RedbStore::open_with_config(
        RedbStoreConfig::new(destination).with_clock(Arc::new(AtExpiry)),
    )?;
    assert!(!store.collect_workflow_task(&prior.workflow, 3, &right, reached_projection)?);
    assert_eq!(store.workflow(&prior.workflow)?.as_ref(), Some(&prior));
    assert_eq!(store.workflow_capacity()?, before);
    assert_eq!(store.workflow_closed_lineage(&prior.workflow, 3, &left)?, 1);
    assert_eq!(
        store.workflow_closed_lineage(&prior.workflow, 3, &right)?,
        0
    );
    Ok(())
}
