//! Controls and model additions need open attempts and their direct subjects.
//! The full reader independently checks the projection after these edits.
#[path = "decision_reads.rs"]
mod decision_reads;

#[path = "proposal_slots.rs"]
mod proposal_slots;

#[path = "renewal.rs"]
mod renewal;

use super::{
    RedbStore, RevocableAuthority, TestResult, context,
    model_actions::ModelExecutor,
    read_faults::{ReadFaults, fixture},
    request, task_store,
};
use milkdrift_blueprint::{
    NewTask, TaskActionPolicy, TaskBatch, TaskChange, TaskId, WorkflowCreate, WorkflowId,
};
use milkdrift_capability::{
    CapabilityDescriptorDocument, ErrorClass, InvocationEventKind, InvocationFailure,
    InvocationTerminal, OperationId, SideEffectClass, TerminalStatus,
};
use milkdrift_control::{ControlError, TaskControlService};
use milkdrift_persistence::{
    PersistenceError, WorkflowCommandReceipt, WorkflowReader, WorkflowStore,
};
use milkdrift_runtime::{
    DeterministicExecutor, ManualClock, ModelAdmissionStatus, RuntimeError, SequentialIdGenerator,
    TaskRuntime, TaskState, WorkflowRecord,
};
use serde_json::json;
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

fn submission(ready: usize) -> TestResult<WorkflowCreate> {
    let mut create = request()?;
    create.finish_when_settled = false;
    let mut definition = create
        .tasks
        .first()
        .ok_or("missing task")?
        .definition
        .clone();
    for number in 1..8 {
        create.tasks.push(NewTask {
            alias: TaskId::new(format!("waiting-{number}"))?,
            definition: definition.clone(),
        });
    }
    definition.inputs.clear();
    for number in 0..ready {
        create.tasks.push(NewTask {
            alias: TaskId::new(format!("ready-{number}"))?,
            definition: definition.clone(),
        });
    }
    Ok(create)
}

fn batch(expected_generation: u64, change: TaskChange) -> TaskBatch {
    TaskBatch {
        expected_generation,
        changes: vec![change],
    }
}

fn accepted(
    control: &TaskControlService,
    faults: &ReadFaults,
    id: &WorkflowId,
    key: &str,
    generation: u64,
    change: TaskChange,
    rows: &[&TaskId],
) -> TestResult<WorkflowCommandReceipt> {
    let actor = context()?;
    let edit = batch(generation, change);
    let receipt = control.edit(&actor, key, id, edit.clone())?;
    let expected: BTreeMap<_, _> = rows.iter().map(|&id| (id.clone(), 1)).collect();
    assert_eq!(faults.take_reads()?, expected, "{key}");
    assert_eq!(receipt.workflow, *id);
    assert_eq!(receipt.acceptance.actor, actor.actor().as_str());
    assert_eq!(receipt.acceptance.key, key);
    assert_eq!(
        receipt.generation,
        generation.checked_add(1).ok_or("generation overflow")?
    );
    assert_eq!(
        receipt.acceptance.canonical_request,
        serde_json::to_vec(&json!({"operation":"edit_workflow","workflow":id,"batch":edit}))?
    );
    assert_eq!(
        receipt.acceptance.result,
        json!({"workflow_id":id,"generation":receipt.generation,"aliases":{}})
    );
    assert_eq!(control.edit(&actor, key, id, edit.clone())?, receipt);
    let mut different = edit;
    different.expected_generation = receipt.generation;
    assert!(matches!(
        control.edit(&actor, key, id, different),
        Err(ControlError::Runtime(RuntimeError::Persistence(
            PersistenceError::WorkflowIdempotencyConflict { .. }
        )))
    ));
    assert!(faults.take_reads()?.is_empty());
    Ok(receipt)
}

