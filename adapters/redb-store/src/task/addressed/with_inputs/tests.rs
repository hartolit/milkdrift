use super::super::{convert_with_inputs, tests::Interrupt};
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
    task::{Accounting, add, headers, replace, rows},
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
        "id":"draft", "version":1, "definition":{"title":"First draft"},
        "previous_definitions":[], "result":null,
        "frozen":{
            "accepted_generation":1,
            "definition":{"title":"First draft"},
            "inputs":{"brief":{"kind":"text","text":"first"}},
            "dispatch":{"entry_authorization":{}, "request":{"invocation":"entered"}},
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

fn seed(root: &Path) -> TestResult {
    // The command, input and invocation tables have the same writers in 26.
    // The task row predates the second command and uses the old inline facts.
    let store = RedbStore::open(root)?;
    let workflow = WorkflowId::new("waiting")?;
    let invocation = InvocationId::new("entered")?;
    for (generation, key, bindings) in [
        (1, "create", vec![binding("first")]),
        (2, "edit", vec![binding("middle"), binding("last")]),
    ] {
        store.commit_workflow(WorkflowCommit {
            expected_generation: (generation == 2).then_some(1),
            snapshot: WorkflowSnapshot {
                workflow: workflow.clone(),
                generation,
                title: "Input history".into(),
                description: String::new(),
                owner_actor: "actor".into(),
                updated_at: TimestampMillis::new(generation),
                document: json!({"schema_version":6}),
                input_heads: BTreeMap::new(),
                activity: Default::default(),
                entered_invocations: vec![invocation.clone()],
                managed_executions: vec![],
                task_bytes: 0,
                unentered_output_bytes: 0,
                open_outputs: BTreeMap::from([(invocation.clone(), 32)]),
                reserved_bytes: 7,
                reserved_receipts: 1,
            },
            task_rows: BTreeMap::new(),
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
    let saved = store.workflow(&workflow)?.ok_or("missing workflow")?;
    drop(store);

    let db = Database::open(root.join(DATABASE_FILENAME))?;
    let write = db.begin_write()?;
    assert!(write.delete_table(TASK_FACTS)?);
    for key in [SCHEMA_VERSION_KEY, INTERNAL_DOCUMENT_FORMAT_VERSION_KEY] {
        write.open_table(METADATA)?.insert(key, 26)?;
    }
    let mut snapshot = saved.clone();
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
        .insert(workflow.as_str(), bytes.as_slice())?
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
        old_len as u64,
        add(bytes.len() as u64, snapshot.task_bytes)?,
    )?;
    totals.history_bytes = headers::replace(&write, Some(&saved), &snapshot, totals.history_bytes)?;
    accounts.insert(
        "global",
        json::encode(&totals, "task accounting")?.as_slice(),
    )?;
    drop(accounts);
    write.commit()?;
    Ok(())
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
        verify,
    )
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
        assert_eq!(snapshot.document, json!({"schema_version":6}));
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
    assert_eq!(convert_with_inputs(&db, &config)?, (1, 2));
    let read = db.begin_read()?;
    let mut used = 0;
    for (table, count) in [
        (TASK_INPUTS, 3),
        (TASK_HEADERS, 1),
        (TASK_PROOFS, 1),
        (TASK_RECEIPTS, 2),
    ] {
        let original = before.open_table(table)?;
        let converted = read.open_table(table)?;
        assert_eq!(original.len()?, count);
        assert_eq!(converted.len()?, count);
        for row in original.iter()? {
            let (key, bytes) = row?;
            assert_eq!(
                converted.get(key.value())?.ok_or("lost row")?.value(),
                bytes.value()
            );
            if table.name() == TASK_INPUTS.name() {
                used = add(used, key.value().len() as u64)?;
            }
            if table.name() != TASK_RECEIPTS.name() {
                used = add(used, bytes.value().len() as u64)?;
            }
        }
    }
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
        (7, 1, 32)
    );
    let limit = add(used, 39)?;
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
