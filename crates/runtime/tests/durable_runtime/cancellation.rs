//! A busy cancellation worker must not block later stop requests.
use super::{Fixture, TestResult, context};
use milkdrift_blueprint::{TaskBatch, TaskChange, TaskId, WorkflowId};
use milkdrift_capability::TerminalStatus;
use milkdrift_runtime::{
    CancellationDispatch, EffectAction, ExecutionDispatch, ManualClock, TaskState,
};
use std::sync::{Arc, atomic::Ordering};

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
