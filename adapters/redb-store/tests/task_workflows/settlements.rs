use super::{commit, config};
use milkdrift_blueprint::{MAX_LIVE_WORKFLOW_TASKS, MAX_TASK_OUTPUT_BYTES, TaskId, WorkflowId};
use milkdrift_capability::InvocationId;
use milkdrift_persistence::{
    AttemptId, PersistenceError, WorkflowCommit, WorkflowCommitOutcome, WorkflowReader,
    WorkflowSettlement, WorkflowStorageLimits, WorkflowStore,
};
use milkdrift_redb_store::RedbStore;
use redb::{Database, TableDefinition};
use serde_json::{Value, json};
use std::path::Path;

const SETTLEMENTS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new("milkdrift.v2.tasks.settlements");
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn release(name: &str) -> TestResult<WorkflowSettlement> {
    Ok(WorkflowSettlement {
        workflow: WorkflowId::new("brief")?,
        task: TaskId::new(name)?,
        attempt: AttemptId::new(format!("attempt-{name}"))?,
        invocation: InvocationId::new(format!("invoke-{name}"))?,
    })
}

fn row(release: &WorkflowSettlement, state: &str) -> Value {
    json!({
        "id":release.task, "version":1, "definition":{}, "previous_definitions":[],
        "state":state, "ended_at":(state == "stopped").then_some(10), "result":null,
        "frozen":{
            "accepted_generation":1,"definition":{},"inputs":{},"entered":false,"reports":[],
            "dispatch":{"run":release.workflow,"node":release.task,"attempt":release.attempt,
                "request":{"invocation":release.invocation},"entry_authorization":{}}
        }
    })
}

fn request(generation: u64, count: u32) -> TestResult<WorkflowCommit> {
    let mut request = commit("brief", generation, (generation == 1).then_some("create"))?;
    request.snapshot.activity.task_count = count;
    request.snapshot.document = json!({"schema_version":6});
    request.snapshot.work_index = Some(json!({}));
    request.snapshot.load = Some(Default::default());
    Ok(request)
}

fn encoded(root: &Path) -> TestResult<Vec<u8>> {
    let db = Database::open(root.join("milkdrift.redb"))?;
    let table = db.begin_read()?.open_table(SETTLEMENTS)?;
    Ok(table
        .get("brief")?
        .ok_or("missing settlement index")?
        .value()
        .to_vec())
}

