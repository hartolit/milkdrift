//! A stopped physical 40 store can already have compact evidence. Check
//! the entry proof and closed count separately from its retained sibling.
use super::*;
use crate::{
    offline::ConversionOperation,
    schema::{TASK_EXPIRED, TASK_EXPIRY_QUEUE, TASK_RETENTION},
    task::{addressed::tests::prior_policy, collection, expiry_queue},
};
use milkdrift_persistence::{WorkflowExpiryCandidate, WorkflowExpiryProjection};

fn compact(
    candidate: WorkflowExpiryCandidate,
) -> Result<Option<WorkflowExpiryProjection>, PersistenceError> {
    let WorkflowExpiryCandidate {
        mut snapshot,
        task,
        document,
        cutoff,
        expired_at,
    } = candidate;
    assert_eq!(snapshot.generation, 3);
    snapshot.generation = 4;
    snapshot.activity.task_count = 1;
    snapshot.activity.expired_tasks = 1;
    *snapshot
        .document
        .get_mut("generation")
        .ok_or_else(|| error::corruption("missing generation"))? = 4.into();
    snapshot.work_index = Some(json!([{"settled":{
        "count":1, "expired":1, "closed_roots":2, "closed_failures":1
    }}]));
    let digest = blake3::hash(&serde_json::to_vec(&document)?).to_string();
    let compact = json!({
        "id":task, "version":1, "created_at":1, "ended_at":3, "state":"failed",
        "required":false, "removed":false, "digest":digest, "generation":4,
        "cutoff":cutoff, "expired_at":expired_at, "reason":"retention",
        "start":{
            "attempt":"draft-start", "invocation":"entered", "accepted_generation":1,
            "entered":true, "started_at":2, "terminal":"failure", "charged_ms":12,
            "clock":{"started_at":2, "accounted_at":3, "maximum_ms":12}
        }
    });
    Ok(Some(WorkflowExpiryProjection { snapshot, compact }))
}

fn settle_and_compact(store: &RedbStore) -> TestResult<WorkflowSnapshot> {
    let draft = TaskId::new("draft")?;
    let sibling = TaskId::new("sibling")?;
    let mut row = task();
    for path in ["/definition", "/frozen/definition"] {
        row.pointer_mut(path)
            .and_then(Value::as_object_mut)
            .ok_or("missing definition")?
            .insert("required".into(), false.into());
    }
    let fields = row.as_object_mut().ok_or("missing task")?;
    fields.insert("created_at".into(), 1.into());
    fields.insert("started_at".into(), 2.into());
    fields.insert("removed".into(), false.into());
    let mut snapshot = create_with_document(store, &row, &current_document()?)?;
    let id = snapshot.workflow.clone();
    let terminal = json!({"status":"failure","outputs":[]});
    let fields = row.as_object_mut().ok_or("missing task")?;
    fields.insert("state".into(), "failed".into());
    fields.insert("ended_at".into(), 3.into());
    fields.insert(
        "result".into(),
        json!({"terminal":terminal,"outputs":{},"recorded_at":3}),
    );
    let start = fields
        .get_mut("frozen")
        .and_then(Value::as_object_mut)
        .ok_or("missing start")?;
    start.insert(
        "execution_duration".into(),
        json!({"started_at":2,"accounted_at":3,"maximum_ms":12}),
    );
    start
        .get_mut("reports")
        .and_then(Value::as_array_mut)
        .ok_or("missing reports")?
        .push(json!({
            "invocation":"entered", "sequence":2, "kind":{"type":"terminal","terminal":terminal}
        }));
    snapshot.generation = 3;
    snapshot.updated_at = TimestampMillis::new(4);
    snapshot
        .document
        .as_object_mut()
        .ok_or("missing workflow document")?
        .insert("generation".into(), 3.into());
    snapshot.activity.task_count = 2;
    snapshot.task_bytes = 0;
    snapshot.input_heads.clear();
    snapshot.open_outputs.clear();
    snapshot.entered_invocations.clear();
    snapshot.load = Some(Default::default());
    snapshot.work_index = Some(json!([{"settled":{
        "count":2, "closed_roots":2, "closed_failures":1
    }}]));
    store.commit_workflow(WorkflowCommit {
        expected_generation: Some(2),
        snapshot,
        lineage_changes: BTreeMap::from([(draft.clone(), Some(1)), (sibling.clone(), Some(0))]),
        task_rows: BTreeMap::from([
            (draft.clone(), row),
            (
                sibling,
                json!({
                    "id":"sibling", "version":1, "definition":{"required":false},
                    "previous_definitions":[], "state":"stopped", "created_at":1,
                    "ended_at":4, "removed":true, "frozen":null, "result":null
                }),
            ),
        ]),
        input_bindings: vec![],
        command: None,
    })?;
    let release = store
        .workflow_settlements(&id, 3, None, 1)?
        .pop()
        .ok_or("missing cleanup")?;
    store.acknowledge_workflow_settlement(&release)?;
    assert!(store.collect_workflow_task(&id, 3, &draft, compact)?);
    store
        .workflow(&id)?
        .ok_or_else(|| "missing workflow".into())
}