fn controls(with_open_attempts: bool) -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let authority = Arc::new(RevocableAuthority(AtomicBool::new(false)));
    let ((runtime, executor, control, store), faults) =
        fixture(root.path(), authority.clone(), clock.clone(), 4)?;
    let actor = context()?;
    let create = submission(if with_open_attempts { 3 } else { 1 })?;
    let id = control.create(&actor, "initial", create)?.workflow;
    runtime.execute(runtime.tick(1)?.pop().ok_or("missing first start")?)?;
    let mut open = Vec::new();
    if with_open_attempts {
        executor.set_script(
            OperationId::new("model.generate")?,
            vec![InvocationEventKind::Terminal {
                terminal: InvocationTerminal::new(
                    TerminalStatus::Uncertain,
                    Vec::new(),
                    Some(InvocationFailure::new(
                        ErrorClass::Transport,
                        false,
                        "interrupted",
                        "Outcome unknown",
                        None,
                    )?),
                    None,
                    SideEffectClass::None,
                )?,
            }],
        )?;
        for _ in 0..2 {
            let dispatch = runtime.tick(1)?.pop().ok_or("missing uncertain start")?;
            open.push(TaskId::new(dispatch.node().as_str())?);
            runtime.execute(dispatch)?;
        }
    }
    let before = runtime.workflow(&id)?.ok_or("workflow absent")?;
    assert!(
        before
            .tasks
            .values()
            .any(|row| row.state == TaskState::Completed)
    );
    let queued = &before
        .tasks
        .values()
        .find(|row| row.state == TaskState::Queued)
        .ok_or("missing queued task")?
        .id;
    let original = store.workflow(&id)?.ok_or("missing snapshot")?;
    let clocks: Vec<_> = open.iter().collect();
    faults.take_reads()?;
    clock.advance(17)?;
    let wait = TaskChange::Wait {
        question: "Approve the next step?".into(),
    };
    let paused = accepted(
        &control,
        &faults,
        &id,
        "hold",
        before.generation,
        wait.clone(),
        &clocks,
    )?;
    let held = store.workflow(&id)?.ok_or("missing snapshot")?;
    authority.0.store(true, Ordering::SeqCst);
    for (key, edit) in [
        ("hold", batch(before.generation, wait)),
        (
            "revoked-stop",
            batch(
                paused.generation,
                TaskChange::Stop {
                    task: queued.clone(),
                },
            ),
        ),
    ] {
        assert!(matches!(
            control.edit(&actor, key, &id, edit),
            Err(ControlError::AuthorizationDenied { .. })
        ));
    }
    authority.0.store(false, Ordering::SeqCst);
    assert!(faults.take_reads()?.is_empty());
    let refuse = |key, change| control.edit(&actor, key, &id, batch(paused.generation, change));
    assert!(matches!(
        refuse(
            "old-pause",
            TaskChange::Resume {
                pause_generation: before.generation
            }
        ),
        Err(ControlError::Runtime(RuntimeError::InvalidTransition(_)))
    ));
    assert!(matches!(
        refuse("unnamed", TaskChange::Continue),
        Err(ControlError::Runtime(RuntimeError::InvalidCommand(_)))
    ));
    assert!(matches!(
        refuse(
            "unknown",
            TaskChange::Stop {
                task: TaskId::new("missing")?
            }
        ),
        Err(ControlError::Runtime(RuntimeError::InvalidCommand(_)))
    ));
    assert!(matches!(
        refuse(
            "unknown-admission",
            TaskChange::DismissAdmission {
                task: TaskId::new("missing")?
            }
        ),
        Err(ControlError::Runtime(RuntimeError::InvalidCommand(_)))
    ));
    assert!(matches!(
        control.edit(
            &actor,
            "stale",
            &id,
            batch(before.generation, TaskChange::Finish)
        ),
        Err(ControlError::Runtime(RuntimeError::InvalidTransition(_)))
    ));
    for key in [
        "revoked-stop",
        "old-pause",
        "unnamed",
        "unknown",
        "unknown-admission",
        "stale",
    ] {
        assert!(
            store
                .workflow_receipt(actor.actor().as_str(), key)?
                .is_none()
        );
    }
    assert_eq!(store.workflow(&id)?.as_ref(), Some(&held));
    assert!(faults.take_reads()?.keys().all(|id| open.contains(id)));
    let mut generation = paused.generation;
    for (key, change) in [
        (
            "resume",
            TaskChange::Resume {
                pause_generation: paused.generation,
            },
        ),
        ("continue", TaskChange::Continue),
        ("finish", TaskChange::Finish),
    ] {
        generation = accepted(&control, &faults, &id, key, generation, change, &clocks)?.generation;
    }
    let finished = store.workflow(&id)?.ok_or("missing snapshot")?;
    assert_eq!(finished.reserved_bytes, original.reserved_bytes);
    assert_eq!(finished.reserved_receipts, original.reserved_receipts);
    let key = format!("stop:{id}:{queued}");
    let mut rows = clocks.clone();
    rows.push(queued);
    let stop = accepted(
        &control,
        &faults,
        &id,
        &key,
        generation,
        TaskChange::Stop {
            task: queued.clone(),
        },
        &rows,
    )?;
    assert_eq!(stop.acceptance.reserved_action.as_ref(), Some(&key));
    let stopped = store.workflow(&id)?.ok_or("missing snapshot")?;
    assert_eq!(
        stopped.reserved_receipts.checked_add(1),
        Some(original.reserved_receipts)
    );
    assert!(stopped.reserved_bytes < original.reserved_bytes);
    assert!(stopped.unentered_output_bytes < original.unentered_output_bytes);
    assert_eq!(stopped.open_outputs, original.open_outputs);
    if let Some(task) = open.first() {
        // The named task is already in the clock set. It must be loaded just once.
        accepted(
            &control,
            &faults,
            &id,
            "stop-uncertain",
            stop.generation,
            TaskChange::Stop { task: task.clone() },
            &clocks,
        )?;
    }
    let after = runtime.workflow(&id)?.ok_or("missing workflow")?;
    assert!(after.finish_when_settled && after.pause.is_none());
    assert_eq!(
        after.tasks.get(queued).ok_or("missing stopped task")?.state,
        TaskState::Stopped
    );
    for task in &open {
        let current = after.tasks.get(task).ok_or("missing open attempt")?;
        assert_eq!(current.state, TaskState::Uncertain);
        assert_eq!(current.stop_requested, open.first() == Some(task));
        assert_eq!(
            current.frozen,
            before.tasks.get(task).ok_or("lost start")?.frozen
        );
    }
    clock.advance(5)?;
    assert!(runtime.tick(1)?.is_empty());
    let checked = runtime.workflow(&id)?.ok_or("missing workflow")?;
    assert_eq!(
        checked.active_execution_ms,
        if with_open_attempts { 44 } else { 0 }
    );
    WorkflowRecord::verify_import(
        store.as_ref(),
        store.workflow(&id)?.ok_or("missing snapshot")?,
    )?;
    Ok(())
}