#[test]
fn settlement_keeps_its_slot_until_cleanup_even_when_admission_races_the_terminal() -> TestResult {
    let root = tempfile::tempdir()?;
    // Let the executor release count bind before storage bytes do.
    let open = || {
        RedbStore::open_with_config(config(root.path()).with_workflow_limits(
            WorkflowStorageLimits {
                history_bytes: WorkflowStorageLimits::MAXIMUM.history_bytes,
                ..Default::default()
            },
        ))
    };
    let store = open()?;
    let queued = MAX_LIVE_WORKFLOW_TASKS - 2;
    let mut first = request(1, queued)?;
    first.snapshot.unentered_output_bytes = u64::from(queued) * MAX_TASK_OUTPUT_BYTES;
    first.snapshot.activity.active_starts = 2;
    super::producer(&mut first, "closing", 1)?;
    super::producer(&mut first, "running", 1)?;
    first.snapshot.load = Some(super::active::occupied(u64::from(MAX_LIVE_WORKFLOW_TASKS)));
    let mut close = first.clone();
    for number in 0..queued {
        let task = TaskId::new(format!("waiting-{number}"))?;
        first
            .task_rows
            .insert(task.clone(), json!({"id":task,"state":"queued"}));
    }
    store.commit_workflow(first)?;
    super::settle(&mut close, "closing")?;
    close.snapshot.load = Some(super::active::occupied(u64::from(
        MAX_LIVE_WORKFLOW_TASKS - 1,
    )));
    close.snapshot.activity.active_starts = 1;
    let workflow = close.snapshot.workflow.clone();
    let mut add = close.clone();
    add.command = commit("brief", 2, Some("append"))?.command;
    add.snapshot.activity.task_count += 1;
    add.snapshot.unentered_output_bytes += MAX_TASK_OUTPUT_BYTES;
    add.snapshot.load = Some(super::active::occupied(u64::from(MAX_LIVE_WORKFLOW_TASKS)));
    add.task_rows.insert(
        TaskId::new("extra")?,
        json!({"id":"extra","state":"queued"}),
    );

    // In the first attempt the release is part of this write. On retry
    // after restart it is already pending. Neither may spend its slot.
    let refused = |store: &RedbStore, add: &WorkflowCommit| -> TestResult {
        let usage = store.workflow_storage_usage()?;
        let before = store.workflow(&workflow)?;
        assert!(matches!(
            store.commit_workflow(add.clone()),
            Err(PersistenceError::Bounds { location: "task_storage", reason })
                if reason.contains("pending executor releases")
        ));
        assert_eq!(store.workflow_storage_usage()?, usage);
        assert_eq!(store.workflow(&workflow)?, before);
        assert!(store.workflow_receipt("alice", "append")?.is_none());
        Ok(())
    };
    refused(&store, &add)?;
    assert!(
        store
            .workflow_settlements(&workflow, 1, None, 1)?
            .is_empty()
    );
    store.commit_workflow(close)?;
    drop(store);

    let store = open()?;
    add.expected_generation = Some(2);
    add.snapshot.generation = 3;
    add.task_rows.retain(|task, _| task.as_str() == "extra");
    refused(&store, &add)?;
    let pending = store.workflow_settlements(&workflow, 2, None, 2)?;
    assert_eq!(pending.len(), 1);
    let item = pending.first().ok_or("lost executor release")?;
    assert_eq!(item.invocation.as_str(), "closing");
    store.acknowledge_workflow_settlement(item)?;
    store.commit_workflow(add.clone())?;
    assert!(matches!(
        store.commit_workflow(add)?,
        WorkflowCommitOutcome::Replay(_)
    ));
    assert!(
        store
            .workflow_settlements(&workflow, 3, None, 1)?
            .is_empty()
    );
    Ok(())
}

#[test]
fn terminal_releases_page_in_order_and_survive_unrelated_edits() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut create = request(1, 203)?;
    let first = release("task-000")?;
    let workflow = &first.workflow;
    for n in 0..=200 {
        let item = release(&format!("task-{n:03}"))?;
        create
            .task_rows
            .insert(item.task.clone(), row(&item, "stopped"));
    }
    let uncertain = release("uncertain")?;
    create
        .task_rows
        .insert(uncertain.task.clone(), row(&uncertain, "uncertain"));
    create.task_rows.insert(
        TaskId::new("withdrawn")?,
        json!({
            "id":"withdrawn", "state":"stopped", "ended_at":10, "frozen":null
        }),
    );
    store.commit_workflow(create.clone())?;
    for limit in [0, 201] {
        assert!(
            store
                .workflow_settlements(workflow, 1, None, limit)
                .is_err()
        );
    }
    let page = store.workflow_settlements(workflow, 1, None, 200)?;
    assert_eq!(page.len(), 200);
    for (n, actual) in page.iter().enumerate() {
        assert_eq!(actual, &release(&format!("task-{n:03}"))?);
    }
    let last = release("task-200")?;
    let after = page.last().ok_or("no first page")?;
    assert_eq!(
        store.workflow_settlements(workflow, 1, Some(&after.task), 200)?,
        std::slice::from_ref(&last)
    );
    assert!(
        store
            .workflow_settlements(workflow, 1, Some(&last.task), 1)?
            .is_empty()
    );
    assert!(store.acknowledge_workflow_settlement(&uncertain).is_err());

    store.commit_workflow(request(2, 203)?)?;
    assert!(matches!(
        store.workflow_settlements(workflow, 1, None, 1),
        Err(PersistenceError::WorkflowGenerationConflict { .. })
    ));
    // The host can return after an unrelated edit. An exact release still
    // applies, and neither a receipt retry nor a later edit can recreate it.
    store.acknowledge_workflow_settlement(&first)?;
    let mut edit = request(3, 203)?;
    edit.task_rows
        .insert(first.task.clone(), row(&first, "stopped"));
    store.commit_workflow(edit)?;
    assert!(matches!(
        store.commit_workflow(create)?,
        WorkflowCommitOutcome::Replay(_)
    ));
    let remaining = store.workflow_settlements(workflow, 3, None, 200)?;
    assert_eq!(remaining.len(), 200);
    assert_eq!(remaining.first(), Some(&release("task-001")?));
    assert_eq!(remaining.last(), Some(&last));
    Ok(())
}

