//! A second workflow competes for the same allowance. Settlement makes
//! capacity reusable even though both the task and its receipt remain.
use super::{commit, config, producer, settle};
use milkdrift_blueprint::{MAX_TASK_OUTPUT_BYTES, TaskId};
use milkdrift_persistence::{
    PersistenceError, WorkflowCommit, WorkflowCommitOutcome, WorkflowLoad, WorkflowReader,
    WorkflowStore,
};
use milkdrift_redb_store::RedbStore;
use serde_json::json;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

// Sparse storage fixtures model only their explicit output commitments.
pub(super) fn occupied(live: u64) -> WorkflowLoad {
    WorkflowLoad {
        rows: live,
        reservations: live,
        bytes: WorkflowLoad::RELEASE_BYTES * live,
        ..WorkflowLoad::default()
    }
}

// Two live tasks, a workflow hold slot, one dependency and two obligations.
const BRANCH: WorkflowLoad = WorkflowLoad {
    rows: 3,
    edges: 1,
    checks: 3,
    reservations: 2,
    bytes: 8 * 1024 * 1024,
};

fn branch(id: &str) -> TestResult<WorkflowCommit> {
    let mut request = commit(id, 1, Some(id))?;
    producer(&mut request, "first", MAX_TASK_OUTPUT_BYTES)?;
    let next = TaskId::new("second")?;
    request.task_rows.insert(
        next.clone(),
        json!({
            "id":next,"version":1,"definition":{"dependencies":["task-first"]},
            "previous_definitions":[],"state":"queued","frozen":null,"result":null
        }),
    );
    let snapshot = &mut request.snapshot;
    snapshot.load = Some(BRANCH);
    snapshot.activity.task_count = 2;
    snapshot.activity.active_starts = 1;
    snapshot.unentered_output_bytes = MAX_TASK_OUTPUT_BYTES;
    snapshot.document = json!({"schema_version":7});
    snapshot.work_index = Some(json!([{"live":{"task-first":{}, "second":{}}}]));
    Ok(request)
}

#[test]
fn each_limit_is_shared_and_rejects_the_entire_new_workflow() -> TestResult {
    let root = tempfile::tempdir()?;
    let first = branch("one")?;
    let next = branch("two")?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    store.commit_workflow(first.clone())?;
    let usage = store.workflow_storage_usage()?;
    assert_eq!(usage.active, BRANCH);
    let balances = store.workflow_capacity()?;
    assert_eq!(balances.usage, usage);
    assert_eq!(
        balances.protected_history_bytes,
        usage.reserved_bytes + usage.artifact_reserved_bytes + usage.pending_artifact_bytes
    );
    assert!(balances.protected_history_bytes >= 2 * MAX_TASK_OUTPUT_BYTES);
    assert_eq!(
        balances.charged_history_bytes,
        usage.history_bytes + usage.artifact_content_bytes + balances.protected_history_bytes
    );
    assert_eq!(
        balances.protected_receipt_bytes,
        usage.reserved_receipts * 8192
    );
    assert_eq!(
        balances.charged_receipt_bytes,
        usage.receipt_bytes + balances.protected_receipt_bytes
    );
    assert_eq!(
        balances.charged_receipt_entries,
        usage.receipt_entries + usage.reserved_receipts
    );
    drop(store);

    let exact = BRANCH.checked_add(BRANCH).ok_or("sum")?;
    for (limits, expected) in [
        (WorkflowLoad { rows: 5, ..exact }, "workflow.active.rows"),
        (WorkflowLoad { edges: 1, ..exact }, "workflow.active.edges"),
        (
            WorkflowLoad { checks: 5, ..exact },
            "workflow.active.checks",
        ),
        (
            WorkflowLoad {
                reservations: 3,
                ..exact
            },
            "workflow.active.reservations",
        ),
        (
            WorkflowLoad {
                bytes: exact.bytes - 1,
                ..exact
            },
            "workflow.active.bytes",
        ),
    ] {
        let store = RedbStore::open_with_config(config(root.path()).with_active_limits(limits))?;
        assert_eq!(store.active_limits(), limits);
        assert!(matches!(
            store.commit_workflow(next.clone()),
            Err(PersistenceError::Bounds { location, .. }) if location == expected
        ));
        assert!(store.workflow(&next.snapshot.workflow)?.is_none());
        assert!(store.workflow_receipt("alice", "two")?.is_none());
        assert!(matches!(
            store.commit_workflow(first.clone())?,
            WorkflowCommitOutcome::Replay(_)
        ));
        assert_eq!(store.workflow_storage_usage()?, usage);
    }
    let store = RedbStore::open_with_config(config(root.path()).with_active_limits(exact))?;
    store.commit_workflow(next)?;
    assert_eq!(store.workflow_storage_usage()?.active, exact);
    Ok(())
}

