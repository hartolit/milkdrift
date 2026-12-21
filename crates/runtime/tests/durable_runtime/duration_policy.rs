//! Changing a limit or filling the store must preserve clocks, stop delivery and settlement.

use super::{Fixture, TestResult, context};
use milkdrift_blueprint::{TaskBatch, TaskChange, TaskId, WorkflowId, WorkflowRenewal};
use milkdrift_capability::TerminalStatus;
use milkdrift_control::{ActorAuthorityContext, ControlError};
use milkdrift_persistence::{
    PersistenceError, WorkflowReader, WorkflowStorageLimits, WorkflowStore, WorkflowWakeReason,
};
use milkdrift_runtime::{
    EffectAction, ManualClock, RuntimeError, TaskSelection, TaskState, WorkflowState,
};
use std::sync::Arc;

fn approver() -> TestResult<ActorAuthorityContext> {
    Ok(ActorAuthorityContext::new(
        milkdrift_authority::ActorRef::new("human:approver")?,
        super::claim()?,
    ))
}

fn extension(expected_generation: u64, currency: Option<&str>) -> TaskBatch {
    TaskBatch {
        expected_generation,
        changes: vec![TaskChange::Renew {
            renewal: WorkflowRenewal {
                grant: None,
                expected_account: 1,
                tasks: 0,
                model_batches: 0,
                active_execution_ms: 12_000,
                currency: currency.map(str::to_owned),
                reason: "Allow one follow-up while the first outcome remains open".into(),
            },
        }],
    }
}

#[test]
fn tightening_uses_elapsed_time_since_the_last_observation() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path(), Arc::new(ManualClock::new(1_000)), 5_000)?;
    let id = fixture.create(1)?;
    let active = fixture.start(fixture.runtime.tick(1)?.pop().ok_or("dispatch absent")?)?;
    let before = fixture.record(&id)?;
    fixture.clock.advance(1_000)?;
    let owner = context()?;
    let change = |active_execution_ms| {
        let mut limits = before.limits.clone();
        limits.active_execution_ms = active_execution_ms;
        fixture.control.edit(
            &owner,
            "tighten",
            &id,
            TaskBatch {
                expected_generation: before.generation,
                changes: vec![TaskChange::SetLimits { limits }],
            },
        )
    };
    assert!(change(999).is_err());
    assert_eq!(fixture.record(&id)?, before);
    change(1_000)?;
    let stopped = fixture.record(&id)?;
    assert_eq!(stopped.active_execution_ms, 1_000);
    assert_eq!(stopped.account, before.account);
    assert!(stopped.wait_question.is_some());
    assert!(stopped.tasks.values().all(|task| task.stop_requested));
    active.finish(TerminalStatus::Cancelled)
}