#[test]
fn controls_skip_settled_and_queued_siblings_without_open_clocks() -> TestResult {
    controls(false)
}

#[test]
fn controls_keep_both_unresolved_clocks_and_read_each_subject_once() -> TestResult {
    controls(true)
}

pub(super) type ModelFixture = (
    Arc<TaskRuntime>,
    TaskControlService,
    Arc<RedbStore>,
    Arc<ReadFaults>,
);

pub(super) fn model_fixture(root: &std::path::Path) -> TestResult<ModelFixture> {
    let clock = Arc::new(ManualClock::new(1_000));
    let authority = Arc::new(RevocableAuthority(AtomicBool::new(false)));
    let store = task_store(root, &clock)?;
    let faults = Arc::new(ReadFaults::new(store.clone()));
    let descriptor = CapabilityDescriptorDocument::from_json(include_bytes!(
        "../../../capability/tests/fixtures/descriptor-v1.json"
    ))?;
    let runtime = Arc::new(TaskRuntime::new(
        faults.clone(),
        Arc::new(ModelExecutor(DeterministicExecutor::new(
            descriptor.body().clone(),
        ))),
        authority.clone(),
        clock.clone(),
        Arc::new(SequentialIdGenerator::new("model-controls", 1)?),
    ));
    let control = TaskControlService::new(runtime.clone(), authority, clock, store.clone());
    Ok((runtime, control, store, faults))
}

