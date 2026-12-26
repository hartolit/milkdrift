use super::*;
use crate::{
    offline::{ConversionOperation, INSPECTION_MARKER, private_test_directory},
    store::DATABASE_FILENAME,
    task::conversion,
};
use std::{cell::Cell, fs, sync::Arc};

fn check_format(db: &redb::Database, physical: u64, internal: u64, checkpoint: bool) -> TestResult {
    let read = db.begin_read()?;
    let metadata = read.open_table(schema::METADATA)?;
    for (key, expected) in [
        (schema::SCHEMA_VERSION_KEY, physical),
        (schema::INTERNAL_DOCUMENT_FORMAT_VERSION_KEY, internal),
    ] {
        assert_eq!(metadata.get(key)?.ok_or("lost format")?.value(), expected);
    }
    for table in [schema::DAEMON_METADATA, schema::DAEMON_RENAME_RECEIPTS] {
        if physical == 19 {
            assert!(matches!(
                read.open_table(table),
                Err(redb::TableError::TableDoesNotExist(_))
            ));
        } else {
            drop(read.open_table(table)?);
        }
    }
    assert_eq!(conversion::has_progress(&read)?, checkpoint);
    Ok(())
}

fn resume_inline(format: u64) -> TestResult {
    use FaultPoint::{
        AfterDaemonSchemaAdoptionCommit, AfterTaskProjectionCommit,
        BeforeDaemonSchemaAdoptionCommit,
    };
    let original = private_test_directory()?;
    let scratch = private_test_directory()?;
    let destination = &scratch.path().join("converted");
    let source_file = original.path().join(DATABASE_FILENAME);
    let (source, receipt) = seed(original.path())?;
    let mut interruptions = Vec::new();
    if format == 19 {
        before_daemon_metadata(&source_file)?;
        interruptions.extend([
            (BeforeDaemonSchemaAdoptionCommit, 19),
            (AfterDaemonSchemaAdoptionCommit, 20),
        ]);
    }
    interruptions.push((AfterTaskProjectionCommit, 20));
    let bytes = fs::read(&source_file)?;
    let projected = Cell::new(false);
    let convert = |config: &RedbStoreConfig, operation: ConversionOperation<'_>| {
        LegacyCopy::convert_tasks(
            config,
            scratch.path(),
            operation,
            |old| {
                assert!(!projected.replace(true), "repeated inline projection");
                assert_eq!(old, source);
                project(old)
            },
            reject_addressed,
            index,
            |reader, snapshot| {
                assert_eq!(snapshot.generation, source.generation);
                assert_eq!(snapshot.entered_invocations, source.entered_invocations);
                assert_eq!(
                    Some(&serde_json::to_value(
                        reader.workflow_inputs(&snapshot.workflow, snapshot.generation)?
                    )?),
                    source.document.get("inputs")
                );
                assert_eq!(
                    reader.workflow_receipt("actor", "create")?.as_ref(),
                    Some(&receipt)
                );
                Ok(())
            },
        )
    };
    let prepare = ConversionOperation::Prepare { destination };
    let mut config = RedbStoreConfig::new(original.path());
    for (point, physical) in interruptions {
        config.faults = Arc::new(Interrupt(point));
        let result = convert(&config, prepare);
        assert!(
            matches!(&result, Err(PersistenceError::Storage {
                class: StorageFailureClass::Corruption, message
            }) if message == "injected conversion interruption"),
            "{point:?} returned {result:?}"
        );
        assert_eq!(projected.get(), point == AfterTaskProjectionCommit);
        assert!(destination.join(INSPECTION_MARKER).is_file());
        assert!(!original.path().join(INSPECTION_MARKER).try_exists()?);
        assert_eq!(fs::read(&source_file)?, bytes);
        let db = redb::Database::open(destination.join(DATABASE_FILENAME))?;
        check_format(&db, physical, 22, projected.get())?;
    }
    let prepared = convert(&config, prepare)?;
    assert_eq!(
        (prepared.workflows_checked, prepared.receipts_checked),
        (1, 1)
    );
    assert!(!prepared.activated);
    assert!(RedbStore::open(destination).is_err());
    let activated = convert(
        &config,
        ConversionOperation::Activate {
            destination,
            source_digest: &prepared.source_database_blake3,
            destination_digest: &prepared.destination_database_blake3,
        },
    )?;
    assert!(activated.activated);
    assert!(original.path().join(INSPECTION_MARKER).is_file());
    assert!(matches!(
        RedbStore::open(original.path()),
        Err(PersistenceError::Storage { class: StorageFailureClass::Corruption, message })
        if message.contains("inspection-only generation")
    ));
    assert!(convert(&config, prepare).is_err());
    assert_eq!(fs::read(&source_file)?, bytes);
    let store = RedbStore::open(destination)?;
    conversion::tests::check_adopted_history(&store, &source.workflow, source.generation)?;
    check_format(
        store.database(),
        schema::STORAGE_SCHEMA_VERSION,
        schema::INTERNAL_DOCUMENT_FORMAT_VERSION,
        false,
    )?;
    assert_eq!(store.workflow_receipt("actor", "create")?, Some(receipt));
    Ok(())
}

#[test]
fn physical_19_resumes_before_and_after_daemon_adoption_then_reuses_the_projection() -> TestResult {
    resume_inline(19)
}

#[test]
fn physical_20_resumes_without_repeating_the_inline_projection() -> TestResult {
    resume_inline(20)
}
