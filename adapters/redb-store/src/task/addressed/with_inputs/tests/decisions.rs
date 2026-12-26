use super::*;
use crate::{
    offline::ConversionOperation,
    schema::{TASK_DECISIONS, TASK_SETTLEMENTS},
};
use milkdrift_persistence::{
    WorkflowAdmissionSelection::One, WorkflowCommandReceipt, WorkflowCommitOutcome,
};

const KEY: &str = "model:actions:waiting:plan";

#[test]
fn physical_42_preserves_steering_and_receipts_without_backfilling_an_entered_peer() -> TestResult {
    let source = private_test_directory()?;
    let scratch = private_test_directory()?;
    let path = source.path().join(DATABASE_FILENAME);
    let mut document = current_document()?;
    let fields = document.as_object_mut().ok_or("missing workflow")?;
    fields.insert("schema_version".into(), json!(8));
    fields.insert("steering".into(), json!({"direction":"redirect"}));
    fields.insert(
        "recent_acceptances".into(),
        json!([{"actor":"actor","key":"create","generation":1}]),
    );
    let mut remote = task();
    remote
        .pointer_mut("/frozen/dispatch")
        .and_then(Value::as_object_mut)
        .ok_or("missing dispatch")?
        .insert(
            "resolution".into(),
            json!({"peer":"server","descriptor_revision":7}),
        );
    let store = RedbStore::open(source.path())?;
    let saved = create_with_document(&store, &remote, &document)?;
    let receipt = store
        .workflow_receipt("actor", "create")?
        .ok_or("missing control receipt")?;
    drop(store);
    previous_format(&Database::open(&path)?, 42)?;
    let config = RedbStoreConfig::new(source.path());
    let original = std::fs::read(&path)?;
    let (_, workflows, receipts) = LegacyCopy::inspect_tasks(
        &config,
        scratch.path(),
        |_| Err(error::corruption("unexpected inline reader")),
        |_, _| Err(error::corruption("unexpected input cutover")),
        |_, snapshot, physical| {
            assert_eq!(physical, 42);
            assert_eq!(snapshot, saved);
            Ok(projected(&snapshot, snapshot.work_index.clone()))
        },
        |reader, snapshot| {
            assert_eq!(snapshot, saved);
            assert_eq!(
                reader.workflow_receipt("actor", "create")?.as_ref(),
                Some(&receipt)
            );
            let page = reader.workflow_tasks(&snapshot.workflow, snapshot.generation, None, 1)?;
            assert_eq!(page.items.first().map(|(_, row)| row), Some(&remote));
            Ok(())
        },
    )?;
    assert_eq!((workflows, receipts), (1, 2));
    assert_eq!(std::fs::read(&path)?, original);
    Ok(())
}

#[test]
fn physical_42_refuses_a_later_unfinished_handoff() -> TestResult {
    let source = private_test_directory()?;
    let scratch = private_test_directory()?;
    let path = source.path().join(DATABASE_FILENAME);
    let mut remote = task();
    *remote
        .pointer_mut("/frozen/reports")
        .ok_or("missing reports")? = json!([]);
    remote
        .pointer_mut("/frozen/dispatch")
        .and_then(Value::as_object_mut)
        .ok_or("missing dispatch")?
        .insert(
            "resolution".into(),
            json!({"peer":"server","descriptor_revision":7}),
        );
    create_with_document(
        &RedbStore::open(source.path())?,
        &remote,
        &current_document()?,
    )?;
    previous_format(&Database::open(&path)?, 42)?;
    let config = RedbStoreConfig::new(source.path());
    let original = std::fs::read(&path)?;
    let rejected = inspect(&config, scratch.path(), |_, _| Ok(()));
    assert!(
        matches!(&rejected, Err(PersistenceError::Storage {
        class: StorageFailureClass::Corruption, message
    }) if message.contains("historical peer evidence")),
        "{rejected:?}"
    );
    assert_eq!(std::fs::read(&path)?, original);
    Ok(())
}