#[test]
fn renewal_requires_current_spending_and_charges_both_clocks_before_raising_the_limit() -> TestResult
{
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path(), Arc::new(ManualClock::new(1_000)), 5_000)?;
    let id = fixture.create(2)?;
    let mut starts = fixture.runtime.tick(2)?;
    let first = fixture.start(starts.pop().ok_or("first start absent")?)?;
    let second = fixture.start(starts.pop().ok_or("second start absent")?)?;
    let original = fixture.record(&id)?;
    fixture.clock.advance(500)?;
    assert!(first.heartbeat()?);
    let current = fixture.record(&id)?;
    assert_eq!(current.decision_generation, original.decision_generation);
    assert!(current.generation > original.generation);
    let approver = approver()?;
    assert!(matches!(
        fixture.control.edit(
            &approver,
            "stale",
            &id,
            extension(original.generation, Some("USD"))
        ),
        Err(ControlError::Runtime(RuntimeError::InvalidTransition(_)))
    ));
    for currency in [None, Some("EUR")] {
        assert!(matches!(
            fixture.control.edit(&approver, "renew", &id, extension(current.generation, currency)),
            Err(ControlError::Runtime(RuntimeError::InvalidCommand(message))) if message.contains("currency")
        ));
    }
    assert_eq!(fixture.record(&id)?, current);
    fixture.clock.advance(4_500)?;
    let batch = extension(current.generation, Some("USD"));
    let accepted = fixture
        .control
        .edit(&approver, "renew", &id, batch.clone())?;
    let renewed = fixture.record(&id)?;
    assert_eq!(renewed.active_execution_ms, 10_000);
    assert_eq!(renewed.limits.active_execution_ms, 22_000);
    assert_eq!(renewed.committed_allowance, original.committed_allowance);
    assert_eq!(renewed.committed_allowance.cost_minor, Some(2));
    assert!(
        renewed
            .wait_question
            .as_deref()
            .is_some_and(|reason| reason.contains("exhausted"))
    );
    assert!(renewed.tasks.values().all(|task| task.stop_requested));
    assert_eq!(fixture.runtime.cancellation_actions(2)?.len(), 2);
    let page = fixture
        .runtime
        .task_window(
            &id,
            TaskSelection::Page {
                after: None,
                limit: 1,
            },
        )?
        .ok_or("window absent")?;
    assert_eq!(page.account, renewed.account);
    assert_eq!(page.spending_currency.as_deref(), Some("USD"));
    assert_eq!(page.owner_actor, context()?.actor().as_str());
    first.finish(TerminalStatus::Cancelled)?;
    second.finish(TerminalStatus::Cancelled)?;
    assert_eq!(
        fixture.control.edit(&approver, "renew", &id, batch)?,
        accepted
    );
    let settled = fixture.record(&id)?;
    assert_eq!(settled.account, renewed.account);
    assert_eq!(settled.active_execution_ms, 10_000);
    assert_eq!(settled.wait_question, renewed.wait_question);
    Ok(())
}

#[test]
fn prospective_duration_increase_preserves_unknown_clock_and_spent_allowance() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let id;
    let original;
    {
        let fixture = Fixture::open(root.path(), clock.clone(), 10_000)?;
        id = fixture.create(1)?;
        let active = fixture.start(fixture.runtime.tick(1)?.pop().ok_or("dispatch absent")?)?;
        clock.advance(10_000)?;
        assert!(!active.heartbeat()?);
        active.lose_outcome()?;
        let record = fixture.record(&id)?;
        original = record.tasks.keys().next().ok_or("task absent")?.clone();
        assert_eq!(record.active_execution_ms, 10_000);
        assert_eq!(
            record.tasks.get(&original).ok_or("task absent")?.state,
            TaskState::Uncertain
        );
    }
    let fixture = Fixture::open(root.path(), clock.clone(), 1_000)?;
    fixture.runtime.recover()?;
    let record = fixture.record(&id)?;
    assert!(
        fixture
            .control
            .edit(
                &context()?,
                "resume_spent",
                &id,
                TaskBatch {
                    expected_generation: record.generation,
                    changes: vec![TaskChange::Continue],
                }
            )
            .is_err()
    );
    let mut limits = record.limits.clone();
    limits.active_execution_ms = 9_999;
    assert!(
        fixture
            .control
            .edit(
                &context()?,
                "below_elapsed",
                &id,
                TaskBatch {
                    expected_generation: record.generation,
                    changes: vec![TaskChange::SetLimits { limits }],
                }
            )
            .is_err()
    );
    let batch = extension(record.generation, Some("USD"));
    let accepted = fixture
        .control
        .edit(&approver()?, "raise_duration", &id, batch)?;
    let raised = fixture.record(&id)?;
    assert_eq!(raised.wait_question, record.wait_question);
    assert!(raised.wait_question.is_some());
    assert_eq!(raised.limits.active_execution_ms, 22_000);
    assert_eq!(raised.account.revision, 2);
    assert_eq!(raised.active_execution_ms, record.active_execution_ms);
    assert_eq!(raised.committed_allowance, record.committed_allowance);
    assert_eq!(raised.allowance, record.allowance);
    assert_eq!(raised.tasks.get(&original), record.tasks.get(&original));
    fixture.control.edit(
        &context()?,
        "continue",
        &id,
        TaskBatch {
            expected_generation: accepted.generation,
            changes: vec![TaskChange::Continue],
        },
    )?;
    fixture.add(&id, "future")?;
    let active = fixture.start(
        fixture
            .runtime
            .tick(2)?
            .pop()
            .ok_or("new dispatch absent")?,
    )?;
    clock.advance(1_000)?;
    active.finish(TerminalStatus::Success)?;
    let record = fixture.record(&id)?;
    assert_eq!(
        record.active_execution_ms, 12_000,
        "both the uncertain and new clocks accrue"
    );
    assert_eq!(record.committed_allowance.invocations, Some(2));
    assert_eq!(
        record.tasks.get(&original).ok_or("task absent")?.state,
        TaskState::Uncertain
    );
    assert_eq!(record.state, WorkflowState::Blocked);
    Ok(())
}

