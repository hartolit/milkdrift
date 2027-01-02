//! A renewal changes only the accepted ceilings. The runtime still guards
//! their use when called by an already authorized control service.
use super::super::{InvocationAllowance, runtime};
use super::{TestResult, batch, context, model_fixture, submission};
use milkdrift_blueprint::{
    TaskActionPolicy, TaskBatch, TaskChange, TaskId, WorkflowAccount, WorkflowRenewal,
};
use milkdrift_persistence::{PersistenceError, WorkflowReader, WorkflowStore};
use milkdrift_runtime::{ManualClock, RuntimeError, TaskState, WorkflowRecord};
use serde_json::json;
use std::{collections::BTreeMap, sync::Arc};

const APPROVER: &str = "human:approver";

fn request() -> WorkflowRenewal {
    WorkflowRenewal {
        grant: None,
        expected_account: 1,
        tasks: 4096,
        model_batches: 4096,
        active_execution_ms: 604_800_000,
        currency: None,
        reason: "Keep comparing results after the first round".into(),
    }
}

fn extend(generation: u64, renewal: WorkflowRenewal) -> TaskBatch {
    batch(generation, TaskChange::Renew { renewal })
}

#[test]
fn ordinary_policy_and_invalid_renewals_leave_account_and_receipts_untouched() -> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, control, store, _) = model_fixture(root.path())?;
    let id = control
        .create(&context()?, "initial", submission(0)?)?
        .workflow;
    let saved = runtime.workflow(&id)?.ok_or("missing workflow")?;
    let usage = store.workflow_storage_usage()?;
    let generation = saved.generation;
    let renewal = extend(generation, request());
    let reject = |actor, edit| -> TestResult {
        assert!(matches!(
            runtime.edit(actor, "extend", &id, edit),
            Err(RuntimeError::InvalidCommand(_))
        ));
        assert!(store.workflow_receipt(actor, "extend")?.is_none());
        Ok(())
    };
    reject(saved.owner_actor.as_str(), renewal.clone())?;
    let mut mixed = renewal;
    mixed.changes.insert(0, TaskChange::Finish);
    reject(APPROVER, mixed)?;
    for invalid in [
        WorkflowRenewal {
            expected_account: 2,
            ..request()
        },
        WorkflowRenewal {
            currency: Some("USD".into()),
            ..request()
        },
        WorkflowRenewal {
            reason: "  ".into(),
            ..request()
        },
        WorkflowRenewal {
            tasks: u64::MAX,
            ..request()
        },
        WorkflowRenewal {
            tasks: 0,
            model_batches: 0,
            active_execution_ms: 0,
            ..request()
        },
    ] {
        reject(APPROVER, extend(generation, invalid))?;
    }
    let mut tasks = saved.limits.clone();
    tasks.tasks += 1;
    let mut batches = saved.limits.clone();
    batches.model_batches += 1;
    let mut time = saved.limits.clone();
    time.active_execution_ms += 1;
    for limits in [tasks, batches, time] {
        reject(
            saved.owner_actor.as_str(),
            batch(generation, TaskChange::SetLimits { limits }),
        )?;
    }
    assert_eq!(runtime.workflow(&id)?.as_ref(), Some(&saved));
    assert_eq!(store.workflow_storage_usage()?, usage);
    Ok(())
}

#[test]
fn renewed_task_admission_cannot_extend_the_frozen_invocation_grant() -> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, executor, control) = runtime(
        root.path(),
        Arc::new(InvocationAllowance(Some(1))),
        Arc::new(ManualClock::new(1_000)),
    )?;
    let mut create = submission(1)?;
    create.limits.tasks = 9;
    let definition = create
        .tasks
        .last()
        .ok_or("missing task")?
        .definition
        .clone();
    let id = control.create(&context()?, "initial", create)?.workflow;
    runtime.execute(runtime.tick(1)?.pop().ok_or("missing start")?)?;
    let spent = runtime.workflow(&id)?.ok_or("missing workflow")?;
    assert_eq!(spent.committed_allowance.invocations, Some(1));
    let add = TaskChange::Add {
        alias: TaskId::new("next")?,
        definition,
    };
    assert!(
        control
            .edit(
                &context()?,
                "add",
                &id,
                batch(spent.generation, add.clone())
            )
            .is_err()
    );
    let renewed = runtime.edit(APPROVER, "extend", &id, extend(spent.generation, request()))?;
    control.edit(&context()?, "add", &id, batch(renewed.generation, add))?;
    runtime.execute(runtime.tick(1)?.pop().ok_or("missing second start")?)?;
    let after = runtime.workflow(&id)?.ok_or("missing workflow")?;
    assert_eq!(after.admitted_tasks, 10);
    assert_eq!(after.account.tasks, 4105);
    assert_eq!(after.execution_authority, spent.execution_authority);
    assert_eq!(after.allowance, spent.allowance);
    assert_eq!(after.committed_allowance, spent.committed_allowance);
    assert_eq!(executor.entry_count(), 1);
    assert!(after.tasks.values().any(|task| {
        task.state == TaskState::Failed
            && task
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("invocations cumulative allowance exhausted"))
    }));
    Ok(())
}

