//! A busy cancellation worker must not block later stop requests.
use super::{Active, Fixture, TestResult, WAIT, boundary, context};
use milkdrift_blueprint::{TaskBatch, TaskChange, TaskId, WorkflowId};
use milkdrift_capability::{CancellationAcknowledgement, TerminalStatus};
use milkdrift_runtime::{
    CancellationDispatch, EffectAction, ExecutionDispatch, ExecutorError, IdGenerator, ManualClock,
    RuntimeError, SequentialIdGenerator, TaskState,
};
use std::sync::{
    Arc,
    atomic::Ordering,
    mpsc::{self, SyncSender},
};

pub(super) type DelayedCancel =
    SyncSender<SyncSender<Result<CancellationAcknowledgement, ExecutorError>>>;

fn stop_all(fixture: &Fixture, workflow: &WorkflowId) -> TestResult {
    let record = fixture.record(workflow)?;
    fixture.control.edit(
        &context()?,
        "stop-all",
        workflow,
        TaskBatch {
            expected_generation: record.generation,
            changes: record
                .tasks
                .keys()
                .map(|task| TaskChange::Stop { task: task.clone() })
                .collect(),
        },
    )?;
    Ok(())
}

fn next_stop(fixture: &Fixture) -> TestResult<CancellationDispatch> {
    let mut actions = fixture.runtime.cancellation_actions(1)?;
    assert_eq!(actions.len(), 1);
    let Some(EffectAction::Cancel(stop)) = actions.pop() else {
        return Err("expected a cancellation".into());
    };
    Ok(stop)
}

fn two_starts(fixture: &Fixture) -> TestResult<[ExecutionDispatch; 2]> {
    let mut starts = fixture.runtime.tick(2)?;
    starts.sort_by(|left, right| left.node().as_str().cmp(right.node().as_str()));
    starts.try_into().map_err(|_| "expected two starts".into())
}

#[test]
fn one_slot_polls_reach_later_stops_while_the_first_request_is_pending() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path(), Arc::new(ManualClock::new(1_000)), 1_000)?;
    let workflow = fixture.create(2)?;
    let starts = two_starts(&fixture)?;
    stop_all(&fixture, &workflow)?;

    // The host can still have the first request queued when it polls for another.
    for start in starts {
        let stop = next_stop(&fixture)?;
        assert_eq!(stop.run(), start.run());
        assert_eq!(stop.attempt(), start.attempt());
        assert_eq!(stop.request().invocation(), start.request().invocation());
    }
    Ok(())
}

#[test]
fn an_acknowledged_open_stop_does_not_consume_a_delivery_slot() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path(), Arc::new(ManualClock::new(1_000)), 1_000)?;
    let workflow = fixture.create(2)?;
    let [first, second] = two_starts(&fixture)?;
    fixture.start(first)?.lose_outcome()?;
    stop_all(&fixture, &workflow)?;
    let acknowledged = next_stop(&fixture)?;
    fixture.runtime.execute_cancellation(&acknowledged)?;

    // The first pass resumes at the second task. After wrapping, the same
    // one-slot poll must skip the acknowledged request and reach it again.
    for _ in 0..2 {
        let pending = next_stop(&fixture)?;
        assert_eq!(
            pending.request().invocation(),
            second.request().invocation()
        );
    }
    assert_eq!(fixture.executor.cancellations.load(Ordering::SeqCst), 1);
    Ok(())
}