#[test]
fn full_ordinary_receipt_capacity_preserves_active_stop_and_terminal_settlement() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open_with_storage_limits(
        root.path(),
        Arc::new(ManualClock::new(1_000)),
        10_000,
        WorkflowStorageLimits {
            history_bytes: 64 * 1024 * 1024,
            receipt_bytes: 1024 * 1024,
            // One each for creation, mandatory stop and storage management.
            receipt_entries: 3,
        },
    )?;
    let id = fixture.create(1)?;
    let active = fixture.start(fixture.runtime.tick(1)?.pop().ok_or("dispatch absent")?)?;
    let record = fixture.record(&id)?;
    let task = record.tasks.values().next().ok_or("task absent")?;
    assert_eq!(task.state, TaskState::Running);
    assert!(
        fixture
            .control
            .edit(
                &context()?,
                "ordinary_when_full",
                &id,
                TaskBatch {
                    expected_generation: record.generation,
                    changes: vec![TaskChange::Wait {
                        question: "Should this work continue?".into()
                    }],
                }
            )
            .is_err()
    );
    assert_eq!(fixture.record(&id)?, record);
    let key = format!("stop:{id}:{}", task.id);
    let stop = fixture.control.edit(
        &context()?,
        &key,
        &id,
        TaskBatch {
            expected_generation: record.generation,
            changes: vec![TaskChange::Stop {
                task: task.id.clone(),
            }],
        },
    )?;
    let stopped = fixture.record(&id)?;
    assert!(
        stopped
            .tasks
            .get(&task.id)
            .ok_or("task absent")?
            .stop_requested
    );
    assert_eq!(
        stopped.tasks.get(&task.id).ok_or("task absent")?.state,
        TaskState::Running
    );
    assert_eq!(fixture.runtime.cancellation_actions(1)?.len(), 1);
    active.finish(TerminalStatus::Cancelled)?;
    let settled = fixture.record(&id)?;
    assert_eq!(
        settled.tasks.get(&task.id).ok_or("task absent")?.state,
        TaskState::Stopped
    );
    assert_eq!(
        fixture
            .store
            .workflow_receipt(context()?.actor().as_str(), &key)?,
        Some(stop)
    );
    assert!(
        fixture
            .store
            .workflow_receipt(context()?.actor().as_str(), "create")?
            .is_some()
    );
    assert!(
        fixture
            .store
            .workflow_receipt(context()?.actor().as_str(), "ordinary_when_full")?
            .is_none()
    );
    let usage = fixture.store.workflow_storage_usage()?;
    assert_eq!(usage.reserved_receipts, 1);
    assert_eq!(usage.reserved_bytes, 0);
    Ok(())
}

