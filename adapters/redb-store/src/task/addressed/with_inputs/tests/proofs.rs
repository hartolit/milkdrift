//! A closed invocation disappears from the current workflow, but keeps
//! exactly the same durable proof through conversion, resume and later edits.
use super::*;
use crate::{offline::ConversionOperation, task::proofs};

const KEY: &str = "7:waitingentered";

fn settle(root: &Path) -> TestResult<WorkflowSnapshot> {
    let mut snapshot = create(root)?;
    let mut stopped = task();
    *stopped.get_mut("state").ok_or("missing state")? = "stopped".into();
    *stopped.get_mut("ended_at").ok_or("missing end time")? = 3.into();
    snapshot.generation = 3;
    snapshot.updated_at = TimestampMillis::new(3);
    snapshot.task_bytes = 0;
    snapshot.input_heads.clear();
    snapshot.open_outputs.clear();
    snapshot.entered_invocations.clear();
    snapshot.work_index = Some(json!({"open":[]}));
    let store = RedbStore::open(root)?;
    store.commit_workflow(WorkflowCommit {
        expected_generation: Some(2),
        snapshot: snapshot.clone(),
        task_rows: BTreeMap::from([(TaskId::new("draft")?, stopped)]),
        input_bindings: vec![],
        command: None,
    })?;
    store
        .workflow(&snapshot.workflow)?
        .ok_or_else(|| "lost closed task".into())
}

fn prior_envelope(db: &Database, snapshot: &WorkflowSnapshot) -> TestResult<Vec<u8>> {
    let read = db.begin_read()?;
    let original = proofs::expand(&read, snapshot)?;
    assert_eq!(
        original.entered_invocations,
        [InvocationId::new("entered")?]
    );
    let bytes = json::encode(&original, "task workflow")?;
    let write = db.begin_write()?;
    let old_len = write
        .open_table(TASK_WORKFLOWS)?
        .insert(snapshot.workflow.as_str(), bytes.as_slice())?
        .ok_or("lost workflow")?
        .value()
        .len();
    let mut accounts = write.open_table(TASK_ACCOUNTING)?;
    let mut totals: Accounting = json::decode(
        accounts.get("global")?.ok_or("no balance")?.value(),
        "task accounting",
    )?;
    totals.history_bytes = replace(totals.history_bytes, old_len as u64, bytes.len() as u64)?;
    accounts.insert(
        "global",
        json::encode(&totals, "task accounting")?.as_slice(),
    )?;
    drop(accounts);
    write.commit()?;
    let proof = read
        .open_table(TASK_PROOFS)?
        .get(KEY)?
        .ok_or("missing proof")?
        .value()
        .to_vec();
    previous_format(db, 31)?;
    Ok(proof)
}

#[test]
fn physical_31_cannot_resume_without_the_original_closed_proof() -> TestResult {
    let root = private_test_directory()?;
    let scratch = private_test_directory()?;
    let destination = &scratch.path().join("converted");
    let file = root.path().join(DATABASE_FILENAME);
    let mut snapshot = settle(root.path())?;
    let proof = prior_envelope(&Database::open(&file)?, &snapshot)?;
    let original = std::fs::read(&file)?;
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
            |_, prior| {
                assert_eq!(prior.entered_invocations.len(), 1);
                Ok(snapshot.work_index.clone())
            },
            |_, current| {
                assert_eq!(current, snapshot);
                assert!(current.entered_invocations.is_empty());
                Ok(())
            },
        )
    };
    assert!(
        matches!(convert(prepare),Err(PersistenceError::Corruption(message)) if message=="injected conversion interruption")
    );
    let target = destination.join(DATABASE_FILENAME);
    {
        let db = Database::open(&target)?;
        let write = db.begin_write()?;
        let removed = write
            .open_table(TASK_PROOFS)?
            .remove(KEY)?
            .ok_or("lost proof")?
            .value()
            .to_vec();
        assert_eq!(removed, proof);
        write.commit()?;
    }
    assert!(matches!(
        convert(prepare),
        Err(PersistenceError::Storage {
            class: StorageFailureClass::Corruption,
            ..
        })
    ));
    {
        let db = Database::open(&target)?;
        let write = db.begin_write()?;
        write
            .open_table(TASK_PROOFS)?
            .insert(KEY, proof.as_slice())?;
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
    snapshot.generation = 4;
    snapshot.updated_at = TimestampMillis::new(4);
    snapshot.title = "Reviewed".into();
    snapshot.task_bytes = 0;
    snapshot.input_heads.clear();
    store.commit_workflow(WorkflowCommit {
        snapshot: snapshot.clone(),
        expected_generation: Some(3),
        task_rows: BTreeMap::new(),
        input_bindings: vec![],
        command: None,
    })?;
    let current = store
        .workflow(&snapshot.workflow)?
        .ok_or("lost reviewed workflow")?;
    assert!(current.entered_invocations.is_empty());
    assert_eq!(current.title, "Reviewed");
    let read = store.database().begin_read()?;
    assert_eq!(
        read.open_table(TASK_PROOFS)?
            .get(KEY)?
            .ok_or("lost proof")?
            .value(),
        proof
    );
    Ok(())
}
