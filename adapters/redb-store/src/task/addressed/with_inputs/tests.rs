mod active;
mod assessment;
mod decisions;
mod lineages;
mod pins;
mod proofs;
mod releases;
mod resume;
mod retention;
use super::super::{
    convert_with_inputs,
    tests::{Interrupt, previous_format, queue_charge},
    with_facts,
};
use crate::task::conversion::tests::{ENTERED, current_document, prior_document, projected};
use crate::{
    RedbStore, RedbStoreConfig, error,
    fault::FaultPoint,
    json,
    offline::{LegacyCopy, private_test_directory},
    schema::{
        INTERNAL_DOCUMENT_FORMAT_VERSION_KEY, METADATA, SCHEMA_VERSION_KEY, TASK_ACCOUNTING,
        TASK_FACTS, TASK_HEADERS, TASK_INPUTS, TASK_PROOFS, TASK_RECEIPTS, TASK_ROWS,
        TASK_WORKFLOWS,
    },
    store::DATABASE_FILENAME,
    task::{Accounting, add, conversion, headers, replace, rows},
};
use milkdrift_blueprint::{TaskId, TaskInputValue, WorkflowId};
use milkdrift_capability::InvocationId;
use milkdrift_persistence::{
    PersistenceError, StorageFailureClass, TimestampMillis, WorkflowCommandAcceptance,
    WorkflowCommit, WorkflowInputBinding, WorkflowInputPosition, WorkflowReader, WorkflowSnapshot,
    WorkflowStore,
};
use redb::{Database, ReadableTable, ReadableTableMetadata, TableHandle as _};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, sync::Arc};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn task() -> Value {
    json!({
        "id":"draft", "state":"running","ended_at":null, "version":1, "definition":{"title":"First draft"},
        "previous_definitions":[], "result":null,
        "frozen":{
            "accepted_generation":1,
            "definition":{"title":"First draft"},
            "inputs":{"brief":{"kind":"text","text":"first"}},
            "dispatch":{"run":"waiting","node":"draft","attempt":"draft-start","entry_authorization":{}, "request":{"invocation":"entered"}},
            "entered":true,
            "reports":[{"invocation":"entered","sequence":1,"kind":{"type":"progress"}}]
        }
    })
}

fn binding(text: &str) -> WorkflowInputBinding {
    WorkflowInputBinding {
        name: "brief".into(),
        value: TaskInputValue::Text { text: text.into() },
    }
}

fn create(root: &Path) -> TestResult<WorkflowSnapshot> {
    create_with_task(&RedbStore::open(root)?, &task())
}

fn create_with_task(store: &RedbStore, entered: &Value) -> TestResult<WorkflowSnapshot> {
    create_with_document(store, entered, &prior_document())
}

fn create_with_document(
    store: &RedbStore,
    entered: &Value,
    document: &Value,
) -> TestResult<WorkflowSnapshot> {
    let workflow = WorkflowId::new("waiting")?;
    let invocation = InvocationId::new("entered")?;
    for (generation, key, bindings) in [
        (1, "create", vec![binding("first")]),
        (2, "edit", vec![binding("middle"), binding("last")]),
    ] {
        let mut task_rows = BTreeMap::new();
        let preparing = generation == 1;
        // Historical definitions precede enrollment. A reviewer's first
        // frozen start also needs the assessment granted by that edit.
        let mut document = document.clone();
        if preparing && let Some(fields) = document.as_object_mut() {
            fields.remove("steering");
            fields.remove("assessment");
        }
        {
            let mut row = entered.clone();
            if preparing && entered.pointer("/frozen/accepted_generation") == Some(&json!(2)) {
                *row.get_mut("state").ok_or("missing state")? = "queued".into();
                *row.get_mut("frozen").ok_or("missing start")? = Value::Null;
            } else if preparing {
                *row.get_mut("state").ok_or("missing state")? = "running".into();
                *row.pointer_mut("/frozen/entered").ok_or("missing entry")? = false.into();
                *row.pointer_mut("/frozen/reports")
                    .ok_or("missing reports")? = json!([]);
                *row.pointer_mut("/frozen/dispatch/entry_authorization")
                    .ok_or("missing preparation")? = json!({"prepared":true});
            }
            task_rows.insert(TaskId::new("draft")?, row);
        }
        store.commit_workflow(WorkflowCommit {
            project_id: None,
            project_guard: None,
            method_activation: None,
            released_pins: Default::default(),
            lineage_changes: Default::default(),
            expected_generation: (generation == 2).then_some(1),
            snapshot: WorkflowSnapshot {
                load: Some(if preparing {
                    Default::default()
                } else {
                    ENTERED
                }),
                work_index: Some(json!({"open":["draft"]})),
                workflow: workflow.clone(),
                generation,
                title: "Input history".into(),
                description: String::new(),
                owner_actor: "actor".into(),
                updated_at: TimestampMillis::new(generation),
                document,
                input_heads: BTreeMap::new(),
                activity: milkdrift_persistence::WorkflowActivity {
                    task_count: 1,
                    ..Default::default()
                },
                entered_invocations: if preparing {
                    vec![]
                } else {
                    vec![invocation.clone()]
                },
                managed_executions: vec![],
                task_bytes: 0,
                unentered_output_bytes: 0,
                open_outputs: if preparing {
                    BTreeMap::new()
                } else {
                    BTreeMap::from([(invocation.clone(), 32)])
                },
                reserved_bytes: 7,
                reserved_receipts: 1,
            },
            task_rows,
            command: Some(WorkflowCommandAcceptance {
                actor: "actor".into(),
                key: key.into(),
                reserved_action: None,
                canonical_request: serde_json::to_vec(&json!(bindings))?,
                result: json!({"generation":generation}),
            }),
            input_bindings: bindings,
        })?;
    }
    store
        .workflow(&workflow)?
        .ok_or_else(|| "missing workflow".into())
}

