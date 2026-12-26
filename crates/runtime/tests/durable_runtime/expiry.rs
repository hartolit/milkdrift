//! Collection should free a detail slot without freeing its identity, command
//! receipt, execution account or outstanding sources.
use super::{
    InvocationAllowance, NewTask, RevocableAuthority, TaskBatch, TaskChange, TaskId,
    TaskInputValue, TestResult,
    addition_reads::{add, allocated, initial},
    context,
    read_faults::fixture,
};
use milkdrift_control::ControlError;
use milkdrift_persistence::{
    PersistenceError, WorkflowExpiryCandidate, WorkflowReader, WorkflowStore,
};
use milkdrift_runtime::{ManualClock, RuntimeError, TaskSelection, WorkflowRecord, WorkflowState};
use serde_json::Value;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const MONTH: u64 = 30 * 24 * 60 * 60 * 1_000;

#[test]
fn withdrawn_detail_expires_at_cutoff_and_restart_cannot_reuse_the_identity() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let open = || {
        fixture(
            root.path(),
            Arc::new(InvocationAllowance(Some(8))),
            clock.clone(),
            2,
        )
    };
    let actor = context()?;
    let (create, mut definition) = initial()?;
    let ((runtime, _, control, store), faults) = open()?;
    let receipt = control.create(&actor, "initial", create.clone())?;
    let id = &receipt.workflow;
    let original = allocated(&receipt, "inspect")?;
    let withdraw = TaskBatch {
        expected_generation: receipt.generation,
        changes: vec![TaskChange::Remove {
            task: original.clone(),
            expected_version: 1,
        }],
    };
    let removed = control.edit(&actor, "withdraw", id, withdraw.clone())?;
    let before = store.workflow(id)?.ok_or("missing workflow")?;
    WorkflowRecord::upgrade_work_index(
        faults.as_ref(),
        super::before_steering(before.clone())?,
        39,
    )?;
    let document = store
        .workflow_task(id, removed.generation, &original)?
        .ok_or("missing detail")?;
    let usage = store.workflow_storage_usage()?;
    clock.advance(MONTH - 1)?;
    assert!(!runtime.collect_workflow_task(id, removed.generation, &original)?);
    assert_eq!(store.workflow_storage_usage()?, usage);
    let now = clock.advance(1)?;
    assert!(runtime.collect_workflow_task(id, removed.generation, &original)?);
    let after = store.workflow(id)?.ok_or("missing workflow")?;
    assert_eq!(after.generation, removed.generation + 1);
    assert_eq!(after.updated_at, before.updated_at);
    assert_eq!(after.activity.task_count, 0);
    assert_eq!(after.activity.expired_tasks, 1);
    assert_eq!(after.task_bytes, 0);
    assert_eq!(after.load, before.load);
    assert_eq!(after.activity.state, before.activity.state);
    let decision = before
        .document
        .get("decision_generation")
        .ok_or("missing decision generation")?;
    assert_eq!(after.document.get("decision_generation"), Some(decision));
    assert!(
        store
            .workflow_task(id, after.generation, &original)?
            .is_none()
    );
    let compact = store
        .workflow_expired_task(id, after.generation, &original)?
        .ok_or("missing compact row")?;
    assert_eq!(
        compact.get("expired_at").and_then(Value::as_u64),
        Some(now.get())
    );
    assert_eq!(compact.get("cutoff").and_then(Value::as_u64), Some(1_000));
    assert_eq!(compact.get("removed").and_then(Value::as_bool), Some(true));
    let digest = blake3::hash(&serde_json::to_vec(&document)?).to_string();
    assert_eq!(
        compact.get("digest").and_then(Value::as_str),
        Some(digest.as_str())
    );
    assert!(compact.get("definition").is_none());
    assert_eq!(compact.get("start"), Some(&Value::Null));
    assert_eq!(
        store.workflow_closed_lineage(id, after.generation, &original)?,
        0
    );
    assert!(matches!(
        runtime.task_rows(id, Some(removed.generation), TaskSelection::One(&original)),
        Err(RuntimeError::Persistence(
            PersistenceError::WorkflowGenerationConflict { .. }
        ))
    ));
    assert!(matches!(
        runtime.collect_workflow_task(id, removed.generation, &original),
        Err(RuntimeError::Persistence(
            PersistenceError::WorkflowGenerationConflict { .. }
        ))
    ));
    assert!(!runtime.collect_workflow_task(id, after.generation, &original)?);
    assert!(
        WorkflowRecord::upgrade_work_index(
            faults.as_ref(),
            super::before_steering(after.clone())?,
            39
        )
        .is_err()
    );
    assert_eq!(faults.expired_pages(), 0);
    WorkflowRecord::upgrade_work_index(
        faults.as_ref(),
        super::before_steering(after.clone())?,
        40,
    )?;
    assert_eq!(faults.expired_pages(), 1);
    WorkflowRecord::verify_import(faults.as_ref(), after.clone())?;
    assert_eq!(faults.expired_pages(), 2);
    drop((runtime, control, store, faults));

    let ((runtime, _, control, store), faults) = open()?;
    runtime.recover()?;
    assert_eq!(control.create(&actor, "initial", create.clone())?, receipt);
    assert_eq!(control.edit(&actor, "withdraw", id, withdraw)?, removed);
    let mut changed = create;
    changed.title.push_str(" again");
    assert!(matches!(
        control.create(&actor, "initial", changed),
        Err(ControlError::Runtime(RuntimeError::Persistence(
            PersistenceError::WorkflowIdempotencyConflict { .. }
        )))
    ));
    let window = runtime
        .task_window(
            id,
            TaskSelection::Page {
                after: None,
                limit: 1,
            },
        )?
        .ok_or("missing window")?;
    assert!(window.tasks.is_empty() && window.next.is_none());
    assert_eq!(window.admitted_tasks, 1);
    definition.inputs.clear();
    let mut linked = definition.clone();
    linked.dependencies.insert(original.clone());
    assert!(
        control
            .edit(
                &actor,
                "expired-link",
                id,
                TaskBatch {
                    expected_generation: after.generation,
                    changes: vec![add(TaskId::new("linked")?, linked.clone())],
                }
            )
            .is_err()
    );
    assert_eq!(store.workflow(id)?.as_ref(), Some(&after));
    drop((runtime, control, store, faults));

    // The test allocator restarts at exactly the collected address.
    let ((runtime, _, control, store), faults) = open()?;
    runtime.recover()?;
    let addition = control.edit(
        &actor,
        "next",
        id,
        TaskBatch {
            expected_generation: after.generation,
            changes: vec![add(TaskId::new("next")?, definition)],
        },
    )?;
    let next = allocated(&addition, "next")?;
    assert_ne!(next, original);
    // Withdrawal hides the edited definition from final graph validation.
    // It must not turn a new link to expired evidence into accepted history.
    let edits = TaskBatch {
        expected_generation: addition.generation,
        changes: vec![
            TaskChange::Revise {
                task: next.clone(),
                expected_version: 1,
                definition: linked,
            },
            TaskChange::Remove {
                task: next.clone(),
                expected_version: 2,
            },
        ],
    };
    assert!(matches!(
        control.edit(&actor, "withdraw-linked", id, edits),
        Err(ControlError::Runtime(RuntimeError::InvalidCommand(reason)))
            if reason.contains("outside retained history")
    ));
    assert!(
        store
            .workflow_receipt(actor.actor().as_str(), "withdraw-linked")?
            .is_none()
    );
    let dispatch = runtime.tick_due(1)?.pop().ok_or("next start missing")?;
    assert_eq!(dispatch.node().as_str(), next.as_str());
    runtime.execute(dispatch)?;
    assert_eq!(faults.expired_pages(), 0);
    let current = runtime.workflow(id)?.ok_or("workflow absent")?;
    assert_eq!(current.admitted_tasks, 2);
    assert_eq!(current.tasks.len(), 1);
    assert_eq!(current.state, WorkflowState::Completed);
    assert_eq!(faults.expired_pages(), 1);
    WorkflowRecord::verify_import(
        store.as_ref(),
        store.workflow(id)?.ok_or("missing workflow")?,
    )?;
    Ok(())
}

