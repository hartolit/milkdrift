//! Metadata adoption runs on a guarded offline copy and never on the source.
#![cfg(feature = "test-admin")]

use milkdrift_blueprint::WorkflowId;
use milkdrift_capability::PeerId;
use milkdrift_persistence::{
    PeerExecutionStore, PersistenceError, TimestampMillis, WorkflowCommandAcceptance,
    WorkflowCommit, WorkflowSnapshot, WorkflowStore,
};
use milkdrift_redb_store::{
    FaultPoint, RedbStore, RedbStoreConfig,
    offline::{INSPECTION_MARKER, LegacyCopy},
    testing::private_offline_directory,
};
use redb::{Database, ReadableTable, TableDefinition};
use std::path::Path;

const METADATA: TableDefinition<'static, &'static str, u64> =
    TableDefinition::new("milkdrift.v1.metadata");
const DAEMON_METADATA: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new("milkdrift.v1.daemon.metadata");
const DAEMON_RECEIPTS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new("milkdrift.v1.daemon.rename_receipts");

fn task_commit() -> Result<WorkflowCommit, Box<dyn std::error::Error>> {
    Ok(WorkflowCommit {
        project_id: None,
        project_guard: None,
        method_activation: None,
        released_pins: Default::default(),
        lineage_changes: Default::default(),
        input_bindings: Vec::new(),
        task_rows: Default::default(),
        expected_generation: None,
        snapshot: WorkflowSnapshot {
            load: None,
            work_index: None,
            input_heads: Default::default(),
            task_bytes: 0,
            workflow: WorkflowId::new("workflow:preserved")?,
            generation: 1,
            title: "Preserved task".into(),
            description: "Retained across metadata adoption".into(),
            owner_actor: "alice".into(),
            updated_at: TimestampMillis::new(1),
            document: serde_json::json!({"frozen_input":"preserve these exact bytes"}),
            entered_invocations: Vec::new(),
            managed_executions: Vec::new(),
            activity: Default::default(),
            unentered_output_bytes: 0,
            open_outputs: Default::default(),
            reserved_bytes: 0,
            reserved_receipts: 0,
        },
        command: Some(WorkflowCommandAcceptance {
            actor: "alice".into(),
            key: "original-command".into(),
            reserved_action: None,
            canonical_request: serde_json::to_vec(&serde_json::json!({"task":"original"}))?,
            result: serde_json::json!({"workflow":"workflow:preserved"}),
        }),
    })
}

fn create_previous(root: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let store = RedbStore::open(root)?;
    store.bind_serving_host(&PeerId::new("host:original")?)?;
    store.commit_workflow(task_commit()?)?;
    drop(store);
    let db = Database::open(root.join("milkdrift.redb"))?;
    let write = db.begin_write()?;
    for table in [
        "milkdrift.v1.methods.catalog",
        "milkdrift.v1.methods.operations",
        "milkdrift.v1.methods.activations",
        "milkdrift.v1.methods.origins",
        "milkdrift.v1.projects.registrations",
        "milkdrift.v1.projects.operations",
        "milkdrift.v1.projects.workflow_associations",
        "milkdrift.v2.tasks.headers",
        "milkdrift.v2.tasks.proofs",
        "milkdrift.v2.tasks.rows",
        "milkdrift.v2.tasks.inputs",
        "milkdrift.v2.tasks.facts",
        "milkdrift.v2.tasks.settlements",
        "milkdrift.v2.tasks.decisions",
        "milkdrift.v2.tasks.admissions",
        "milkdrift.v2.tasks.references",
        "milkdrift.v2.tasks.input_pins",
        "milkdrift.v2.tasks.wakes",
        "milkdrift.v2.tasks.closed_lineages",
        "milkdrift.v2.tasks.storage_approvals",
        "milkdrift.v2.tasks.expired",
        "milkdrift.v2.tasks.retention",
        "milkdrift.v2.tasks.expiry_queue",
    ] {
        assert!(write.delete_table(TableDefinition::<&str, &[u8]>::new(table))?);
    }
    assert!(write.delete_table(DAEMON_METADATA)?);
    assert!(write.delete_table(DAEMON_RECEIPTS)?);
    write
        .open_table(METADATA)?
        .insert("storage_schema_version", 19)?;
    write
        .open_table(METADATA)?
        .insert("internal_document_format_version", 22)?;
    write
        .open_table(METADATA)?
        .remove("active_workflow_check")?;
    write.commit()?;
    assert_eq!(db.begin_read()?.list_tables()?.count(), 44);
    Ok(())
}

type TaskBytes = Vec<(String, Vec<(String, Vec<u8>)>)>;

