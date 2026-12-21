use super::{commit, config, fault};
use milkdrift_blueprint::{
    MAX_TASK_BATCH_ACTIONS, MAX_WORKFLOW_INPUTS, TaskInputValue, WorkflowId,
};
use milkdrift_persistence::{
    IntegrityScanRequest, PageSize, PersistenceError, StorageAdmin, WorkflowCommit,
    WorkflowCommitOutcome, WorkflowInputBinding, WorkflowInputPosition, WorkflowReader,
    WorkflowStorageLimits, WorkflowStore,
};
use milkdrift_redb_store::{FaultPoint, RedbStore};
use redb::{Database, ReadableTable, TableDefinition};
use std::{collections::BTreeMap, path::Path};

const INPUTS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new("milkdrift.v2.tasks.inputs");
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn bind(name: &str, text: &str) -> WorkflowInputBinding {
    WorkflowInputBinding {
        name: name.into(),
        value: TaskInputValue::Text { text: text.into() },
    }
}

fn change(
    generation: u64,
    key: &str,
    bindings: Vec<WorkflowInputBinding>,
) -> TestResult<WorkflowCommit> {
    let mut request = commit("brief", generation, Some(key))?;
    request.command.as_mut().ok_or("command")?.canonical_request =
        serde_json::to_vec(&serde_json::to_value(&bindings)?)?;
    request.input_bindings = bindings;
    Ok(request)
}

fn position(generation: u64, ordinal: u16) -> WorkflowInputPosition {
    WorkflowInputPosition {
        generation,
        ordinal,
        cutover: false,
    }
}

// Independently sum physical rows in this small fixture. It has no task or
// invocation rows and receipts have their own allowance.
fn history(root: &Path) -> TestResult<(u64, BTreeMap<String, Vec<u8>>)> {
    let db = Database::open(root.join("milkdrift.redb"))?;
    let read = db.begin_read()?;
    let mut total = super::accounting::reference_bytes(&read)?;
    for name in [
        "milkdrift.v1.tasks.workflows",
        "milkdrift.v2.tasks.headers",
        "milkdrift.v2.tasks.settlements",
    ] {
        let table = read.open_table(TableDefinition::<&str, &[u8]>::new(name))?;
        total += table
            .get("brief")?
            .ok_or("workflow metadata missing")?
            .value()
            .len() as u64;
    }
    let mut rows = BTreeMap::new();
    for row in read.open_table(INPUTS)?.iter()? {
        let (key, value) = row?;
        total += (key.value().len() + value.value().len()) as u64;
        rows.insert(key.value().to_owned(), value.value().to_owned());
    }
    Ok((total, rows))
}

#[test]
fn input_history_retains_each_acceptance_and_charges_the_exact_stored_rows() -> TestResult {
    let root = tempfile::tempdir()?;
    let id = WorkflowId::new("brief")?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let file = WorkflowInputBinding {
        name: "source".into(),
        value: TaskInputValue::text_file("brief.txt".into(), "captured".into())?,
    };
    let create = change(1, "create", vec![file.clone(), bind("topic", "first")])?;
    store.commit_workflow(create)?;
    let before = store.workflow_storage_usage()?;
    drop(store);
    let (bytes, initial) = history(root.path())?;
    assert_eq!(before.history_bytes, bytes);
    assert_eq!(initial.len(), 2);
    let store = RedbStore::open_with_config(config(root.path()))?;
    let edit = change(
        2,
        "edit",
        vec![
            bind("topic", "middle"),
            bind("topic", "last"),
            bind("topic", "last"),
        ],
    )?;
    let accepted = store.commit_workflow(edit.clone())?;
    let usage = store.workflow_storage_usage()?;
    assert_eq!(usage.receipt_entries, 2);
    assert!(matches!(
        store.workflow_inputs(&id, 1),
        Err(PersistenceError::WorkflowGenerationConflict {
            actual: Some(2),
            ..
        })
    ));
    assert_eq!(
        store.input_binding(&id, position(1, 0))?,
        Some(file.clone())
    );
    assert_eq!(
        store.input_binding(&id, position(1, 1))?,
        Some(bind("topic", "first"))
    );
    for (index, binding) in edit.input_bindings.iter().enumerate() {
        assert_eq!(
            store
                .input_binding(&id, position(2, u16::try_from(index)?))?
                .as_ref(),
            Some(binding)
        );
    }
    let heads = store.workflow(&id)?.ok_or("workflow missing")?.input_heads;
    assert_eq!(
        heads,
        BTreeMap::from([
            ("source".into(), position(1, 0)),
            ("topic".into(), position(2, 2))
        ])
    );
    store.commit_workflow(commit("brief", 3, None)?)?;
    assert_eq!(store.workflow_storage_usage()?, usage);
    drop(store);
    let (bytes, all) = history(root.path())?;
    assert_eq!(bytes, usage.history_bytes);
    assert_eq!(all.len(), 5);
    for (key, value) in initial {
        assert_eq!(all.get(&key), Some(&value));
    }
    let limits = WorkflowStorageLimits {
        history_bytes: usage.history_bytes + usage.reserved_bytes,
        ..Default::default()
    };
    let store = RedbStore::open_with_config(config(root.path()).with_workflow_limits(limits))?;
    let WorkflowCommitOutcome::Applied(Some(receipt)) = accepted else {
        return Err("missing acceptance".into());
    };
    assert_eq!(
        store.commit_workflow(edit)?,
        WorkflowCommitOutcome::Replay(receipt)
    );
    assert!(matches!(
        store.commit_workflow(change(4, "edit", vec![bind("topic", "changed")])?),
        Err(PersistenceError::WorkflowIdempotencyConflict { .. })
    ));
    assert!(matches!(
        store.commit_workflow(change(4, "full", vec![bind("topic", "last")])?),
        Err(PersistenceError::Bounds { .. })
    ));
    assert!(store.workflow_receipt("alice", "full")?.is_none());
    assert!(store.input_binding(&id, position(4, 0))?.is_none());
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert_eq!(
        store.workflow_inputs(&id, 3)?,
        BTreeMap::from([
            ("source".into(), file.value),
            ("topic".into(), bind("topic", "last").value),
        ])
    );
    drop(store);
    assert_eq!(history(root.path())?.1, all);
    Ok(())
}