#[test]
fn collecting_a_neighbor_keeps_the_frozen_start_and_its_original_inputs_through_recovery()
-> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let open = || {
        fixture(
            root.path(),
            Arc::new(InvocationAllowance(Some(8))),
            clock.clone(),
            1,
        )
    };
    let actor = context()?;
    let (mut create, definition) = initial()?;
    let original = TaskInputValue::Text {
        text: "original".into(),
    };
    let replacement = TaskInputValue::Text {
        text: "later".into(),
    };
    create.inputs.insert("manifest".into(), original.clone());
    create.tasks.push(NewTask {
        alias: TaskId::new("other")?,
        definition,
    });
    let ((runtime, _, control, store), faults) = open()?;
    let receipt = control.create(&actor, "initial", create)?;
    let id = &receipt.workflow;
    let first = runtime.tick_due(1)?.pop().ok_or("missing first start")?;
    let expired = TaskId::new(first.node().as_str())?;
    runtime.execute(first.clone())?;
    clock.advance(MONTH)?;
    let second = runtime.tick_due(1)?.pop().ok_or("missing second start")?;
    let active = TaskId::new(second.node().as_str())?;
    let before = store.workflow(id)?.ok_or("missing workflow")?;
    let frozen = store
        .workflow_task(id, before.generation, &active)?
        .ok_or("missing live task")?;
    assert!(!runtime.collect_workflow_task(id, before.generation, &active)?);
    assert!(runtime.collect_workflow_task(id, before.generation, &expired)?);
    let after = store.workflow(id)?.ok_or("missing workflow")?;
    assert_eq!(after.activity.active_starts, 1);
    assert_eq!(after.load, before.load);
    assert_eq!(after.input_heads, before.input_heads);
    assert_eq!(
        store.workflow_task(id, after.generation, &active)?,
        Some(frozen)
    );
    control.edit(
        &actor,
        "replace",
        id,
        TaskBatch {
            expected_generation: after.generation,
            changes: vec![TaskChange::BindInput {
                name: "manifest".into(),
                value: replacement.clone(),
            }],
        },
    )?;
    assert_eq!(faults.expired_pages(), 0);
    drop((runtime, control, store, faults));

    let ((runtime, executor, _, store), faults) = open()?;
    runtime.recover()?;
    assert!(runtime.execute(first).is_err());
    let window = runtime
        .task_window(id, TaskSelection::One(&active))?
        .ok_or("missing workflow")?;
    assert_eq!(window.inputs.get("manifest"), Some(&replacement));
    let start = window
        .tasks
        .get(&active)
        .and_then(|task| task.frozen.as_ref())
        .ok_or("missing start")?;
    assert_eq!(start.inputs.get("manifest"), Some(&original));
    assert_eq!(start.dispatch, second);
    let retry = runtime.tick_due(1)?.pop().ok_or("missing redispatch")?;
    assert_eq!(retry, second);
    runtime.execute(retry)?;
    assert_eq!(executor.entry_count(), 1);
    assert_eq!(faults.expired_pages(), 0);
    WorkflowRecord::verify_import(
        store.as_ref(),
        store.workflow(id)?.ok_or("missing workflow")?,
    )?;
    Ok(())
}

