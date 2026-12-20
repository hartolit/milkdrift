//! Fresh tasks can depend on other additions and on prior producers without
//! loading those producers' ancestors. Retired task identities still count.
use super::{
    InvocationAllowance, TestResult, context, read_faults::fixture, request, start_runtime,
};
use milkdrift_blueprint::{
    NewTask, TaskBatch, TaskChange, TaskDefinition, TaskId, TaskInputBinding, TaskInputValue,
    TaskOutputDeclaration, WorkflowCreate,
};
use milkdrift_capability::{
    ErrorClass, InvocationEventKind, InvocationFailure, InvocationTerminal, OperationId,
    SideEffectClass, TerminalStatus,
};
use milkdrift_control::ControlError;
use milkdrift_persistence::{
    PersistenceError, WorkflowCommandReceipt, WorkflowReader, WorkflowStore,
};
use milkdrift_runtime::{ManualClock, RuntimeError, TaskState, WorkflowRecord, WorkflowState};
use std::{collections::BTreeMap, sync::Arc};

pub(super) fn allocated(receipt: &WorkflowCommandReceipt, alias: &str) -> TestResult<TaskId> {
    let aliases = receipt
        .acceptance
        .result
        .get("aliases")
        .ok_or("missing aliases")?;
    let id = aliases
        .get(alias)
        .and_then(|value| value.as_str())
        .ok_or("missing identity")?;
    Ok(TaskId::new(id)?)
}

pub(super) fn initial() -> TestResult<(WorkflowCreate, TaskDefinition)> {
    let create = request()?;
    let task = create
        .tasks
        .first()
        .ok_or("missing task")?
        .definition
        .clone();
    Ok((create, task))
}

pub(super) fn add(alias: TaskId, definition: TaskDefinition) -> TaskChange {
    TaskChange::Add { alias, definition }
}

pub(super) fn report() -> TaskOutputDeclaration {
    TaskOutputDeclaration {
        required: false,
        media_type: None,
        max_bytes: 4096,
    }
}

#[test]
fn an_absent_predecessor_cannot_become_a_local_alias_by_allocation() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((_, _, control, store), _) = fixture(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1_000)),
        4,
    )?;
    let actor = context()?;
    let (create, definition) = initial()?;
    let created = control.create(&actor, "initial", create)?;
    assert_eq!(
        allocated(&created, "inspect")?.as_str(),
        "task-tests-task-1"
    );
    // The allocator would choose this address for the first addition.
    // The second addition names neither its alias nor an existing producer.
    let mut consumer = definition.clone();
    consumer
        .dependencies
        .insert(TaskId::new("task-tests-task-2")?);
    let batch = TaskBatch {
        expected_generation: created.generation,
        changes: vec![
            add(TaskId::new("first")?, definition),
            add(TaskId::new("second")?, consumer),
        ],
    };
    let before = store.workflow(&created.workflow)?;
    assert!(matches!(
        control.edit(&actor, "absent", &created.workflow, batch),
        Err(ControlError::Runtime(RuntimeError::InvalidCommand(_)))
    ));
    assert_eq!(store.workflow(&created.workflow)?, before);
    assert!(
        store
            .workflow_receipt(actor.actor().as_str(), "absent")?
            .is_none()
    );
    Ok(())
}

