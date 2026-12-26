use super::{check_charges, commit, config, failures, producer, settle};
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_persistence::{
    PersistenceError, StorageFailureClass, TimestampMillis, WorkflowCommit, WorkflowCommitOutcome,
    WorkflowStorageLimits, WorkflowStore, WorkflowWake, WorkflowWakeReason as Reason,
    WorkflowWakeTimes,
};
use milkdrift_redb_store::RedbStore;
use redb::{Database, TableDefinition};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const WAKES: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new("milkdrift.v2.tasks.wakes");
const LAST: TimestampMillis = TimestampMillis::new(u64::MAX);

fn scheduled(id: &str, generation: u64, due: u64) -> TestResult<WorkflowCommit> {
    let mut change = commit(id, generation, None)?;
    change.snapshot.activity.schedule = true;
    change.snapshot.activity.wakes = Some(WorkflowWakeTimes {
        schedule: Some(TimestampMillis::new(due)),
        deadline: None,
        peer: None,
    });
    Ok(change)
}

fn one(store: &RedbStore, reason: Reason) -> TestResult<WorkflowWake> {
    let page = store.workflow_wakes(reason, LAST, None, 200)?;
    assert!(page.next.is_none());
    assert_eq!(page.items.len(), 1);
    let wake = page.items.into_iter().next().ok_or("lost wake")?;
    assert_eq!(wake.reason, reason);
    assert_eq!(store.next_workflow_wake(reason)?, Some(wake.due));
    Ok(wake)
}

#[test]
fn due_pages_order_by_time_and_identity_and_skip_parked_workflows() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    for (name, time) in [("a", 19), ("z", 10), ("b:1", 10), ("final", u64::MAX)] {
        store.commit_workflow(scheduled(name, 1, time)?)?;
    }
    let mut parked = commit("parked", 1, None)?;
    parked.snapshot.activity.schedule = true;
    parked.snapshot.activity.wakes = Some(WorkflowWakeTimes::default());
    store.commit_workflow(parked)?;
    let kind = Reason::Schedule;
    for limit in [0, 201] {
        assert!(matches!(
            store.workflow_wakes(kind, LAST, None, limit),
            Err(PersistenceError::Bounds { .. })
        ));
    }
    let at = TimestampMillis::new(10);
    assert_eq!(store.next_workflow_wake(kind)?, Some(at));
    assert!(
        store
            .workflow_wakes(kind, TimestampMillis::new(9), None, 200)?
            .items
            .is_empty()
    );
    let page = store.workflow_wakes(kind, at, None, 1)?;
    let first = page.items.first().ok_or("first item")?;
    assert_eq!(page.next, Some((at, WorkflowId::new("b:1")?)));
    // The cursor remains usable after the first key moves. A busy
    // workflow rejoining later must leave the neighbor visible.
    store.reschedule_workflow_wake(first, Some(TimestampMillis::new(18)))?;
    let rest = store.workflow_wakes(kind, at, page.next.as_ref(), 1)?;
    assert_eq!(rest.items.len(), 1);
    assert_eq!(
        rest.items.first().ok_or("second item")?.workflow.as_str(),
        "z"
    );
    assert!(rest.next.is_none());
    let later = store.workflow_wakes(kind, LAST, page.next.as_ref(), 4)?;
    assert_eq!(
        later
            .items
            .iter()
            .map(|wake| (wake.due.get(), wake.workflow.as_str()))
            .collect::<Vec<_>>(),
        [(10, "z"), (18, "b:1"), (19, "a"), (u64::MAX, "final")]
    );
    assert!(later.next.is_none());
    let usage = store.workflow_storage_usage()?;
    drop(store);
    check_charges(root.path(), usage)
}

#[test]
fn large_header_reads_continue_before_the_row_limit() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    for n in 0..65 {
        let mut change = scheduled(&format!("workflow-{n:02}"), 1, 10)?;
        change.snapshot.description = "x".repeat(64 * 1024);
        store.commit_workflow(change)?;
    }
    let first = store.workflow_wakes(Reason::Schedule, LAST, None, 200)?;
    let after = first.next.ok_or("oversized wake page")?;
    let rest = store.workflow_wakes(Reason::Schedule, LAST, Some(&after), 200)?;
    assert!(rest.next.is_none());
    let combined = first.items.iter().chain(&rest.items);
    assert!(
        combined
            .map(|wake| wake.workflow.as_str().to_owned())
            .eq((0..65).map(|n| format!("workflow-{n:02}")))
    );
    Ok(())
}