fn task_bytes(root: &Path) -> Result<TaskBytes, Box<dyn std::error::Error>> {
    let db = Database::open(root.join("milkdrift.redb"))?;
    let read = db.begin_read()?;
    let mut result = Vec::new();
    for name in [
        "milkdrift.v1.tasks.workflows",
        "milkdrift.v1.tasks.receipts",
        "milkdrift.v1.tasks.accounting",
        "milkdrift.v1.tasks.output_usage",
    ] {
        let table = read.open_table(TableDefinition::<&str, &[u8]>::new(name))?;
        let mut rows = Vec::new();
        for row in table.iter()? {
            let (key, value) = row?;
            rows.push((key.value().to_owned(), value.value().to_vec()));
        }
        result.push((name.to_owned(), rows));
    }
    for name in [
        "milkdrift.v1.tasks.action_owners",
        "milkdrift.v1.serving.host_identity",
    ] {
        let mut rows = Vec::new();
        for row in read
            .open_table(TableDefinition::<&str, &str>::new(name))?
            .iter()?
        {
            let (key, value) = row?;
            rows.push((key.value().to_owned(), value.value().as_bytes().to_vec()));
        }
        result.push((name.to_owned(), rows));
    }
    Ok(result)
}

#[test]
fn adoption_is_exclusive_and_preserves_task_bytes_receipts_and_source()
-> Result<(), Box<dyn std::error::Error>> {
    let parent = private_offline_directory()?;
    let root = tempfile::tempdir()?;
    create_previous(root.path())?;
    let before = task_bytes(root.path())?;
    let path = root.path().join("milkdrift.redb");
    let bytes = std::fs::read(&path)?;
    let modified = std::fs::metadata(&path)?.modified()?;
    let dest = parent.path().join("copy");
    let config = RedbStoreConfig::new(root.path());
    assert!(RedbStore::open(root.path()).is_err());
    let copy = LegacyCopy::stage(&config, &dest)?;
    assert_eq!(copy.source_digest(), blake3::hash(&bytes).to_hex().as_str());
    assert!(LegacyCopy::stage(&config, &parent.path().join("conflict")).is_err());
    drop(copy);
    assert_eq!(std::fs::read(&path)?, bytes);
    assert_eq!(std::fs::metadata(&path)?.modified()?, modified);
    assert_eq!(task_bytes(&dest)?, before);
    assert!(LegacyCopy::stage(&config, &dest).is_err());
    assert!(RedbStore::open(&dest).is_err());
    let db = Database::open(dest.join("milkdrift.redb"))?;
    let read = db.begin_read()?;
    assert_eq!(read.list_tables()?.count(), 46);
    assert_eq!(
        read.open_table(METADATA)?
            .get("storage_schema_version")?
            .ok_or("missing marker")?
            .value(),
        20
    );
    Ok(())
}

#[test]
fn interrupted_adoption_is_wholly_old_or_new_and_both_copies_remain_guarded()
-> Result<(), Box<dyn std::error::Error>> {
    let parent = private_offline_directory()?;
    for point in [
        FaultPoint::BeforeDaemonSchemaAdoptionCommit,
        FaultPoint::AfterDaemonSchemaAdoptionCommit,
    ] {
        let root = tempfile::tempdir()?;
        create_previous(root.path())?;
        let before = task_bytes(root.path())?;
        let path = root.path().join("milkdrift.redb");
        let bytes = std::fs::read(&path)?;
        let dest = parent.path().join(format!("{point:?}"));
        let config = RedbStoreConfig::new(root.path())
            .with_fault_injector(std::sync::Arc::new(fault::FailOnce::new(point)));
        assert!(LegacyCopy::stage(&config, &dest).is_err());
        assert_eq!(std::fs::read(&path)?, bytes);
        assert!(RedbStore::open(&dest).is_err());
        assert_eq!(task_bytes(&dest)?, before);
        let db = Database::open(dest.join("milkdrift.redb"))?;
        let read = db.begin_read()?;
        let expected = if point == FaultPoint::BeforeDaemonSchemaAdoptionCommit {
            (19, 44)
        } else {
            (20, 46)
        };
        assert_eq!(
            read.open_table(METADATA)?
                .get("storage_schema_version")?
                .ok_or("missing marker")?
                .value(),
            expected.0
        );
        assert_eq!(read.list_tables()?.count(), expected.1);
        let retry = parent.path().join(format!("retry-{point:?}"));
        drop(LegacyCopy::stage(
            &RedbStoreConfig::new(root.path()),
            &retry,
        )?);
        assert_eq!(task_bytes(&retry)?, before);
    }
    Ok(())
}

