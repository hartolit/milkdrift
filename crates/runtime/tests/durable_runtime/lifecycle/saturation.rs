//! Once another admission consumes the last byte, retries still owe the
//! owner a fresh explanation, a finite wait and the same frozen invocation.
use super::{Fixture, InvocationAllowance, TestResult, context, ready, request};
use milkdrift_authority::AuthorityBudget;
use milkdrift_blueprint::{TaskBatch, TaskChange, WorkflowId};
use milkdrift_control::ControlError;
use milkdrift_persistence::{
    PersistenceError, WorkflowCommandReceipt, WorkflowStorageLimits, WorkflowStorageUsage,
    WorkflowStore, WorkflowWakeReason,
};
use milkdrift_runtime::{ExecutionDispatch, ManualClock, RuntimeError, TaskState, WorkflowRecord};
use std::sync::{Arc, atomic::Ordering};

fn exact_limits(usage: WorkflowStorageUsage) -> TestResult<WorkflowStorageLimits> {
    assert_eq!(usage.pending_artifact_bytes, 0);
    assert_eq!(usage.artifact_content_bytes, 0);
    assert!(usage.reserved_receipts > 1);
    Ok(WorkflowStorageLimits {
        history_bytes: usage.history_bytes + usage.reserved_bytes + usage.artifact_reserved_bytes,
        receipt_entries: u32::try_from(usage.receipt_entries + usage.reserved_receipts)?,
        ..WorkflowStorageLimits::default()
    })
}

fn check_receipts(fixture: &Fixture, original: WorkflowStorageUsage) -> TestResult {
    let usage = fixture.store.workflow_storage_usage()?;
    assert_eq!(usage.active, original.active);
    assert_eq!(usage.receipt_entries, original.receipt_entries);
    assert_eq!(usage.receipt_bytes, original.receipt_bytes);
    assert_eq!(usage.reserved_receipts, original.reserved_receipts);
    assert_eq!(
        usage.artifact_reserved_bytes,
        original.artifact_reserved_bytes
    );
    assert!(
        usage.history_bytes + usage.reserved_bytes
            <= original.history_bytes + original.reserved_bytes
    );
    Ok(())
}

fn check_held(fixture: &Fixture, id: &WorkflowId) -> TestResult {
    let held = fixture.record(id)?;
    assert!(
        held.wait_question
            .as_deref()
            .is_some_and(|question| question.contains("five minutes"))
    );
    assert_eq!(held.active_execution_ms, 0);
    assert_eq!(held.committed_allowance, AuthorityBudget::default());
    assert_eq!(fixture.store.active_workflow_starts()?, 0);
    assert_eq!(
        fixture
            .store
            .next_workflow_wake(WorkflowWakeReason::Schedule)?,
        None
    );
    assert!(fixture.runtime.tick(1)?.is_empty());
    assert_eq!(fixture.record(id)?, held);
    assert_eq!(fixture.executor.inner.entry_count(), 0);
    Ok(())
}