#[test]
fn physical_41_keeps_a_pause_manual_and_rejects_later_control_fields() -> TestResult {
    let source = private_test_directory()?;
    let scratch = private_test_directory()?;
    let path = source.path().join(DATABASE_FILENAME);
    let mut document = current_document()?;
    document.as_object_mut().ok_or("missing workflow")?.insert(
        "pause".into(),
        json!({"generation":1, "question":"Review before continuing?"}),
    );
    let saved = create_with_document(&RedbStore::open(source.path())?, &task(), &document)?;
    previous_format(&Database::open(&path)?, 41)?;
    let config = RedbStoreConfig::new(source.path());
    let original = std::fs::read(&path)?;
    assert!(matches!(
        RedbStore::open(source.path()),
        Err(PersistenceError::UnsupportedVersion {
            found: 41,
            supported: 48,
            ..
        })
    ));
    let (_, workflows, receipts) = inspect(&config, scratch.path(), |_, converted| {
        assert_eq!(converted, saved);
        assert!(converted.document.get("steering").is_none());
        assert!(converted.document.get("recent_acceptances").is_none());
        Ok(())
    })?;
    assert_eq!((workflows, receipts), (1, 2));
    assert_eq!(std::fs::read(&path)?, original);

    for (field, value) in [
        ("steering", json!({"direction":"redirect"})),
        ("steering", Value::Null),
        ("recent_acceptances", json!([])),
        (
            "recent_acceptances",
            json!([{"actor":"actor","key":"edit","generation":2}]),
        ),
    ] {
        let mut changed = saved.clone();
        changed
            .document
            .as_object_mut()
            .ok_or("missing workflow")?
            .insert(field.into(), value);
        let db = Database::open(&path)?;
        let write = db.begin_write()?;
        write.open_table(TASK_WORKFLOWS)?.insert(
            saved.workflow.as_str(),
            json::encode(&changed, "task workflow")?.as_slice(),
        )?;
        write.commit()?;
        drop(db);
        let before = std::fs::read(&path)?;
        assert!(matches!(inspect(&config, scratch.path(), |_, _| Ok(())),
            Err(PersistenceError::Storage { class: StorageFailureClass::Corruption, message })
                if message.contains("unexpected steering")));
        assert_eq!(std::fs::read(&path)?, before);
    }
    Ok(())
}

fn accepted() -> Value {
    json!({
        "status":"accepted", "expected_generation":3, "receipt_key":KEY,
        "response":{"identity":"proposal", "digest":"b".repeat(64), "size_bytes":128},
        "aliases":{"measure":"trace"}, "reason":null, "repair_allowed":false
    })
}

fn legacy(status: &str) -> Value {
    json!({
        "status":status, "expected_generation":3, "receipt_key":null, "response":null,
        "aliases":{}, "reason":null, "repair_allowed":false
    })
}

// Use the unchanged task and receipt writers. Only the stopped fixture gets
// the physical 29 envelope, where every proposal was still inline.
fn source(root: &Path) -> TestResult<(WorkflowSnapshot, WorkflowCommandReceipt, Vec<u8>)> {
    let mut snapshot = create(root)?;
    let store = RedbStore::open(root)?;
    for generation in 3..=5 {
        snapshot.generation = generation;
        snapshot.updated_at = TimestampMillis::new(generation);
        snapshot.activity.task_count = if generation == 3 { 4 } else { 5 };
        let mut task_rows = BTreeMap::new();
        let added: &[&str] = match generation {
            3 => &["plan", "held", "reviewed"],
            4 => &["trace"],
            _ => &[],
        };
        for id in added {
            task_rows.insert(TaskId::new(*id)?, json!({"id":id}));
        }
        let command = (generation == 4).then(|| WorkflowCommandAcceptance {
            actor: "actor".into(),
            key: KEY.into(),
            reserved_action: None,
            canonical_request: br#"{"alias":"measure"}"#.to_vec(),
            result: json!({"workflow_id":"waiting", "generation":4, "aliases":{"measure":"trace"}}),
        });
        store.commit_workflow(WorkflowCommit {
            project_id: None,
            project_guard: None,
            method_activation: None,
            released_pins: Default::default(),
            lineage_changes: Default::default(),
            snapshot: snapshot.clone(),
            task_rows,
            command,
            input_bindings: vec![],
            expected_generation: generation.checked_sub(1),
        })?;
    }
    let receipt = store
        .workflow_receipt("actor", KEY)?
        .ok_or("lost acceptance")?;
    let mut original = store.workflow(&snapshot.workflow)?.ok_or("lost workflow")?;
    drop(store);
    let db = Database::open(root.join(DATABASE_FILENAME))?;
    previous_format(&db, 29)?;
    original.load = None;
    original.document = json!({
        "schema_version":6,
        "limits":crate::task::conversion::tests::limits(),
        "spending_currency":null,
        "pause":{"generation":5,"question":"Review the trace?"},
        "finish_when_settled":true,
        "admissions":{"plan":accepted(), "held":legacy("pending"), "reviewed":legacy("dismissed")}
    });
    let write = db.begin_write()?;
    let key = original.workflow.as_str();
    let settlements = write
        .open_table(TASK_SETTLEMENTS)?
        .get(key)?
        .ok_or("lost settlement index")?
        .value()
        .to_vec();
    let bytes = json::encode(&original, "task workflow")?;
    let old_len = write
        .open_table(TASK_WORKFLOWS)?
        .insert(key, bytes.as_slice())?
        .ok_or("missing source")?
        .value()
        .len();
    let mut accounts = write.open_table(TASK_ACCOUNTING)?;
    let mut totals: Accounting = json::decode(
        accounts.get("global")?.ok_or("missing accounting")?.value(),
        "task accounting",
    )?;
    totals.history_bytes = replace(totals.history_bytes, old_len as u64, bytes.len() as u64)?;
    accounts.insert(
        "global",
        json::encode(&totals, "task accounting")?.as_slice(),
    )?;
    drop(accounts);
    write.commit()?;
    Ok((original, receipt, settlements))
}