#[test]
fn physical_40_keeps_compact_entries_and_only_queues_remaining_detail_on_resume() -> TestResult {
    let source = private_test_directory()?;
    let scratch = private_test_directory()?;
    let destination = &scratch.path().join("converted");
    let path = source.path().join(DATABASE_FILENAME);
    let draft = TaskId::new("draft")?;
    let sibling = TaskId::new("sibling")?;
    let store = RedbStore::open(source.path())?;
    let saved = settle_and_compact(&store)?;
    let id = &saved.workflow;
    let compact = store
        .workflow_expired_task(id, 4, &draft)?
        .ok_or("missing compact entry")?;
    let usage = store.workflow_storage_usage()?;
    let charge = queue_charge(&store.database().begin_read()?)?;
    drop(store);
    let db = Database::open(&path)?;
    previous_format(&db, 40)?;
    let read = db.begin_read()?;
    let totals: Accounting = json::decode(
        read.open_table(TASK_ACCOUNTING)?
            .get("global")?
            .ok_or("missing account")?
            .value(),
        "task accounting",
    )?;
    assert!(charge > 0);
    assert_eq!(add(totals.history_bytes, charge)?, usage.history_bytes);
    drop(read);
    drop(db);
    let original = std::fs::read(&path)?;
    assert!(matches!(
        RedbStore::open(source.path()),
        Err(PersistenceError::UnsupportedVersion {
            found: 40,
            supported: 41,
            ..
        })
    ));
    let mut config = RedbStoreConfig::new(source.path());
    config.faults = Arc::new(Interrupt(FaultPoint::AfterWorkIndexCommit));
    let prepare = ConversionOperation::Prepare { destination };
    let convert = |operation: ConversionOperation<'_>, failures| {
        LegacyCopy::convert_tasks(
            &config,
            scratch.path(),
            operation,
            |_| Err(error::corruption("unexpected inline projection")),
            |_, _| Err(error::corruption("unexpected input projection")),
            |reader, prior, physical| {
                assert_eq!(physical, 40);
                assert_eq!(prior, saved);
                assert!(prior.entered_invocations.is_empty());
                assert_eq!(
                    reader.workflow_expired_task(id, 4, &draft)?.as_ref(),
                    Some(&compact)
                );
                assert_eq!(reader.workflow_closed_lineage(id, 4, &draft)?, 1);
                let mut upgrade = projected(&prior, prior.work_index.clone());
                upgrade.closed_lineages.insert(sibling.clone(), failures);
                Ok(upgrade)
            },
            |reader, current| {
                assert_eq!(current, saved);
                assert_eq!(
                    reader.workflow_expired_task(id, 4, &draft)?.as_ref(),
                    Some(&compact)
                );
                assert_eq!(reader.workflow_closed_lineage(id, 4, &sibling)?, 0);
                Ok(())
            },
        )
    };
    assert!(matches!(convert(prepare, 1),
        Err(PersistenceError::Storage { class: StorageFailureClass::Corruption, message })
            if message.contains("closed lineage")));
    assert!(matches!(convert(prepare, 0),
        Err(PersistenceError::Corruption(message)) if message == "injected conversion interruption"));

    // A valid parked position with the same charge still contradicts
    // the initial queue. Restore the exact row set after the refusal.
    let target = destination.join(DATABASE_FILENAME);
    let db = Database::open(&target)?;
    let read = db.begin_read()?;
    let selected =
        expiry_queue::select(&read, TimestampMillis::new(4), &[])?.ok_or("not queued")?;
    assert_eq!(selected.task, sibling);
    let write = db.begin_write()?;
    expiry_queue::advance(&write, &selected, true)?;
    write.commit()?;
    drop(read);
    drop(db);
    assert!(matches!(convert(prepare, 0),
        Err(PersistenceError::Storage { class: StorageFailureClass::Corruption, message })
            if message.contains("checkpoint")));
    let db = Database::open(&target)?;
    let write = db.begin_write()?;
    expiry_queue::rearm(&write, id, 4, &sibling)?;
    // Both periods are legal in physical 40. Only the exact source
    // policy may be replaced by the adoption transaction.
    prior_policy(&write, "awaiting_review")?;
    write.commit()?;
    drop(db);
    assert!(matches!(convert(prepare, 0),
        Err(PersistenceError::Storage { class: StorageFailureClass::Corruption, message })
            if message.contains("retention policy")));
    let db = Database::open(&target)?;
    assert!(conversion::has_progress(&db.begin_read()?)?);
    let write = db.begin_write()?;
    prior_policy(&write, "initial_thirty_days")?;
    write.commit()?;
    drop(db);

    let report = convert(prepare, 0)?;
    assert_eq!((report.workflows_checked, report.receipts_checked), (1, 2));
    let activated = convert(
        ConversionOperation::Activate {
            destination,
            source_digest: &report.source_database_blake3,
            destination_digest: &report.destination_database_blake3,
        },
        0,
    )?;
    assert!(activated.activated);
    assert_eq!(std::fs::read(&path)?, original);
    let store = RedbStore::open(destination)?;
    let read = store.database().begin_read()?;
    assert_eq!(collection::period_ms(&read)?, None);
    assert_eq!(expiry_queue::oldest(&read)?, Some(TimestampMillis::new(4)));
    assert_eq!(queue_charge(&read)?, charge);
    assert_eq!(read.open_table(TASK_EXPIRY_QUEUE)?.len()?, 5);
    assert_eq!(read.open_table(TASK_PROOFS)?.len()?, 1);
    assert!(read.open_table(TASK_EXPIRED)?.len()? > 1);
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert_eq!(store.workflow_expired_task(id, 4, &draft)?, Some(compact));
    assert_eq!(store.workflow_closed_lineage(id, 4, &draft)?, 1);
    resume::check_replay(&store)
}