#[test]
fn local_additions_reopen_completion_and_follow_remapped_dependencies() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, executor, control, store), faults) = fixture(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1_000)),
        4,
    )?;
    let actor = context()?;
    let (mut create, mut producer) = initial()?;
    let manifest = TaskInputValue::Text {
        text: "original".into(),
    };
    create.inputs.insert("manifest".into(), manifest.clone());
    let id = control.create(&actor, "initial", create)?.workflow;
    runtime.execute(runtime.tick(1)?.pop().ok_or("missing initial start")?)?;
    let before = runtime.workflow(&id)?.ok_or("missing workflow")?;
    assert_eq!(before.state, WorkflowState::Completed);

    let first = TaskId::new("first")?;
    let mut consumer = producer.clone();
    consumer.dependencies.insert(first.clone());
    consumer.corrective_of = Some(first.clone());
    consumer.inputs.insert(
        "report".into(),
        TaskInputBinding::TaskOutput {
            task: first.clone(),
            output: "report".into(),
            optional: true,
        },
    );
    producer.outputs.insert("report".into(), report());
    let batch = TaskBatch {
        expected_generation: before.generation,
        changes: vec![add(TaskId::new("second")?, consumer), add(first, producer)],
    };
    faults.take_reads()?;
    let inputs = faults.input_reads();
    let receipt = control.edit(&actor, "extend", &id, batch.clone())?;
    assert!(faults.take_reads()?.is_empty());
    assert_eq!(faults.input_reads(), inputs + 1);
    let first = allocated(&receipt, "first")?;
    let second = allocated(&receipt, "second")?;
    let reopened = runtime.workflow(&id)?.ok_or("missing workflow")?;
    assert_eq!(reopened.state, WorkflowState::Waiting);
    assert!(reopened.finish_when_settled);
    assert_eq!(reopened.admitted_tasks, 3);
    for next in [&first, &second] {
        let mut starts = runtime.tick(4)?;
        assert_eq!(starts.len(), 1);
        let dispatch = starts.pop().ok_or("missing start")?;
        assert_eq!(dispatch.node().as_str(), next.as_str());
        runtime.execute(dispatch)?;
    }
    let done = runtime.workflow(&id)?.ok_or("missing workflow")?;
    assert_eq!(done.state, WorkflowState::Completed);
    let start = done
        .tasks
        .get(&second)
        .and_then(|row| row.frozen.as_ref())
        .ok_or("missing consumer")?;
    assert_eq!(start.definition.corrective_of.as_ref(), Some(&first));
    assert_eq!(start.inputs.get("manifest"), Some(&manifest));
    assert_eq!(start.inputs.get("report"), Some(&TaskInputValue::Absent));
    let snapshot = store.workflow(&id)?.ok_or("missing snapshot")?;
    faults.take_reads()?;
    assert_eq!(control.edit(&actor, "extend", &id, batch.clone())?, receipt);
    assert!(matches!(
        control.edit(&actor, "stale", &id, batch.clone()),
        Err(ControlError::Runtime(RuntimeError::InvalidTransition(_)))
    ));
    let mut changed = batch;
    changed.expected_generation = done.generation;
    assert!(matches!(
        control.edit(&actor, "extend", &id, changed),
        Err(ControlError::Runtime(RuntimeError::Persistence(
            PersistenceError::WorkflowIdempotencyConflict { .. }
        )))
    ));
    assert!(faults.take_reads()?.is_empty());
    assert_eq!(store.workflow(&id)?.as_ref(), Some(&snapshot));
    assert!(
        store
            .workflow_receipt(actor.actor().as_str(), "stale")?
            .is_none()
    );
    assert_eq!(executor.entry_count(), 3);
    WorkflowRecord::verify_import(store.as_ref(), snapshot)?;
    Ok(())
}