#[test]
fn refused_input_batches_preserve_each_prior_head_and_receipt() -> TestResult {
    let root = tempfile::tempdir()?;
    let id = WorkflowId::new("brief")?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    for invalid in [
        vec![bind("b", "one"), bind("a", "two")],
        vec![bind("a", "one"), bind("a", "two")],
        vec![bind("a", "one"), bind("", "two")],
    ] {
        assert!(
            store
                .commit_workflow(change(1, "create", invalid)?)
                .is_err()
        );
        assert_eq!(
            store.workflow_storage_usage()?,
            milkdrift_persistence::WorkflowStorageUsage {
                reserved_receipts: 1,
                ..Default::default()
            }
        );
        assert!(store.input_binding(&id, position(1, 0))?.is_none());
    }
    let initial = (0..MAX_WORKFLOW_INPUTS)
        .map(|i| bind(&format!("{i:03}"), "one"))
        .collect();
    store.commit_workflow(change(1, "create", initial)?)?;
    let before = store.workflow_storage_usage()?;
    let original = store.workflow_inputs(&id, 1)?;
    assert_eq!(original.len(), MAX_WORKFLOW_INPUTS);
    let valid = change(2, "edit", vec![bind("001", "two")])?;
    let mut no_receipt = valid.clone();
    no_receipt.command = None;
    let mut forged = valid.clone();
    forged
        .snapshot
        .input_heads
        .insert("001".into(), position(1, 0));
    let mut stop = change(2, "stop:brief:first", vec![bind("001", "stop")])?;
    stop.snapshot.reserved_receipts = 0;
    stop.command.as_mut().ok_or("missing stop")?.reserved_action = Some("stop:brief:first".into());
    for invalid in [
        no_receipt,
        forged,
        stop,
        change(2, "edit", vec![bind("001", "two"), bind("new", "overflow")])?,
        change(
            2,
            "edit",
            vec![bind("001", "two"), bind("002", &"x".repeat(16_385))],
        )?,
        change(
            2,
            "edit",
            vec![bind("001", "two"); MAX_TASK_BATCH_ACTIONS + 1],
        )?,
        change(3, "edit", vec![bind("001", "stale")])?,
    ] {
        assert!(store.commit_workflow(invalid).is_err());
        assert_eq!(store.workflow_storage_usage()?, before);
        assert!(store.workflow_receipt("alice", "edit")?.is_none());
        assert!(
            store
                .workflow_receipt("alice", "stop:brief:first")?
                .is_none()
        );
        assert!(store.input_binding(&id, position(2, 0))?.is_none());
    }
    assert_eq!(store.workflow_inputs(&id, 1)?, original);
    store.commit_workflow(valid)?;
    assert_eq!(
        store.workflow_inputs(&id, 2)?.get("001"),
        Some(&bind("001", "two").value)
    );
    Ok(())
}