#[test]
fn longer_capacity_errors_and_a_blocked_neighbor_still_fit_at_saturation() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(9));
    let authority = Arc::new(InvocationAllowance(Some(8)));
    let actor = context()?;
    let (main, neighbor, usage) = {
        let fixture = Fixture::open(root.path(), authority.clone(), clock.clone())?;
        let main = fixture.control.create(&actor, "initial", ready()?)?;
        let neighbor = fixture.control.create(&actor, "neighbor", request()?)?;
        (main, neighbor, fixture.store.workflow_storage_usage()?)
    };
    let fixture = Fixture::open_with_storage_limits(
        root.path(),
        authority,
        clock.clone(),
        exact_limits(usage)?,
    )?;
    fixture.runtime.recover()?;
    assert_eq!(fixture.store.workflow_storage_usage()?, usage);
    let unavailable = |reason: &str| -> TestResult {
        *fixture
            .executor
            .unavailable
            .lock()
            .map_err(|_| "resolution lock")? = Some(reason.to_owned());
        Ok(())
    };
    unavailable("busy")?;
    // Both are due. Selection order must not affect publication of either reason.
    for pass in 1..=2 {
        assert!(
            fixture
                .runtime
                .tick_due(1)
                .map_err(|error| format!("initial explanation {pass} failed: {error}"))?
                .is_empty()
        );
    }
    let blocked = fixture.record(&neighbor.workflow)?;
    assert!(
        blocked
            .tasks
            .values()
            .any(|task| task.reason.as_deref() == Some("missing supplied input manifest"))
    );
    let id = &main.workflow;
    let first = fixture.record(id)?;
    assert!(first.tasks.values().any(|task| {
        task.reason
            .as_deref()
            .is_some_and(|text| text.ends_with("busy"))
    }));
    let escaped = "\u{1}".repeat(4096);
    for round in 1..=10 {
        assert!(fixture.runtime.tick_due(1)?.is_empty());
        clock.advance(1_000)?;
        let large = round % 2 == 1;
        unavailable(if large { &escaped } else { "busy" })?;
        assert!(
            fixture
                .runtime
                .tick_due(1)
                .map_err(|error| format!("resolution retry {round} failed: {error}"))?
                .is_empty()
        );
        let queued = fixture.record(id)?;
        assert_eq!(queued.generation, first.generation + round);
        assert_eq!(queued.decision_generation, first.decision_generation);
        let task = queued.tasks.values().next().ok_or("queued task absent")?;
        assert_eq!(task.state, TaskState::Queued);
        assert!(task.frozen.is_none());
        let reason = task.reason.as_deref().ok_or("missing contention reason")?;
        if large {
            assert_eq!(reason.len(), 4096);
            assert!(serde_json::to_vec(reason)?.len() > 24_000);
        } else {
            assert!(reason.ends_with("busy"));
        }
        check_receipts(&fixture, usage)?;
    }
    clock.set(300_009);
    assert!(
        fixture
            .runtime
            .tick_due(1)
            .map_err(|error| format!("resolution expiry failed: {error}"))?
            .is_empty()
    );
    check_held(&fixture, id)?;
    assert_eq!(fixture.record(&neighbor.workflow)?, blocked);
    assert_eq!(fixture.control.create(&actor, "initial", ready()?)?, main);
    assert_eq!(
        fixture.control.create(&actor, "neighbor", request()?)?,
        neighbor
    );
    assert!(matches!(
        fixture.control.create(&actor, "initial", request()?),
        Err(ControlError::Runtime(RuntimeError::Persistence(
            PersistenceError::WorkflowIdempotencyConflict { .. }
        )))
    ));
    check_receipts(&fixture, usage)
}

fn next_start(fixture: &Fixture) -> TestResult<ExecutionDispatch> {
    fixture
        .runtime
        .tick_due(1)?
        .pop()
        .ok_or_else(|| "expected a due start".into())
}

fn start_busy(fixture: &Fixture) -> TestResult<(WorkflowCommandReceipt, ExecutionDispatch)> {
    let receipt = fixture.control.create(&context()?, "initial", ready()?)?;
    let dispatch = next_start(fixture)?;
    *fixture.executor.busy.lock().map_err(|_| "busy lock")? =
        Some(dispatch.node().as_str().to_owned());
    fixture.runtime.execute(dispatch.clone())?;
    Ok((receipt, dispatch))
}

#[test]
fn physical_37_conversion_preserves_busy_retry_and_checks_the_prior_reservation() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(9)),
    )?;
    let (receipt, _) = start_busy(&fixture)?;
    let saved = fixture
        .store
        .workflow(&receipt.workflow)?
        .ok_or("missing retry")?;
    let saved = super::super::before_steering(saved)?;
    let store = fixture.store.as_ref();
    // Both formats have the same live charge and queue position. Only the
    // destination protects a future closed proof in the retained byte limit.
    let mut source = saved.clone();
    source.reserved_bytes -= 512;
    let result = WorkflowRecord::upgrade_work_index(store, source.clone(), 37)?;
    assert_eq!(result.previous, saved.work_index);
    assert_eq!(result.work_index, saved.work_index);
    assert_eq!(result.reserved_bytes, saved.reserved_bytes);
    assert_eq!(Some(result.load), saved.load);
    assert!(result.closed_lineages.is_empty());
    assert!(WorkflowRecord::upgrade_work_index(store, saved, 37).is_err());
    let wake = source.activity.wakes.as_mut().ok_or("missing wakes")?;
    assert!(wake.schedule.take().is_some());
    assert!(WorkflowRecord::upgrade_work_index(store, source, 37).is_err());
    Ok(())
}