#[test]
fn additions_read_the_direct_producer_before_and_after_settlement() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, _, control, store), faults) = fixture(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1_000)),
        4,
    )?;
    let actor = context()?;
    let (mut create, mut consumer) = initial()?;
    create.inputs.insert(
        "manifest".into(),
        TaskInputValue::Text {
            text: "ready".into(),
        },
    );
    let mut definition = consumer.clone();
    definition.dependencies.insert(TaskId::new("inspect")?);
    definition.outputs.insert("report".into(), report());
    create.tasks.push(NewTask {
        alias: TaskId::new("producer")?,
        definition,
    });
    let created = control.create(&actor, "initial", create)?;
    let id = &created.workflow;
    let ancestor = allocated(&created, "inspect")?;
    let producer = allocated(&created, "producer")?;
    let append = |key: &str, expected_generation, definition, reads| -> TestResult<TaskId> {
        faults.take_reads()?;
        let inputs = faults.input_reads();
        let batch = TaskBatch {
            expected_generation,
            changes: vec![add(TaskId::new(key)?, definition)],
        };
        let receipt = control.edit(&actor, key, id, batch)?;
        assert_eq!(
            faults.take_reads()?,
            BTreeMap::from([(producer.clone(), reads)])
        );
        assert_eq!(faults.input_reads(), inputs + 1);
        allocated(&receipt, key)
    };
    consumer.dependencies.insert(producer.clone());
    consumer.inputs.insert(
        "outcome".into(),
        TaskInputBinding::SettledOutcome {
            task: producer.clone(),
        },
    );
    let early = append("early", created.generation, consumer.clone(), 1)?;
    for next in [&ancestor, &producer] {
        let mut starts = runtime.tick(4)?;
        assert_eq!(starts.len(), 1);
        let dispatch = starts.pop().ok_or("missing dependency start")?;
        assert_eq!(dispatch.node().as_str(), next.as_str());
        runtime.execute(dispatch)?;
    }
    let settled = runtime.workflow(id)?.ok_or("missing workflow")?;
    let source = settled.tasks.get(&producer).ok_or("missing producer")?;
    assert_eq!(source.state, TaskState::Completed);
    consumer.inputs.insert(
        "report".into(),
        TaskInputBinding::TaskOutput {
            task: producer.clone(),
            output: "report".into(),
            optional: true,
        },
    );
    // Control checks the output declaration once before runtime reads the
    // same producer for the graph, even with two bindings to that producer.
    let late = append("late", settled.generation, consumer, 2)?;
    let starts = runtime.tick(4)?;
    assert_eq!(starts.len(), 2);
    for dispatch in starts {
        runtime.execute(dispatch)?;
    }
    let done = runtime.workflow(id)?.ok_or("missing workflow")?;
    assert_eq!(done.state, WorkflowState::Completed);
    assert_eq!(done.tasks.get(&producer), Some(source));
    let outcome = TaskInputValue::Json {
        value: serde_json::json!({"task":producer,"state":source.state,"result":source.result}),
    };
    for task in [&early, &late] {
        let start = done
            .tasks
            .get(task)
            .and_then(|row| row.frozen.as_ref())
            .ok_or("missing consumer")?;
        assert_eq!(start.inputs.get("outcome"), Some(&outcome));
        if task == &late {
            assert_eq!(start.inputs.get("report"), Some(&TaskInputValue::Absent));
        }
    }
    WorkflowRecord::verify_import(
        store.as_ref(),
        store.workflow(id)?.ok_or("missing snapshot")?,
    )?;
    Ok(())
}

#[test]
fn refused_additions_preserve_rows_inputs_receipts_and_retired_identities() -> TestResult {
    let root = tempfile::tempdir()?;
    let authority = Arc::new(InvocationAllowance(Some(8)));
    let clock = Arc::new(ManualClock::new(1_000));
    let ((runtime, _, control, store), faults) =
        fixture(root.path(), authority.clone(), clock.clone(), 4)?;
    let actor = context()?;
    let (mut create, definition) = initial()?;
    create.inputs.insert(
        "manifest".into(),
        TaskInputValue::Text {
            text: "a".repeat(13_000),
        },
    );
    create.tasks.push(NewTask {
        alias: TaskId::new("retire")?,
        definition: definition.clone(),
    });
    let creation = control.create(&actor, "initial", create)?;
    let id = &creation.workflow;
    let retired = allocated(&creation, "retire")?;
    let settled = allocated(&creation, "inspect")?;
    control.edit(
        &actor,
        "remove",
        id,
        TaskBatch {
            expected_generation: creation.generation,
            changes: vec![TaskChange::Remove {
                task: retired.clone(),
                expected_version: 1,
            }],
        },
    )?;
    runtime.execute(runtime.tick(1)?.pop().ok_or("missing start")?)?;
    let before = runtime.workflow(id)?.ok_or("missing workflow")?;
    assert!(before.tasks.get(&retired).is_some_and(|task| task.removed));
    assert_eq!(
        before.tasks.get(&settled).map(|row| row.state),
        Some(TaskState::Completed)
    );
    let snapshot = store.workflow(id)?;
    let usage = store.workflow_storage_usage()?;
    faults.take_reads()?;
    let batch = |changes| TaskBatch {
        expected_generation: before.generation,
        changes,
    };
    let a = TaskId::new("a")?;
    let b = TaskId::new("b")?;
    let mut left = definition.clone();
    let mut right = definition.clone();
    left.dependencies.insert(b.clone());
    right.corrective_of = Some(a.clone());
    let mut oversized = definition.clone();
    oversized.inputs.insert(
        "copy".into(),
        TaskInputBinding::Supplied {
            name: "manifest".into(),
            optional: false,
        },
    );
    let collision = |alias: &TaskId| vec![add(alias.clone(), definition.clone())];
    let depends_on = |producer: TaskId| {
        let mut consumer = definition.clone();
        consumer.dependencies.insert(producer);
        vec![add(a.clone(), consumer)]
    };
    let cycle = vec![add(a.clone(), left), add(b.clone(), right)];
    let over_budget = vec![add(a.clone(), definition.clone()), add(b, oversized)];
    for (key, changes, target) in [
        ("settled", collision(&settled), Some(&settled)),
        ("retired", collision(&retired), Some(&retired)),
        (
            "removed-source",
            depends_on(retired.clone()),
            Some(&retired),
        ),
        ("missing-source", depends_on(TaskId::new("missing")?), None),
        ("cycle", cycle, None),
        ("budget", over_budget, None),
    ] {
        assert!(
            matches!(
                control.edit(&actor, key, id, batch(changes)),
                Err(ControlError::Runtime(RuntimeError::InvalidCommand(_)))
            ),
            "{key}"
        );
        let expected: BTreeMap<_, _> = target.into_iter().map(|id| (id.clone(), 1)).collect();
        assert_eq!(faults.take_reads()?, expected, "{key}");
        assert!(
            store
                .workflow_receipt(actor.actor().as_str(), key)?
                .is_none()
        );
        assert_eq!(store.workflow(id)?, snapshot);
        assert_eq!(store.workflow_storage_usage()?, usage);
    }
    assert_eq!(runtime.workflow(id)?.as_ref(), Some(&before));

    // Reset the fixture's deterministic counter to force both generated IDs
    // to collide. Allocation must skip each one without overwriting its row.
    drop((runtime, control));
    let (runtime, _, control, _) = start_runtime(store, faults.clone(), authority, clock, 4)?;
    faults.take_reads()?;
    let added = control.edit(&actor, "fresh", id, batch(vec![add(a, definition)]))?;
    assert_eq!(
        faults.take_reads()?,
        BTreeMap::from([(settled, 1), (retired, 1)])
    );
    assert!(!before.tasks.contains_key(&allocated(&added, "a")?));
    let after = runtime.workflow(id)?.ok_or("missing workflow")?;
    for (id, task) in &before.tasks {
        assert_eq!(after.tasks.get(id), Some(task));
    }
    Ok(())
}