fn seed(root: &Path) -> TestResult {
    // The command, input and invocation tables have the same writers in 26.
    // The task row predates the second command and uses the old inline facts.
    let saved = create(root)?;
    let db = Database::open(root.join(DATABASE_FILENAME))?;
    let write = db.begin_write()?;
    for table in crate::schema::offline_additions(26) {
        assert!(write.delete_table(table)?);
    }
    let wakes = crate::task::wakes::check(&db.begin_read()?, &saved)?;
    assert!(write.delete_table(crate::schema::TASK_WAKES)?);
    let closed = crate::task::references::lineages::check(&db.begin_read()?, &saved)?;
    assert!(write.delete_table(crate::schema::TASK_CLOSED_LINEAGES)?);
    assert!(write.delete_table(crate::schema::TASK_STORAGE_APPROVALS)?);
    let pins = crate::task::retention::check(&db.begin_read()?, &saved)?;
    let queue = queue_charge(&db.begin_read()?)?;
    assert!(write.delete_table(crate::schema::TASK_EXPIRY_QUEUE)?);
    assert!(write.delete_table(crate::schema::TASK_EXPIRED)?);
    assert!(write.delete_table(crate::schema::TASK_RETENTION)?);
    let reference_bytes = crate::task::references::check(&db.begin_read()?, &saved)?;
    let decision_bytes = crate::task::decisions::check(&db.begin_read()?, &saved)?;
    assert!(write.delete_table(crate::schema::TASK_REFERENCES)?);
    assert!(write.delete_table(crate::schema::TASK_INPUT_PINS)?);
    assert!(write.delete_table(TASK_FACTS)?);
    assert!(write.delete_table(TASK_ROWS)?);
    let release_bytes = write
        .open_table(crate::schema::TASK_SETTLEMENTS)?
        .get(saved.workflow.as_str())?
        .ok_or("missing release index")?
        .value()
        .len();
    assert!(write.delete_table(crate::schema::TASK_DECISIONS)?);
    assert!(write.delete_table(crate::schema::TASK_ADMISSIONS)?);
    assert!(write.delete_table(crate::schema::TASK_SETTLEMENTS)?);
    for key in [SCHEMA_VERSION_KEY, INTERNAL_DOCUMENT_FORMAT_VERSION_KEY] {
        write.open_table(METADATA)?.insert(key, 26)?;
    }
    write
        .open_table(METADATA)?
        .remove(crate::schema::ACTIVE_WORKFLOW_CHECK_KEY)?;
    let mut snapshot = saved.clone();
    snapshot.load = None;
    snapshot.work_index = None;
    snapshot.generation = 1;
    snapshot.activity.task_count = 1;
    rows::seed_legacy(
        &write,
        &mut snapshot,
        BTreeMap::from([(TaskId::new("draft")?, task())]),
    )?;
    snapshot.generation = saved.generation;
    let bytes = json::encode(&snapshot, "task workflow")?;
    let old_len = write
        .open_table(TASK_WORKFLOWS)?
        .insert(saved.workflow.as_str(), bytes.as_slice())?
        .ok_or("workflow disappeared")?
        .value()
        .len();
    let mut accounts = write.open_table(TASK_ACCOUNTING)?;
    let mut totals: Accounting = json::decode(
        accounts.get("global")?.ok_or("no balance")?.value(),
        "task accounting",
    )?;
    totals.history_bytes = replace(
        totals.history_bytes,
        add(
            add(add(old_len as u64, release_bytes as u64)?, reference_bytes)?,
            saved.task_bytes,
        )?,
        add(bytes.len() as u64, snapshot.task_bytes)?,
    )?;
    totals.active_starts = 0;
    totals.active = None;
    totals.history_bytes = replace(totals.history_bytes, wakes, 0)?;
    totals.history_bytes = replace(totals.history_bytes, closed, 0)?;
    totals.history_bytes = replace(totals.history_bytes, pins, 0)?;
    totals.history_bytes = replace(totals.history_bytes, queue, 0)?;
    totals.reserved_bytes = saved.reserved_bytes;
    totals.history_bytes = replace(totals.history_bytes, decision_bytes, 0)?;
    totals.history_bytes = headers::replace(&write, Some(&saved), &snapshot, totals.history_bytes)?;
    accounts.insert(
        "global",
        json::encode(&totals, "task accounting")?.as_slice(),
    )?;
    drop(accounts);
    write.commit()?;
    Ok(())
}