#[test]
fn delay_at_capacity_survives_restart_and_cannot_overwrite_a_newer_coordinate() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut request = scheduled("job", 1, 10)?;
    request.snapshot.activity.cancel = true;
    request.snapshot.activity.assess = true;
    let accepted = request.snapshot.workflow.clone();
    store.commit_workflow(request)?;
    let before = store.workflow_storage_usage()?;
    let snapshot = store.workflow(&accepted)?;
    drop(store);
    let exact = config(root.path()).with_workflow_limits(WorkflowStorageLimits {
        history_bytes: before.history_bytes + before.reserved_bytes,
        ..Default::default()
    });
    let store = RedbStore::open_with_config(exact)?;
    assert!(
        store
            .commit_workflow(scheduled("too-many", 1, 11)?)
            .is_err()
    );
    let old = one(&store, Reason::Schedule)?;
    for kind in [Reason::Schedule, Reason::Cancel, Reason::Assess] {
        let wake = one(&store, kind)?;
        assert_eq!(wake.due.get(), 10);
        for invalid in [None, Some(TimestampMillis::new(9)), Some(wake.due)] {
            assert!(matches!(
                store.reschedule_workflow_wake(&wake, invalid),
                Err(PersistenceError::Bounds { .. })
            ));
        }
        store.reschedule_workflow_wake(&wake, Some(LAST))?;
    }
    assert_eq!(store.workflow_storage_usage()?, before);
    assert_eq!(store.workflow(&accepted)?, snapshot);
    drop(store);
    let store = RedbStore::open_with_config(config(root.path()))?;
    // Retry an already committed delay after losing its reply. A
    // different stale retry cannot bring the same generation forward.
    store.reschedule_workflow_wake(&old, Some(LAST))?;
    store.reschedule_workflow_wake(&old, Some(TimestampMillis::new(99)))?;
    for kind in [Reason::Schedule, Reason::Cancel, Reason::Assess] {
        assert_eq!(one(&store, kind)?.due, LAST);
    }
    store.commit_workflow(scheduled("job", 2, 10)?)?;
    store.reschedule_workflow_wake(&old, Some(LAST))?;
    let fresh = one(&store, Reason::Schedule)?;
    assert_eq!(fresh.generation, 2);
    assert_eq!(fresh.due.get(), 10);
    assert_eq!(store.next_workflow_wake(Reason::Cancel)?, None);
    assert_eq!(store.next_workflow_wake(Reason::Assess)?, None);
    assert!(failures(&store)?.is_empty());
    Ok(())
}

