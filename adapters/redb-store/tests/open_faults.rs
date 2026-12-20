//! Process-style schema initialization and exact-current-format refusal tests.

use std::sync::Arc;

use milkdrift_persistence::{
    PersistenceError, StorageAdmin, StorageFailureClass, StorageSchemaCompatibility,
};
use milkdrift_redb_store::{FaultPoint, RedbStore, RedbStoreConfig};
use redb::{Database, MultimapTableDefinition, TableDefinition};
use tempfile::TempDir;

const DATABASE_FILENAME: &str = "milkdrift.redb";
const METADATA: TableDefinition<'static, &'static str, u64> =
    TableDefinition::new("milkdrift.v1.metadata");

fn assert_corruption<T: std::fmt::Debug>(result: Result<T, PersistenceError>) {
    assert!(
        matches!(
            &result,
            Err(PersistenceError::Storage {
                class: StorageFailureClass::Corruption,
                ..
            }) | Err(PersistenceError::Corruption(_))
        ),
        "expected corruption, got {result:?}"
    );
}

#[test]
fn a_guarded_database_cannot_acquire_a_writer_through_a_hard_link()
-> Result<(), Box<dyn std::error::Error>> {
    use milkdrift_redb_store::offline::{BackupProducer, OfflineStore};
    use std::fs;

    let parent = milkdrift_redb_store::testing::private_offline_directory()?;
    let source = parent.path().join("source");
    let backup = parent.path().join("backup");
    let other = parent.path().join("other");
    drop(RedbStore::open(&source)?);
    let manifest = OfflineStore::open(&source, parent.path())?.backup(
        &backup,
        parent.path(),
        BackupProducer {
            version: env!("CARGO_PKG_VERSION").into(),
            binary_digest: blake3::hash(b"open fault fixture").to_hex().to_string(),
            source_revision: "test".into(),
        },
    )?;
    let protected = backup.join(DATABASE_FILENAME);
    let before = fs::read(&protected)?;
    let modified = fs::metadata(&protected)?.modified()?;
    fs::create_dir(&other)?;
    let alias = other.join(DATABASE_FILENAME);
    fs::hard_link(&protected, &alias)?;
    // The guard is in the backup directory. Both names still denote the
    // same physical database, so neither can be an independent owner.
    assert_corruption(RedbStore::open(&other));
    assert!(OfflineStore::open(&backup, parent.path()).is_err());
    assert_eq!(fs::metadata(&protected)?.modified()?, modified);
    assert!(fs::read(&protected)? == before);

    fs::remove_file(alias)?;
    let verified = OfflineStore::verify_backup(&backup, parent.path())?;
    assert_eq!(
        verified.source_database_digest,
        manifest.source_database_digest
    );
    assert_corruption(RedbStore::open(&backup));
    drop(RedbStore::open(&source)?);
    Ok(())
}

#[test]
fn schema_initialization_faults_reopen_as_empty_or_fully_initialized()
-> Result<(), Box<dyn std::error::Error>> {
    for point in [
        FaultPoint::BeforeSchemaCommit,
        FaultPoint::AfterSchemaCommit,
    ] {
        let directory = TempDir::new()?;
        assert!(
            RedbStore::open_with_config(
                RedbStoreConfig::new(directory.path())
                    .with_fault_injector(Arc::new(FailOnce::new(point))),
            )
            .is_err()
        );

        let reopened = RedbStore::open(directory.path())?;
        assert_eq!(
            reopened.schema_info()?.compatibility,
            StorageSchemaCompatibility::Current
        );
    }
    Ok(())
}

#[test]
fn a_nonempty_partially_initialized_database_is_refused() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = TempDir::new()?;
    let database = Database::create(directory.path().join(DATABASE_FILENAME))?;
    let write = database.begin_write()?;
    {
        let _metadata = write.open_table(METADATA)?;
    }
    write.commit()?;
    drop(database);

    assert_corruption(RedbStore::open(directory.path()));
    Ok(())
}

#[test]
fn a_multimap_only_database_is_not_reinitialized() -> Result<(), Box<dyn std::error::Error>> {
    let directory = TempDir::new()?;
    let database = Database::create(directory.path().join(DATABASE_FILENAME))?;
    let write = database.begin_write()?;
    drop(write.open_multimap_table(MultimapTableDefinition::<u64, u64>::new("unexpected"))?);
    write.commit()?;
    drop(database);

    assert_corruption(RedbStore::open(directory.path()));
    let database = Database::open(directory.path().join(DATABASE_FILENAME))?;
    let read = database.begin_read()?;
    assert_eq!(read.list_tables()?.count(), 0);
    assert_eq!(read.list_multimap_tables()?.count(), 1);
    Ok(())
}

#[test]
fn older_and_future_internal_document_formats_are_refused_without_migration()
-> Result<(), Box<dyn std::error::Error>> {
    for found in [
        16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 34,
    ] {
        let directory = TempDir::new()?;
        drop(RedbStore::open(directory.path())?);

        let database = Database::open(directory.path().join(DATABASE_FILENAME))?;
        let write = database.begin_write()?;
        {
            let mut metadata = write.open_table(METADATA)?;
            metadata.insert("internal_document_format_version", found)?;
        }
        write.commit()?;
        drop(database);

        let path = directory.path().join(DATABASE_FILENAME);
        let before = std::fs::read(&path)?;
        let modified = std::fs::metadata(&path)?.modified()?;

        assert!(matches!(
            RedbStore::open(directory.path()),
            Err(PersistenceError::UnsupportedVersion {
                document: "redb internal document envelope",
                found: observed,
                supported: 33,
            }) if u64::from(observed) == found
        ));
        assert_eq!(std::fs::read(&path)?, before);
        assert_eq!(std::fs::metadata(&path)?.modified()?, modified);
    }
    Ok(())
}

#[path = "support/fault.rs"]
mod fault;
use fault::FailOnce;