#[test]
fn polling_survives_progress_and_rechecks_terminal_and_acknowledged_stops() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path(), Arc::new(ManualClock::new(1_000)), 1_000)?;
    let workflow = fixture.create(2)?;
    let [first, second] = two_starts(&fixture)?;
    let unresolved = TaskId::new(first.node().as_str())?;
    let first_attempt = first.attempt().clone();
    let second_attempt = second.attempt().clone();
    fixture.start(first)?.lose_outcome()?;
    let active = fixture.start(second)?;
    stop_all(&fixture, &workflow)?;
    let pending = next_stop(&fixture)?;

    // Both clocks advance. The first request is still eligible in the new generation.
    let generation = fixture.record(&workflow)?.generation;
    fixture.clock.advance(5)?;
    assert!(!active.heartbeat()?);
    assert!(fixture.record(&workflow)?.generation > generation);
    let obsolete = next_stop(&fixture)?;
    active.finish(TerminalStatus::Cancelled)?;
    assert_eq!(pending.attempt(), &first_attempt);
    assert_eq!(obsolete.attempt(), &second_attempt);

    let settled = fixture.record(&workflow)?;
    fixture.runtime.execute_cancellation(&obsolete)?;
    assert_eq!(fixture.executor.cancellations.load(Ordering::SeqCst), 0);
    assert_eq!(fixture.record(&workflow)?, settled);

    // A lost queue entry can be rediscovered after the cursor wraps.
    assert_eq!(next_stop(&fixture)?, pending);
    fixture.runtime.execute_cancellation(&pending)?;
    let acknowledged = fixture.record(&workflow)?;
    let task = acknowledged.tasks.get(&unresolved).ok_or("missing task")?;
    assert_eq!(task.state, TaskState::Uncertain);
    assert!(task.cancellation_sent && task.ended_at.is_none());
    assert_eq!(acknowledged.active_execution_ms, 10);
    fixture.runtime.execute_cancellation(&pending)?;
    assert_eq!(fixture.executor.cancellations.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.record(&workflow)?, acknowledged);
    assert!(fixture.runtime.cancellation_actions(1)?.is_empty());
    Ok(())
}

const THIRTY_DAYS_MS: u64 = 30 * 24 * 60 * 60 * 1_000;

fn pending_stop(
    fixture: &Fixture,
) -> TestResult<(WorkflowId, TaskId, Active, CancellationDispatch)> {
    let workflow = fixture.create(1)?;
    let start = fixture.runtime.tick(1)?.pop().ok_or("missing start")?;
    let task = TaskId::new(start.node().as_str())?;
    let active = fixture.start(start)?;
    stop_all(fixture, &workflow)?;
    Ok((workflow, task, active, next_stop(fixture)?))
}

#[test]
fn a_lost_stop_reply_keeps_the_unsettled_execution_protected() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path(), Arc::new(ManualClock::new(1_000)), 1_000)?;
    let (workflow, task, active, stop) = pending_stop(&fixture)?;
    let (disconnected, receiver) = mpsc::sync_channel(1);
    drop(receiver);
    fixture
        .executor
        .delayed_cancel
        .set(disconnected)
        .map_err(|_| "already paused")?;
    fixture.runtime.execute_cancellation(&stop)?;
    let unresolved = fixture.record(&workflow)?;
    let row = unresolved.tasks.get(&task).ok_or("missing task")?;
    assert_eq!(row.state, TaskState::Uncertain);
    assert!(!row.cancellation_sent && row.ended_at.is_none());
    fixture.clock.advance(25)?;
    fixture
        .runtime
        .execute_cancellation(&next_stop(&fixture)?)?;
    assert_eq!(fixture.executor.cancellations.load(Ordering::SeqCst), 2);
    assert_eq!(fixture.record(&workflow)?, unresolved);
    active.lose_outcome()?;
    fixture.clock.advance(THIRTY_DAYS_MS)?;
    assert!(
        !fixture
            .runtime
            .collect_workflow_task(&workflow, unresolved.generation, &task)?
    );
    assert_eq!(fixture.record(&workflow)?, unresolved);
    assert_eq!(next_stop(&fixture)?, stop);
    fixture.runtime.process_deadlines(1)?;
    let exhausted = fixture.record(&workflow)?;
    assert_eq!(exhausted.active_execution_ms, THIRTY_DAYS_MS + 25);
    assert!(exhausted.wait_question.is_some());
    assert_eq!(next_stop(&fixture)?, stop);
    Ok(())
}