#[test]
fn smaller_limits_preserve_replay_and_transfer_the_slot_until_cleanup() -> TestResult {
    let root = tempfile::tempdir()?;
    let first = branch("one")?;
    let store = RedbStore::open_with_config(config(root.path()).with_active_limits(BRANCH))?;
    store.commit_workflow(first.clone())?;
    let usage = store.workflow_storage_usage()?;
    drop(store);

    let reduced = WorkflowLoad {
        rows: 1,
        reservations: 1,
        bytes: WorkflowLoad::RELEASE_BYTES,
        ..BRANCH
    };
    let open = || RedbStore::open_with_config(config(root.path()).with_active_limits(reduced));
    let store = open()?;
    assert!(matches!(
        store.commit_workflow(first.clone())?,
        WorkflowCommitOutcome::Replay(_)
    ));
    let mut conflict = first.clone();
    conflict
        .command
        .as_mut()
        .ok_or("command")?
        .canonical_request = b"{}".to_vec();
    assert!(matches!(
        store.commit_workflow(conflict),
        Err(PersistenceError::WorkflowIdempotencyConflict { .. })
    ));
    assert_eq!(store.workflow_storage_usage()?, usage);
    let mut close = first.clone();
    settle(&mut close, "first")?;
    close.snapshot.activity.active_starts = 0;
    close.snapshot.work_index = Some(json!([{"live":{"second":{}}}]));
    let waiting = WorkflowLoad {
        rows: 2,
        checks: 2,
        reservations: 1,
        bytes: BRANCH.bytes / 2,
        ..BRANCH
    };
    close.snapshot.load = Some(waiting);
    store.commit_workflow(close)?;
    drop(store);

    let store = open()?;
    let pending = store.workflow_storage_usage()?;
    assert_eq!(pending.active.reservations, 2);
    assert_eq!(
        pending.active.bytes,
        waiting.bytes + WorkflowLoad::RELEASE_BYTES
    );
    let workflow = &first.snapshot.workflow;
    assert!(matches!(
        store.workflow_pending_releases(workflow, 1),
        Err(PersistenceError::WorkflowGenerationConflict { .. })
    ));
    assert_eq!(store.workflow_pending_releases(workflow, 2)?, 1);
    let page = store.workflow_settlements(workflow, 2, None, 1)?;
    let release = page.first().ok_or("missing release")?;
    store.acknowledge_workflow_settlement(release)?;
    store.acknowledge_workflow_settlement(release)?;
    assert_eq!(store.workflow_pending_releases(workflow, 2)?, 0);
    assert_eq!(store.workflow_capacity()?.usage.active, waiting);
    assert!(store.workflow_receipt("alice", "one")?.is_some());
    Ok(())
}

#[test]
fn a_missing_or_inconsistent_load_cannot_hide_a_waiting_task() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let before = store.workflow_storage_usage()?;
    for load in [
        None,
        Some(WorkflowLoad {
            reservations: 1,
            ..BRANCH
        }),
        Some(WorkflowLoad { rows: 1, ..BRANCH }),
        Some(WorkflowLoad { bytes: 1, ..BRANCH }),
    ] {
        let mut bad = branch("one")?;
        bad.snapshot.load = load;
        assert!(matches!(
            store.commit_workflow(bad),
            Err(PersistenceError::InvalidDocument(_))
        ));
        assert_eq!(store.workflow_storage_usage()?, before);
    }
    let mut bad = branch("one")?;
    bad.snapshot.work_index = Some(json!([{"live":{"task-first":{}}}]));
    assert!(store.commit_workflow(bad).is_err());
    assert!(store.workflow_receipt("alice", "one")?.is_none());
    assert_eq!(store.workflow_storage_usage()?, before);
    Ok(())
}
