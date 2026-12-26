use super::{check_charges, commit, config, dispatch, failures, output_request};
use milkdrift_blueprint::TaskId;
use milkdrift_capability::InvocationId;
use milkdrift_persistence::{ArtifactStore, WorkflowCommit, WorkflowReader, WorkflowStore};
use milkdrift_redb_store::RedbStore;
use redb::{Database, TableDefinition};
use serde_json::{Value, json};
use std::path::Path;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const PROOFS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new("milkdrift.v2.tasks.proofs");

pub(super) fn producer(change: &mut WorkflowCommit, name: &str, limit: u64) -> TestResult {
    let task = TaskId::new(format!("task-{name}"))?;
    let invocation = InvocationId::new(name)?;
    let snapshot = &mut change.snapshot;
    let row = dispatch::row(
        &snapshot.workflow,
        &task,
        &invocation,
        snapshot.generation,
        true,
        None,
    );
    change.task_rows.insert(task, row);
    snapshot.activity.task_count += 1;
    snapshot.open_outputs.insert(invocation, limit);
    snapshot.entered_invocations = snapshot.open_outputs.keys().cloned().collect();
    Ok(())
}

pub(super) fn settle(change: &mut WorkflowCommit, name: &str) -> TestResult {
    let task = TaskId::new(format!("task-{name}"))?;
    dispatch::stop(change.task_rows.get_mut(&task).ok_or("missing producer")?)?;
    let snapshot = &mut change.snapshot;
    snapshot
        .open_outputs
        .remove(&InvocationId::new(name)?)
        .ok_or("missing output")?;
    snapshot.entered_invocations = snapshot.open_outputs.keys().cloned().collect();
    change.expected_generation = Some(snapshot.generation);
    snapshot.generation += 1;
    change.command = None;
    Ok(())
}

pub(super) fn refused(store: &RedbStore, mut change: WorkflowCommit, reason: &str) -> TestResult {
    let before = store.workflow_storage_usage()?;
    let workflow = change.snapshot.workflow.clone();
    let snapshot = store.workflow(&workflow)?;
    change.command = commit(workflow.as_str(), 1, Some("refused"))?.command;
    assert!(store.commit_workflow(change).is_err(), "accepted {reason}");
    assert!(store.workflow_receipt("alice", "refused")?.is_none());
    assert_eq!(store.workflow_storage_usage()?, before);
    assert_eq!(store.workflow(&workflow)?, snapshot);
    Ok(())
}

#[test]
fn entry_requires_one_matching_dispatch_and_one_open_allowance() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut entry = commit("brief", 1, None)?;
    producer(&mut entry, "one", 1000)?;
    let mut missing = entry.clone();
    missing.snapshot.activity.task_count = 0;
    missing.task_rows.clear();
    refused(&store, missing, "entry without a task")?;
    let mut missing = entry.clone();
    missing.snapshot.open_outputs.clear();
    refused(&store, missing, "entry without an allowance")?;
    let mut missing = entry.clone();
    missing.snapshot.open_outputs.clear();
    missing.snapshot.entered_invocations.clear();
    refused(&store, missing, "entered task without proof")?;

    let task = TaskId::new("task-one")?;
    for (path, replacement) in [
        ("/state", json!("unknown")),
        ("/frozen/dispatch/attempt", Value::Null),
        ("/frozen/dispatch/run", json!("other")),
        ("/frozen/dispatch/node", json!("task-two")),
        ("/frozen/dispatch/request/invocation", json!("two")),
        ("/frozen/accepted_generation", json!(2)),
        ("/frozen/entered", json!(false)),
    ] {
        let mut bad = entry.clone();
        let row = bad.task_rows.get_mut(&task).ok_or("missing task")?;
        *row.pointer_mut(path).ok_or("missing field")? = replacement;
        refused(&store, bad, path)?;
    }
    let mut closed = entry.clone();
    dispatch::stop(closed.task_rows.get_mut(&task).ok_or("missing task")?)?;
    closed.snapshot.entered_invocations.clear();
    closed.snapshot.open_outputs.clear();
    refused(&store, closed, "closed entry without a prior open proof")?;
    let mut duplicate = entry.clone();
    let alias = TaskId::new("alias")?;
    let row = dispatch::row(
        &entry.snapshot.workflow,
        &alias,
        &InvocationId::new("one")?,
        1,
        true,
        None,
    );
    duplicate.task_rows.insert(alias, row);
    duplicate.snapshot.activity.task_count += 1;
    refused(&store, duplicate, "two tasks sharing an entry")?;

    store.commit_workflow(entry)?;
    assert_eq!(
        store.workflow_storage_usage()?.artifact_reserved_bytes,
        1000
    );
    assert!(failures(&store)?.is_empty());
    Ok(())
}

