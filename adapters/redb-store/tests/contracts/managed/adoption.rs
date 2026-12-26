//! An entered editor still owns its generation when the stopped copy is activated.
use super::*;
use milkdrift_blueprint::{WorkflowAccount, WorkflowLimits};
use milkdrift_persistence::WorkflowLoad;
use milkdrift_redb_store::{
    offline::{ConversionOperation, LegacyCopy},
    testing::private_offline_directory,
};

fn enter_writer(
    store: &RedbStore,
    workflow: &WorkflowId,
    descriptor: &CapabilityDescriptor,
) -> TestResult<String> {
    let mut start = reservation(store, workflow, "writer", descriptor)?;
    let limits = WorkflowLimits::default();
    start.snapshot.document = json!({
        "schema_version": 7, "limits": limits, "spending_currency": null,
        "account": WorkflowAccount::initial(&limits)?
    });
    start.snapshot.work_index = Some(json!({"open":["task-writer"]}));
    start.snapshot.unentered_output_bytes = 1024;
    start.snapshot.load = Some(WorkflowLoad {
        rows: 1,
        reservations: 1,
        bytes: WorkflowLoad::RELEASE_BYTES,
        ..WorkflowLoad::default()
    });
    let fact = start
        .snapshot
        .managed_executions
        .first()
        .ok_or("missing writer")?;
    let id = managed_use_id(&fact.invocation);
    store.commit_workflow(start)?;
    enter(store, workflow, "writer", &id, 1)?;
    Ok(id)
}

#[test]
fn physical_47_keeps_the_entered_editor_and_blocks_new_writers() -> TestResult {
    let source = private_offline_directory()?;
    let scratch = private_offline_directory()?;
    let destination = &scratch.path().join("converted");
    let store = RedbStore::open(source.path())?;
    let descriptor = setup(&store)?;
    let workflow = WorkflowId::new("editor")?;
    let id = enter_writer(&store, &workflow, &descriptor)?;
    let before = store.workflow(&workflow)?.ok_or("missing workflow")?;
    let usage = store.managed_use(&id)?.ok_or("missing editor")?;
    assert_eq!((usage.binding.generation, usage.claim), (1, 1));
    assert_eq!(usage.editing, [name("working")?]);
    assert!(matches!(usage.phase, ManagedUsePhase::Entered { .. }));
    let installation = store.managed_installation(&usage.binding.installation)?;
    store.verify_managed_integrity()?;
    drop(store);

    // This manual workflow and schema-three inventory have the same layout
    // in physical 47. Only the two format markers differ in the stopped fixture.
    let path = source.path().join("milkdrift.redb");
    {
        let db = Database::open(&path)?;
        let write = db.begin_write()?;
        let metadata = TableDefinition::<&str, u64>::new("milkdrift.v1.metadata");
        for key in ["storage_schema_version", "internal_document_format_version"] {
            let mut table = write.open_table(metadata)?;
            assert_eq!(table.insert(key, 47)?.ok_or("missing format")?.value(), 48);
        }
        write.commit()?;
    }
    let bytes = std::fs::read(&path)?;
    let config = RedbStoreConfig::new(source.path());
    let unexpected =
        || PersistenceError::Corruption("unexpected projection of a format 47 editor".into());
    let convert = |operation| {
        LegacyCopy::convert_tasks(
            &config,
            scratch.path(),
            operation,
            |_| Err(unexpected()),
            |_, _| Err(unexpected()),
            |_, _, _| Err(unexpected()),
            |_, snapshot| {
                assert_eq!(snapshot, before);
                Ok(())
            },
        )
    };
    let prepared = convert(ConversionOperation::Prepare { destination })?;
    assert_eq!(prepared.workflows_checked, 1);
    assert_eq!(std::fs::read(&path)?, bytes);
    assert!(
        convert(ConversionOperation::Activate {
            destination,
            source_digest: &prepared.source_database_blake3,
            destination_digest: &prepared.destination_database_blake3,
        })?
        .activated
    );
    assert_eq!(std::fs::read(&path)?, bytes);

    let converted = RedbStore::open(destination)?;
    assert_eq!(
        converted.managed_installation(&usage.binding.installation)?,
        installation
    );
    assert_eq!(converted.managed_use(&id)?, Some(usage));
    assert!(converted.release_managed_use(&id, 1).is_err());
    let other = reservation(
        &converted,
        &WorkflowId::new("other")?,
        "another",
        &descriptor,
    )?;
    assert!(matches!(
        converted.commit_workflow(other),
        Err(PersistenceError::Storage {
            class: StorageFailureClass::OwnerBusy,
            ..
        })
    ));
    converted.verify_managed_integrity()?;
    Ok(())
}
