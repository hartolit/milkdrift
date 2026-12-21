use super::{accounting::ACTION_OWNERS, check_charges, commit, config, failures};
use milkdrift_blueprint::TaskId;
use milkdrift_persistence::{
    PersistenceError, WorkflowCommandAcceptance, WorkflowCommit, WorkflowCommitOutcome,
    WorkflowReader, WorkflowStorageLimits, WorkflowStore,
};
use milkdrift_redb_store::RedbStore;
use redb::{Database, ReadableTable, Table};
use serde_json::json;
use std::path::Path;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn command(request: &mut WorkflowCommit) -> TestResult<&mut WorkflowCommandAcceptance> {
    request
        .command
        .as_mut()
        .ok_or_else(|| "missing command".into())
}

fn action(id: &str, generation: u64, key: &str, target: &str) -> TestResult<WorkflowCommit> {
    let mut request = commit(id, generation, Some(key))?;
    request.snapshot.reserved_receipts = 0;
    let command = command(&mut request)?;
    command.reserved_action = Some(target.into());
    command.canonical_request = serde_json::to_vec(&json!({"workflow":id, "action":target}))?;
    command.result = json!({"workflow_id":id, "generation":generation});
    Ok(request)
}

fn refused(store: &RedbStore, request: WorkflowCommit) -> TestResult {
    refused_at(store, request, "task_storage")
}

fn refused_at(store: &RedbStore, request: WorkflowCommit, expected: &str) -> TestResult {
    let before = store.workflow_storage_usage()?;
    let command = request.command.clone().ok_or("missing command")?;
    assert!(matches!(
        store.commit_workflow(request),
        Err(PersistenceError::Bounds {
            location,
            ..
        }) if location == expected
    ));
    assert_eq!(store.workflow_storage_usage()?, before);
    assert!(
        store
            .workflow_receipt(&command.actor, &command.key)?
            .is_none()
    );
    Ok(())
}

#[test]
fn a_stop_stays_spent_across_retry_keys_actors_and_restart() -> TestResult {
    let root = tempfile::tempdir()?;
    let open = || {
        RedbStore::open_with_config(config(root.path()).with_workflow_limits(
            WorkflowStorageLimits {
                receipt_entries: 3,
                ..Default::default()
            },
        ))
    };
    let store = open()?;
    let mut initial = commit("job", 1, None)?;
    initial.snapshot.reserved_receipts = 2;
    store.commit_workflow(initial)?;
    let mut first = action("job", 2, "phone:42", "stop:job:first")?;
    first.snapshot.reserved_receipts = 1;
    let WorkflowCommitOutcome::Applied(Some(original)) = store.commit_workflow(first.clone())?
    else {
        return Err("missing original receipt".into());
    };
    assert_eq!(Some(&original.acceptance), first.command.as_ref());
    let before = store.workflow_storage_usage()?;
    drop(store);
    check_charges(root.path(), before)?;
    let store = open()?;
    for (actor, key) in [("alice", "next"), ("bob", "phone:42"), ("bob", "next")] {
        let mut duplicate = action("job", 3, key, "stop:job:first")?;
        command(&mut duplicate)?.actor = actor.into();
        refused(&store, duplicate)?;
    }
    assert_eq!(store.workflow_storage_usage()?, before);
    store.commit_workflow(action("job", 3, "next", "stop:job:second")?)?;
    let full = store.workflow_storage_usage()?;
    assert_eq!((full.receipt_entries, full.reserved_receipts), (2, 1));
    command(&mut first)?.result = json!({"generation":3});
    assert_eq!(
        store.commit_workflow(first.clone())?,
        WorkflowCommitOutcome::Replay(original.clone())
    );
    command(&mut first)?.canonical_request = br#"{"action":"other"}"#.to_vec();
    assert!(matches!(
        store.commit_workflow(first),
        Err(PersistenceError::WorkflowIdempotencyConflict { .. })
    ));
    assert_eq!(store.workflow_receipt("alice", "phone:42")?, Some(original));
    assert_eq!(store.workflow_storage_usage()?, full);
    assert!(failures(&store)?.is_empty());
    Ok(())
}

#[test]
fn a_reserved_action_requires_the_named_transition() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut initial = commit("job", 1, None)?;
    initial.snapshot.document = json!({"schema_version":7});
    initial.snapshot.load = Some(Default::default());
    initial.snapshot.work_index = Some(json!({}));
    initial.snapshot.activity.task_count = 1;
    let task = TaskId::new("one")?;
    initial.task_rows.insert(
        task.clone(),
        json!({"id":"one","state":"queued","stop_requested":false}),
    );
    let mut request = action("job", 2, "stop-now", "stop:job:one")?;
    request.snapshot.document = initial.snapshot.document.clone();
    request.snapshot.load = initial.snapshot.load;
    request.snapshot.work_index = initial.snapshot.work_index.clone();
    request.snapshot.activity.task_count = 1;
    store.commit_workflow(initial)?;
    refused(&store, request.clone())?;
    request.task_rows.insert(
        task,
        json!({"id":"one","state":"stopped","stop_requested":true}),
    );
    for target in [
        "stop:other:one",
        "stop:job:",
        "stop:job:a/b",
        "retry:job:one",
        "stop:job:two",
        "dismiss:job:one",
    ] {
        let mut invalid = request.clone();
        command(&mut invalid)?.reserved_action = Some(target.into());
        refused(&store, invalid)?;
    }
    store.commit_workflow(request)?;
    assert!(failures(&store)?.is_empty());
    Ok(())
}