fn index(
    reader: &dyn WorkflowReader,
    snapshot: WorkflowSnapshot,
    physical: u32,
) -> Result<milkdrift_persistence::WorkflowIndexUpgrade, PersistenceError> {
    assert!((26..=43).contains(&physical));
    assert_eq!(snapshot.load, (physical >= 37).then_some(ENTERED));
    if let Some(index) = &snapshot.work_index {
        assert_eq!(index, &json!({"open":["draft"]}));
    }
    let id = &snapshot.workflow;
    let generation = snapshot.generation;
    let page = reader.workflow_tasks(id, generation, None, 1)?;
    assert_eq!(page.items.first().map(|(_, row)| row), Some(&task()));
    assert!(page.next.is_none());
    assert_eq!(
        reader.workflow_inputs(id, generation)?.get("brief"),
        Some(&binding("last").value)
    );
    assert_eq!(
        reader
            .workflow_receipt("actor", "edit")?
            .map(|receipt| receipt.generation),
        Some(generation)
    );
    Ok(crate::task::conversion::tests::projected(
        &snapshot,
        Some(json!({"open":["draft"]})),
    ))
}

fn inspect(
    config: &RedbStoreConfig,
    scratch: &Path,
    verify: impl FnMut(&dyn WorkflowReader, WorkflowSnapshot) -> Result<(), PersistenceError>,
) -> Result<(String, u64, u64), PersistenceError> {
    LegacyCopy::inspect_tasks(
        config,
        scratch,
        |_| Err(error::corruption("unexpected inline reader")),
        |_, _| Err(error::corruption("unexpected input cutover")),
        index,
        verify,
    )
}

// Sum the unchanged rows independently of the converter. Receipt bytes have a
// separate allowance. Input addresses are part of the retained history charge.
fn preserved_history(
    before: &redb::ReadTransaction,
    after: &redb::ReadTransaction,
    with_facts: bool,
) -> TestResult<u64> {
    let mut history = after
        .open_table(crate::schema::TASK_SETTLEMENTS)?
        .get("waiting")?
        .ok_or("lost release index")?
        .value()
        .len() as u64;
    history = add(history, queue_charge(after)?)?;
    for table in [
        crate::schema::TASK_REFERENCES,
        crate::schema::TASK_WAKES,
        crate::schema::TASK_CLOSED_LINEAGES,
        crate::schema::TASK_EXPIRED,
        crate::schema::TASK_DECISIONS,
    ] {
        for link in after.open_table(table)?.iter()? {
            let (key, value) = link?;
            history = add(
                history,
                add(key.value().len() as u64, value.value().len() as u64)?,
            )?;
        }
    }
    for (table, count) in [
        (TASK_INPUTS, 3),
        (TASK_HEADERS, 1),
        (TASK_PROOFS, 1),
        (TASK_RECEIPTS, 2),
        (TASK_FACTS, 5),
        (TASK_ROWS, 1),
    ] {
        if !with_facts && (table.name() == TASK_FACTS.name() || table.name() == TASK_ROWS.name()) {
            continue;
        }
        let source = before.open_table(table)?;
        let converted = after.open_table(table)?;
        assert_eq!(source.len()?, count);
        assert_eq!(converted.len()?, count);
        for row in source.iter()? {
            let (key, bytes) = row?;
            let saved = converted.get(key.value())?.ok_or("missing row")?;
            if table.name() == TASK_HEADERS.name() {
                let mut header = headers::decode(key.value(), bytes.value())?;
                assert_eq!(header.document_version.replace(7), Some(6));
                assert_eq!(saved.value(), json::encode(&header, "workflow header")?);
            } else {
                assert_eq!(saved.value(), bytes.value());
            }
            if table.name() == TASK_INPUTS.name() {
                history = add(history, key.value().len() as u64)?;
            }
            if table.name() != TASK_RECEIPTS.name() {
                history = add(history, saved.value().len() as u64)?;
            }
        }
    }
    Ok(history)
}

