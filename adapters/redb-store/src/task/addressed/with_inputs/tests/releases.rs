use super::*;
use crate::{offline::ConversionOperation, schema::TASK_SETTLEMENTS};
use milkdrift_persistence::{AttemptId, WorkflowSettlement};

// Keep the original entered draft open. Only this stopped, unentered
// dispatch needs an idempotent release after upgrading from physical 28.
fn stopped(root: &Path, format: u64) -> TestResult<(WorkflowSettlement, Vec<u8>)> {
    let mut snapshot = create(root)?;
    let item = WorkflowSettlement {
        workflow: snapshot.workflow.clone(),
        task: TaskId::new("stopped")?,
        attempt: AttemptId::new("stopped-attempt")?,
        invocation: InvocationId::new("stopped-call")?,
    };
    let row = json!({
        "id":item.task, "version":1, "definition":{}, "previous_definitions":[],
        "state":"stopped", "stop_requested":true, "started_at":3, "ended_at":3, "result":null,
        "frozen":{
            "accepted_generation":3, "definition":{}, "inputs":{}, "entered":false, "reports":[],
            "dispatch":{"run":item.workflow, "node":item.task, "attempt":item.attempt,
                "request":{"invocation":item.invocation}, "entry_authorization":{}}
        }
    });
    snapshot.generation = 3;
    snapshot.updated_at = TimestampMillis::new(3);
    snapshot.activity.task_count = 2;
    snapshot.task_bytes = 0;
    snapshot.input_heads.clear();
    let store = RedbStore::open(root)?;
    store.commit_workflow(WorkflowCommit {
        project_id: None,
        project_guard: None,
        method_activation: None,
        released_pins: Default::default(),
        lineage_changes: Default::default(),
        expected_generation: Some(2),
        snapshot,
        task_rows: BTreeMap::from([(item.task.clone(), row)]),
        input_bindings: vec![],
        command: None,
    })?;
    // Capture a valid empty row for this same workflow and generation.
    // Physical 28 loses the acknowledgment. Physical 29 already has it.
    store.acknowledge_workflow_settlement(&item)?;
    let empty = store
        .database()
        .begin_read()?
        .open_table(TASK_SETTLEMENTS)?
        .get(item.workflow.as_str())?
        .ok_or("lost empty index")?
        .value()
        .to_vec();
    drop(store);
    previous_format(&Database::open(root.join(DATABASE_FILENAME))?, format)?;
    Ok((item, empty))
}

#[test]
fn physical_28_resume_requires_the_exact_settled_dispatch_until_release() -> TestResult {
    let root = private_test_directory()?;
    let scratch = private_test_directory()?;
    let destination = &scratch.path().join("converted");
    let target = destination.join(DATABASE_FILENAME);
    let (item, empty) = stopped(root.path(), 28)?;
    let mut config = RedbStoreConfig::new(root.path());
    config.faults = Arc::new(Interrupt(FaultPoint::AfterWorkIndexCommit));
    let prepare = ConversionOperation::Prepare { destination };
    let convert = |operation: ConversionOperation<'_>| {
        LegacyCopy::convert_tasks(
            &config,
            scratch.path(),
            operation,
            |_| Err(error::corruption("unexpected inline projection")),
            |_, _| Err(error::corruption("unexpected input cutover")),
            |_, prior, _| Ok(projected(&prior, Some(json!({"open":["draft"]})))),
            |_, snapshot| {
                assert_eq!(snapshot.generation, 3);
                assert_eq!(snapshot.work_index, Some(json!({"open":["draft"]})));
                Ok(())
            },
        )
    };
    assert!(
        matches!(convert(prepare), Err(PersistenceError::Corruption(message))
        if message == "injected conversion interruption")
    );

    let pending = {
        let db = Database::open(&target)?;
        let write = db.begin_write()?;
        let saved = write
            .open_table(TASK_SETTLEMENTS)?
            .remove(item.workflow.as_str())?
            .ok_or("missing staged release")?
            .value()
            .to_vec();
        write.commit()?;
        saved
    };
    // Both absence and a checksummed but incomplete row must fail before
    // publishing the final format. Restore the original row for the next retry.
    for replacement in [empty, pending] {
        let result = convert(prepare);
        assert!(
            matches!(&result,
            Err(PersistenceError::Storage { class: StorageFailureClass::Corruption, message })
            if message.contains("settlement index")),
            "{result:?}"
        );
        let db = Database::open(&target)?;
        let read = db.begin_read()?;
        assert!(conversion::has_progress(&read)?);
        assert_eq!(
            read.open_table(METADATA)?
                .get(SCHEMA_VERSION_KEY)?
                .ok_or("lost format")?
                .value(),
            28
        );
        let write = db.begin_write()?;
        write
            .open_table(TASK_SETTLEMENTS)?
            .insert(item.workflow.as_str(), replacement.as_slice())?;
        write.commit()?;
    }

    let prepared = convert(prepare)?;
    let active = convert(ConversionOperation::Activate {
        destination,
        source_digest: &prepared.source_database_blake3,
        destination_digest: &prepared.destination_database_blake3,
    })?;
    assert!(active.activated);
    let store = RedbStore::open(destination)?;
    assert_eq!(
        store.workflow_settlements(&item.workflow, 3, None, 2)?,
        std::slice::from_ref(&item)
    );
    store.acknowledge_workflow_settlement(&item)?;
    let usage = store.workflow_storage_usage()?;
    drop(store);
    let store = RedbStore::open(destination)?;
    assert!(
        store
            .workflow_settlements(&item.workflow, 3, None, 1)?
            .is_empty()
    );
    store.acknowledge_workflow_settlement(&item)?;
    assert_eq!(store.workflow_storage_usage()?, usage);
    Ok(())
}

#[test]
fn physical_29_keeps_an_acknowledged_release_closed_through_activation() -> TestResult {
    let root = private_test_directory()?;
    let scratch = private_test_directory()?;
    let destination = &scratch.path().join("converted");
    let (item, empty) = stopped(root.path(), 29)?;
    let config = RedbStoreConfig::new(root.path());
    let convert = |operation: ConversionOperation<'_>| {
        LegacyCopy::convert_tasks(
            &config,
            scratch.path(),
            operation,
            |_| Err(error::corruption("unexpected inline projection")),
            |_, _| Err(error::corruption("unexpected input cutover")),
            |_, prior, _| Ok(projected(&prior, Some(json!({"open":["draft"]})))),
            |reader, snapshot| {
                let tasks = reader.workflow_tasks(&snapshot.workflow, 3, None, 2)?;
                assert!(tasks.items.iter().any(
                    |(id, row)| id == &item.task && row.get("state") == Some(&json!("stopped"))
                ));
                Ok(())
            },
        )
    };
    let prepared = convert(ConversionOperation::Prepare { destination })?;
    let active = convert(ConversionOperation::Activate {
        destination,
        source_digest: &prepared.source_database_blake3,
        destination_digest: &prepared.destination_database_blake3,
    })?;
    assert!(active.activated);
    let store = RedbStore::open(destination)?;
    assert!(
        store
            .workflow_settlements(&item.workflow, 3, None, 2)?
            .is_empty()
    );
    assert_eq!(
        store
            .database()
            .begin_read()?
            .open_table(TASK_SETTLEMENTS)?
            .get(item.workflow.as_str())?
            .ok_or("lost acknowledgment")?
            .value(),
        empty
    );
    Ok(())
}
