use super::*;
use crate::{
    offline::{ConversionOperation, INSPECTION_MARKER},
    schema::{INTERNAL_DOCUMENT_FORMAT_VERSION, STORAGE_SCHEMA_VERSION},
    store::DATABASE_FILENAME,
};
use std::fs;

fn check_format(db: &Database, physical: u64, internal: u64, checkpoint: bool) -> TestResult {
    let read = db.begin_read()?;
    let metadata = read.open_table(METADATA)?;
    for (key, expected) in [
        (SCHEMA_VERSION_KEY, physical),
        (INTERNAL_DOCUMENT_FORMAT_VERSION_KEY, internal),
    ] {
        assert_eq!(metadata.get(key)?.ok_or("lost format")?.value(), expected);
    }
    assert_eq!(conversion::has_progress(&read)?, checkpoint);
    Ok(())
}

fn replace_title(path: &Path, key: &str, title: &str) -> TestResult<String> {
    let db = Database::open(path)?;
    check_format(&db, 25, 25, true)?;
    let write = db.begin_write()?;
    let mut table = write.open_table(TASK_WORKFLOWS)?;
    let mut row: WorkflowSnapshot = json::decode(
        table.get(key)?.ok_or("missing workflow")?.value(),
        "task workflow",
    )?;
    let prior = std::mem::replace(&mut row.title, title.into());
    assert_eq!(prior.len(), title.len());
    table.insert(key, json::encode(&row, "task workflow")?.as_slice())?;
    drop(table);
    write.commit()?;
    Ok(prior)
}

#[test]
fn physical_25_reuses_the_committed_planner_hold_when_resuming_projection() -> TestResult {
    let original = private_test_directory()?;
    let scratch = private_test_directory()?;
    seed(original.path(), 2, source_tasks()?)?;
    let source_file = original.path().join(DATABASE_FILENAME);
    let bytes = fs::read(&source_file)?;
    let destination = &scratch.path().join("converted");
    let target_file = destination.join(DATABASE_FILENAME);
    let prepare = ConversionOperation::Prepare { destination };
    let convert =
        |config: &RedbStoreConfig, operation: ConversionOperation<'_>, expected: Option<&str>| {
            let mut next = expected;
            let result = LegacyCopy::convert_tasks(
                config,
                scratch.path(),
                operation,
                |_| Err(error::corruption("unexpected inline projection")),
                |snapshot, tasks| {
                    assert_eq!(next.take(), Some(snapshot.workflow.as_str()));
                    project(snapshot, tasks)
                },
                index,
                check,
            );
            assert!(
                next.is_none(),
                "expected projection {next:?}, got {result:?}"
            );
            result
        };
    let mut config = RedbStoreConfig::new(original.path());
    config.faults = Arc::new(Interrupt(FaultPoint::AfterTaskProjectionCommit));
    assert!(matches!(
        convert(&config, prepare, Some("waiting-00")),
        Err(PersistenceError::Corruption(message)) if message == "injected conversion interruption"
    ));

    // The first planner hold committed. The second workflow must still match
    // the original byte for byte before the projector sees it.
    let title = replace_title(&target_file, "waiting-01", "Fake input upgrade")?;
    assert!(matches!(
        convert(&config, prepare, None),
        Err(PersistenceError::Storage { class: StorageFailureClass::Corruption, message })
        if message == "converted workflow changed after commit"
    ));
    assert_eq!(
        replace_title(&target_file, "waiting-01", &title)?,
        "Fake input upgrade"
    );
    assert!(destination.join(INSPECTION_MARKER).is_file());
    assert!(!original.path().join(INSPECTION_MARKER).try_exists()?);
    assert_eq!(fs::read(&source_file)?, bytes);

    let config = RedbStoreConfig::new(original.path());
    let prepared = convert(&config, prepare, Some("waiting-01"))?;
    assert_eq!(
        (prepared.workflows_checked, prepared.receipts_checked),
        (2, 2)
    );
    assert!(!prepared.activated);
    assert!(RedbStore::open(destination).is_err());
    let report = convert(
        &config,
        ConversionOperation::Activate {
            destination,
            source_digest: &prepared.source_database_blake3,
            destination_digest: &prepared.destination_database_blake3,
        },
        None,
    )?;
    assert!(report.activated);
    assert!(original.path().join(INSPECTION_MARKER).is_file());
    assert!(matches!(
        RedbStore::open(original.path()),
        Err(PersistenceError::Storage { class: StorageFailureClass::Corruption, message })
        if message.contains("inspection-only generation")
    ));
    assert_eq!(fs::read(&source_file)?, bytes);
    let store = RedbStore::open(destination)?;
    check_format(
        store.database(),
        STORAGE_SCHEMA_VERSION,
        INTERNAL_DOCUMENT_FORMAT_VERSION,
        false,
    )?;
    for key in ["waiting-00", "waiting-01"] {
        let id = WorkflowId::new(key)?;
        conversion::tests::check_adopted_history(&store, &id, 2)?;
        check(&store, store.workflow(&id)?.ok_or("lost workflow")?)?;
    }
    Ok(())
}