#[test]
fn dismissal_reads_only_the_model_source_and_the_other_open_attempt() -> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, control, store, faults) = model_fixture(root.path())?;
    let actor = context()?;
    let mut create = submission(2)?;
    for planner in create
        .tasks
        .iter_mut()
        .filter(|task| task.definition.inputs.is_empty())
    {
        planner.definition.actions = Some(TaskActionPolicy {
            automatic_repair: false,
            require_project_check: false,
        });
    }
    let id = control.create(&actor, "initial", create)?.workflow;
    let starts = runtime.tick(2)?;
    let [first, other] = starts.as_slice() else {
        return Err("expected two model starts".into());
    };
    let source = TaskId::new(first.node().as_str())?;
    let sibling = TaskId::new(other.node().as_str())?;
    runtime.execute(first.clone())?;
    let dismiss = TaskChange::DismissAdmission {
        task: source.clone(),
    };
    let pending = store.workflow(&id)?.ok_or("missing snapshot")?;
    assert!(matches!(
        control.edit(
            &actor,
            "pending",
            &id,
            batch(pending.generation, dismiss.clone())
        ),
        Err(ControlError::Runtime(RuntimeError::InvalidCommand(_)))
    ));
    assert_eq!(store.workflow(&id)?.as_ref(), Some(&pending));
    assert!(
        store
            .workflow_receipt(actor.actor().as_str(), "pending")?
            .is_none()
    );
    runtime.reject_model_batch(&id, &source, "incomplete response", false)?;
    let before = runtime.workflow(&id)?.ok_or("missing workflow")?;
    assert_eq!(before.model_admission_wait.as_ref(), Some(&source));
    faults.take_reads()?;
    accepted(
        &control,
        &faults,
        &id,
        "dismiss",
        before.generation,
        dismiss,
        &[&source, &sibling],
    )?;
    let after = runtime.workflow(&id)?.ok_or("missing workflow")?;
    let admission = after
        .admissions
        .get(&source)
        .ok_or("missing model admission")?;
    assert_eq!(admission.status, ModelAdmissionStatus::Dismissed);
    assert_eq!(admission.reason.as_deref(), Some("incomplete response"));
    assert_eq!(after.rejected_responses, 1);
    assert!(after.model_admission_wait.is_none() && after.wait_question.is_none());
    assert_eq!(after.tasks.get(&source), before.tasks.get(&source));
    assert_eq!(after.tasks.get(&sibling), before.tasks.get(&sibling));
    runtime.execute(other.clone())?;
    WorkflowRecord::verify_import(
        store.as_ref(),
        store.workflow(&id)?.ok_or("missing snapshot")?,
    )?;
    Ok(())
}