#[test]
fn physical_40_only_accepts_the_two_historical_periods() -> TestResult {
    let source = private_test_directory()?;
    let scratch = private_test_directory()?;
    let path = source.path().join(DATABASE_FILENAME);
    drop(RedbStore::open(source.path())?);
    previous_format(&Database::open(&path)?, 40)?;
    let config = RedbStoreConfig::new(source.path());
    for (period, supported) in [
        (Some("initial_thirty_days"), true),
        (Some("awaiting_review"), true),
        (Some("unchecked"), false),
        (None, false),
    ] {
        let db = Database::open(&path)?;
        let write = db.begin_write()?;
        if let Some(period) = period {
            prior_policy(&write, period)?;
        } else {
            assert!(
                write
                    .open_table(TASK_RETENTION)?
                    .remove("policy")?
                    .is_some()
            );
        }
        write.commit()?;
        drop(db);
        let bytes = std::fs::read(&path)?;
        let checked = inspect(&config, scratch.path(), |_, _| Ok(()));
        assert_eq!(checked.is_ok(), supported, "{checked:?}");
        assert_eq!(std::fs::read(&path)?, bytes);
    }
    Ok(())
}

#[test]
fn fresh_queue_requires_both_metadata_rows_even_without_workflows() -> TestResult {
    for key in ["g", "gc"] {
        let root = private_test_directory()?;
        let store = RedbStore::open(root.path())?;
        let read = store.database().begin_read()?;
        assert_eq!(collection::period_ms(&read)?, Some(2_592_000_000));
        assert_eq!(expiry_queue::oldest(&read)?, None);
        assert_eq!(queue_charge(&read)?, 0);
        drop(read);
        let write = store.database().begin_write()?;
        assert!(write.open_table(TASK_EXPIRY_QUEUE)?.remove(key)?.is_some());
        write.commit()?;
        drop(store);
        let path = root.path().join(DATABASE_FILENAME);
        let bytes = std::fs::read(&path)?;
        assert!(matches!(
            RedbStore::open(root.path()),
            Err(PersistenceError::Storage {
                class: StorageFailureClass::Corruption,
                ..
            })
        ));
        assert_eq!(std::fs::read(&path)?, bytes);
    }
    Ok(())
}