#[test]
fn terminal_proof_can_expire_while_the_cancel_adapter_is_answering() -> TestResult {
    for reply in [Some(1), Some(2), None] {
        let root = tempfile::tempdir()?;
        let clock = Arc::new(ManualClock::new(1_000));
        let fixture = Fixture::open(root.path(), clock.clone(), 1_000)?;
        let (workflow, task, active, stop) = pending_stop(&fixture)?;
        clock.advance(250)?;
        let (pause, waiting) = mpsc::sync_channel(1);
        fixture
            .executor
            .delayed_cancel
            .set(pause)
            .map_err(|_| "already paused")?;
        let runtime = &fixture.runtime;
        std::thread::scope(|scope| -> TestResult {
            let worker = scope.spawn(|| runtime.execute_cancellation(&stop));
            let send = waiting.recv_timeout(WAIT)?;
            // A stop request cannot override successful terminal proof. The
            // worker must release the transition lock while the adapter waits.
            active.finish(TerminalStatus::Success)?;
            let settled = fixture.record(&workflow)?;
            assert_eq!(settled.active_execution_ms, 250);
            clock.advance(THIRTY_DAYS_MS)?;
            assert!(runtime.collect_workflow_task(&workflow, settled.generation, &task)?);
            let expired = fixture.record(&workflow)?;
            assert!(expired.tasks.is_empty());
            assert_eq!(expired.active_execution_ms, 250);
            let response = match reply {
                Some(sequence) => Ok(CancellationAcknowledgement::new(
                    stop.request().invocation().clone(),
                    sequence,
                    true,
                    false,
                    None,
                )?),
                None => Err(boundary("stop reply lost")),
            };
            send.send(response)?;
            worker.join().map_err(|_| "cancel worker panicked")??;
            assert_eq!(fixture.record(&workflow)?, expired);
            assert_eq!(fixture.executor.cancellations.load(Ordering::SeqCst), 1);
            Ok(())
        })?;

        // A second queued copy arriving after restart must not reach the adapter.
        drop(fixture);
        let reopened = Fixture::open(root.path(), clock, 1_000)?;
        reopened.runtime.recover()?;
        let before = reopened.record(&workflow)?;
        reopened.runtime.execute_cancellation(&stop)?;
        assert_eq!(reopened.record(&workflow)?, before);
        assert_eq!(reopened.executor.cancellations.load(Ordering::SeqCst), 0);
    }
    Ok(())
}

// Generate genuine queued stops in independent stores, varying exactly
// one coordinate. The runtime keeps the dispatch constructor private.
struct ChangedId(&'static str, SequentialIdGenerator);

impl IdGenerator for ChangedId {
    fn next(&self, kind: &'static str) -> Result<String, RuntimeError> {
        self.1.next(if kind == self.0 { "different" } else { kind })
    }
}

fn different_stop(kind: &'static str) -> TestResult<(TaskId, CancellationDispatch)> {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open_with_ids(
        root.path(),
        Arc::new(ManualClock::new(1_000)),
        1_000,
        milkdrift_persistence::WorkflowStorageLimits::default(),
        |ids| Arc::new(ChangedId(kind, ids)),
    )?;
    let workflow = fixture.create(1)?;
    let start = fixture.runtime.tick(1)?.pop().ok_or("missing start")?;
    stop_all(&fixture, &workflow)?;
    Ok((TaskId::new(start.node().as_str())?, next_stop(&fixture)?))
}

#[test]
fn a_missing_task_or_different_compact_start_cannot_retire_a_stop() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path(), Arc::new(ManualClock::new(1_000)), 1_000)?;
    let (workflow, task, active, stop) = pending_stop(&fixture)?;
    active.finish(TerminalStatus::Success)?;
    fixture.clock.advance(THIRTY_DAYS_MS)?;
    let settled = fixture.record(&workflow)?;
    assert!(
        fixture
            .runtime
            .collect_workflow_task(&workflow, settled.generation, &task)?
    );
    let expired = fixture.record(&workflow)?;
    for kind in ["task", "attempt", "invocation"] {
        let (other, changed) = different_stop(kind)?;
        assert_eq!(stop.run(), changed.run());
        assert_eq!(task != other, kind == "task");
        assert_eq!(stop.attempt() != changed.attempt(), kind == "attempt");
        assert_eq!(
            stop.request().invocation() != changed.request().invocation(),
            kind == "invocation"
        );
        assert!(matches!(
            fixture.runtime.execute_cancellation(&changed),
            Err(RuntimeError::InvalidHistory(_))
        ));
    }
    fixture.runtime.execute_cancellation(&stop)?;
    assert_eq!(fixture.record(&workflow)?, expired);
    assert_eq!(fixture.executor.cancellations.load(Ordering::SeqCst), 0);
    Ok(())
}