#[test]
fn frozen_retry_can_enter_or_expire_during_preparation_at_full_capacity() -> TestResult {
    for expire in [false, true] {
        let root = tempfile::tempdir()?;
        let clock = Arc::new(ManualClock::new(9));
        let authority = Arc::new(InvocationAllowance(Some(8)));
        let (receipt, dispatch, usage) = {
            let fixture = Fixture::open(root.path(), authority.clone(), clock.clone())?;
            let (receipt, dispatch) = start_busy(&fixture)?;
            (receipt, dispatch, fixture.store.workflow_storage_usage()?)
        };
        let id = &receipt.workflow;
        let fixture = Fixture::open_with_storage_limits(
            root.path(),
            authority.clone(),
            clock.clone(),
            exact_limits(usage)?,
        )?;
        fixture.runtime.recover()?;
        assert_eq!(fixture.store.workflow_storage_usage()?, usage);
        assert!(fixture.runtime.tick_due(1)?.is_empty());
        *fixture.executor.busy.lock().map_err(|_| "busy lock")? =
            Some(dispatch.node().as_str().to_owned());
        // Cross decimal widths for both the generation and the clock.
        for round in 1..=10 {
            clock.advance(1_000)?;
            let retry = next_start(&fixture)
                .map_err(|error| format!("dispatch retry {round} failed: {error}"))?;
            assert_eq!(retry, dispatch);
            fixture
                .runtime
                .execute(retry)
                .map_err(|error| format!("deferral {round} failed: {error}"))?;
            check_receipts(&fixture, usage)?;
            assert!(fixture.runtime.tick_due(1)?.is_empty());
        }
        assert_eq!(fixture.executor.deferrals.load(Ordering::SeqCst), 10);
        assert_eq!(fixture.executor.inner.entry_count(), 0);
        assert_eq!(fixture.record(id)?.active_execution_ms, 0);
        *fixture.executor.busy.lock().map_err(|_| "busy lock")? = None;
        clock.advance(1_000)?;
        let retry = next_start(&fixture)?;
        assert_eq!(retry, dispatch);
        if expire {
            let during_preparation = clock.clone();
            *fixture
                .executor
                .preparation_hook
                .lock()
                .map_err(|_| "hook lock")? = Some(Box::new(move || {
                during_preparation.advance(289_000)?;
                Ok(())
            }));
        }
        fixture
            .runtime
            .execute(retry)
            .map_err(|error| format!("prepared retry with expire={expire} failed: {error}"))?;
        assert_eq!(fixture.executor.prepared.load(Ordering::SeqCst), 0);
        assert_eq!(
            fixture.control.create(&context()?, "initial", ready()?)?,
            receipt
        );
        if expire {
            check_held(&fixture, id)?;
            check_receipts(&fixture, usage)?;
            let held = fixture.record(id)?;
            let approval = TaskBatch {
                expected_generation: held.generation,
                changes: vec![TaskChange::Continue],
            };
            assert!(matches!(
                fixture
                    .control
                    .edit(&context()?, "approve", id, approval.clone()),
                Err(ControlError::Runtime(RuntimeError::Persistence(
                    PersistenceError::Bounds {
                        location: "workflow.storage.history_bytes",
                        ..
                    }
                )))
            ));
            assert_eq!(fixture.record(id)?, held);
            check_receipts(&fixture, usage)?;
            // An ordinary continuation needs a fresh receipt. More space alone
            // must leave the wait intact until the owner actually approves.
            drop(fixture);
            let resumed = Fixture::open(root.path(), authority, clock)?;
            resumed.runtime.recover()?;
            assert_eq!(resumed.record(id)?, held);
            let accepted = resumed
                .control
                .edit(&context()?, "approve", id, approval.clone())?;
            let approved = next_start(&resumed)?;
            assert_eq!(approved, dispatch);
            resumed.runtime.execute(approved)?;
            assert_eq!(resumed.executor.inner.entry_count(), 1);
            assert_eq!(
                resumed.control.edit(&context()?, "approve", id, approval)?,
                accepted
            );
        } else {
            assert_eq!(fixture.executor.inner.entry_count(), 1);
            assert_eq!(fixture.executor.settlements.load(Ordering::SeqCst), 1);
            let settled = fixture.record(id)?;
            let task = settled.tasks.values().next().ok_or("task absent")?;
            assert_eq!(task.state, TaskState::Completed);
            assert!(task.result.is_some());
            assert_eq!(settled.committed_allowance.invocations, Some(1));
            let settled_usage = fixture.store.workflow_storage_usage()?;
            assert_eq!(settled_usage.active, Default::default());
            assert_eq!(settled_usage.reserved_receipts, 1);
            assert_eq!(settled_usage.reserved_bytes, 0);
            assert_eq!(settled_usage.artifact_reserved_bytes, 0);
        }
    }
    Ok(())
}
