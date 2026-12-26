//! An overwritten upload is still retained by its own accepted binding.
use super::*;
use crate::{offline::ConversionOperation, schema::TASK_INPUT_PINS};
use milkdrift_persistence::WorkflowDependency;

fn upload(id: &str) -> WorkflowInputBinding {
    WorkflowInputBinding {
        name: "notes".into(),
        value: TaskInputValue::TextFile {
            name: "notes.txt".into(),
            text: "same".into(),
            digest: format!("b3_{}", blake3::hash(b"same")),
            source_artifact: Some(id.into()),
        },
    }
}

fn seed_uploads(root: &Path) -> TestResult<WorkflowSnapshot> {
    let mut snapshot = create(root)?;
    let store = RedbStore::open(root)?;
    let id = TaskId::new("review")?;
    let task = json!({
        "id":id,"version":1,"previous_definitions":[],"state":"queued","frozen":null,"result":null,
        "definition":{"inputs":{"optional":{"kind":"supplied","name":"notes","optional":true}}}
    });
    snapshot.generation = 3;
    snapshot.updated_at = TimestampMillis::new(3);
    snapshot.activity.task_count = 2;
    snapshot.task_bytes = 0;
    snapshot.input_heads.clear();
    let input_bindings = vec![upload("first"), upload("second"), upload("first")];
    let command = WorkflowCommandAcceptance {
        actor: "actor".into(),
        key: "uploads".into(),
        reserved_action: None,
        canonical_request: serde_json::to_vec(&json!(input_bindings))?,
        result: json!({"generation":3}),
    };
    store.commit_workflow(WorkflowCommit {
        project_id: None,
        project_guard: None,
        method_activation: None,
        released_pins: Default::default(),
        lineage_changes: Default::default(),
        snapshot: snapshot.clone(),
        expected_generation: Some(2),
        command: Some(command),
        task_rows: BTreeMap::from([(id, task)]),
        input_bindings,
    })?;
    store
        .workflow(&snapshot.workflow)?
        .ok_or_else(|| "lost inputs".into())
}

#[test]
fn physical_30_reconstructs_superseded_uploads_and_checks_them_on_resume() -> TestResult {
    let root = private_test_directory()?;
    let scratch = private_test_directory()?;
    let destination = &scratch.path().join("converted");
    let mut snapshot = seed_uploads(root.path())?;
    snapshot.document = current_document()?;
    let file = root.path().join(DATABASE_FILENAME);
    previous_format(&Database::open(&file)?, 30)?;
    let original = std::fs::read(&file)?;
    let mut config = RedbStoreConfig::new(root.path());
    config.faults = Arc::new(Interrupt(FaultPoint::AfterWorkIndexCommit));
    let convert = |operation: ConversionOperation<'_>| {
        LegacyCopy::convert_tasks(
            &config,
            scratch.path(),
            operation,
            |_| Err(error::corruption("unexpected inline projection")),
            |_, _| Err(error::corruption("unexpected input cutover")),
            |_, prior, _| Ok(projected(&prior, snapshot.work_index.clone())),
            |reader, current| {
                assert_eq!(current, snapshot);
                let values = reader.workflow_inputs(&current.workflow, 3)?;
                assert_eq!(values.get("notes"), Some(&upload("first").value));
                Ok(())
            },
        )
    };
    let prepare = ConversionOperation::Prepare { destination };
    assert!(
        matches!(convert(prepare),Err(PersistenceError::Corruption(message)) if message=="injected conversion interruption")
    );
    let target = destination.join(DATABASE_FILENAME);
    let key = {
        let db = Database::open(&target)?;
        let write = db.begin_write()?;
        let mut table = write.open_table(TASK_INPUT_PINS)?;
        assert_eq!(table.len()?, 3);
        let key = table
            .iter()?
            .find_map(|row| {
                let (key, value) = row.ok()?;
                (value.value() == b"second").then(|| key.value().to_owned())
            })
            .ok_or("lost intermediate binding")?;
        assert!(table.remove(key.as_str())?.is_some());
        drop(table);
        write.commit()?;
        key
    };
    assert!(
        matches!(convert(prepare),Err(PersistenceError::Storage {class:StorageFailureClass::Corruption,message}) if message.contains("supplied artifact link"))
    );
    {
        let db = Database::open(&target)?;
        let write = db.begin_write()?;
        write
            .open_table(TASK_INPUT_PINS)?
            .insert(key.as_str(), b"second".as_slice())?;
        write.commit()?;
    }
    let report = convert(prepare)?;
    let activated = convert(ConversionOperation::Activate {
        destination,
        source_digest: &report.source_database_blake3,
        destination_digest: &report.destination_database_blake3,
    })?;
    assert!(activated.activated);
    assert_eq!(std::fs::read(file)?, original);
    let store = RedbStore::open(destination)?;
    assert_eq!(
        store.workflow_dependents(
            &snapshot.workflow,
            3,
            WorkflowDependency::Input("notes"),
            None,
            1
        )?,
        [TaskId::new("review")?]
    );
    assert_eq!(
        store
            .database()
            .begin_read()?
            .open_table(TASK_INPUT_PINS)?
            .len()?,
        3
    );
    Ok(())
}
