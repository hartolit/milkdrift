//! Physical membership and conversion checks bypass the host filesystem durability boundary.
use milkdrift_persistence::{PersistenceError, StorageFailureClass};
use redb::{Database, MultimapTableDefinition, TableDefinition, TableHandle as _};
use std::path::Path;
use tempfile::TempDir;
const DATABASE_FILENAME: &str = "schema.redb";

fn initialize(path: &Path) -> Result<Database, Box<dyn std::error::Error>> {
    let db = Database::create(path.join(DATABASE_FILENAME))?;
    let write = db.begin_write()?;
    super::initialize_tables(&write)?;
    write.commit()?;
    super::validate_tables(&db.begin_read()?)?;
    Ok(db)
}

fn validate(path: &Path) -> Result<(), PersistenceError> {
    let db = Database::open(path.join(DATABASE_FILENAME)).map_err(crate::error::database)?;
    super::validate_tables(&db.begin_read().map_err(crate::error::redb)?)
}

fn assert_corruption(result: Result<(), PersistenceError>) {
    assert!(
        matches!(
            &result,
            Err(PersistenceError::Storage {
                class: StorageFailureClass::Corruption,
                ..
            })
        ),
        "expected corruption, got {result:?}"
    );
}
#[test]
fn every_initialized_table_is_required_and_type_checked_on_reopen()
-> Result<(), Box<dyn std::error::Error>> {
    let baseline = TempDir::new()?;
    drop(initialize(baseline.path())?);
    let database = Database::open(baseline.path().join(DATABASE_FILENAME))?;
    let names: Vec<_> = database
        .begin_read()?
        .list_tables()?
        .map(|table| table.name().to_owned())
        .collect();
    // Independent physical-format expectation, never generated from the declaration macro.
    assert_eq!(names.len(), 69);
    drop(database);
    for name in names {
        for malformed in [false, true] {
            let directory = TempDir::new()?;
            drop(initialize(directory.path())?);
            let database = Database::open(directory.path().join(DATABASE_FILENAME))?;
            let write = database.begin_write()?;
            let table = write
                .list_tables()?
                .find(|table| table.name() == name)
                .ok_or("table absent from initialization")?;
            assert!(write.delete_table(table)?);
            if malformed {
                // No supported table uses this key/value pair.
                drop(write.open_table(TableDefinition::<u128, u128>::new(&name))?);
            }
            write.commit()?;
            drop(database);
            assert_corruption(validate(directory.path()));
        }
    }
    Ok(())
}

#[test]
fn extra_physical_tables_are_refused_without_repair() -> Result<(), Box<dyn std::error::Error>> {
    for multimap in [false, true] {
        let directory = TempDir::new()?;
        drop(initialize(directory.path())?);
        let database = Database::open(directory.path().join(DATABASE_FILENAME))?;
        let write = database.begin_write()?;
        if multimap {
            drop(
                write
                    .open_multimap_table(MultimapTableDefinition::<u64, u64>::new("unexpected"))?,
            );
        } else {
            drop(write.open_table(TableDefinition::<u64, u64>::new("unexpected"))?);
        }
        write.commit()?;
        drop(database);
        assert_corruption(validate(directory.path()));
        let database = Database::open(directory.path().join(DATABASE_FILENAME))?;
        let read = database.begin_read()?;
        assert_eq!(read.list_tables()?.count(), 69 + usize::from(!multimap));
        assert_eq!(read.list_multimap_tables()?.count(), usize::from(multimap));
    }
    Ok(())
}

fn digest(db: &Database) -> Result<super::Preserved, Box<dyn std::error::Error>> {
    Ok(super::preserved_digest(
        &db.begin_read()?,
        super::ConversionSource::InlineTasks,
    )?)
}

#[test]
fn retention_digest_includes_task_facts_and_storage_approvals_only_when_present_at_cutover()
-> Result<(), Box<dyn std::error::Error>> {
    use super::ConversionSource::{
        WithAssessments, WithClosedLineages, WithExpiryQueue, WithFacts, WithInputs, WithMethods,
        WithProjects, WithRetention, WithStorageApprovals,
    };
    let directory = TempDir::new()?;
    let db = initialize(directory.path())?;
    let digest = |format| -> Result<_, Box<dyn std::error::Error>> {
        Ok(super::preserved_digest(&db.begin_read()?, format)?)
    };
    for (table, earlier, introduced) in [
        (super::TASK_ROWS, WithInputs, WithFacts),
        (super::TASK_FACTS, WithInputs, WithFacts),
        (
            super::TASK_STORAGE_APPROVALS,
            WithClosedLineages,
            WithStorageApprovals,
        ),
        (super::TASK_EXPIRED, WithStorageApprovals, WithRetention),
        (super::TASK_WORKFLOWS, WithRetention, WithExpiryQueue),
        (super::TASK_ACCOUNTING, WithRetention, WithExpiryQueue),
        (super::TASK_HEADERS, WithRetention, WithExpiryQueue),
        (super::TASK_RETENTION, WithRetention, WithExpiryQueue),
        (super::TASK_EXPIRY_QUEUE, WithRetention, WithExpiryQueue),
        (super::PROJECTS, WithAssessments, WithProjects),
        (super::PROJECT_OPERATIONS, WithAssessments, WithProjects),
        (super::WORKFLOW_PROJECTS, WithAssessments, WithProjects),
        (super::METHOD_CATALOG, WithProjects, WithMethods),
        (super::METHOD_OPERATIONS, WithProjects, WithMethods),
        (super::METHOD_ACTIVATIONS, WithProjects, WithMethods),
        (super::METHOD_ORIGINS, WithProjects, WithMethods),
    ] {
        let projected = digest(earlier)?;
        let preserved = digest(introduced)?;
        let write = db.begin_write()?;
        write
            .open_table(table)?
            .insert("task", b"evidence".as_slice())?;
        write.commit()?;
        assert_eq!(digest(earlier)?, projected);
        assert_ne!(digest(introduced)?, preserved);
    }
    Ok(())
}

