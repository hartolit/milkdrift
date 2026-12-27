//! Interrupt one task read between actual worker decisions. Only an open
//! attempt can contribute another task's clock to an entry or settlement.
use super::super::{replace_task, task_reads::next_commit};
use super::{Fixture, TestResult, WorkflowRecord};
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_persistence::WorkflowStore;
use milkdrift_redb_store::RedbStore;
use milkdrift_runtime::{ExecutionDispatch, RuntimeError, TaskRecord, TaskSelection, TaskState};
use std::sync::atomic::Ordering;

fn start_with_neighbor(
    fixture: &Fixture,
) -> TestResult<(WorkflowId, ExecutionDispatch, TaskRecord)> {
    let id = fixture.create(2)?;
    let dispatch = fixture.runtime.tick(1)?.pop().ok_or("start absent")?;
    let neighbor = fixture
        .record(&id)?
        .tasks
        .values()
        .find(|row| row.id.as_str() != dispatch.node().as_str())
        .ok_or("neighbor absent")?
        .clone();
    Ok((id, dispatch, neighbor))
}

fn damage_neighbor(store: &RedbStore, id: &WorkflowId, task: &TaskRecord) -> TestResult {
    let mut broken = next_commit(store, id)?;
    broken
        .task_rows
        .insert(task.id.clone(), super::super::without_state(task)?);
    store.commit_workflow(broken)?;
    Ok(())
}

#[test]
fn entry_and_reports_do_not_need_an_unstarted_neighbor() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let (id, dispatch, neighbor) = start_with_neighbor(&fixture)?;
    assert_eq!(neighbor.state, TaskState::Queued);
    damage_neighbor(&fixture.store, &id, &neighbor)?;
    fixture.runtime.execute(dispatch.clone())?;
    assert!(matches!(
        fixture.runtime.workflow(&id),
        Err(RuntimeError::Json(_))
    ));
    assert_eq!(fixture.executor.inner.entry_count(), 1);
    assert!(!fixture.executor.claim_held.load(Ordering::SeqCst));
    replace_task(&fixture.store, &id, &neighbor)?;
    assert_eq!(fixture.task(&dispatch)?.state, TaskState::Completed);
    assert_eq!(
        fixture.record(&id)?.tasks.get(&neighbor.id),
        Some(&neighbor)
    );
    Ok(())
}

#[test]
fn preparation_reads_one_start_but_entry_and_deferral_require_other_open_attempts() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let id = fixture.create(2)?;
    let mut starts = fixture.runtime.tick(2)?;
    let dispatch = starts.pop().ok_or("start absent")?;
    let other = starts.pop().ok_or("other open attempt absent")?;
    let neighbor = fixture.task(&other)?;
    assert_eq!(neighbor.state, TaskState::Running);
    damage_neighbor(&fixture.store, &id, &neighbor)?;
    assert!(matches!(
        fixture.runtime.workflow(&id),
        Err(RuntimeError::Json(_))
    ));
    assert!(fixture.runtime.execute(dispatch.clone()).is_err());
    let executor = &fixture.executor;
    assert!(executor.claim_held.load(Ordering::SeqCst));
    assert_eq!(executor.prepared.load(Ordering::SeqCst), 0);
    assert_eq!(executor.cleanup_calls.load(Ordering::SeqCst), 0);
    assert_eq!(executor.inner.entry_count(), 0);

    // The failed worker retains ownership until reconciliation can defer it.
    replace_task(&fixture.store, &id, &neighbor)?;
    assert!(matches!(
        fixture.runtime.execute(dispatch.clone()),
        Err(RuntimeError::InvalidTransition(_))
    ));
    let starts = fixture.runtime.tick(2)?;
    assert_eq!(executor.cleanup_calls.load(Ordering::SeqCst), 1);
    assert!(!executor.claim_held.load(Ordering::SeqCst));
    assert_eq!(starts, vec![dispatch.clone()]);
    fixture.runtime.execute(dispatch.clone())?;
    fixture.runtime.execute(other)?;
    assert_eq!(executor.inner.entry_count(), 2);
    assert_eq!(fixture.task(&dispatch)?.state, TaskState::Completed);
    Ok(())
}

