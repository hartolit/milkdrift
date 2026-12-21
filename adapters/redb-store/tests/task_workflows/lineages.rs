//! Sparse task rows isolate the physical account and its transaction.
//! Runtime separately checks which tasks can close or reopen a root.
use super::{check_charges, commit, config, failures};
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_persistence::{
    PersistenceError, WorkflowCommit, WorkflowCommitOutcome, WorkflowReader, WorkflowStorageLimits,
    WorkflowStore,
};
use milkdrift_redb_store::RedbStore;
use redb::{Database, TableDefinition};
use serde_json::json;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const CLOSED: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new("milkdrift.v2.tasks.closed_lineages");

fn change(
    generation: u64,
    roots: u32,
    spent: u32,
    changes: &[(&str, Option<u32>)],
) -> TestResult<WorkflowCommit> {
    let mut request = commit("brief", generation, Some(&format!("edit-{generation}")))?;
    request.snapshot.activity.task_count = 4;
    request.snapshot.work_index = Some(json!([{"settled":{
        "closed_roots":roots, "closed_failures":spent
    }}]));
    if generation == 1 {
        for id in ["x", "x:01", "xx", "xy"] {
            request.task_rows.insert(TaskId::new(id)?, json!({"id":id}));
        }
    }
    for (root, value) in changes {
        request.lineage_changes.insert(TaskId::new(*root)?, *value);
    }
    Ok(request)
}

#[test]
fn closed_counts_are_addressed_and_reopening_releases_only_the_selected_charge() -> TestResult {
    let root = tempfile::tempdir()?;
    let open = || RedbStore::open_with_config(config(root.path()));
    let store = open()?;
    let id = WorkflowId::new("brief")?;
    let first = TaskId::new("x")?;
    let other = TaskId::new("x:01")?;
    let create = change(1, 2, 1, &[("x", Some(0)), ("x:01", Some(1))])?;
    store.commit_workflow(create.clone())?;
    let initial = store.workflow_storage_usage()?;
    assert_eq!(store.workflow_closed_lineage(&id, 1, &first)?, 0);
    assert_eq!(store.workflow_closed_lineage(&id, 1, &other)?, 1);
    store.commit_workflow(change(2, 2, 2, &[("x", Some(0)), ("x:01", Some(2))])?)?;
    let changed = store.workflow_storage_usage()?;
    assert_eq!(initial.history_bytes, changed.history_bytes);
    drop(store);
    check_charges(root.path(), changed)?;
    let store = open()?;
    assert_eq!(store.workflow_closed_lineage(&id, 2, &other)?, 2);
    assert!(matches!(
        store.workflow_closed_lineage(&id, 1, &first),
        Err(PersistenceError::WorkflowGenerationConflict {
            actual: Some(2),
            ..
        })
    ));
    for refused in [
        change(3, 1, 0, &[("xx", None)])?,
        change(3, 1, 1, &[("x:01", None)])?,
        change(3, 2, 2, &[("x:01", None)])?,
        change(3, 3, 2, &[("missing", Some(0))])?,
        change(3, 3, 2, &[("xx", Some(u32::MAX))])?,
        change(3, 0, 0, &[])?,
    ] {
        assert!(store.commit_workflow(refused).is_err());
        assert!(store.workflow_receipt("alice", "edit-3")?.is_none());
        assert_eq!(store.workflow_storage_usage()?, changed);
        assert_eq!(store.workflow_closed_lineage(&id, 2, &other)?, 2);
    }
    store.commit_workflow(change(3, 1, 0, &[("x:01", None)])?)?;
    let reopened = store.workflow_storage_usage()?;
    assert!(reopened.history_bytes < changed.history_bytes);
    assert!(store.workflow_closed_lineage(&id, 3, &other).is_err());
    assert_eq!(store.workflow_closed_lineage(&id, 3, &first)?, 0);
    assert!(matches!(
        store.commit_workflow(create)?,
        WorkflowCommitOutcome::Replay(_)
    ));
    assert_eq!(store.workflow_storage_usage()?, reopened);
    assert!(failures(&store)?.is_empty());
    drop(store);
    check_charges(root.path(), reopened)
}