#[test]
fn stopped_table_sets_require_each_addition_and_refuse_it_before_introduction()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TempDir::new()?;
    let db = initialize(directory.path())?;
    // Walk the supported sources backwards. Check each partial family too.
    let mut latest = 48;
    for (first, previous, tables) in [
        (46, 45, &super::METHOD_TABLES[..]),
        (45, 44, &super::PROJECT_TABLES[..]),
        (41, 40, &[super::TASK_EXPIRY_QUEUE][..]),
        (40, 39, &[super::TASK_EXPIRED, super::TASK_RETENTION][..]),
        (39, 38, &[super::TASK_STORAGE_APPROVALS][..]),
        (38, 37, &[super::TASK_CLOSED_LINEAGES][..]),
        (35, 34, &[super::TASK_WAKES][..]),
        (
            31,
            30,
            &[super::TASK_REFERENCES, super::TASK_INPUT_PINS][..],
        ),
        (30, 29, &[super::TASK_DECISIONS, super::TASK_ADMISSIONS][..]),
        (29, 28, &[super::TASK_SETTLEMENTS][..]),
        (27, 26, &[super::TASK_FACTS][..]),
        (26, 25, &[super::TASK_INPUTS][..]),
        (
            25,
            20,
            &[super::TASK_HEADERS, super::TASK_ROWS, super::TASK_PROOFS][..],
        ),
        (
            20,
            19,
            &[super::DAEMON_METADATA, super::DAEMON_RENAME_RECEIPTS][..],
        ),
    ] {
        for version in first..=latest {
            super::validate_table_membership(&db.begin_read()?, version)?;
        }
        for table in tables {
            assert_corruption(super::validate_table_membership(
                &db.begin_read()?,
                previous,
            ));
            let write = db.begin_write()?;
            assert!(write.delete_table(*table)?);
            write.commit()?;
            assert_corruption(super::validate_table_membership(&db.begin_read()?, first));
        }
        for table in tables {
            let write = db.begin_write()?;
            drop(write.open_table(*table)?);
            write.commit()?;
            assert_corruption(super::validate_table_membership(
                &db.begin_read()?,
                previous,
            ));
            let write = db.begin_write()?;
            assert!(write.delete_table(*table)?);
            write.commit()?;
        }
        latest = previous;
    }
    super::validate_table_membership(&db.begin_read()?, 19)?;
    Ok(())
}

#[test]
fn conversion_digest_allows_rewritten_workflow_rows_account_and_format()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TempDir::new()?;
    let db = initialize(directory.path())?;
    let projections = [
        super::TASK_HEADERS,
        super::TASK_ROWS,
        super::TASK_PROOFS,
        super::TASK_INPUTS,
        super::TASK_FACTS,
        super::TASK_SETTLEMENTS,
        super::TASK_WAKES,
        super::TASK_CLOSED_LINEAGES,
        super::TASK_STORAGE_APPROVALS,
        super::TASK_EXPIRED,
        super::TASK_RETENTION,
        super::TASK_EXPIRY_QUEUE,
        super::TASK_ADMISSIONS,
        super::TASK_DECISIONS,
        super::TASK_REFERENCES,
        super::TASK_INPUT_PINS,
    ];
    let write = db.begin_write()?;
    for table in projections {
        assert!(write.delete_table(table)?);
    }
    {
        let mut metadata = write.open_table(super::METADATA)?;
        metadata.insert(super::SCHEMA_VERSION_KEY, 20)?;
        metadata.remove(super::ACTIVE_WORKFLOW_CHECK_KEY)?;
        metadata.insert(super::INTERNAL_DOCUMENT_FORMAT_VERSION_KEY, 22)?;
        metadata.insert(super::CLOCK_WATERMARK_UNIX_MS_KEY, 55)?;
    }
    write
        .open_table(super::TASK_ACCOUNTING)?
        .insert("global", b"before".as_slice())?;
    write
        .open_table(super::TASK_WORKFLOWS)?
        .insert("workflow", b"inline".as_slice())?;
    write.commit()?;
    let before = digest(&db)?;

    let write = db.begin_write()?;
    for table in projections {
        write
            .open_table(table)?
            .insert("row", b"projection".as_slice())?;
    }
    {
        let mut metadata = write.open_table(super::METADATA)?;
        metadata.insert(super::SCHEMA_VERSION_KEY, super::STORAGE_SCHEMA_VERSION)?;
        metadata.insert(super::ACTIVE_WORKFLOW_CHECK_KEY, 1)?;
        metadata.insert(
            super::INTERNAL_DOCUMENT_FORMAT_VERSION_KEY,
            super::INTERNAL_DOCUMENT_FORMAT_VERSION,
        )?;
    }
    write
        .open_table(super::TASK_ACCOUNTING)?
        .insert("global", b"after".as_slice())?;
    write
        .open_table(super::TASK_WORKFLOWS)?
        .insert("workflow", b"addressed".as_slice())?;
    write.commit()?;
    drop(db);
    let reopened = Database::open(directory.path().join(DATABASE_FILENAME))?;
    assert_eq!(digest(&reopened)?, before);
    Ok(())
}