#[test]
fn unknown_and_mismatched_store_markers_never_authorize_adoption()
-> Result<(), Box<dyn std::error::Error>> {
    // Keep an otherwise readable table inventory. A table error would not
    // demonstrate that the stopped reader checked both format markers.
    for (physical, internal) in [
        (18, 20),
        (19, 19),
        (20, 20),
        (21, 21),
        (22, 22),
        (23, 23),
        (24, 24),
        (25, 22),
        (46, 47),
        (47, 46),
        (47, 48),
        (48, 47),
        (49, 49),
    ] {
        let parent = private_offline_directory()?;
        let root = parent.path().join("source");
        let dest = parent.path().join("copy");
        let path = root.join("milkdrift.redb");
        RedbStore::open(&root)?.commit_workflow(task_commit()?)?;
        let db = Database::open(&path)?;
        let write = db.begin_write()?;
        {
            let mut metadata = write.open_table(METADATA)?;
            metadata.insert("storage_schema_version", physical)?;
            metadata.insert("internal_document_format_version", internal)?;
        }
        write.commit()?;
        drop(db);
        let original = std::fs::read(&path)?;
        let modified = std::fs::metadata(&path)?.modified()?;
        assert!(RedbStore::open(&root).is_err());
        let refusal = LegacyCopy::stage(&RedbStoreConfig::new(&root), &dest)
            .err()
            .ok_or("unexpectedly accepted unsupported source")?;
        let expected = match physical {
            19 | 20 => Some(22),
            25..=47 => Some(physical),
            _ => None,
        };
        match (&refusal, expected) {
            (PersistenceError::InvalidDocument(message), None) => {
                assert!(message.contains("offline conversion requires physical"));
            }
            (
                PersistenceError::UnsupportedVersion {
                    document,
                    found,
                    supported,
                },
                Some(version),
            ) => {
                assert_eq!(*document, "redb internal document envelope");
                assert_eq!(u64::from(*found), internal);
                assert_eq!(u64::from(*supported), version);
            }
            _ => return Err(format!("wrong refusal for {physical}/{internal}: {refusal}").into()),
        }
        assert!(std::fs::read(&path)? == original);
        assert_eq!(std::fs::metadata(&path)?.modified()?, modified);
        assert!(!root.join(INSPECTION_MARKER).try_exists()?);
        assert!(dest.join(INSPECTION_MARKER).is_file());
        assert!(RedbStore::open(&dest).is_err());
    }
    Ok(())
}

#[test]
fn malformed_previous_tables_or_accounting_are_refused_before_source_writes()
-> Result<(), Box<dyn std::error::Error>> {
    let parent = private_offline_directory()?;
    for mutation in [
        "extra",
        "partial-adoption",
        "missing",
        "wrong-type",
        "accounting",
        "extra-account",
        "old-document",
    ] {
        let root = tempfile::tempdir()?;
        create_previous(root.path())?;
        let path = root.path().join("milkdrift.redb");
        let db = Database::open(&path)?;
        let write = db.begin_write()?;
        match mutation {
            "extra" => {
                drop(write.open_table(TableDefinition::<&str, u64>::new("unexpected"))?);
            }
            "partial-adoption" => {
                drop(write.open_table(DAEMON_METADATA)?);
            }
            "missing" => {
                assert!(write.delete_table(TableDefinition::<&str, &[u8]>::new(
                    "milkdrift.v1.tasks.workflows"
                ))?);
            }
            "wrong-type" => {
                assert!(write.delete_table(TableDefinition::<&str, &[u8]>::new(
                    "milkdrift.v1.tasks.workflows"
                ))?);
                drop(write.open_table(TableDefinition::<u64, u64>::new(
                    "milkdrift.v1.tasks.workflows",
                ))?);
            }
            "accounting" => {
                write
                    .open_table(TableDefinition::<&str, &[u8]>::new(
                        "milkdrift.v1.tasks.accounting",
                    ))?
                    .insert("global", b"invalid".as_slice())?;
            }
            "extra-account" => {
                let mut accounts = write.open_table(TableDefinition::<&str, &[u8]>::new(
                    "milkdrift.v1.tasks.accounting",
                ))?;
                let bytes = accounts
                    .get("global")?
                    .ok_or("missing account")?
                    .value()
                    .to_vec();
                accounts.insert("shadow", bytes.as_slice())?;
            }
            "old-document" => {
                write
                    .open_table(METADATA)?
                    .insert("internal_document_format_version", 21)?;
            }
            _ => return Err("unknown mutation".into()),
        }
        write.commit()?;
        drop(db);
        let bytes = std::fs::read(&path)?;
        let modified = std::fs::metadata(&path)?.modified()?;
        assert!(RedbStore::open(root.path()).is_err(), "accepted {mutation}");
        assert!(
            LegacyCopy::stage(
                &RedbStoreConfig::new(root.path()),
                &parent.path().join(mutation)
            )
            .is_err(),
            "copied {mutation}"
        );
        assert_eq!(std::fs::read(&path)?, bytes, "modified {mutation}");
        assert_eq!(std::fs::metadata(&path)?.modified()?, modified);
    }
    Ok(())
}

#[path = "support/fault.rs"]
mod fault;