#[test]
fn only_the_exact_terminal_attempt_can_be_acknowledged_and_refunded_once() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let item = release("one")?;
    let mut create = request(1, 1)?;
    create
        .task_rows
        .insert(item.task.clone(), row(&item, "stopped"));
    store.commit_workflow(create)?;
    let before = store.workflow_storage_usage()?;
    drop(store);
    let pending = encoded(root.path())?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let snapshot = store.workflow(&item.workflow)?;
    let wrong = release("wrong")?;
    let refusals = [
        WorkflowSettlement {
            invocation: wrong.invocation,
            ..item.clone()
        },
        WorkflowSettlement {
            attempt: wrong.attempt,
            ..item.clone()
        },
        WorkflowSettlement {
            task: wrong.task,
            ..item.clone()
        },
    ];
    for invalid in &refusals {
        assert!(store.acknowledge_workflow_settlement(invalid).is_err());
    }
    assert_eq!(store.workflow_storage_usage()?, before);
    store.acknowledge_workflow_settlement(&item)?;
    let after = store.workflow_storage_usage()?;
    store.acknowledge_workflow_settlement(&item)?;
    for invalid in &refusals {
        assert!(store.acknowledge_workflow_settlement(invalid).is_err());
    }
    assert_eq!(store.workflow_storage_usage()?, after);
    assert_eq!(store.workflow(&item.workflow)?, snapshot);
    assert!(
        store
            .workflow_settlements(&item.workflow, 1, None, 1)?
            .is_empty()
    );
    drop(store);
    let empty = encoded(root.path())?;
    let refund = pending.len().checked_sub(empty.len()).ok_or("index grew")?;
    assert!(refund > 0);
    let mut expected = before;
    assert_eq!(before.active.reservations, 1);
    assert_eq!(
        before.active.bytes,
        milkdrift_persistence::WorkflowLoad::RELEASE_BYTES
    );
    expected.active = Default::default();
    expected.history_bytes = expected
        .history_bytes
        .checked_sub(refund as u64)
        .ok_or("underflow")?;
    assert_eq!(after, expected);
    Ok(())
}

#[test]
fn malformed_settlement_or_reopening_a_closed_dispatch_aborts_the_whole_change() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let item = release("one")?;
    let mut create = request(1, 1)?;
    create
        .task_rows
        .insert(item.task.clone(), row(&item, "running"));
    store.commit_workflow(create)?;
    let before = store.workflow_storage_usage()?;
    for (path, replacement) in [
        ("/state", json!("uncertain")),
        ("/ended_at", Value::Null),
        ("/ended_at", json!("unknown")),
        ("/frozen/dispatch/run", json!("another")),
        ("/frozen/dispatch/node", json!("other")),
        ("/frozen/dispatch/attempt", json!("different")),
        ("/frozen/dispatch/request/invocation", json!("different")),
    ] {
        let mut next = row(&item, "stopped");
        *next.pointer_mut(path).ok_or("missing field")? = replacement;
        let mut change = request(2, 1)?;
        change.task_rows.insert(item.task.clone(), next);
        assert!(store.commit_workflow(change).is_err(), "accepted {path}");
        assert_eq!(store.workflow_storage_usage()?, before);
        assert!(
            store
                .workflow_settlements(&item.workflow, 1, None, 1)?
                .is_empty()
        );
    }
    let mut settle = request(2, 1)?;
    settle
        .task_rows
        .insert(item.task.clone(), row(&item, "stopped"));
    store.commit_workflow(settle)?;
    store.acknowledge_workflow_settlement(&item)?;
    let mut reopen = request(3, 1)?;
    reopen
        .task_rows
        .insert(item.task.clone(), row(&item, "running"));
    assert!(store.commit_workflow(reopen).is_err());
    assert!(
        store
            .workflow_settlements(&item.workflow, 2, None, 1)?
            .is_empty()
    );
    Ok(())
}