#[test]
fn completion_without_entry_during_preparation_cannot_release_the_claim() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let id = fixture.create(1)?;
    let dispatch = fixture.runtime.tick(1)?.pop().ok_or("start absent")?;
    let mut task = fixture.task(&dispatch)?;
    // The deterministic twin really completed the same start. Its
    // verified index alone cannot prove entry or settlement in this store.
    let twin_root = tempfile::tempdir()?;
    let twin = Fixture::open(twin_root.path())?;
    assert_eq!(twin.create(1)?, id);
    assert_eq!(twin.runtime.tick(1)?, std::slice::from_ref(&dispatch));
    twin.runtime.execute(dispatch.clone())?;
    let completed = twin.store.workflow(&id)?.ok_or("twin snapshot absent")?;
    WorkflowRecord::verify_import(twin.store.as_ref(), completed.clone())?;
    let store = fixture.store.clone();
    let executor = &fixture.executor;
    executor.after_preparation.arm(move || {
        let mut broken = next_commit(&store, &id)?;
        task.state = TaskState::Completed;
        task.ended_at = task.started_at;
        broken.lineage_changes.insert(task.id.clone(), Some(0));
        broken
            .task_rows
            .insert(task.id.clone(), serde_json::to_value(task)?);
        // Make the aggregate agree with the forged outcome. Only the absent
        // entry and terminal evidence distinguish this from a completed task.
        let snapshot = &mut broken.snapshot;
        snapshot.activity.state = "completed".into();
        *snapshot.document.get_mut("state").ok_or("state absent")? = "completed".into();
        snapshot.activity.active_starts = 0;
        snapshot.activity.schedule = false;
        snapshot.activity.wakes = Some(Default::default());
        snapshot.unentered_output_bytes = 0;
        snapshot.reserved_receipts = 0;
        snapshot.reserved_bytes = 0;
        snapshot.load = Some(Default::default());
        assert_eq!(
            snapshot.document.get("decision_generation"),
            completed.document.get("decision_generation")
        );
        snapshot.work_index = completed.work_index;
        store.commit_workflow(broken)?;
        Ok(())
    })?;
    let result = fixture.runtime.execute(dispatch);
    assert!(
        matches!(&result, Err(RuntimeError::InvalidHistory(message)) if message.contains("unentered task contradicts")),
        "{result:?}"
    );
    assert!(fixture.runtime.tick(1).is_err());
    assert!(executor.claim_held.load(Ordering::SeqCst));
    assert_eq!(executor.prepared.load(Ordering::SeqCst), 0);
    assert_eq!(executor.cleanup_calls.load(Ordering::SeqCst), 0);
    assert_eq!(executor.inner.entry_count(), 0);
    Ok(())
}

#[test]
fn return_and_reconciliation_require_both_terminal_report_and_result() -> TestResult {
    for remove_result in [false, true] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let id = fixture.create(1)?;
        let dispatch = fixture.runtime.tick(1)?.pop().ok_or("start absent")?;
        let task = TaskId::new(dispatch.node().as_str())?;
        let store = fixture.store.clone();
        let faults = fixture.read_faults.clone();
        let executor = &fixture.executor;
        executor.after_report.arm(move || {
            let snapshot = store.workflow(&id)?.ok_or("workflow absent")?;
            let mut row: TaskRecord = serde_json::from_value(
                store
                    .workflow_task(&id, snapshot.generation, &task)?
                    .ok_or("task absent")?,
            )?;
            assert_eq!(row.state, TaskState::Completed);
            // Hide only the selected evidence on worker reads. The durable
            // decision must remain intact for reconciliation after recovery.
            if remove_result {
                row.result.take().ok_or("result absent")?;
            } else {
                let report = row
                    .frozen
                    .as_mut()
                    .ok_or("start absent")?
                    .reports
                    .pop()
                    .ok_or("report absent")?;
                assert!(report.kind().terminal().is_some());
            }
            faults.replace_on_read(&id, &row)
        })?;
        let reason = if remove_result {
            "lost its terminal result"
        } else {
            "result contradicts its reports"
        };
        assert!(matches!(
            fixture.runtime.execute(dispatch),
            Err(RuntimeError::InvalidHistory(message)) if message.contains(reason)
        ));
        assert!(matches!(
            fixture.runtime.tick(1),
            Err(RuntimeError::InvalidHistory(message)) if message.contains(reason)
        ));
        assert!(executor.claim_held.load(Ordering::SeqCst));
        assert_eq!(executor.cleanup_calls.load(Ordering::SeqCst), 0);
        fixture.read_faults.clear()?;
        assert!(fixture.runtime.tick(1)?.is_empty());
        assert!(!executor.claim_held.load(Ordering::SeqCst));
        assert_eq!(executor.inner.entry_count(), 1);
    }
    Ok(())
}

#[test]
fn return_and_settlement_retry_can_use_proof_beside_an_unreadable_task() -> TestResult {
    for interrupt_release in [false, true] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let (id, dispatch, neighbor) = start_with_neighbor(&fixture)?;
        let task = TaskId::new(dispatch.node().as_str())?;
        let store = fixture.store.clone();
        let workflow = id.clone();
        let executor = &fixture.executor;
        executor
            .after_report
            .arm(move || damage_neighbor(&store, &workflow, &neighbor))?;
        executor
            .fail_settle_once
            .store(interrupt_release, Ordering::SeqCst);
        let result = fixture.runtime.execute(dispatch);
        if interrupt_release {
            assert!(matches!(result, Err(RuntimeError::Executor(_))));
        } else {
            result?;
        }
        assert!(matches!(
            fixture.runtime.workflow(&id),
            Err(RuntimeError::Json(_))
        ));
        let rows = fixture
            .runtime
            .task_rows(&id, None, TaskSelection::One(&task))?
            .ok_or("workflow absent")?;
        assert_eq!(
            rows.tasks.get(&task).ok_or("task absent")?.state,
            TaskState::Completed
        );
        assert_eq!(executor.inner.entry_count(), 1);
        assert_eq!(executor.cleanup_calls.load(Ordering::SeqCst), 0);
        assert!(!executor.claim_held.load(Ordering::SeqCst));
    }
    Ok(())
}
