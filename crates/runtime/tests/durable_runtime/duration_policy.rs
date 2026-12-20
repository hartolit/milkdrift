//! Raising a limit leaves unknown execution and its elapsed-time watermark intact.

use super::{Fixture, TestResult, context};
use milkdrift_blueprint::{TaskBatch, TaskChange, WorkflowRenewal};
use milkdrift_capability::TerminalStatus;
use milkdrift_control::{ActorAuthorityContext, ControlError};
use milkdrift_persistence::{WorkflowReader, WorkflowStorageLimits, WorkflowStore};
use milkdrift_runtime::{ManualClock, RuntimeError, TaskSelection, TaskState, WorkflowState};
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
            receipt_entries: 2,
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
    assert_eq!(usage.reserved_receipts, 0);
    assert_eq!(usage.reserved_bytes, 0);
    Ok(())
}