#[test]
fn dismissal_spends_a_reserved_slot_only_for_its_open_proposal() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()).with_workflow_limits(
        WorkflowStorageLimits {
            receipt_entries: 2,
            ..Default::default()
        },
    ))?;
    let proposal = |status: &str| {
        json!({"admissions":{"plan":{
            "status":status,"expected_generation":1,"aliases":{},"receipt_key":null
        }}})
    };
    let mut initial = commit("job", 1, None)?;
    initial.snapshot.activity.task_count = 1;
    initial.snapshot.document = proposal("pending");
    initial
        .task_rows
        .insert(TaskId::new("plan")?, json!({"id":"plan"}));
    store.commit_workflow(initial)?;
    let mut request = action("job", 2, "review", "dismiss:job:plan")?;
    request.snapshot.activity.task_count = 1;
    request.snapshot.document = proposal("dismissed");
    let mut ordinary = request.clone();
    command(&mut ordinary)?.reserved_action = None;
    refused_at(&store, ordinary, "workflow.storage.receipt_entries")?;
    let mut wrong = request.clone();
    command(&mut wrong)?.reserved_action = Some("dismiss:job:other".into());
    refused(&store, wrong)?;
    store.commit_workflow(request)?;
    let usage = store.workflow_storage_usage()?;
    assert_eq!((usage.receipt_entries, usage.reserved_receipts), (1, 1));
    assert!(failures(&store)?.is_empty());
    drop(store);
    check_charges(root.path(), usage)
}

#[test]
fn the_owner_and_receipt_together_must_fit_the_eight_kibibyte_reservation() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let padded = |id: &str, count: usize| -> TestResult<WorkflowCommit> {
        let mut request = action(id, 2, id, &format!("stop:{id}:task"))?;
        command(&mut request)?.result = json!("x".repeat(count));
        Ok(request)
    };
    // Measure the fixed cost with equal-width identities and an empty result.
    for id in ["a", "b"] {
        store.commit_workflow(commit(id, 1, None)?)?;
    }
    store.commit_workflow(padded("a", 0)?)?;
    let fixed = store.workflow_storage_usage()?.receipt_bytes;
    let remaining = usize::try_from(8192 - fixed)?;
    refused(&store, padded("b", remaining + 1)?)?;
    store.commit_workflow(padded("b", remaining)?)?;
    let usage = store.workflow_storage_usage()?;
    assert_eq!(usage.receipt_bytes, fixed + 8192);
    drop(store);
    check_charges(root.path(), usage)
}

fn edit_owners(
    root: &Path,
    edit: impl FnOnce(&mut Table<'_, &'static str, &'static str>) -> TestResult,
) -> TestResult<RedbStore> {
    let db = Database::open(root.join("milkdrift.redb"))?;
    let write = db.begin_write()?;
    edit(&mut write.open_table(ACTION_OWNERS)?)?;
    write.commit()?;
    drop(db);
    Ok(RedbStore::open_with_config(config(root))?)
}

const SHARED: &str = "stop:a:b:c";
const LEFT: &str = "v2:stop:1:ab:c";
const RIGHT: &str = "v2:stop:3:a:bc";

#[test]
fn colon_collisions_do_not_hide_transplanted_or_lost_owners() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    for (id, key) in [("a", "left"), ("a:b", "right")] {
        store.commit_workflow(commit(id, 1, None)?)?;
        store.commit_workflow(action(id, 2, key, SHARED)?)?;
    }
    assert!(failures(&store)?.is_empty());
    drop(store);
    let store = edit_owners(root.path(), |owners| {
        let right = owners
            .get(RIGHT)?
            .ok_or("missing right")?
            .value()
            .to_owned();
        assert!(owners.insert(LEFT, right.as_str())?.is_some());
        Ok(())
    })?;
    assert_eq!(failures(&store)?, ["task_receipts", "task_action_owners"]);
    drop(store);
    let store = edit_owners(root.path(), |owners| {
        assert!(owners.remove(LEFT)?.is_some());
        Ok(())
    })?;
    assert_eq!(failures(&store)?, ["task_receipts"]);
    Ok(())
}

#[test]
fn the_legacy_actor_mapping_protects_only_its_original_target() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut initial = commit("a", 1, None)?;
    initial.snapshot.reserved_receipts = 2;
    store.commit_workflow(initial)?;
    let mut first = action("a", 2, SHARED, SHARED)?;
    first.snapshot.reserved_receipts = 1;
    let WorkflowCommitOutcome::Applied(Some(receipt)) = store.commit_workflow(first.clone())?
    else {
        return Err("missing acceptance".into());
    };
    drop(store);
    let store = edit_owners(root.path(), |owners| {
        owners.insert(SHARED, "alice")?;
        Ok(())
    })?;
    assert_eq!(failures(&store)?, ["task_action_owners"]);
    drop(store);
    // Isolate the pre-36 owner layout, where the target was also the retry key.
    let store = edit_owners(root.path(), |owners| {
        assert!(owners.remove(LEFT)?.is_some());
        Ok(())
    })?;
    assert_eq!(
        store.commit_workflow(first)?,
        WorkflowCommitOutcome::Replay(receipt)
    );
    refused(&store, action("a", 3, "other-key", SHARED)?)?;
    store.commit_workflow(commit("a:b", 1, None)?)?;
    store.commit_workflow(action("a:b", 2, "other-key", SHARED)?)?;
    assert!(failures(&store)?.is_empty());
    Ok(())
}