#[test]
fn only_the_matching_settlement_can_remove_an_open_entry() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut entry = commit("brief", 1, None)?;
    producer(&mut entry, "one", 1000)?;
    producer(&mut entry, "two", 2000)?;
    let mut reversed = entry.clone();
    reversed.snapshot.entered_invocations.reverse();
    refused(&store, reversed, "unordered invocations")?;
    store.commit_workflow(entry.clone())?;
    let first = TaskId::new("task-one")?;
    let second = TaskId::new("task-two")?;
    let mut closure = entry.clone();
    settle(&mut closure, "one")?;
    closure.task_rows.remove(&second);
    let mut missing = closure.clone();
    missing.task_rows.clear();
    refused(&store, missing, "missing settlement")?;
    let mut wrong = closure.clone();
    wrong.task_rows = entry.task_rows.clone();
    dispatch::stop(wrong.task_rows.get_mut(&second).ok_or("second task")?)?;
    refused(&store, wrong, "settled the wrong invocation")?;
    let mut retained = closure.clone();
    retained.snapshot.entered_invocations = entry.snapshot.entered_invocations.clone();
    retained.snapshot.open_outputs = entry.snapshot.open_outputs.clone();
    refused(&store, retained, "settled task retaining output credit")?;
    let mut repriced = entry.clone();
    repriced.expected_generation = Some(1);
    repriced.snapshot.generation = 2;
    repriced
        .snapshot
        .open_outputs
        .insert(InvocationId::new("one")?, 1001);
    refused(&store, repriced, "repriced output credit")?;
    for (path, replacement) in [
        ("/state", json!("uncertain")),
        ("/ended_at", Value::Null),
        ("/frozen/entered", json!(false)),
        ("/frozen/accepted_generation", json!(2)),
        ("/frozen/dispatch/request/invocation", json!("two")),
    ] {
        let mut bad = closure.clone();
        let row = bad.task_rows.get_mut(&first).ok_or("first task")?;
        *row.pointer_mut(path).ok_or("missing field")? = replacement;
        refused(&store, bad, path)?;
    }
    store.commit_workflow(closure)?;
    entry.expected_generation = Some(2);
    entry.snapshot.generation = 3;
    entry.task_rows.clear();
    refused(&store, entry, "restoring a settled allowance")?;
    assert_eq!(
        store.workflow_storage_usage()?.artifact_reserved_bytes,
        2000
    );
    assert!(failures(&store)?.is_empty());
    Ok(())
}

fn proof(root: &Path) -> TestResult<Vec<u8>> {
    let db = Database::open(root.join("milkdrift.redb"))?;
    let table = db.begin_read()?.open_table(PROOFS)?;
    Ok(table
        .get("5:briefone")?
        .ok_or("missing proof")?
        .value()
        .to_vec())
}