#[test]
fn additions_keep_an_unresolved_clock_and_skip_queued_and_settled_rows() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let ((runtime, executor, control, _), faults) = fixture(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        clock.clone(),
        4,
    )?;
    let actor = context()?;
    let (mut create, mut waiting) = initial()?;
    for name in ["ready", "another"] {
        let mut definition = waiting.clone();
        definition.inputs.clear();
        create.tasks.push(NewTask {
            alias: TaskId::new(name)?,
            definition,
        });
    }
    let id = control.create(&actor, "initial", create)?.workflow;
    let earlier = runtime.tick(1)?.pop().ok_or("missing first start")?;
    let settled = TaskId::new(earlier.node().as_str())?;
    runtime.execute(earlier)?;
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
    let dispatch = runtime.tick(1)?.pop().ok_or("missing second start")?;
    let open = TaskId::new(dispatch.node().as_str())?;
    runtime.execute(dispatch)?;
    let before = runtime.workflow(&id)?.ok_or("missing workflow")?;
    assert_eq!(
        before.tasks.get(&open).map(|row| row.state),
        Some(TaskState::Uncertain)
    );
    faults.take_reads()?;
    clock.advance(17)?;
    let added = control.edit(
        &actor,
        "extend",
        &id,
        TaskBatch {
            expected_generation: before.generation,
            changes: vec![add(TaskId::new("later")?, waiting.clone())],
        },
    )?;
    assert_eq!(faults.take_reads()?, BTreeMap::from([(open.clone(), 1)]));
    waiting.dependencies.insert(settled.clone());
    control.edit(
        &actor,
        "connected",
        &id,
        TaskBatch {
            expected_generation: added.generation,
            changes: vec![add(TaskId::new("connected")?, waiting)],
        },
    )?;
    assert_eq!(
        faults.take_reads()?,
        BTreeMap::from([(open.clone(), 1), (settled, 1)])
    );
    assert!(runtime.tick(4)?.is_empty());
    let after = runtime.workflow(&id)?.ok_or("missing workflow")?;
    assert_eq!(after.active_execution_ms, 17);
    assert_eq!(
        after.tasks.get(&open).map(|row| row.state),
        Some(TaskState::Uncertain)
    );
    let later = allocated(&added, "later")?;
    assert_eq!(
        after
            .tasks
            .get(&later)
            .and_then(|task| task.reason.as_deref()),
        Some("missing supplied input manifest")
    );
    Ok(())
}