#[test]
fn automatic_addition_reads_the_planner_predecessor_and_open_attempt_once() -> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, control, store, faults) = model_fixture(root.path())?;
    let actor = context()?;
    let mut create = submission(2)?;
    let mut child = create
        .tasks
        .last()
        .ok_or("missing producer")?
        .definition
        .clone();
    let mut planner = child.clone();
    planner.actions = Some(TaskActionPolicy {
        automatic_repair: false,
        require_project_check: false,
    });
    planner.dependencies = create
        .tasks
        .iter()
        .filter(|task| task.definition.inputs.is_empty())
        .map(|task| task.alias.clone())
        .collect();
    for alias in ["planner-a", "planner-b"] {
        create.tasks.push(NewTask {
            alias: TaskId::new(alias)?,
            definition: planner.clone(),
        });
    }
    let id = control.create(&actor, "initial", create)?.workflow;
    let producers = runtime.tick(2)?;
    let [first, _] = producers.as_slice() else {
        return Err("expected two producers".into());
    };
    let prior = TaskId::new(first.node().as_str())?;
    for start in producers {
        runtime.execute(start)?;
    }
    let starts = runtime.tick(2)?;
    let [open, last] = starts.as_slice() else {
        return Err("expected two planners".into());
    };
    let other = TaskId::new(open.node().as_str())?;
    let source = TaskId::new(last.node().as_str())?;
    runtime.execute(last.clone())?;
    let pending = runtime
        .next_model_response(&id, None)?
        .ok_or("missing response")?;
    assert_eq!(pending.task.id, source);
    assert_eq!(pending.admission.status, ModelAdmissionStatus::Pending);

    // The source is also a dependency. Its second producer is only an ancestor.
    child.dependencies.extend([prior.clone(), source.clone()]);
    child.dependency_predicates = child
        .dependencies
        .iter()
        .map(|id| {
            (
                id.clone(),
                milkdrift_blueprint::DependencyPredicate::Success,
            )
        })
        .collect();
    let alias = TaskId::new("child")?;
    let edit = batch(
        pending.admission.expected_generation,
        TaskChange::Add {
            alias: alias.clone(),
            definition: child.clone(),
        },
    );
    faults.take_reads()?;
    let receipt =
        runtime.admit_model_batch(actor.actor().as_str(), &id, &source, edit.clone(), false)?;
    assert_eq!(
        faults.take_reads()?,
        BTreeMap::from([(prior, 1), (source.clone(), 1), (other, 1)])
    );
    assert!(runtime.next_model_response(&id, None)?.is_none());
    assert!(faults.take_reads()?.is_empty());
    assert!(faults.take_decision_reads()?.is_empty());
    let after = runtime.workflow(&id)?.ok_or("missing workflow")?;
    let accepted = after.admissions.get(&source).ok_or("missing admission")?;
    assert_eq!(accepted.status, ModelAdmissionStatus::Accepted);
    assert_eq!(after.admitted_model_batches, 1);
    let assigned = accepted.aliases.get(&alias).ok_or("missing child alias")?;
    assert_eq!(
        after.tasks.get(assigned).ok_or("missing child")?.definition,
        child
    );
    let usage = store.workflow_storage_usage()?;
    drop((runtime, control, store, faults));

    let (runtime, control, store, faults) = model_fixture(root.path())?;
    assert_eq!(
        runtime.admit_model_batch(actor.actor().as_str(), &id, &source, edit.clone(), false)?,
        receipt
    );
    let mut different = edit;
    different.expected_generation = receipt.generation;
    assert!(matches!(
        runtime.admit_model_batch(actor.actor().as_str(), &id, &source, different, false),
        Err(RuntimeError::Persistence(
            PersistenceError::WorkflowIdempotencyConflict { .. }
        ))
    ));
    assert!(faults.take_reads()?.is_empty());
    assert!(faults.take_decision_reads()?.is_empty());
    // A queued task cannot be a proposal source. This refusal needs no
    // history, even if an accepted planner created the task.
    assert!(matches!(
        runtime.reject_model_batch(&id, assigned, "unrelated rejection", false),
        Err(RuntimeError::InvalidTransition(_))
    ));
    assert!(faults.take_decision_reads()?.is_empty());
    assert_eq!(store.workflow_storage_usage()?, usage);
    WorkflowRecord::verify_import(
        store.as_ref(),
        store.workflow(&id)?.ok_or("missing snapshot")?,
    )?;
    assert_eq!(runtime.workflow(&id)?.as_ref(), Some(&after));
    control.edit(
        &actor,
        "stop-child",
        &id,
        batch(
            receipt.generation,
            TaskChange::Stop {
                task: assigned.clone(),
            },
        ),
    )?;
    faults.take_decision_reads()?;
    // Once settled, the child has an origin but no proposal of its own.
    let usage = store.workflow_storage_usage()?;
    assert!(matches!(
        runtime.reject_model_batch(&id, assigned, "unrelated rejection", false),
        Err(RuntimeError::InvalidTransition(_))
    ));
    assert_eq!(faults.take_decision_reads()?, vec![vec![source]]);
    assert_eq!(store.workflow_storage_usage()?, usage);
    Ok(())
}