#[test]
fn occupied_slots_and_cleanup_share_recovery_until_both_have_finished() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut other = commit("other", 1, None)?;
    producer(&mut other, "external", 100)?;
    other.snapshot.activity.active_starts = 1;
    other.snapshot.activity.wakes = Some(WorkflowWakeTimes::default());
    store.commit_workflow(other)?;
    let mut work = commit("job", 1, Some("create"))?;
    producer(&mut work, "left", 100)?;
    producer(&mut work, "right", 100)?;
    work.snapshot.activity.active_starts = 2;
    work.snapshot.activity.schedule = true;
    let create = work.clone();
    store.commit_workflow(work.clone())?;
    let initial = one(&store, Reason::Schedule)?;
    // This workflow predates exact wake times. An idle inspection can
    // finish scheduling, but only the owner can change a time limit.
    store.reschedule_workflow_wake(&initial, None)?;
    assert_eq!(store.next_workflow_wake(Reason::Schedule)?, None);
    let deadline = one(&store, Reason::Deadline)?;
    assert_eq!(deadline.due.get(), 10);
    assert!(
        store
            .reschedule_workflow_wake(&deadline, Some(LAST))
            .is_err()
    );
    assert_eq!(store.active_workflow_starts()?, 3);
    settle(&mut work, "left")?;
    work.snapshot.activity.active_starts = 1;
    work.snapshot.activity.wakes = Some(WorkflowWakeTimes {
        schedule: None,
        deadline: Some(TimestampMillis::new(500)),
        peer: None,
    });
    let mut closing = work.clone();
    closing.task_rows.remove(&TaskId::new("task-right")?);
    store.commit_workflow(closing)?;
    assert_eq!(one(&store, Reason::Deadline)?.due.get(), 500);
    assert_eq!(store.active_workflow_starts()?, 2);
    let release = one(&store, Reason::Release)?;
    assert!(store.reschedule_workflow_wake(&release, None).is_err());
    store.reschedule_workflow_wake(&release, Some(LAST))?;
    drop(store);
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert_eq!(store.active_workflow_starts()?, 2);
    assert_eq!(one(&store, Reason::Release)?.due, LAST);
    let first = store.workflow_wakes(Reason::Recovery, TimestampMillis::new(0), None, 1)?;
    let recovering = first.items.first().ok_or("missing recovery")?;
    assert_eq!(recovering.workflow, work.snapshot.workflow);
    assert!(
        store
            .reschedule_workflow_wake(recovering, Some(LAST))
            .is_err()
    );
    let pending = store.workflow_settlements(&work.snapshot.workflow, 2, None, 1)?;
    let left = pending.first().ok_or("missing release")?;
    store.acknowledge_workflow_settlement(left)?;
    assert_eq!(store.next_workflow_wake(Reason::Release)?, None);
    assert_eq!(
        store
            .workflow_wakes(Reason::Recovery, LAST, None, 2)?
            .items
            .len(),
        2
    );
    settle(&mut work, "right")?;
    work.task_rows.remove(&TaskId::new("task-left")?);
    work.snapshot.activity.active_starts = 0;
    work.snapshot.activity.wakes = Some(WorkflowWakeTimes::default());
    work.snapshot.updated_at = TimestampMillis::new(20);
    store.commit_workflow(work)?;
    assert_eq!(one(&store, Reason::Release)?.due.get(), 20);
    let next = store.workflow_wakes(Reason::Recovery, LAST, first.next.as_ref(), 2)?;
    assert_eq!(next.items.len(), 1);
    assert_eq!(
        next.items
            .first()
            .ok_or("missing neighbor")?
            .workflow
            .as_str(),
        "other"
    );
    let pending = store.workflow_settlements(&release.workflow, 3, None, 1)?;
    let right = pending.first().ok_or("missing final release")?;
    store.acknowledge_workflow_settlement(right)?;
    store.acknowledge_workflow_settlement(right)?;
    assert!(matches!(
        store.commit_workflow(create)?,
        WorkflowCommitOutcome::Replay(_)
    ));
    assert_eq!(one(&store, Reason::Recovery)?.workflow.as_str(), "other");
    assert_eq!(store.next_workflow_wake(Reason::Release)?, None);
    assert_eq!(store.next_workflow_wake(Reason::Deadline)?, None);
    assert_eq!(store.active_workflow_starts()?, 1);
    assert!(failures(&store)?.is_empty());
    let usage = store.workflow_storage_usage()?;
    drop(store);
    check_charges(root.path(), usage)
}

#[test]
fn due_reads_check_their_own_generation_without_scanning_idle_headers() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("milkdrift.redb");
    let store = RedbStore::open_with_config(config(root.path()))?;
    store.commit_workflow(commit("idle", 1, None)?)?;
    store.commit_workflow(scheduled("job", 1, 10)?)?;
    drop(store);
    let headers = TableDefinition::<&str, &[u8]>::new("milkdrift.v2.tasks.headers");
    let first_header = {
        let db = Database::open(&path)?;
        let write = db.begin_write()?;
        write
            .open_table(headers)?
            .insert("idle", b"unreadable".as_slice())?;
        write.commit()?;
        let table = db.begin_read()?.open_table(headers)?;
        table.get("job")?.ok_or("missing header")?.value().to_vec()
    };
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert!(store.workflow_headers(None, 1).is_err());
    assert_eq!(one(&store, Reason::Schedule)?.workflow.as_str(), "job");
    store.commit_workflow(scheduled("job", 2, 10)?)?;
    let wake = one(&store, Reason::Schedule)?;
    drop(store);
    {
        let db = Database::open(&path)?;
        let write = db.begin_write()?;
        write
            .open_table(headers)?
            .insert("job", first_header.as_slice())?;
        write.commit()?;
    }
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert!(store.next_workflow_wake(Reason::Schedule).is_err());
    assert!(store.reschedule_workflow_wake(&wake, Some(LAST)).is_err());
    Ok(())
}

fn move_due_key(path: &std::path::Path, moved: &str) -> TestResult {
    let db = Database::open(path)?;
    let write = db.begin_write()?;
    {
        let mut table = write.open_table(WAKES)?;
        let bytes = table
            .remove(format!("s{:020}job", 10).as_str())?
            .ok_or("lost schedule")?
            .value()
            .to_vec();
        table.insert(moved, bytes.as_slice())?;
    }
    write.commit()?;
    Ok(())
}