fn fill_around_worker(
    root: &std::path::Path,
    before_neighbor: impl Fn(&Fixture, &WorkflowId, &TaskId) -> TestResult,
) -> TestResult<(Fixture, WorkflowId, TaskId, super::Active)> {
    let open = |path: &std::path::Path, limits| -> TestResult<_> {
        let fixture =
            Fixture::open_with_storage_limits(path, Arc::new(ManualClock::new(9)), 10_000, limits)?;
        let id = fixture.create(1)?;
        let dispatch = fixture
            .runtime
            .tick_due(1)?
            .pop()
            .ok_or("dispatch absent")?;
        let task = TaskId::new(dispatch.node().as_str())?;
        let active = fixture.start(dispatch)?;
        before_neighbor(&fixture, &id, &task)?;
        // Admission can spend the bytes no longer needed for an earlier transition.
        fixture.add(&id, "neighbor")?;
        Ok((fixture, id, task, active))
    };
    // Repeat the measured prefix in another store to keep the worker alive
    // across the last admission, with no free byte or receipt left.
    let measured = {
        let probe = tempfile::tempdir()?;
        let (fixture, _, _, active) = open(probe.path(), WorkflowStorageLimits::default())?;
        let usage = fixture.store.workflow_storage_usage()?;
        active.finish(TerminalStatus::Cancelled)?;
        usage
    };
    let exact = WorkflowStorageLimits {
        history_bytes: measured.history_bytes
            + measured.reserved_bytes
            + measured.artifact_reserved_bytes,
        receipt_entries: u32::try_from(measured.receipt_entries + measured.reserved_receipts)?,
        ..WorkflowStorageLimits::default()
    };
    let (fixture, id, task, active) = open(root, exact)?;
    assert_eq!(fixture.store.workflow_storage_usage()?, measured);
    assert!(matches!(
        fixture.control.edit(
            &context()?,
            "overflow",
            &id,
            TaskBatch {
                expected_generation: fixture.record(&id)?.generation,
                changes: vec![TaskChange::Add {
                    alias: TaskId::new("overflow")?,
                    definition: super::definition()?,
                }],
            }
        ),
        Err(ControlError::Runtime(RuntimeError::Persistence(
            PersistenceError::Bounds {
                location: "workflow.storage.history_bytes",
                ..
            }
        )))
    ));
    assert_eq!(fixture.store.workflow_storage_usage()?, measured);
    Ok((fixture, id, task, active))
}

fn acknowledge_stop(fixture: &Fixture, id: &WorkflowId, task: &TaskId) -> TestResult {
    let action = fixture
        .runtime
        .cancellation_actions(1)?
        .pop()
        .ok_or("stop missing")?;
    let EffectAction::Cancel(request) = action else {
        return Err("wrong cancellation action".into());
    };
    let current = fixture.record(id)?;
    let entry = current
        .tasks
        .get(task)
        .and_then(|task| task.frozen.as_ref())
        .ok_or("entered task absent")?;
    assert_eq!(
        request.request().invocation(),
        entry.dispatch.request().invocation()
    );
    fixture.runtime.execute_cancellation(&request)?;
    let acknowledged = fixture.record(id)?;
    let still_running = acknowledged
        .tasks
        .get(task)
        .ok_or("acknowledged task absent")?;
    assert!(still_running.stop_requested && still_running.cancellation_sent);
    assert_eq!(still_running.state, TaskState::Running);
    assert!(still_running.ended_at.is_none() && still_running.result.is_none());
    assert_eq!(fixture.store.active_workflow_starts()?, 1);
    assert!(fixture.runtime.cancellation_actions(1)?.is_empty());
    Ok(())
}