#[test]
fn physical_29_resume_requires_the_observed_decisions_and_keeps_the_earlier_receipt() -> TestResult
{
    let root = private_test_directory()?;
    let scratch = private_test_directory()?;
    let destination = &scratch.path().join("converted");
    let target = destination.join(DATABASE_FILENAME);
    let (original, receipt, settlements) = source(root.path())?;
    let mut upgraded = original.clone();
    upgraded.load = Some(ENTERED);
    upgraded
        .document
        .as_object_mut()
        .ok_or("missing source document")?
        .extend(
            current_document()?
                .as_object()
                .ok_or("missing current document")?
                .clone(),
        );
    let source_bytes = std::fs::read(root.path().join(DATABASE_FILENAME))?;
    let workflow = &original.workflow;
    let child = TaskId::new("trace")?;
    let plan = TaskId::new("plan")?;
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
            |_, snapshot, _| {
                assert_eq!(snapshot.document, original.document);
                Ok(projected(&snapshot, original.work_index.clone()))
            },
            |reader, snapshot| {
                assert_eq!(snapshot.generation, 5);
                assert_eq!(
                    snapshot.document.get("admissions"),
                    Some(&json!({"held":legacy("pending")}))
                );
                assert_eq!(
                    reader.workflow_receipt("actor", KEY)?.as_ref(),
                    Some(&receipt)
                );
                assert_eq!(
                    reader.workflow_admissions(workflow, 5, One(&child))?,
                    BTreeMap::from([(plan.clone(), accepted())])
                );
                Ok(())
            },
        )
    };
    assert!(
        matches!(convert(prepare), Err(PersistenceError::Corruption(message))
        if message == "injected conversion interruption")
    );

    // The receipt is from generation four. There must be no reconstructed
    // history before the observation at generation five.
    let address = "7:waiting:00000000000000000005:plan";
    let saved = {
        let db = Database::open(&target)?;
        let write = db.begin_write()?;
        let mut decisions = write.open_table(TASK_DECISIONS)?;
        assert_eq!(decisions.len()?, 5); // Head, controls and three observations.
        let value = decisions
            .remove(address)?
            .ok_or("missing observation")?
            .value()
            .to_vec();
        let row: Value = serde_json::from_slice(&value)?;
        assert_eq!(row.pointer("/payload/observed"), Some(&json!(true)));
        assert_eq!(row.pointer("/payload/receipt"), Some(&Value::Null));
        assert_eq!(
            row.pointer("/payload/change/admission/value"),
            Some(&accepted())
        );
        drop(decisions);
        write.commit()?;
        value
    };
    let failed = convert(prepare);
    assert!(
        matches!(&failed, Err(PersistenceError::Storage {
        class: StorageFailureClass::Corruption, message
    }) if message.contains("workflow decisions")),
        "{failed:?}"
    );
    {
        let db = Database::open(&target)?;
        let read = db.begin_read()?;
        assert!(conversion::has_progress(&read)?);
        assert_eq!(
            read.open_table(METADATA)?
                .get(SCHEMA_VERSION_KEY)?
                .ok_or("missing format")?
                .value(),
            29
        );
        let write = db.begin_write()?;
        write
            .open_table(TASK_DECISIONS)?
            .insert(address, saved.as_slice())?;
        write.commit()?;
    }
    let prepared = convert(prepare)?;
    let active = convert(ConversionOperation::Activate {
        destination,
        source_digest: &prepared.source_database_blake3,
        destination_digest: &prepared.destination_database_blake3,
    })?;
    assert!(active.activated);
    assert_eq!(
        std::fs::read(root.path().join(DATABASE_FILENAME))?,
        source_bytes
    );
    let store = RedbStore::open(destination)?;
    let snapshot = store
        .workflow(workflow)?
        .ok_or("missing converted workflow")?;
    let read = store.database().begin_read()?;
    assert_eq!(
        crate::task::decisions::check_backfill(&read, &snapshot)?,
        upgraded
    );
    assert_eq!(
        read.open_table(TASK_SETTLEMENTS)?
            .get(workflow.as_str())?
            .ok_or("lost acknowledgment state")?
            .value(),
        settlements
    );
    let usage = store.workflow_storage_usage()?;
    assert_eq!(receipt.generation, 4);
    assert_eq!(
        store.commit_workflow(WorkflowCommit {
            project_id: None,
            project_guard: None,
            method_activation: None,
            released_pins: Default::default(),
            lineage_changes: Default::default(),
            snapshot,
            expected_generation: Some(3),
            command: Some(receipt.acceptance.clone()),
            task_rows: BTreeMap::new(),
            input_bindings: vec![],
        })?,
        WorkflowCommitOutcome::Replay(receipt)
    );
    assert_eq!(store.workflow_storage_usage()?, usage);
    Ok(())
}