#[test]
fn one_reserved_slot_funds_the_longest_closed_root_at_saturation() -> TestResult {
    let root = tempfile::tempdir()?;
    let id = "w".repeat(128);
    let task = TaskId::new("r".repeat(128))?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut request = commit(&id, 1, None)?;
    request.snapshot.activity.task_count = 1;
    request.snapshot.reserved_bytes = 512;
    request.snapshot.work_index = Some(json!([{"settled":{}}]));
    request.task_rows.insert(task.clone(), json!({"id":task}));
    store.commit_workflow(request.clone())?;
    let limit = store.workflow_capacity()?.charged_history_bytes;
    drop(store);
    let limits = WorkflowStorageLimits {
        history_bytes: limit,
        ..Default::default()
    };
    let store = RedbStore::open_with_config(config(root.path()).with_workflow_limits(limits))?;
    request.expected_generation = Some(1);
    request.snapshot.generation = 2;
    request.task_rows.clear();
    request.snapshot.work_index = Some(json!([{"settled":{"closed_roots":1,"closed_failures":1}}]));
    request.lineage_changes.insert(task.clone(), Some(1));
    let workflow = request.snapshot.workflow.clone();
    assert!(matches!(
        store.commit_workflow(request.clone()),
        Err(PersistenceError::Bounds { .. })
    ));
    assert!(store.workflow_closed_lineage(&workflow, 1, &task).is_err());
    assert_eq!(store.workflow_capacity()?.charged_history_bytes, limit);
    request.snapshot.reserved_bytes = 0;
    store.commit_workflow(request)?;
    assert_eq!(store.workflow_closed_lineage(&workflow, 2, &task)?, 1);
    let usage = store.workflow_storage_usage()?;
    assert!(usage.history_bytes <= limit);
    drop(store);
    check_charges(root.path(), usage)
}

#[test]
fn missing_corrupt_and_rolled_back_counts_refuse_reads_and_replacement() -> TestResult {
    for damage in ["missing", "corrupt", "rollback"] {
        let root = tempfile::tempdir()?;
        let open = || RedbStore::open_with_config(config(root.path()));
        let path = root.path().join("milkdrift.redb");
        let store = open()?;
        store.commit_workflow(change(1, 2, 0, &[("x", Some(0)), ("xx", Some(0))])?)?;
        drop(store);
        let original = "5:brief2:xx0000000000";
        let previous = Database::open(&path)?
            .begin_read()?
            .open_table(CLOSED)?
            .get(original)?
            .ok_or("lost original proof")?
            .value()
            .to_vec();
        let store = open()?;
        store.commit_workflow(change(2, 2, 1, &[("xx", Some(1))])?)?;
        drop(store);
        let db = Database::open(&path)?;
        let write = db.begin_write()?;
        {
            let mut rows = write.open_table(CLOSED)?;
            let current = "5:brief2:xx0000000001";
            assert!(rows.remove(current)?.is_some());
            if damage == "rollback" {
                rows.insert(original, previous.as_slice())?;
            } else if damage == "corrupt" {
                rows.insert(current, [0; 32].as_slice())?;
            }
        }
        write.commit()?;
        drop(db);
        let store = open()?;
        let id = WorkflowId::new("brief")?;
        assert!(
            store
                .workflow_closed_lineage(&id, 2, &TaskId::new("xx")?)
                .is_err()
        );
        assert!(
            store
                .commit_workflow(change(3, 2, 2, &[("xx", Some(2))])?)
                .is_err()
        );
        assert!(store.workflow_receipt("alice", "edit-3")?.is_none());
        assert!(!failures(&store)?.is_empty());
    }
    Ok(())
}

#[cfg(feature = "test-admin")]
#[test]
fn interruption_cannot_publish_the_receipt_separately_from_the_closed_root() -> TestResult {
    use milkdrift_redb_store::FaultPoint::{AfterCommandCommit, BeforeCommandCommit};
    use std::sync::Arc;
    let task = TaskId::new("x")?;
    for point in [BeforeCommandCommit, AfterCommandCommit] {
        let root = tempfile::tempdir()?;
        let create = change(1, 1, 1, &[("x", Some(1))])?;
        let id = create.snapshot.workflow.clone();
        let store = RedbStore::open_with_config(
            config(root.path()).with_fault_injector(Arc::new(super::fault::FailOnce::new(point))),
        )?;
        assert!(store.commit_workflow(create.clone()).is_err());
        drop(store);
        let store = RedbStore::open_with_config(config(root.path()))?;
        let receipt = store.workflow_receipt("alice", "edit-1")?;
        if point == BeforeCommandCommit {
            assert!(receipt.is_none());
            assert!(store.workflow(&id)?.is_none());
            assert!(store.workflow_closed_lineage(&id, 1, &task).is_err());
            assert_eq!(
                store.workflow_storage_usage()?,
                milkdrift_persistence::WorkflowStorageUsage {
                    reserved_receipts: 1,
                    ..Default::default()
                }
            );
        } else {
            let usage = store.workflow_storage_usage()?;
            assert_eq!(store.workflow_closed_lineage(&id, 1, &task)?, 1);
            assert_eq!(
                store.commit_workflow(create)?,
                WorkflowCommitOutcome::Replay(receipt.ok_or("lost receipt")?)
            );
            assert_eq!(store.workflow_storage_usage()?, usage);
        }
    }
    Ok(())
}