#[test]
fn stale_transplanted_or_damaged_rows_cannot_hide_a_release() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("milkdrift.redb");
    let store = RedbStore::open_with_config(config(root.path()))?;
    let item = release("one")?;
    let mut create = request(1, 1)?;
    create
        .task_rows
        .insert(item.task.clone(), row(&item, "running"));
    store.commit_workflow(create)?;
    drop(store);
    let old = encoded(root.path())?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut settle = request(2, 1)?;
    settle
        .task_rows
        .insert(item.task.clone(), row(&item, "stopped"));
    store.commit_workflow(settle)?;
    for generation in 1..=2 {
        store.commit_workflow(commit("other", generation, None)?)?;
    }
    let before = store.workflow_storage_usage()?;
    drop(store);
    let other = {
        let db = Database::open(&path)?;
        let table = db.begin_read()?.open_table(SETTLEMENTS)?;
        table
            .get("other")?
            .ok_or("missing other index")?
            .value()
            .to_vec()
    };
    let mut damaged = encoded(root.path())?;
    let from = b"attempt-one";
    let offset = damaged
        .windows(from.len())
        .position(|field| field == from)
        .ok_or("missing attempt")?;
    *damaged.get_mut(offset).ok_or("missing byte")? = b'b';
    for replacement in [old, other, damaged] {
        let db = Database::open(&path)?;
        let write = db.begin_write()?;
        write
            .open_table(SETTLEMENTS)?
            .insert("brief", replacement.as_slice())?;
        write.commit()?;
        drop(db);
        let store = RedbStore::open_with_config(config(root.path()))?;
        assert!(
            store
                .workflow_settlements(&item.workflow, 2, None, 1)
                .is_err()
        );
        assert!(store.acknowledge_workflow_settlement(&item).is_err());
        assert!(store.commit_workflow(request(3, 1)?).is_err());
        assert_eq!(store.workflow_storage_usage()?, before);
    }
    let db = Database::open(&path)?;
    let write = db.begin_write()?;
    write.open_table(SETTLEMENTS)?.remove("brief")?;
    write.commit()?;
    drop(db);
    assert!(RedbStore::open_with_config(config(root.path())).is_err());
    Ok(())
}

#[cfg(feature = "test-admin")]
#[test]
fn interrupted_ack_reopens_with_both_the_obligation_and_its_charge_or_neither() -> TestResult {
    use milkdrift_redb_store::FaultPoint::{AfterSettlementAckCommit, BeforeSettlementAckCommit};
    for point in [BeforeSettlementAckCommit, AfterSettlementAckCommit] {
        let root = tempfile::tempdir()?;
        let store = RedbStore::open_with_config(
            config(root.path())
                .with_fault_injector(std::sync::Arc::new(super::fault::FailOnce::new(point))),
        )?;
        let item = release("one")?;
        let mut create = request(1, 1)?;
        create
            .task_rows
            .insert(item.task.clone(), row(&item, "stopped"));
        store.commit_workflow(create)?;
        let before = store.workflow_storage_usage()?;
        assert!(store.acknowledge_workflow_settlement(&item).is_err());
        drop(store);
        let store = RedbStore::open_with_config(config(root.path()))?;
        let page = store.workflow_settlements(&item.workflow, 1, None, 1)?;
        let observed = store.workflow_storage_usage()?;
        if point == BeforeSettlementAckCommit {
            assert_eq!(page, std::slice::from_ref(&item));
            assert_eq!(observed, before);
        } else {
            assert!(page.is_empty());
            assert!(observed.history_bytes < before.history_bytes);
        }
        store.acknowledge_workflow_settlement(&item)?;
        let after = store.workflow_storage_usage()?;
        assert!(after.history_bytes < before.history_bytes);
        assert_eq!(after.active, milkdrift_persistence::WorkflowLoad::default());
        if point == AfterSettlementAckCommit {
            assert_eq!(after, observed);
        }
        assert!(
            store
                .workflow_settlements(&item.workflow, 1, None, 1)?
                .is_empty()
        );
    }
    Ok(())
}