#[test]
fn parking_a_due_key_cannot_hide_work_behind_an_empty_page() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    store.commit_workflow(commit("idle", 1, None)?)?;
    store.commit_workflow(scheduled("job", 1, 10)?)?;
    drop(store);
    move_due_key(
        &root.path().join("milkdrift.redb"),
        "s____________________job",
    )?;
    // The total number of rows is unchanged. The idle workflow sorts
    // first in the parked range and must witness the formerly due work.
    assert!(matches!(
        RedbStore::open_with_config(config(root.path())),
        Err(PersistenceError::Storage {
            class: StorageFailureClass::Corruption,
            ..
        })
    ));
    Ok(())
}

#[test]
fn a_future_key_witnesses_a_missing_interior_wake_even_on_an_empty_continuation() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    store.commit_workflow(commit("idle", 1, None)?)?;
    // Keep the parked end of the range unchanged too. Otherwise its
    // new last key would break the wrap to the first reason at open.
    store.commit_workflow(commit("sleeping", 1, None)?)?;
    for (name, at) in [("early", 1), ("job", 10), ("late", 20)] {
        store.commit_workflow(scheduled(name, 1, at)?)?;
    }
    let time = TimestampMillis::new(10);
    let first = store.workflow_wakes(Reason::Schedule, time, None, 1)?;
    let after = first.next.ok_or("lost continuation")?;
    drop(store);
    move_due_key(
        &root.path().join("milkdrift.redb"),
        "s____________________job",
    )?;
    // Open checks the boundaries only. The first future key follows
    // the missing interior work, so even returning no items must fail.
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert!(matches!(
        store.workflow_wakes(Reason::Schedule, time, Some(&after), 1),
        Err(PersistenceError::Storage {
            class: StorageFailureClass::Corruption,
            ..
        })
    ));
    Ok(())
}

#[test]
fn damaged_or_missing_wake_coordinates_refuse_inspection_or_open() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("milkdrift.redb");
    let store = RedbStore::open_with_config(config(root.path()))?;
    store.commit_workflow(scheduled("job", 1, 10)?)?;
    let wake = one(&store, Reason::Schedule)?;
    // Keep both boundaries intact. A page through the damaged interior
    // and inspection of this workflow must still reject the substitution.
    store.commit_workflow(scheduled("early", 1, 1)?)?;
    store.commit_workflow(scheduled("late", 1, 20)?)?;
    let before = store.workflow_storage_usage()?;
    drop(store);
    let moved = format!("s{:020}job", 11);
    move_due_key(&path, &moved)?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert!(store.next_workflow_wake(Reason::Schedule).is_err());
    assert!(store.reschedule_workflow_wake(&wake, Some(LAST)).is_err());
    assert!(store.commit_workflow(scheduled("job", 2, 10)?).is_err());
    assert_eq!(store.workflow_storage_usage()?, before);
    assert!(!failures(&store)?.is_empty());
    drop(store);
    {
        let db = Database::open(&path)?;
        let write = db.begin_write()?;
        write.open_table(WAKES)?.remove(moved.as_str())?;
        write.commit()?;
    }
    assert!(RedbStore::open_with_config(config(root.path())).is_err());
    Ok(())
}

#[cfg(feature = "test-admin")]
#[test]
fn a_lost_commit_reply_preserves_either_all_wakes_and_charges_or_none() -> TestResult {
    use milkdrift_redb_store::FaultPoint::{AfterCommandCommit, BeforeCommandCommit};
    for point in [BeforeCommandCommit, AfterCommandCommit] {
        let root = tempfile::tempdir()?;
        let store = RedbStore::open_with_config(
            config(root.path())
                .with_fault_injector(std::sync::Arc::new(super::fault::FailOnce::new(point))),
        )?;
        let mut work = commit("job", 1, Some("request"))?;
        producer(&mut work, "active", 100)?;
        work.snapshot.activity.active_starts = 1;
        assert!(store.commit_workflow(work.clone()).is_err());
        drop(store);
        let store = RedbStore::open_with_config(config(root.path()))?;
        let committed = point == AfterCommandCommit;
        assert_eq!(store.active_workflow_starts()?, u64::from(committed));
        assert_eq!(
            store.next_workflow_wake(Reason::Recovery)?.is_some(),
            committed
        );
        assert_eq!(
            store.next_workflow_wake(Reason::Deadline)?.is_some(),
            committed
        );
        let outcome = store.commit_workflow(work)?;
        assert_eq!(
            matches!(outcome, WorkflowCommitOutcome::Replay(_)),
            committed
        );
        assert_eq!(store.active_workflow_starts()?, 1);
        assert_eq!(one(&store, Reason::Deadline)?.due.get(), 10);
        let usage = store.workflow_storage_usage()?;
        drop(store);
        check_charges(root.path(), usage)?;
    }
    Ok(())
}