#[test]
fn optional_failure_stays_charged_but_unmet_success_and_live_work_keep_detail() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let authority = Arc::new(RevocableAuthority(AtomicBool::new(false)));
    let ((runtime, _, control, store), faults) =
        fixture(root.path(), authority.clone(), clock.clone(), 4)?;
    let (mut create, waiting) = initial()?;
    let first = create.tasks.first_mut().ok_or("no original")?;
    first.definition.inputs.clear();
    let mut optional = first.definition.clone();
    optional.required = false;
    create.tasks.extend([
        NewTask {
            alias: TaskId::new("optional")?,
            definition: optional,
        },
        NewTask {
            alias: TaskId::new("waiting")?,
            definition: waiting,
        },
    ]);
    let receipt = control.create(&context()?, "initial", create)?;
    let id = &receipt.workflow;
    let optional = allocated(&receipt, "optional")?;
    let required = allocated(&receipt, "inspect")?;
    let waiting = allocated(&receipt, "waiting")?;
    authority.0.store(true, Ordering::SeqCst);
    assert!(runtime.tick_due(4)?.is_empty());
    let before = store.workflow(id)?.ok_or("workflow absent")?;
    let now = clock.advance(MONTH)?;
    for task in [&waiting, &required] {
        assert!(!runtime.collect_workflow_task(id, before.generation, task)?);
    }
    let mut damaged = store
        .workflow_task(id, before.generation, &optional)?
        .ok_or("missing task")?;
    *damaged.get_mut("version").ok_or("missing version")? = 2.into();
    faults.next_expiry_candidate(WorkflowExpiryCandidate {
        snapshot: before.clone(),
        task: optional.clone(),
        document: damaged,
        cutoff: before.updated_at,
        expired_at: now,
    })?;
    assert!(matches!(
        runtime.collect_workflow_task(id, before.generation, &optional),
        Err(RuntimeError::Persistence(PersistenceError::Corruption(reason)))
            if reason.contains("definition history")
    ));
    assert_eq!(store.workflow(id)?.as_ref(), Some(&before));
    assert!(runtime.collect_workflow_task(id, before.generation, &optional)?);
    let saved = store.workflow(id)?.ok_or("workflow absent")?;
    assert_eq!(saved.activity.task_count, 2);
    assert_eq!(saved.activity.expired_tasks, 1);
    assert_eq!(saved.load, before.load);
    assert_eq!(
        store.workflow_closed_lineage(id, saved.generation, &optional)?,
        1
    );
    assert_eq!(saved.activity.state, "blocked");
    let window = runtime
        .task_window(id, TaskSelection::One(&required))?
        .ok_or("missing window")?;
    assert_eq!(window.capacity.unmet, 1);
    assert_eq!(window.capacity.live_tasks, 1);
    assert_eq!(window.admitted_tasks, 3);
    assert_eq!(faults.expired_pages(), 0);
    faults.hide_lineage(&optional)?;
    assert!(WorkflowRecord::verify_import(faults.as_ref(), saved.clone()).is_err());
    WorkflowRecord::verify_import(store.as_ref(), saved)?;
    Ok(())
}