#[test]
fn physical_27_indexes_only_the_workflow_and_preserves_every_original_fact() -> TestResult {
    let root = tempfile::tempdir()?;
    let scratch = private_test_directory()?;
    let path = root.path().join(DATABASE_FILENAME);
    let mut expected = create(root.path())?;
    expected.document = current_document()?;
    expected.work_index = Some(json!({"open":["draft"]}));
    previous_format(&Database::open(&path)?, 27)?;
    let original = std::fs::read(&path)?;
    let modified = std::fs::metadata(&path)?.modified()?;
    assert!(matches!(
        RedbStore::open(root.path()),
        Err(PersistenceError::UnsupportedVersion {
            found: 27,
            supported: 48,
            ..
        })
    ));
    for point in [
        FaultPoint::BeforeWorkIndexCommit,
        FaultPoint::AfterWorkIndexCommit,
        FaultPoint::BeforeTaskFormatCommit,
        FaultPoint::AfterTaskFormatCommit,
    ] {
        let mut config = RedbStoreConfig::new(root.path());
        config.faults = Arc::new(Interrupt(point));
        assert!(matches!(inspect(&config, scratch.path(), |_, _| Ok(())),
            Err(PersistenceError::Corruption(message)) if message == "injected conversion interruption"));
        assert_eq!(std::fs::read(&path)?, original);
        assert_eq!(std::fs::read_dir(scratch.path())?.count(), 0);
    }

    let mut config = RedbStoreConfig::new(root.path());
    let copy = scratch.path().join("guarded");
    let limit = {
        let exclusive = LegacyCopy::stage(&config, &copy)?;
        assert!(LegacyCopy::stage(&config, &scratch.path().join("second")).is_err());
        drop(exclusive);
        let db = Database::open(copy.join(DATABASE_FILENAME))?;
        let before = db.begin_read()?;
        let staged = with_facts(
            db.begin_read()?,
            crate::store::schema::ConversionSource::WithFacts,
        )?;
        assert_eq!(
            conversion::finish(&db, &config, staged, index, |_| Ok(()))?,
            (1, 2)
        );
        let after = db.begin_read()?;
        for key in [SCHEMA_VERSION_KEY, INTERNAL_DOCUMENT_FORMAT_VERSION_KEY] {
            assert_eq!(
                after
                    .open_table(METADATA)?
                    .get(key)?
                    .ok_or("missing marker")?
                    .value(),
                48
            );
        }
        let encoded = json::encode(&expected, "task workflow")?;
        assert_eq!(
            after
                .open_table(TASK_WORKFLOWS)?
                .get("waiting")?
                .ok_or("lost workflow")?
                .value(),
            encoded
        );
        // The separate preparation is no longer visible in the assembled task.
        // A conversion that split that projection again would lose the decision.
        let preparation = "7:waiting5:draftp";
        assert_eq!(
            before
                .open_table(TASK_FACTS)?
                .get(preparation)?
                .ok_or("lost preparation")?
                .value(),
            br#"{"prepared":true}"#
        );
        let history = add(
            encoded.len() as u64,
            preserved_history(&before, &after, true)?,
        )?;
        let totals: Accounting = json::decode(
            after
                .open_table(TASK_ACCOUNTING)?
                .get("global")?
                .ok_or("lost balance")?
                .value(),
            "task accounting",
        )?;
        assert_eq!(totals.history_bytes, history);
        add(
            history,
            add(totals.reserved_bytes, totals.artifact_reserved_bytes)?,
        )?
    };
    assert!(RedbStore::open(&copy).is_err());
    config.workflow_limits.history_bytes = limit.checked_sub(1).ok_or("zero capacity")?;
    assert!(matches!(
        inspect(&config, scratch.path(), |_, _| Ok(())),
        Err(PersistenceError::Bounds { .. })
    ));
    config.workflow_limits.history_bytes = limit;
    let (digest, workflows, receipts) = inspect(&config, scratch.path(), |reader, snapshot| {
        assert_eq!(snapshot, expected);
        assert_eq!(
            reader
                .workflow_tasks(&snapshot.workflow, 2, None, 1)?
                .items
                .first()
                .map(|(_, row)| row),
            Some(&task())
        );
        Ok(())
    })?;
    assert_eq!((workflows, receipts), (1, 2));
    assert_eq!(digest, blake3::hash(&original).to_hex().as_str());
    assert_eq!(std::fs::read(&path)?, original);
    assert_eq!(std::fs::metadata(&path)?.modified()?, modified);
    Ok(())
}