fn check_row<K: redb::Key, V: redb::Value>(
    db: &Database,
    table: TableDefinition<'_, K, V>,
    key: K::SelfType<'_>,
    original: V::SelfType<'_>,
    changed: V::SelfType<'_>,
) -> Result<(), Box<dyn std::error::Error>> {
    let empty = digest(db)?;
    let write = db.begin_write()?;
    write.open_table(table)?.insert(&key, original)?;
    write.commit()?;
    let first = digest(db)?;
    assert_ne!(first, empty, "ignored insertion into {table}");

    let write = db.begin_write()?;
    write.open_table(table)?.insert(&key, changed)?;
    write.commit()?;
    let second = digest(db)?;
    assert_ne!(second, first, "ignored replacement in {table}");

    let write = db.begin_write()?;
    write.open_table(table)?.remove(&key)?;
    write.commit()?;
    let removed = digest(db)?;
    assert_ne!(removed, second, "ignored deletion from {table}");
    assert_eq!(removed, empty);
    Ok(())
}

#[test]
fn conversion_digest_tracks_retained_rows_and_non_format_metadata()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TempDir::new()?;
    let db = initialize(directory.path())?;
    for table in [
        super::TASK_RECEIPTS,
        super::TASK_OUTPUT_USAGE,
        super::DAEMON_METADATA,
        super::DAEMON_RENAME_RECEIPTS,
        super::NATIVE_PATH_CLAIMS,
        super::MANAGED_INSTALLATIONS,
        super::PEER_EXECUTIONS,
        super::ARTIFACT_METADATA,
        super::WORKSPACE_USAGE,
    ] {
        // A format key outside the metadata table must still participate.
        check_row(&db, table, super::SCHEMA_VERSION_KEY, b"one", b"two")?;
    }
    for table in [
        super::TASK_ACTION_OWNERS,
        super::SERVING_HOST_IDENTITY,
        super::MANAGED_USES,
    ] {
        check_row(&db, table, "id", "alice", "carol")?;
    }
    for key in [
        super::CLOCK_WATERMARK_UNIX_MS_KEY,
        super::SECURITY_AUDIT_COUNT_KEY,
        "another_counter",
    ] {
        check_row(&db, super::METADATA, key, 1, 2)?;
    }
    check_row(&db, super::SECURITY_AUDIT, 1, b"one", b"two")?;
    check_row(&db, super::MANAGED_RECEIPTS, b"\xff", b"one", b"two")?;
    check_row(&db, super::PEER_ACTIVE_CLAIMS, b"\x00", "one", "two")?;
    check_row(&db, super::ARTIFACT_DELETE_GUARDS, b"\x00", 0, 1)?;
    check_row(&db, super::PEER_EXECUTION_LOCATIONS, "id", 1, 2)?;
    Ok(())
}

#[test]
fn conversion_digest_binds_each_value_to_its_key_and_table()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TempDir::new()?;
    let db = initialize(directory.path())?;
    let write = db.begin_write()?;
    {
        let mut owners = write.open_table(super::TASK_ACTION_OWNERS)?;
        owners.insert("a", "bc")?;
        owners.insert("d", "ef")?;
    }
    write.commit()?;
    let initial = digest(&db)?;
    let write = db.begin_write()?;
    {
        let mut owners = write.open_table(super::TASK_ACTION_OWNERS)?;
        owners.insert("a", "ef")?;
        owners.insert("d", "bc")?;
    }
    write.commit()?;
    assert_ne!(digest(&db)?, initial);

    // Both rows still concatenate to "abcdef" without key and value framing.
    let write = db.begin_write()?;
    {
        let mut owners = write.open_table(super::TASK_ACTION_OWNERS)?;
        owners.remove("a")?;
        owners.insert("ab", "c")?;
        owners.insert("d", "ef")?;
    }
    write.commit()?;
    let shifted = digest(&db)?;
    assert_ne!(shifted, initial);

    let write = db.begin_write()?;
    write.open_table(super::TASK_ACTION_OWNERS)?.remove("d")?;
    write.open_table(super::MANAGED_USES)?.insert("d", "ef")?;
    write.commit()?;
    assert_ne!(digest(&db)?, shifted);
    Ok(())
}