#[test]
fn an_unrelated_commit_preserves_closed_provenance_without_lending_output_credit() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut change = commit("brief", 1, Some("create"))?;
    producer(&mut change, "one", 1000)?;
    producer(&mut change, "two", 2000)?;
    store.commit_workflow(change.clone())?;
    settle(&mut change, "one")?;
    change.task_rows.remove(&TaskId::new("task-two")?);
    store.commit_workflow(change.clone())?;
    drop(store);
    let closed = proof(root.path())?;
    let saved: Value = serde_json::from_slice(&closed)?;
    assert_eq!(
        saved.get("payload"),
        Some(&json!({
            "key":"5:briefone", "entered":true,"output_limit":null,"managed":null
        }))
    );

    let store = RedbStore::open_with_config(config(root.path()))?;
    change.task_rows.clear();
    change.expected_generation = Some(2);
    change.snapshot.generation = 3;
    change.snapshot.description.push('!');
    store.commit_workflow(change)?;
    let usage = store.workflow_storage_usage()?;
    drop(store);
    assert_eq!(proof(root.path())?, closed);
    check_charges(root.path(), usage)?;

    let store = RedbStore::open_with_config(config(root.path()))?;
    let report = output_request(&store, "late", "brief", &[2; 600], Some("one"), Some(1000))?;
    store.begin_publication(&report)?;
    let pending = store.workflow_storage_usage()?;
    assert_eq!(pending.pending_artifact_bytes, 600);
    assert_eq!(pending.artifact_reserved_bytes, 2000);
    store.write_chunk(report.publication(), 0, &[2; 600])?;
    store.commit_publication(report.publication())?;
    assert!(store.is_committed(report.metadata().reference())?);
    let too_much = output_request(&store, "extra", "brief", &[3; 401], Some("one"), Some(1000))?;
    assert!(store.begin_publication(&too_much).is_err());
    assert_eq!(
        store.workflow_storage_usage()?.artifact_reserved_bytes,
        2000
    );
    assert!(failures(&store)?.is_empty());
    Ok(())
}

#[test]
fn missing_or_stale_proof_cannot_restore_an_old_allowance_or_be_replaced_silently() -> TestResult {
    for stale in [false, true] {
        let root = tempfile::tempdir()?;
        let store = RedbStore::open_with_config(config(root.path()))?;
        let mut change = commit("brief", 1, None)?;
        producer(&mut change, "one", 1000)?;
        producer(&mut change, "two", 2000)?;
        store.commit_workflow(change.clone())?;
        drop(store);
        let open = proof(root.path())?;
        let store = RedbStore::open_with_config(config(root.path()))?;
        settle(&mut change, "one")?;
        change.task_rows.remove(&TaskId::new("task-two")?);
        store.commit_workflow(change.clone())?;
        let before = store.workflow_storage_usage()?;
        drop(store);
        let db = Database::open(root.path().join("milkdrift.redb"))?;
        let write = db.begin_write()?;
        {
            let mut table = write.open_table(PROOFS)?;
            assert!(table.remove("5:briefone")?.is_some());
            if stale {
                table.insert("5:briefone", open.as_slice())?;
            }
        }
        write.commit()?;
        drop(db);

        let store = RedbStore::open_with_config(config(root.path()))?;
        let workflow = &change.snapshot.workflow;
        let report = output_request(
            &store,
            "unsafe",
            "brief",
            &[2; 600],
            Some("one"),
            Some(1000),
        )?;
        assert!(store.begin_publication(&report).is_err());
        assert_eq!(store.workflow_storage_usage()?, before);
        assert!(
            store
                .workflow_task(workflow, 2, &TaskId::new("task-one")?)
                .is_err()
        );
        assert!(store.workflow_tasks(workflow, 2, None, 2).is_err());
        assert!(
            store
                .workflow_task(workflow, 2, &TaskId::new("task-two")?)?
                .is_some()
        );
        assert!(!failures(&store)?.is_empty());
        change.expected_generation = Some(2);
        change.snapshot.generation = 3;
        refused(
            &store,
            change,
            "re-presented terminal row without its exact proof",
        )?;
    }
    Ok(())
}