#[test]
fn a_false_historical_marker_or_a_missing_index_cannot_adopt_a_workflow() -> TestResult {
    let root = tempfile::tempdir()?;
    let scratch = private_test_directory()?;
    let path = root.path().join(DATABASE_FILENAME);
    create(root.path())?;
    let config = RedbStoreConfig::new(root.path());
    let set_version = |version: u64| -> TestResult {
        let db = Database::open(&path)?;
        let write = db.begin_write()?;
        for key in [SCHEMA_VERSION_KEY, INTERNAL_DOCUMENT_FORMAT_VERSION_KEY] {
            write.open_table(METADATA)?.insert(key, version)?;
        }
        write.commit()?;
        Ok(())
    };
    previous_format(&Database::open(&path)?, 28)?;
    set_version(27)?;
    let before = std::fs::read(&path)?;
    assert!(matches!(inspect(&config, scratch.path(), |_, _| Ok(())),
        Err(PersistenceError::Storage { class: StorageFailureClass::Corruption, message })
        if message.contains("work index")));
    assert_eq!(std::fs::read(&path)?, before);

    set_version(28)?;
    assert!(matches!(LegacyCopy::inspect_tasks(
        &config, scratch.path(),
        |_| Err(error::corruption("unexpected inline reader")),
        |_, _| Err(error::corruption("unexpected input cutover")),
        |_, prior, _| Ok(projected(&prior, Some(json!({"open":[]})))),
        |_, _| Ok(()),
    ), Err(PersistenceError::Storage { class: StorageFailureClass::Corruption, message })
        if message.contains("work index")));
    let unindexed = tempfile::tempdir()?;
    create(unindexed.path())?;
    let path = unindexed.path().join(DATABASE_FILENAME);
    previous_format(&Database::open(&path)?, 27)?;
    let config = RedbStoreConfig::new(unindexed.path());
    let before = std::fs::read(&path)?;
    for invalid in [None, Some(Value::Null)] {
        assert!(matches!(LegacyCopy::inspect_tasks(
            &config, scratch.path(),
            |_| Err(error::corruption("unexpected inline reader")),
            |_, _| Err(error::corruption("unexpected input cutover")),
            |_, prior, _| Ok(projected(&prior, invalid.clone())),
            |_, _| Ok(()),
        ), Err(PersistenceError::InvalidDocument(message)) if message.contains("work index")));
    }
    assert_eq!(std::fs::read(&path)?, before);
    let current = tempfile::tempdir()?;
    create(current.path())?;
    {
        let db = Database::open(current.path().join(DATABASE_FILENAME))?;
        let write = db.begin_write()?;
        let mut workflows = write.open_table(TASK_WORKFLOWS)?;
        let mut saved: WorkflowSnapshot = json::decode(
            workflows.get("waiting")?.ok_or("missing workflow")?.value(),
            "task workflow",
        )?;
        saved.work_index = None;
        workflows.insert("waiting", json::encode(&saved, "task workflow")?.as_slice())?;
        drop(workflows);
        write.commit()?;
    }
    let store = RedbStore::open(current.path())?;
    assert!(store.workflow(&WorkflowId::new("waiting")?).is_err());
    assert!(store.workflows(None, 1).is_err());
    let scan = milkdrift_persistence::StorageAdmin::scan_integrity(
        &store,
        milkdrift_persistence::IntegrityScanRequest {
            limit: milkdrift_persistence::PageSize::new(128)?,
            verify_artifact_content: false,
            cursor: None,
        },
    )?;
    assert!(!scan.failures.is_empty());
    Ok(())
}