#[test]
fn interrupted_input_replacement_reopens_with_one_complete_decision() -> TestResult {
    let id = WorkflowId::new("brief")?;
    for point in [
        FaultPoint::BeforeCommandCommit,
        FaultPoint::AfterCommandCommit,
    ] {
        let root = tempfile::tempdir()?;
        let store = RedbStore::open_with_config(config(root.path()))?;
        store.commit_workflow(change(1, "create", vec![bind("topic", "first")])?)?;
        let before = store.workflow_storage_usage()?;
        drop(store);
        let store = RedbStore::open_with_config(
            config(root.path())
                .with_fault_injector(std::sync::Arc::new(fault::FailOnce::new(point))),
        )?;
        let edit = change(
            2,
            "edit",
            vec![bind("topic", "middle"), bind("topic", "last")],
        )?;
        assert!(store.commit_workflow(edit.clone()).is_err());
        drop(store);
        let applied = point == FaultPoint::AfterCommandCommit;
        let (bytes, rows) = history(root.path())?;
        assert_eq!(rows.len(), if applied { 3 } else { 1 });
        let store = RedbStore::open_with_config(config(root.path()))?;
        let actual = store.workflow_storage_usage()?;
        assert_eq!(actual.history_bytes, bytes);
        assert_eq!(actual.receipt_entries, if applied { 2 } else { 1 });
        assert_eq!(store.workflow_receipt("alice", "edit")?.is_some(), applied);
        let (generation, text) = if applied { (2, "last") } else { (1, "first") };
        assert_eq!(
            store.workflow_inputs(&id, generation)?.get("topic"),
            Some(&bind("topic", text).value)
        );
        let outcome = store.commit_workflow(edit)?;
        if applied {
            assert!(matches!(outcome, WorkflowCommitOutcome::Replay(_)));
            assert_eq!(actual, store.workflow_storage_usage()?);
        } else {
            assert_eq!(actual, before);
            assert!(matches!(outcome, WorkflowCommitOutcome::Applied(Some(_))));
        }
        assert_eq!(
            store.input_binding(&id, position(2, 0))?,
            Some(bind("topic", "middle"))
        );
        assert_eq!(
            store.input_binding(&id, position(2, 1))?,
            Some(bind("topic", "last"))
        );
        drop(store);
        assert_eq!(history(root.path())?.1.len(), 3);
    }
    Ok(())
}

fn integrity_failures(store: &RedbStore) -> TestResult<usize> {
    let mut cursor = None;
    let mut failures = 0;
    for _ in 0..64 {
        let page = store.scan_integrity(IntegrityScanRequest {
            limit: PageSize::new(1)?,
            verify_artifact_content: false,
            cursor,
        })?;
        failures += page.failures.len();
        cursor = page.next_cursor;
        if cursor.is_none() {
            return Ok(failures);
        }
    }
    Err("input integrity page failed to advance".into())
}

#[test]
fn input_integrity_checks_history_without_loading_old_values_for_current_reads() -> TestResult {
    let root = tempfile::tempdir()?;
    let id = WorkflowId::new("brief")?;
    let path = root.path().join("milkdrift.redb");
    let store = RedbStore::open_with_config(config(root.path()))?;
    store.commit_workflow(change(1, "create", vec![bind("topic", "first")])?)?;
    store.commit_workflow(change(2, "edit", vec![bind("topic", "last")])?)?;
    assert_eq!(integrity_failures(&store)?, 0);
    drop(store);
    let (_, rows) = history(root.path())?;
    let (old, first) = rows.first_key_value().ok_or("no original input")?;
    let (head, last) = rows.last_key_value().ok_or("no replacement")?;
    let db = Database::open(&path)?;
    let write = db.begin_write()?;
    write
        .open_table(INPUTS)?
        .insert(old.as_str(), last.as_slice())?;
    write.commit()?;
    drop(db);
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert_eq!(
        store.workflow_inputs(&id, 2)?.get("topic"),
        Some(&bind("topic", "last").value)
    );
    assert!(integrity_failures(&store)? > 0);
    drop(store);
    let db = Database::open(&path)?;
    let write = db.begin_write()?;
    write
        .open_table(INPUTS)?
        .insert(old.as_str(), first.as_slice())?;
    write
        .open_table(INPUTS)?
        .insert(head.as_str(), first.as_slice())?;
    write.commit()?;
    drop(db);
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert!(store.workflow_inputs(&id, 2).is_err());
    assert!(
        store
            .commit_workflow(change(3, "replace", vec![bind("topic", "new")])?)
            .is_err()
    );
    assert!(store.workflow_receipt("alice", "replace")?.is_none());
    drop(store);
    let db = Database::open(&path)?;
    let write = db.begin_write()?;
    write
        .open_table(INPUTS)?
        .insert(head.as_str(), last.as_slice())?;
    write.open_table(INPUTS)?.remove(old.as_str())?;
    write.commit()?;
    drop(db);
    assert!(RedbStore::open_with_config(config(root.path())).is_err());
    Ok(())
}