#[test]
fn renewal_skips_history_preserves_independent_holds_and_replays_after_restart() -> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, control, store, faults) = model_fixture(root.path())?;
    let mut create = submission(2)?;
    create.limits.tasks = 16;
    create.limits.model_batches = 8;
    create.limits.active_execution_ms = 10_000;
    for task in create
        .tasks
        .iter_mut()
        .filter(|task| task.definition.inputs.is_empty())
    {
        task.definition.actions = Some(TaskActionPolicy {
            automatic_repair: false,
            require_project_check: false,
        });
    }
    let id = control.create(&context()?, "initial", create)?.workflow;
    let mut starts = runtime.tick(2)?;
    runtime.execute(starts.pop().ok_or("missing planner")?)?;
    let open = TaskId::new(starts.pop().ok_or("missing sibling")?.node().as_str())?;
    let pending = runtime
        .next_model_response(&id, None)?
        .ok_or("missing response")?;
    let source = &pending.task.id;
    for repair in [false, true] {
        let edit = extend(pending.admission.expected_generation, request());
        assert!(matches!(
            runtime.admit_model_batch(APPROVER, &id, source, edit, repair),
            Err(RuntimeError::InvalidCommand(reason)) if reason.contains("model")
        ));
    }
    runtime.reject_model_batch(&id, source, "review the result", false)?;
    let stopped = runtime.workflow(&id)?.ok_or("missing workflow")?;
    let mut tighter = stopped.limits.clone();
    tighter.tasks = 10;
    let pause = control.edit(
        &context()?,
        "hold",
        &id,
        TaskBatch {
            expected_generation: stopped.generation,
            changes: vec![
                TaskChange::Wait {
                    question: "Keep the first sample?".into(),
                },
                TaskChange::SetLimits { limits: tighter },
            ],
        },
    )?;
    let before = runtime.workflow(&id)?.ok_or("missing workflow")?;
    assert_eq!(before.model_admission_wait.as_ref(), Some(source));
    assert_eq!(
        before.pause.as_ref().map(|p| p.generation),
        Some(pause.generation)
    );
    let edit = extend(before.generation, request());
    faults.take_reads()?;
    let inputs = faults.input_reads();
    let receipt = runtime.edit(APPROVER, "extend", &id, edit.clone())?;
    assert_eq!(faults.take_reads()?, BTreeMap::from([(open, 1)]));
    assert_eq!(faults.input_reads(), inputs);
    let after = runtime.workflow(&id)?.ok_or("missing workflow")?;
    let accepted = WorkflowAccount {
        revision: 2,
        tasks: 4112,
        model_batches: 4104,
        active_execution_ms: 604_810_000,
    };
    assert_eq!(after.account, accepted);
    assert_eq!(after.limits.tasks, 4106);
    assert_eq!(after.limits.model_batches, accepted.model_batches);
    assert_eq!(
        after.limits.active_execution_ms,
        accepted.active_execution_ms
    );
    assert_eq!(after.admitted_tasks, 10);
    assert_eq!(after.tasks, before.tasks);
    assert_eq!(after.execution_authority, before.execution_authority);
    assert_eq!(after.allowance, before.allowance);
    assert_eq!(after.committed_allowance, before.committed_allowance);
    assert_eq!(after.admissions, before.admissions);
    assert_eq!(after.rejected_responses, 1);
    assert_eq!(after.model_admission_wait, before.model_admission_wait);
    assert_eq!(after.wait_question, before.wait_question);
    assert_eq!(after.pause, before.pause);
    assert_eq!(
        receipt.acceptance.result,
        json!({
            "workflow_id": id, "generation": after.generation, "aliases": {},
            "renewal": {"actor": APPROVER, "before": before.account, "after": accepted, "request": request()},
        })
    );
    assert!(matches!(
        runtime.edit(
            APPROVER,
            "stale-account",
            &id,
            extend(after.generation, request())
        ),
        Err(RuntimeError::InvalidCommand(_))
    ));
    drop((runtime, control, store, faults));

    let (runtime, _, store, faults) = model_fixture(root.path())?;
    runtime.recover()?;
    let recovered = runtime.workflow(&id)?.ok_or("missing workflow")?;
    let usage = store.workflow_storage_usage()?;
    faults.take_reads()?;
    let changed = extend(
        edit.expected_generation,
        WorkflowRenewal {
            reason: "different reason".into(),
            ..request()
        },
    );
    assert_eq!(runtime.edit(APPROVER, "extend", &id, edit)?, receipt);
    assert!(matches!(
        runtime.edit(APPROVER, "extend", &id, changed),
        Err(RuntimeError::Persistence(
            PersistenceError::WorkflowIdempotencyConflict { .. }
        ))
    ));
    assert!(faults.take_reads()?.is_empty());
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert_eq!(recovered.account, accepted);
    assert_eq!(recovered.pause, before.pause);
    assert_eq!(recovered.model_admission_wait, before.model_admission_wait);
    assert!(runtime.tick(1)?.is_empty());
    assert_eq!(runtime.workflow(&id)?.as_ref(), Some(&recovered));
    WorkflowRecord::verify_import(
        store.as_ref(),
        store.workflow(&id)?.ok_or("missing workflow")?,
    )?;
    Ok(())
}