#[test]
fn interrupted_splits_leave_the_source_intact_and_reopen_with_the_original_acceptances()
-> TestResult {
    let root = tempfile::tempdir()?;
    let scratch = private_test_directory()?;
    seed(root.path())?;
    let path = root.path().join(DATABASE_FILENAME);
    let before = std::fs::read(&path)?;
    assert!(matches!(
        RedbStore::open(root.path()),
        Err(PersistenceError::UnsupportedVersion { found: 26, .. })
    ));
    for point in [
        FaultPoint::BeforeTaskProjectionCommit,
        FaultPoint::AfterTaskProjectionCommit,
        FaultPoint::BeforeWorkIndexCommit,
        FaultPoint::AfterWorkIndexCommit,
        FaultPoint::BeforeTaskFormatCommit,
        FaultPoint::AfterTaskFormatCommit,
    ] {
        let mut config = RedbStoreConfig::new(root.path());
        config.faults = Arc::new(Interrupt(point));
        assert!(matches!(inspect(&config, scratch.path(), |_, _| Ok(())),
            Err(PersistenceError::Corruption(message)) if message == "injected conversion interruption"));
        assert_eq!(std::fs::read(&path)?, before);
        assert_eq!(std::fs::read_dir(scratch.path())?.count(), 0);
    }
    let config = RedbStoreConfig::new(root.path());
    let mut verified = false;
    let (digest, workflows, receipts) = inspect(&config, scratch.path(), |reader, snapshot| {
        verified = true;
        assert_eq!(snapshot.generation, 2);
        assert_eq!(snapshot.work_index, Some(json!({"open":["draft"]})));
        assert_eq!(snapshot.document, current_document()?);
        assert_eq!(
            snapshot.input_heads.get("brief"),
            Some(&WorkflowInputPosition {
                generation: 2,
                ordinal: 1,
                cutover: false,
            })
        );
        let values = reader.workflow_inputs(&snapshot.workflow, snapshot.generation)?;
        assert_eq!(values.get("brief"), Some(&binding("last").value));
        let tasks = reader.workflow_tasks(&snapshot.workflow, snapshot.generation, None, 1)?;
        assert_eq!(tasks.items.first().map(|(_, row)| row), Some(&task()));
        let receipt = reader
            .workflow_receipt("actor", "edit")?
            .ok_or_else(|| error::corruption("missing edit receipt"))?;
        assert_eq!(receipt.generation, 2);
        assert_eq!(
            receipt.acceptance.canonical_request,
            serde_json::to_vec(&json!([binding("middle"), binding("last")]))?
        );
        Ok(())
    })?;
    assert!(verified);
    assert_eq!((workflows, receipts), (1, 2));
    assert_eq!(digest, blake3::hash(&before).to_hex().as_str());
    assert_eq!(std::fs::read(&path)?, before);
    assert_eq!(std::fs::read_dir(scratch.path())?.count(), 0);
    Ok(())
}