#[test]
fn pending_dependency_page_protects_both_withdrawn_endpoints_and_the_source() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let ((runtime, _, control, store), faults) = fixture(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        clock.clone(),
        2,
    )?;
    let actor = context()?;
    let (mut create, waiting) = initial()?;
    let producer = create.tasks.first_mut().ok_or("missing producer")?;
    producer.definition.inputs.clear();
    let mut consumer = waiting.clone();
    consumer.dependencies.insert(producer.alias.clone());
    for alias in ["first", "middle", "last"] {
        create.tasks.push(NewTask {
            alias: TaskId::new(alias)?,
            definition: consumer.clone(),
        });
    }
    create.tasks.push(NewTask {
        alias: TaskId::new("other")?,
        definition: waiting,
    });
    let receipt = control.create(&actor, "initial", create)?;
    let id = &receipt.workflow;
    let source = allocated(&receipt, "inspect")?;
    let next = allocated(&receipt, "first")?;
    let through = allocated(&receipt, "last")?;
    let middle = allocated(&receipt, "middle")?;
    let other = allocated(&receipt, "other")?;
    runtime.execute(runtime.tick_due(1)?.pop().ok_or("missing producer start")?)?;
    let settled = store.workflow(id)?.ok_or("missing settlement")?;
    let remove = |task: &TaskId| TaskChange::Remove {
        task: task.clone(),
        expected_version: 1,
    };
    let withdraw = control.edit(
        &actor,
        "withdraw",
        id,
        TaskBatch {
            expected_generation: settled.generation,
            changes: vec![remove(&next), remove(&through), remove(&other)],
        },
    )?;
    let before = store.workflow(id)?.ok_or("workflow absent")?;
    let index = before.work_index.as_ref().ok_or("missing work index")?;
    let page = index
        .pointer("/0/fanout/pages")
        .and_then(|pages| pages.get(source.as_str()))
        .ok_or("missing pending dependency page")?;
    assert_eq!(
        page.get("next").and_then(Value::as_str),
        Some(next.as_str())
    );
    assert_eq!(
        page.get("through").and_then(Value::as_str),
        Some(through.as_str())
    );
    clock.advance(MONTH)?;
    for task in [&source, &next, &through] {
        assert!(!runtime.collect_workflow_task(id, withdraw.generation, task)?);
    }
    // Visit all four. Only the unrelated withdrawal can leave the queue.
    for _ in 0..4 {
        assert!(runtime.process_expiry()?);
    }
    assert!(!runtime.process_expiry()?);
    assert!(store.next_workflow_expiry()?.is_none());
    let after = store.workflow(id)?.ok_or("workflow absent")?;
    assert_eq!(after.activity.expired_tasks, 1);
    assert!(
        store
            .workflow_expired_task(id, after.generation, &other)?
            .is_some()
    );
    assert_eq!(after.activity.wakes, before.activity.wakes);
    assert_eq!(after.load, before.load);
    WorkflowRecord::verify_import(store.as_ref(), after)?;
    assert!(runtime.tick_due(1)?.is_empty());
    // The dependency turn retired both endpoints. The source still has
    // a live consumer and will park again, even if it is visited first.
    for _ in 0..3 {
        assert!(runtime.process_expiry()?);
    }
    assert!(store.next_workflow_expiry()?.is_none());
    let current = store.workflow(id)?.ok_or("workflow absent")?;
    assert_eq!(current.activity.expired_tasks, 3);
    assert!(!runtime.collect_workflow_task(id, current.generation, &source)?);
    let released = control.edit(
        &actor,
        "release",
        id,
        TaskBatch {
            expected_generation: current.generation,
            changes: vec![remove(&middle)],
        },
    )?;
    assert!(runtime.process_expiry()?);
    assert!(
        store
            .workflow_expired_task(id, released.generation + 1, &source)?
            .is_some()
    );
    assert_eq!(faults.expired_pages(), 0);
    WorkflowRecord::verify_import(
        store.as_ref(),
        store.workflow(id)?.ok_or("missing workflow")?,
    )?;
    Ok(())
}