#[test]
fn saturated_history_preserves_heartbeats_deadline_stop_acknowledgment_and_terminal() -> TestResult
{
    for manual in [false, true] {
        let root = tempfile::tempdir()?;
        let (fixture, id, task, active) = fill_around_worker(root.path(), |_, _, _| Ok(()))?;
        let measured = fixture.store.workflow_storage_usage()?;
        let before = fixture.record(&id)?;
        fixture.clock.advance(9_999)?;
        assert!(
            active.heartbeat()?,
            "the last millisecond must remain available"
        );
        let current = fixture.record(&id)?;
        assert_eq!(current.active_execution_ms, 9_999);
        let actor = context()?;
        let batch = TaskBatch {
            expected_generation: current.generation,
            changes: vec![TaskChange::Stop { task: task.clone() }],
        };
        let stop = if manual {
            Some(
                fixture
                    .control
                    .edit(&actor, "user-stop", &id, batch.clone())?,
            )
        } else {
            None
        };
        fixture.clock.advance(1)?;
        fixture.runtime.process_deadlines(1)?;
        let due = fixture.record(&id)?;
        assert_eq!(due.active_execution_ms, 10_000);
        assert!(
            due.wait_question
                .as_deref()
                .is_some_and(|text| text.contains("exhausted"))
        );
        assert_eq!(
            fixture
                .store
                .next_workflow_wake(WorkflowWakeReason::Deadline)?,
            None
        );
        acknowledge_stop(&fixture, &id, &task)?;
        assert!(fixture.runtime.tick_due(1)?.is_empty());
        fixture.clock.advance(1)?;
        active.finish(TerminalStatus::Cancelled)?;
        let settled = fixture.record(&id)?;
        assert_eq!(settled.active_execution_ms, 10_001);
        assert_eq!(settled.committed_allowance, before.committed_allowance);
        let stopped = settled.tasks.get(&task).ok_or("stopped task absent")?;
        assert_eq!(stopped.state, TaskState::Stopped);
        assert!(stopped.ended_at.is_some() && stopped.result.is_some());
        assert_eq!(fixture.store.active_workflow_starts()?, 0);
        assert_eq!(
            fixture
                .store
                .next_workflow_wake(WorkflowWakeReason::Release)?,
            None
        );
        let usage = fixture.store.workflow_storage_usage()?;
        assert_eq!(usage.reserved_receipts + 1, measured.reserved_receipts);
        assert_eq!(
            usage.receipt_entries,
            measured.receipt_entries + u64::from(manual)
        );
        if let Some(receipt) = stop {
            assert_eq!(
                fixture.control.edit(&actor, "user-stop", &id, batch)?,
                receipt
            );
            assert_eq!(fixture.store.workflow_storage_usage()?, usage);
        }
    }
    Ok(())
}

#[test]
fn filling_the_store_after_a_stop_keeps_its_remaining_evidence_writable() -> TestResult {
    for acknowledged in [false, true] {
        let root = tempfile::tempdir()?;
        let (fixture, id, task, active) = fill_around_worker(root.path(), |fixture, id, task| {
            fixture.control.edit(
                &context()?,
                "stop-first",
                id,
                TaskBatch {
                    expected_generation: fixture.record(id)?.generation,
                    changes: vec![TaskChange::Stop { task: task.clone() }],
                },
            )?;
            if acknowledged {
                acknowledge_stop(fixture, id, task)?;
            }
            Ok(())
        })?;
        if !acknowledged {
            acknowledge_stop(&fixture, &id, &task)?;
        }
        fixture.clock.advance(10_000)?;
        fixture.runtime.process_deadlines(1)?;
        let due = fixture.record(&id)?;
        assert_eq!(due.active_execution_ms, 10_000);
        assert!(due.wait_question.is_some());
        active.finish(TerminalStatus::Cancelled)?;
        let settled = fixture.record(&id)?;
        let stopped = settled.tasks.get(&task).ok_or("missing stop evidence")?;
        assert_eq!(stopped.state, TaskState::Stopped);
        assert!(stopped.cancellation_sent && stopped.result.is_some());
        assert_eq!(fixture.store.active_workflow_starts()?, 0);
    }
    Ok(())
}
