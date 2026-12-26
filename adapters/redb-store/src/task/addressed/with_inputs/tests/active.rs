//! A 36 source has outstanding scheduler reservations but no active balance.
//! A resumed copy must use the current operator's limits and count each
//! reservation once. Leave the original available on refusal.
use super::{
    Accounting, Arc, DATABASE_FILENAME, Database, ENTERED, FaultPoint, Interrupt, LegacyCopy,
    PersistenceError, RedbStore, RedbStoreConfig, TASK_ACCOUNTING, TestResult,
    create_with_document, current_document, error, previous_format, private_test_directory,
    projected, task,
};
use crate::{
    json, offline::ConversionOperation, store::schema::ConversionSource,
    task::addressed::check_current,
};
use milkdrift_persistence::{TimestampMillis, WorkflowCommit, WorkflowLoad, WorkflowStore};
use redb::ReadableTable;

#[test]
fn lowering_the_limit_after_indexing_blocks_publication_without_repeating_the_charge() -> TestResult
{
    let source = private_test_directory()?;
    let scratch = private_test_directory()?;
    let destination = &scratch.path().join("converted");
    let path = source.path().join(DATABASE_FILENAME);
    let store = RedbStore::open(source.path())?;
    let mut row = task();
    row.as_object_mut()
        .ok_or("task")?
        .insert("stop_requested".into(), false.into());
    let mut snapshot = create_with_document(&store, &row, &current_document()?)?;
    // Both the live task and the workflow already have counter allowances
    // in physical 36. Conversion must not charge either a second time.
    snapshot.work_index = Some(serde_json::json!([{"live":{"draft":{}}}]));
    snapshot.generation = 3;
    snapshot.updated_at = TimestampMillis::new(3);
    snapshot.task_bytes = 0;
    snapshot.input_heads.clear();
    store.commit_workflow(WorkflowCommit {
        project_id: None,
        project_guard: None,
        method_activation: None,
        released_pins: Default::default(),
        lineage_changes: Default::default(),
        expected_generation: Some(2),
        snapshot,
        task_rows: Default::default(),
        input_bindings: vec![],
        command: None,
    })?;
    let before = store.workflow_storage_usage()?;
    drop(store);
    previous_format(&Database::open(&path)?, 36)?;
    let original = std::fs::read(&path)?;
    let prepare = |config: &RedbStoreConfig| {
        LegacyCopy::convert_tasks(
            config,
            scratch.path(),
            ConversionOperation::Prepare { destination },
            |_| Err(error::corruption("unexpected inline projection")),
            |_, _| Err(error::corruption("unexpected input projection")),
            |_, prior, physical| {
                assert_eq!(physical, 36);
                assert!(prior.load.is_none());
                Ok(projected(&prior, prior.work_index.clone()))
            },
            |_, current| {
                assert_eq!(current.load, Some(ENTERED));
                Ok(())
            },
        )
    };
    let limits = WorkflowLoad {
        edges: 1,
        ..ENTERED
    };
    let mut config = RedbStoreConfig::new(source.path()).with_active_limits(limits);
    config.faults = Arc::new(Interrupt(FaultPoint::AfterWorkIndexCommit));
    assert!(matches!(
        prepare(&config),
        Err(PersistenceError::Corruption(message)) if message == "injected conversion interruption"
    ));
    let reduced = WorkflowLoad {
        bytes: ENTERED.bytes - 1,
        ..limits
    };
    let config = RedbStoreConfig::new(source.path()).with_active_limits(reduced);
    assert!(matches!(
        prepare(&config),
        Err(PersistenceError::Bounds {
            location: "workflow.active.bytes",
            ..
        })
    ));
    assert!(RedbStore::open(destination).is_err());
    let config = config.with_active_limits(limits);
    let report = prepare(&config)?;
    assert_eq!(report.workflows_checked, 1);
    assert_eq!(report.receipts_checked, 2);
    assert_eq!(std::fs::read(&path)?, original);
    let database = Database::open(destination.join(DATABASE_FILENAME))?;
    check_current(&database, &config, ConversionSource::WithFanout)?;
    let write = database.begin_write()?;
    let mut accounts = write.open_table(TASK_ACCOUNTING)?;
    let mut totals: Accounting = json::decode(
        accounts.get("global")?.ok_or("missing account")?.value(),
        "task accounting",
    )?;
    assert_eq!(totals.active, Some(ENTERED));
    assert_eq!(totals.reserved_bytes, before.reserved_bytes);
    // Even a balance with a matching metadata check must agree with the
    // independently counted inventory before activation.
    totals.active = Some(WorkflowLoad::default());
    totals.write_load_check(&write)?;
    accounts.insert(
        "global",
        json::encode(&totals, "task accounting")?.as_slice(),
    )?;
    drop(accounts);
    write.commit()?;
    assert!(check_current(&database, &config, ConversionSource::WithFanout).is_err());
    Ok(())
}