#[test]
fn splitting_charges_exact_retained_bytes_and_keeps_each_input_and_proof() -> TestResult {
    let root = tempfile::tempdir()?;
    let scratch = private_test_directory()?;
    seed(root.path())?;
    let mut config = RedbStoreConfig::new(root.path());
    let copy = scratch.path().join("guarded");
    drop(LegacyCopy::stage(&config, &copy)?);
    let db = Database::open(copy.join(DATABASE_FILENAME))?;
    let before = db.begin_read()?;
    let staged = convert_with_inputs(&db, db.begin_read()?, &config)?;
    assert_eq!(
        conversion::finish(&db, &config, staged, index, |_| Ok(()))?,
        (1, 2)
    );
    let read = db.begin_read()?;
    let mut used = preserved_history(&before, &read, false)?;
    // The source recorded only the final authorization. No earlier decision
    // can be inferred for an already-entered task.
    let mut facts = Vec::new();
    for row in read.open_table(TASK_FACTS)?.iter()? {
        let (key, _) = row?;
        facts.push(
            key.value()
                .strip_prefix("7:waiting5:draft")
                .ok_or("unexpected fact owner")?
                .to_owned(),
        );
    }
    assert_eq!(facts, ["d001", "e", "r001", "s"]);
    for table in [TASK_WORKFLOWS, TASK_ROWS, TASK_FACTS] {
        let records = read.open_table(table)?;
        assert!(!records.is_empty()?);
        for row in records.iter()? {
            let (_, bytes) = row?;
            used = add(used, bytes.value().len() as u64)?;
            if table.name() == TASK_ROWS.name() {
                let envelope: Value = serde_json::from_slice(bytes.value())?;
                assert_eq!(envelope.pointer("/payload/generation"), Some(&json!(1)));
            }
        }
    }
    let totals: Accounting = json::decode(
        read.open_table(TASK_ACCOUNTING)?
            .get("global")?
            .ok_or("no balance")?
            .value(),
        "task accounting",
    )?;
    assert_eq!(totals.history_bytes, used);
    assert_eq!(totals.input_count, 3);
    assert_eq!(
        (
            totals.reserved_bytes,
            totals.reserved_receipts,
            totals.artifact_reserved_bytes
        ),
        // One time index, 64 named reports and 256 terminal outputs.
        (7 + 321 * 2048, 1, 32)
    );
    let limit = add(
        used,
        add(totals.reserved_bytes, totals.artifact_reserved_bytes)?,
    )?;
    config.workflow_limits.history_bytes = limit.checked_sub(1).ok_or("zero capacity")?;
    assert!(matches!(
        inspect(&config, scratch.path(), |_, _| Ok(())),
        Err(PersistenceError::Bounds { .. })
    ));
    config.workflow_limits.history_bytes = limit;
    inspect(&config, scratch.path(), |_, _| Ok(()))?;
    Ok(())
}

#[test]
fn a_superseded_input_with_the_wrong_address_prevents_conversion() -> TestResult {
    let root = tempfile::tempdir()?;
    let scratch = private_test_directory()?;
    seed(root.path())?;
    let path = root.path().join(DATABASE_FILENAME);
    let db = Database::open(&path)?;
    let write = db.begin_write()?;
    let mut inputs = write.open_table(TASK_INPUTS)?;
    let first = inputs
        .first()?
        .ok_or("missing first binding")?
        .0
        .value()
        .to_owned();
    let last = inputs
        .last()?
        .ok_or("missing last binding")?
        .1
        .value()
        .to_owned();
    inputs.insert(first.as_str(), last.as_slice())?;
    drop(inputs);
    write.commit()?;
    drop(db);
    let before = std::fs::read(&path)?;
    let config = RedbStoreConfig::new(root.path());
    assert!(matches!(inspect(&config, scratch.path(), |_, _| Ok(())),
        Err(PersistenceError::Storage { class: StorageFailureClass::Corruption, message })
        if message == "invalid workflow input or position"));
    assert_eq!(std::fs::read(&path)?, before);
    Ok(())
}

#[test]
fn balancing_the_byte_account_cannot_hide_a_proof_without_a_workflow() -> TestResult {
    let root = tempfile::tempdir()?;
    let scratch = private_test_directory()?;
    seed(root.path())?;
    let db = Database::open(root.path().join(DATABASE_FILENAME))?;
    let write = db.begin_write()?;
    let mut proofs = write.open_table(TASK_PROOFS)?;
    let bytes = proofs.first()?.ok_or("missing proof")?.1.value().to_owned();
    proofs.insert("6:absententered", bytes.as_slice())?;
    drop(proofs);
    let mut accounts = write.open_table(TASK_ACCOUNTING)?;
    let mut totals: Accounting = json::decode(
        accounts.get("global")?.ok_or("no balance")?.value(),
        "task accounting",
    )?;
    totals.history_bytes = add(totals.history_bytes, bytes.len() as u64)?;
    accounts.insert(
        "global",
        json::encode(&totals, "task accounting")?.as_slice(),
    )?;
    drop(accounts);
    write.commit()?;
    drop(db);
    let config = RedbStoreConfig::new(root.path());
    assert!(matches!(inspect(&config, scratch.path(), |_, _| Ok(())),
        Err(PersistenceError::Storage { class: StorageFailureClass::Corruption, message })
        if message == "addressed task inventory differs from accounting"));
    Ok(())
}
