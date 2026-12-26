//! Observe both page and point reads during admission. A separate complete
//! read after reopening checks the resulting index against every task.
#[path = "mixed_reads/closed.rs"]
mod closed;

use super::{
    InvocationAllowance, RevocableAuthority, StoredTaskRuntime, TestResult,
    addition_reads::{add, allocated, initial, report},
    context, correction, policy,
    read_faults::{ReadFaults, fixture},
};
use milkdrift_blueprint::{
    NewTask, TaskBatch, TaskBindingRedirect, TaskChange, TaskDefinition, TaskId, TaskInputBinding,
    TaskInputValue, WorkflowId,
};
use milkdrift_control::ControlError;
use milkdrift_persistence::{PersistenceError, WorkflowReader, WorkflowStore};
use milkdrift_redb_store::RedbStore;
use milkdrift_runtime::{ManualClock, RuntimeError, TaskState, WorkflowRecord, WorkflowState};
use std::{
    collections::BTreeSet,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

fn open(root: &Path) -> TestResult<(StoredTaskRuntime, Arc<ReadFaults>)> {
    fixture(
        root,
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1_000)),
        4,
    )
}

fn only_related(faults: &ReadFaults, allowed: &[&TaskId]) -> TestResult {
    let rows = faults.take_reads()?;
    assert!(
        rows.keys().all(|id| allowed.contains(&id)),
        "read unrelated task histories among {rows:?}, expected a subset of {allowed:?}"
    );
    Ok(())
}

fn verify(store: &RedbStore, id: &WorkflowId) -> TestResult {
    WorkflowRecord::verify_import(store, store.workflow(id)?.ok_or("missing snapshot")?)?;
    Ok(())
}

fn named(alias: &str, definition: TaskDefinition) -> TestResult<NewTask> {
    Ok(NewTask {
        alias: TaskId::new(alias)?,
        definition,
    })
}

fn accept_outcome(definition: &mut TaskDefinition, producer: &TaskId) {
    definition.dependencies.insert(producer.clone());
    definition.inputs.insert(
        "outcome".into(),
        TaskInputBinding::SettledOutcome {
            task: producer.clone(),
        },
    );
}

fn check_failure_limit(workflow: &WorkflowRecord, root: &TaskId, failures: u32) -> TestResult {
    let reason = workflow
        .wait_question
        .as_deref()
        .ok_or("missing failure hold")?;
    assert!(
        reason.contains(root.as_str()) && reason.contains(&format!("{failures} failed task")),
        "{reason}"
    );
    Ok(())
}

fn revise(task: &TaskId, definition: TaskDefinition) -> TaskChange {
    TaskChange::Revise {
        task: task.clone(),
        expected_version: 1,
        definition,
    }
}

fn remove(task: &TaskId) -> TaskChange {
    TaskChange::Remove {
        task: task.clone(),
        expected_version: 1,
    }
}

#[test]
fn revisions_check_old_paths_and_removal_requires_releasing_the_last_reference() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, _, control, store), faults) = open(root.path())?;
    let actor = context()?;
    let (mut create, template) = initial()?;
    let first = create.tasks.first_mut().ok_or("missing producer")?;
    first.definition.outputs.insert("report".into(), report());
    let mut producer = first.definition.clone();
    let mut middle = template.clone();
    middle.dependencies.insert(first.alias.clone());
    middle.inputs.insert(
        "report".into(),
        TaskInputBinding::TaskOutput {
            task: first.alias.clone(),
            output: "report".into(),
            optional: false,
        },
    );
    let mut leaf = template.clone();
    leaf.dependencies.insert(TaskId::new("middle")?);
    let mut independent = template.clone();
    independent.inputs.clear();
    create.tasks.extend([
        named("middle", middle)?,
        named("leaf", leaf)?,
        named("waiting", template.clone())?,
        named("independent", independent)?,
    ]);
    let created = control.create(&actor, "initial", create)?;
    let id = &created.workflow;
    let source = allocated(&created, "inspect")?;
    let consumer = allocated(&created, "middle")?;
    let last = allocated(&created, "leaf")?;
    runtime.execute(runtime.tick(1)?.pop().ok_or("missing independent start")?)?;
    let before = runtime.workflow(id)?.ok_or("missing workflow")?;
    let usage = store.workflow_storage_usage()?;
    faults.take_reads()?;

    // Both proposed cycles cross two unchanged edges. The second also
    // passes through a new alias before it gets back to the old producer.
    let mut via_old = producer.clone();
    via_old.dependencies.insert(last.clone());
    let mut extension = template.clone();
    extension.dependencies.insert(last.clone());
    let alias = TaskId::new("extension")?;
    producer.dependencies.insert(alias.clone());
    for (key, changes) in [
        ("cycle", vec![revise(&source, via_old)]),
        (
            "mixed-cycle",
            vec![revise(&source, producer), add(alias, extension)],
        ),
        ("drop-output", vec![revise(&source, template.clone())]),
        ("drop-producer", vec![remove(&source)]),
        ("drop-dependency", vec![remove(&consumer)]),
    ] {
        let batch = TaskBatch {
            expected_generation: before.generation,
            changes,
        };
        assert!(
            matches!(
                control.edit(&actor, key, id, batch),
                Err(ControlError::Runtime(RuntimeError::InvalidCommand(_)))
            ),
            "{key}"
        );
        only_related(&faults, &[&source, &consumer, &last])?;
        assert!(
            store
                .workflow_receipt(actor.actor().as_str(), key)?
                .is_none()
        );
        assert_eq!(store.workflow_storage_usage()?, usage);
    }
    assert_eq!(runtime.workflow(id)?.as_ref(), Some(&before));
    faults.take_reads()?;
    let revise_middle = TaskBatch {
        expected_generation: before.generation,
        changes: vec![revise(&consumer, template.clone())],
    };
    let revised = control.edit(&actor, "detach", id, revise_middle.clone())?;
    only_related(&faults, &[&source, &consumer, &last])?;
    let mut stale_version = revise_middle;
    stale_version.expected_generation = revised.generation;
    assert!(matches!(
        control.edit(&actor, "stale-version", id, stale_version),
        Err(ControlError::Runtime(RuntimeError::InvalidTransition(_)))
    ));
    assert!(
        store
            .workflow_receipt(actor.actor().as_str(), "stale-version")?
            .is_none()
    );
    only_related(&faults, &[&source, &consumer, &last])?;
    control.edit(
        &actor,
        "remove",
        id,
        TaskBatch {
            expected_generation: revised.generation,
            changes: vec![remove(&source)],
        },
    )?;
    only_related(&faults, &[&source])?;
    drop((runtime, control, store, faults));

    let ((runtime, _, _, store), _) = open(root.path())?;
    let after = runtime.workflow(id)?.ok_or("missing workflow")?;
    assert_eq!(after.admitted_tasks, before.admitted_tasks);
    assert!(after.tasks.get(&source).is_some_and(|task| task.removed));
    let changed = after.tasks.get(&consumer).ok_or("missing consumer")?;
    assert_eq!(changed.version, 2);
    assert_eq!(changed.definition, template);
    assert_eq!(
        changed.previous_definitions,
        [before
            .tasks
            .get(&consumer)
            .ok_or("missing original")?
            .definition
            .clone()]
    );
    assert_eq!(after.tasks.get(&last), before.tasks.get(&last));
    verify(&store, id)
}

#[test]
fn withdrawing_a_revised_correction_requires_a_retained_acyclic_origin() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, _, control, store), faults) = open(root.path())?;
    let actor = context()?;
    let (mut create, template) = initial()?;
    let correction = |origin: &TaskId| {
        let mut definition = template.clone();
        definition.corrective_of = Some(origin.clone());
        definition
    };
    create.tasks.extend([
        named("original", template.clone())?,
        named("earlier", correction(&TaskId::new("original")?))?,
        named("child", correction(&TaskId::new("inspect")?))?,
        named("unrelated", template.clone())?,
    ]);
    let created = control.create(&actor, "initial", create)?;
    let id = &created.workflow;
    let task = allocated(&created, "inspect")?;
    let original = allocated(&created, "original")?;
    let earlier = allocated(&created, "earlier")?;
    let child = allocated(&created, "child")?;
    control.edit(
        &actor,
        "withdraw-earlier",
        id,
        TaskBatch {
            expected_generation: created.generation,
            changes: vec![remove(&child), remove(&earlier), remove(&original)],
        },
    )?;
    verify(&store, id)?;
    let before = runtime.workflow(id)?.ok_or("missing workflow")?;
    let usage = store.workflow_storage_usage()?;
    faults.take_reads()?;
    let withdraw = |origin: &TaskId| TaskBatch {
        expected_generation: before.generation,
        changes: vec![
            revise(&task, correction(origin)),
            TaskChange::Remove {
                task: task.clone(),
                expected_version: 2,
            },
        ],
    };
    // The earlier child still points at this task even though its edge
    // no longer appears in the index of current dependencies.
    for (key, batch) in [
        ("self", withdraw(&task)),
        ("missing", withdraw(&TaskId::new("absent")?)),
        ("cycle", withdraw(&child)),
        (
            "live",
            TaskBatch {
                expected_generation: before.generation,
                changes: vec![revise(&task, correction(&earlier))],
            },
        ),
    ] {
        assert!(
            matches!(
                control.edit(&actor, key, id, batch),
                Err(ControlError::Runtime(RuntimeError::InvalidCommand(_)))
            ),
            "{key}"
        );
        only_related(&faults, &[&task, &child, &earlier, &original])?;
        assert!(
            store
                .workflow_receipt(actor.actor().as_str(), key)?
                .is_none()
        );
        assert_eq!(store.workflow_storage_usage()?, usage);
    }
    assert_eq!(runtime.workflow(id)?.as_ref(), Some(&before));
    faults.take_reads()?;
    // Both earlier links are retained. The withdrawn task needs no live
    // dependency on the earlier work, but the complete chain must resolve.
    let batch = withdraw(&earlier);
    let receipt = control.edit(&actor, "withdraw", id, batch.clone())?;
    only_related(&faults, &[&task, &earlier, &original])?;
    drop((runtime, control, store, faults));

    let ((runtime, _, control, store), faults) = open(root.path())?;
    assert_eq!(control.edit(&actor, "withdraw", id, batch)?, receipt);
    assert!(faults.take_reads()?.is_empty());
    let after = runtime.workflow(id)?.ok_or("missing workflow")?;
    let withdrawn = after.tasks.get(&task).ok_or("lost withdrawn task")?;
    assert!(withdrawn.removed);
    assert_eq!(withdrawn.version, 2);
    assert_eq!(withdrawn.definition.corrective_of.as_ref(), Some(&earlier));
    assert_eq!(after.tasks.get(&earlier), before.tasks.get(&earlier));
    assert_eq!(after.tasks.get(&original), before.tasks.get(&original));
    verify(&store, id)
}

#[test]
fn revising_a_consumer_can_use_a_completed_producer_without_rereading_its_parent() -> TestResult {
    completed_producer(false)
}

#[test]
fn using_a_settled_correction_as_an_input_does_not_read_its_earlier_origin() -> TestResult {
    completed_producer(true)
}

fn completed_producer(correction: bool) -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, _, control, store), faults) = open(root.path())?;
    let actor = context()?;
    let (mut create, mut ready) = initial()?;
    ready.inputs.clear();
    let parent = named("parent", ready.clone())?;
    let mut producer = ready.clone();
    producer.dependencies.insert(parent.alias.clone());
    if correction {
        producer.corrective_of = Some(parent.alias.clone());
    }
    create.tasks.extend([parent, named("producer", producer)?]);
    let created = control.create(&actor, "initial", create)?;
    let id = &created.workflow;
    let consumer = allocated(&created, "inspect")?;
    let producer = allocated(&created, "producer")?;
    let parent = allocated(&created, "parent")?;
    for expected in [&parent, &producer] {
        let start = runtime.tick(1)?.pop().ok_or("missing producer start")?;
        assert_eq!(start.node().as_str(), expected.as_str());
        runtime.execute(start)?;
    }
    let before = runtime.workflow(id)?.ok_or("missing workflow")?;
    let source = before.tasks.get(&producer).ok_or("missing producer")?;
    assert_eq!(source.state, TaskState::Completed);
    faults.take_reads()?;
    accept_outcome(&mut ready, &producer);
    control.edit(
        &actor,
        "connect",
        id,
        TaskBatch {
            expected_generation: before.generation,
            changes: vec![revise(&consumer, ready)],
        },
    )?;
    only_related(&faults, &[&consumer, &producer])?;
    drop((runtime, control, store, faults));

    let ((runtime, _, _, store), _) = open(root.path())?;
    let start = runtime.tick(1)?.pop().ok_or("missing consumer start")?;
    assert_eq!(start.node().as_str(), consumer.as_str());
    runtime.execute(start)?;
    let after = runtime.workflow(id)?.ok_or("missing workflow")?;
    assert_eq!(after.state, WorkflowState::Completed);
    assert_eq!(after.tasks.get(&parent), before.tasks.get(&parent));
    assert_eq!(after.tasks.get(&producer), Some(source));
    let frozen = after
        .tasks
        .get(&consumer)
        .and_then(|task| task.frozen.as_ref())
        .ok_or("missing consumer")?;
    assert_eq!(
        frozen.inputs.get("outcome"),
        Some(&TaskInputValue::Json {
            value: serde_json::json!({"task":producer,"state":source.state,"result":source.result})
        })
    );
    verify(&store, id)
}

#[test]
fn stopped_tasks_can_still_form_cycles_through_an_unstarted_predecessor() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, _, control, store), faults) = open(root.path())?;
    let actor = context()?;
    let (mut create, mut ready) = initial()?;
    create.tasks.extend([
        named("consumer", ready.clone())?,
        named("unrelated", ready.clone())?,
    ]);
    ready.inputs.clear();
    let mut first = named("first", ready.clone())?;
    first
        .definition
        .dependencies
        .insert(TaskId::new("inspect")?);
    let mut second = named("second", ready.clone())?;
    second.definition.dependencies.insert(first.alias.clone());
    create.tasks.extend([first, second]);
    let created = control.create(&actor, "initial", create)?;
    let id = &created.workflow;
    let predecessor = allocated(&created, "inspect")?;
    let first = allocated(&created, "first")?;
    let second = allocated(&created, "second")?;
    let consumer = allocated(&created, "consumer")?;
    let stopped = control.edit(
        &actor,
        "stop",
        id,
        TaskBatch {
            expected_generation: created.generation,
            changes: vec![
                TaskChange::Stop {
                    task: first.clone(),
                },
                TaskChange::Stop {
                    task: second.clone(),
                },
            ],
        },
    )?;
    only_related(&faults, &[&predecessor, &first, &second])?;
    let before = runtime.workflow(id)?.ok_or("missing workflow")?;
    let usage = store.workflow_storage_usage()?;
    faults.take_reads()?;
    // Both stops predate any execution. The accepted definitions still
    // contain the path back to the queued predecessor.
    let connect = |task: &TaskId, source: &TaskId| {
        let mut definition = ready.clone();
        accept_outcome(&mut definition, source);
        TaskBatch {
            expected_generation: stopped.generation,
            changes: vec![revise(task, definition)],
        }
    };
    for (key, source) in [("direct", &first), ("transitive", &second)] {
        let row = before.tasks.get(source).ok_or("missing stopped task")?;
        assert_eq!(row.state, TaskState::Stopped);
        assert!(row.frozen.is_none());
        assert!(
            matches!(
                control.edit(&actor, key, id, connect(&predecessor, source)),
                Err(ControlError::Runtime(RuntimeError::InvalidCommand(message))) if message.contains("cycle")
            ),
            "{key}"
        );
        only_related(&faults, &[&predecessor, &first, &second])?;
        assert!(
            store
                .workflow_receipt(actor.actor().as_str(), key)?
                .is_none()
        );
        assert_eq!(store.workflow_storage_usage()?, usage);
    }
    assert_eq!(runtime.workflow(id)?.as_ref(), Some(&before));
    faults.take_reads()?;
    control.edit(&actor, "independent", id, connect(&consumer, &second))?;
    only_related(&faults, &[&predecessor, &first, &second, &consumer])?;
    drop((runtime, control, store, faults));

    let ((runtime, _, _, store), _) = open(root.path())?;
    let start = runtime
        .tick(1)?
        .pop()
        .ok_or("missing independent consumer")?;
    assert_eq!(start.node().as_str(), consumer.as_str());
    runtime.execute(start)?;
    let after = runtime.workflow(id)?.ok_or("missing workflow")?;
    assert_eq!(
        after.tasks.get(&predecessor),
        before.tasks.get(&predecessor)
    );
    assert_eq!(
        after.tasks.get(&consumer).map(|row| row.state),
        Some(TaskState::Completed)
    );
    verify(&store, id)
}

#[test]
fn stop_rebind_and_add_check_growing_inputs_against_the_final_definitions() -> TestResult {
    let root = tempfile::tempdir()?;
    let authority = Arc::new(RevocableAuthority(AtomicBool::new(false)));
    let clock = Arc::new(ManualClock::new(1_000));
    let ((runtime, _, control, store), faults) =
        fixture(root.path(), authority.clone(), clock.clone(), 4)?;
    let actor = context()?;
    let (mut create, follow) = initial()?;
    create.inputs.insert(
        "manifest".into(),
        TaskInputValue::Text { text: "old".into() },
    );
    let first = create.tasks.first_mut().ok_or("missing consumer")?;
    let gate = TaskId::new("gate")?;
    accept_outcome(&mut first.definition, &gate);
    first.definition.inputs.insert(
        "copy".into(),
        TaskInputBinding::Supplied {
            name: "manifest".into(),
            optional: true,
        },
    );
    for alias in [
        gate,
        TaskId::new("waiting")?,
        TaskId::new("history")?,
        TaskId::new("open")?,
    ] {
        let mut definition = follow.clone();
        definition.inputs.clear();
        if matches!(alias.as_str(), "gate" | "waiting") {
            definition.inputs.insert(
                "notes".into(),
                TaskInputBinding::Supplied {
                    name: "notes".into(),
                    optional: false,
                },
            );
        }
        create.tasks.push(NewTask { alias, definition });
    }
    let created = control.create(&actor, "initial", create)?;
    let id = &created.workflow;
    let gate = allocated(&created, "gate")?;
    let consumer = allocated(&created, "inspect")?;
    let mut starts = runtime.tick(2)?;
    assert_eq!(starts.len(), 2);
    runtime.execute(starts.pop().ok_or("missing independent start")?)?;
    let open = starts.pop().ok_or("missing open attempt")?;
    let active = TaskId::new(open.node().as_str())?;
    let before = runtime.workflow(id)?.ok_or("missing workflow")?;
    let usage = store.workflow_storage_usage()?;
    faults.take_reads()?;
    let value = TaskInputValue::Text {
        text: "\0".repeat(2_100),
    };
    let alias = TaskId::new("follow")?;
    let mut batch = TaskBatch {
        expected_generation: before.generation,
        changes: vec![
            TaskChange::Stop { task: gate.clone() },
            TaskChange::BindInput {
                name: "manifest".into(),
                value: value.clone(),
            },
            add(alias.clone(), follow),
        ],
    };
    // Escaping makes two copies exceed 24 KiB. No change names the
    // duplicate slot, so validation must also find unchanged consumers.
    assert!(matches!(
        control.edit(&actor, "change", id, batch.clone()),
        Err(ControlError::Runtime(RuntimeError::InvalidCommand(message))) if message.contains("24 KiB")
    ));
    only_related(&faults, &[&gate, &consumer, &active])?;
    assert!(
        store
            .workflow_receipt(actor.actor().as_str(), "change")?
            .is_none()
    );
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert_eq!(runtime.workflow(id)?.as_ref(), Some(&before));
    faults.take_reads()?;

    let mut single = before
        .tasks
        .get(&consumer)
        .ok_or("missing consumer")?
        .definition
        .clone();
    single.inputs.remove("copy").ok_or("missing second slot")?;
    single.dependency_predicates.insert(
        alias.clone(),
        milkdrift_blueprint::DependencyPredicate::Success,
    );
    single.dependencies.insert(alias);
    batch.changes.push(revise(&consumer, single));
    let receipt = control.edit(&actor, "change", id, batch.clone())?;
    let follow = allocated(&receipt, "follow")?;
    only_related(&faults, &[&gate, &consumer, &active])?;
    assert!(matches!(
        control.edit(&actor, "stale", id, batch.clone()),
        Err(ControlError::Runtime(RuntimeError::InvalidTransition(_)))
    ));
    only_related(&faults, &[&gate, &consumer, &active, &follow])?;
    assert!(
        store
            .workflow_receipt(actor.actor().as_str(), "stale")?
            .is_none()
    );
    let changed = runtime.workflow(id)?.ok_or("missing workflow")?;
    assert_eq!(changed.generation, receipt.generation);
    assert_eq!(changed.inputs.get("manifest"), Some(&value));
    assert_eq!(
        changed.tasks.get(&gate).map(|row| row.state),
        Some(TaskState::Stopped)
    );
    assert_eq!(changed.tasks.get(&active), before.tasks.get(&active));
    runtime.execute(open)?;
    let usage = store.workflow_storage_usage()?;
    drop((runtime, control, store, faults));

    let ((runtime, _, control, store), faults) = fixture(root.path(), authority.clone(), clock, 4)?;
    authority.0.store(true, Ordering::SeqCst);
    assert!(matches!(
        control.edit(&actor, "change", id, batch.clone()),
        Err(ControlError::AuthorizationDenied { .. })
    ));
    authority.0.store(false, Ordering::SeqCst);
    assert_eq!(control.edit(&actor, "change", id, batch.clone())?, receipt);
    batch.expected_generation = receipt.generation;
    assert!(matches!(
        control.edit(&actor, "change", id, batch),
        Err(ControlError::Runtime(RuntimeError::Persistence(
            PersistenceError::WorkflowIdempotencyConflict { .. }
        )))
    ));
    assert!(faults.take_reads()?.is_empty());
    assert_eq!(store.workflow_storage_usage()?, usage);
    verify(&store, id)?;
    for expected in [&follow, &consumer] {
        let mut starts = runtime.tick(4)?;
        assert_eq!(starts.len(), 1);
        let dispatch = starts.pop().ok_or("missing newly ready task")?;
        assert_eq!(dispatch.node().as_str(), expected.as_str());
        runtime.execute(dispatch)?;
    }
    let after = runtime.workflow(id)?.ok_or("missing workflow")?;
    for task in [&consumer, &follow] {
        let start = after
            .tasks
            .get(task)
            .and_then(|row| row.frozen.as_ref())
            .ok_or("missing start")?;
        assert_eq!(start.inputs.get("manifest"), Some(&value));
        assert!(!start.inputs.contains_key("copy"));
    }
    verify(&store, id)
}

#[test]
fn adopting_a_correction_releases_only_the_named_consumer_and_preserves_the_failure() -> TestResult
{
    let root = tempfile::tempdir()?;
    let ((runtime, executor, control, store), faults) = open(root.path())?;
    let actor = context()?;
    let (mut create, mut independent) = initial()?;
    independent.inputs.clear();
    let first = create.tasks.first_mut().ok_or("missing producer")?;
    first.definition.inputs.clear();
    first.definition.outputs.insert("report".into(), report());
    let mut repair = first.definition.clone();
    let mut consumer = independent.clone();
    consumer.dependencies.insert(first.alias.clone());
    consumer.inputs.insert(
        "review".into(),
        TaskInputBinding::TaskOutput {
            task: first.alias.clone(),
            output: "report".into(),
            optional: false,
        },
    );
    create.tasks.extend([
        named("review", consumer.clone())?,
        named("sibling", consumer)?,
        named("independent", independent)?,
    ]);
    let created = control.create(&actor, "initial", create)?;
    let id = &created.workflow;
    let original = allocated(&created, "inspect")?;
    let redirected = allocated(&created, "review")?;
    let sibling = allocated(&created, "sibling")?;
    let mut starts = runtime.tick(4)?;
    assert_eq!(starts.len(), 2);
    let index = starts
        .iter()
        .position(|start| start.node().as_str() == original.as_str())
        .ok_or("missing original start")?;
    let start = starts.remove(index);
    runtime.execute(starts.pop().ok_or("missing independent start")?)?;
    policy::fail(&executor)?;
    runtime.execute(start)?;
    let failed = runtime.workflow(id)?.ok_or("missing workflow")?;
    let old = failed.tasks.get(&original).ok_or("missing failure")?;
    assert_eq!(old.state, TaskState::Failed);
    faults.take_reads()?;
    repair.corrective_of = Some(original.clone());
    let added = control.edit(
        &actor,
        "repair",
        id,
        TaskBatch {
            expected_generation: failed.generation,
            changes: vec![add(TaskId::new("repair")?, repair)],
        },
    )?;
    let correction = allocated(&added, "repair")?;
    only_related(&faults, &[&original, &redirected, &sibling])?;
    correction::output(&executor, "text/plain", 17)?;
    let mut starts = runtime.tick(4)?;
    assert_eq!(starts.len(), 1);
    let start = starts.pop().ok_or("missing repair")?;
    assert_eq!(start.node().as_str(), correction.as_str());
    runtime.execute(start)?;
    let before = runtime.workflow(id)?.ok_or("missing workflow")?;
    let output = before
        .tasks
        .get(&correction)
        .and_then(|task| task.result.as_ref())
        .and_then(|result| result.outputs.get("report"))
        .ok_or("missing correction report")?;
    faults.take_reads()?;
    let adoption = |expected_version| TaskBatch {
        expected_generation: before.generation,
        changes: vec![TaskChange::AdoptCorrection {
            task: original.clone(),
            correction: correction.clone(),
            redirects: vec![TaskBindingRedirect {
                consumer: redirected.clone(),
                expected_version,
                input: "review".into(),
            }],
        }],
    };
    let related = [&original, &correction, &redirected, &sibling];
    assert!(matches!(
        control.edit(&actor, "adopt", id, adoption(2)),
        Err(ControlError::Runtime(RuntimeError::InvalidTransition(_)))
    ));
    only_related(&faults, &related)?;
    assert!(
        store
            .workflow_receipt(actor.actor().as_str(), "adopt")?
            .is_none()
    );
    let receipt = control.edit(&actor, "adopt", id, adoption(1))?;
    only_related(&faults, &related)?;
    drop((runtime, control, store, faults));

    let ((runtime, _, control, store), faults) = open(root.path())?;
    assert_eq!(control.edit(&actor, "adopt", id, adoption(1))?, receipt);
    assert!(faults.take_reads()?.is_empty());
    let after = runtime.workflow(id)?.ok_or("missing workflow")?;
    let failed = after.tasks.get(&original).ok_or("lost failure")?;
    assert_eq!(failed.state, TaskState::Failed);
    assert_eq!(failed.result, old.result);
    assert_eq!(failed.frozen, old.frozen);
    assert_eq!(failed.adopted_correction.as_ref(), Some(&correction));
    let revised = after
        .tasks
        .get(&redirected)
        .ok_or("missing redirected consumer")?;
    assert_eq!(revised.version, 2);
    assert_eq!(
        revised.definition.dependencies,
        BTreeSet::from([correction.clone()])
    );
    assert_eq!(after.tasks.get(&sibling), before.tasks.get(&sibling));
    verify(&store, id)?;
    let mut starts = runtime.tick(4)?;
    assert_eq!(starts.len(), 1);
    let start = starts.pop().ok_or("missing redirected start")?;
    assert_eq!(start.node().as_str(), redirected.as_str());
    runtime.execute(start)?;
    assert!(runtime.tick(4)?.is_empty());
    let blocked = runtime.workflow(id)?.ok_or("missing workflow")?;
    assert_eq!(
        blocked
            .tasks
            .get(&redirected)
            .and_then(|task| task.frozen.as_ref())
            .and_then(|start| start.inputs.get("review")),
        Some(&TaskInputValue::Artifact {
            reference: output.clone()
        })
    );
    assert_eq!(
        blocked.tasks.get(&sibling).map(|row| row.state),
        Some(TaskState::Queued)
    );
    assert_ne!(blocked.state, WorkflowState::Completed);
    faults.take_reads()?;
    control.edit(
        &actor,
        "withdraw-sibling",
        id,
        TaskBatch {
            expected_generation: blocked.generation,
            changes: vec![remove(&sibling)],
        },
    )?;
    only_related(&faults, &related)?;
    assert_eq!(
        runtime.workflow(id)?.ok_or("missing workflow")?.state,
        WorkflowState::Completed
    );
    verify(&store, id)
}

#[test]
fn extending_a_closed_lineage_counts_failed_siblings_but_not_independent_failures() -> TestResult {
    for required in [false, true] {
        extend_failed_siblings(required)?;
    }
    Ok(())
}

fn extend_failed_siblings(required: bool) -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, executor, control, store), faults) = open(root.path())?;
    let actor = context()?;
    let (mut create, waiting) = initial()?;
    create.limits.corrective_failures = 3;
    let first = create.tasks.first_mut().ok_or("missing producer")?;
    first.definition.inputs.clear();
    first.definition.required = required;
    let mut independent = first.definition.clone();
    independent.required = false;
    let mut repair = first.definition.clone();
    repair.corrective_of = Some(first.alias.clone());
    create.tasks.extend([
        named("earlier", repair.clone())?,
        named("waiting", waiting)?,
        named("independent", independent)?,
    ]);
    let created = control.create(&actor, "initial", create)?;
    let id = &created.workflow;
    let original = allocated(&created, "inspect")?;
    let earlier = allocated(&created, "earlier")?;
    let independent = allocated(&created, "independent")?;
    policy::fail(&executor)?;
    let starts = runtime.tick(4)?;
    assert_eq!(starts.len(), 2);
    for start in starts {
        runtime.execute(start)?;
    }
    runtime.execute(runtime.tick(1)?.pop().ok_or("missing first correction")?)?;
    let before = runtime.workflow(id)?.ok_or("missing workflow")?;
    for task in [&original, &earlier, &independent] {
        assert_eq!(
            before.tasks.get(task).map(|row| row.state),
            Some(TaskState::Failed)
        );
    }
    assert!(before.wait_question.is_none());
    faults.take_reads()?;
    faults.take_lineage_reads()?;
    if !required {
        assert_eq!(
            store.workflow_closed_lineage(id, before.generation, &original)?,
            2
        );
    }
    // Neither failed correction is the other's predecessor. Their common
    // origin still makes both failures count against the same allowance.
    // Only the optional pair had already left the active index.
    repair.corrective_of = Some(original.clone());
    repair.required = true;
    let added = control.edit(
        &actor,
        "sibling",
        id,
        TaskBatch {
            expected_generation: before.generation,
            changes: vec![add(TaskId::new("sibling")?, repair)],
        },
    )?;
    only_related(&faults, &[&original])?;
    let restored = faults.take_lineage_reads()?;
    if required {
        assert!(restored.is_empty());
    } else {
        assert_eq!(restored, std::slice::from_ref(&original));
    }
    let sibling = allocated(&added, "sibling")?;
    verify(&store, id)?;
    let dispatch = runtime.tick(1)?.pop().ok_or("missing sibling start")?;
    assert_eq!(dispatch.node().as_str(), sibling.as_str());
    runtime.execute(dispatch)?;
    let held = runtime.workflow(id)?.ok_or("missing workflow")?;
    check_failure_limit(&held, &original, 3)?;
    assert_eq!(held.committed_allowance.invocations, Some(4));
    drop((runtime, control, store, faults));

    let ((runtime, _, control, store), faults) = open(root.path())?;
    assert!(matches!(
        control.edit(
            &actor,
            "resume",
            id,
            TaskBatch {
                expected_generation: held.generation,
                changes: vec![TaskChange::Continue],
            }
        ),
        Err(ControlError::Runtime(RuntimeError::InvalidCommand(_)))
    ));
    only_related(&faults, &[&original, &earlier, &sibling])?;
    assert!(
        store
            .workflow_receipt(actor.actor().as_str(), "resume")?
            .is_none()
    );
    assert_eq!(runtime.workflow(id)?, Some(held));
    verify(&store, id)
}

#[test]
fn revising_a_queued_repair_moves_its_descendants_to_the_same_failure_limit() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, executor, control, store), faults) = open(root.path())?;
    let actor = context()?;
    let (mut create, waiting) = initial()?;
    create.limits.corrective_failures = 3;
    let first = create.tasks.first_mut().ok_or("missing producer")?;
    first.definition.inputs.clear();
    let mut revision = first.definition.clone();
    let mut child = revision.clone();
    child.corrective_of = Some(TaskId::new("repair")?);
    create.tasks.extend([
        named("repair", waiting.clone())?,
        named("child", child)?,
        named("unrelated", waiting)?,
    ]);
    let created = control.create(&actor, "initial", create)?;
    let id = &created.workflow;
    let original = allocated(&created, "inspect")?;
    let repair = allocated(&created, "repair")?;
    let child = allocated(&created, "child")?;
    policy::fail(&executor)?;
    runtime.execute(runtime.tick(1)?.pop().ok_or("missing original start")?)?;
    let before = runtime.workflow(id)?.ok_or("missing workflow")?;
    let related = [&original, &repair, &child];
    faults.take_reads()?;
    // The only reference to the queued task is a correction origin.
    assert!(matches!(
        control.edit(
            &actor,
            "withdraw",
            id,
            TaskBatch {
                expected_generation: before.generation,
                changes: vec![remove(&repair)],
            }
        ),
        Err(ControlError::Runtime(RuntimeError::InvalidCommand(_)))
    ));
    only_related(&faults, &related)?;
    assert!(
        store
            .workflow_receipt(actor.actor().as_str(), "withdraw")?
            .is_none()
    );
    revision.corrective_of = Some(original.clone());
    control.edit(
        &actor,
        "link",
        id,
        TaskBatch {
            expected_generation: before.generation,
            changes: vec![revise(&repair, revision)],
        },
    )?;
    only_related(&faults, &related)?;
    verify(&store, id)?;
    drop((runtime, control, store, faults));

    let ((runtime, executor, _, store), _) = open(root.path())?;
    policy::fail(&executor)?;
    for expected in [&repair, &child] {
        let dispatch = runtime.tick(1)?.pop().ok_or("missing correction start")?;
        assert_eq!(dispatch.node().as_str(), expected.as_str());
        runtime.execute(dispatch)?;
    }
    let held = runtime.workflow(id)?.ok_or("missing workflow")?;
    check_failure_limit(&held, &original, 3)?;
    verify(&store, id)
}

#[test]
fn continue_checks_the_lineage_at_its_position_in_the_batch() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, executor, control, store), faults) = open(root.path())?;
    let actor = context()?;
    let (mut create, waiting) = initial()?;
    create.limits.corrective_failures = 1;
    let first = create.tasks.first_mut().ok_or("missing producer")?;
    first.definition.inputs.clear();
    first.definition.required = false;
    let mut unlinked = waiting.clone();
    unlinked.required = false;
    let mut child = waiting.clone();
    child.corrective_of = Some(TaskId::new("repair")?);
    create.tasks.extend([
        named("repair", unlinked.clone())?,
        named("child", child)?,
        named("unrelated", waiting)?,
    ]);
    let created = control.create(&actor, "initial", create)?;
    let id = &created.workflow;
    let original = allocated(&created, "inspect")?;
    let repair = allocated(&created, "repair")?;
    let child = allocated(&created, "child")?;
    let related = [&original, &repair, &child];
    control.edit(
        &actor,
        "stop",
        id,
        TaskBatch {
            expected_generation: created.generation,
            changes: vec![TaskChange::Stop {
                task: child.clone(),
            }],
        },
    )?;
    only_related(&faults, &related)?;
    policy::fail(&executor)?;
    runtime.execute(runtime.tick(1)?.pop().ok_or("missing optional start")?)?;
    let before = runtime.workflow(id)?.ok_or("missing workflow")?;
    assert_eq!(
        before.tasks.get(&original).map(|row| row.state),
        Some(TaskState::Failed)
    );
    assert_eq!(
        before.tasks.get(&child).map(|row| row.state),
        Some(TaskState::Stopped)
    );
    assert!(before.wait_question.is_none());
    faults.take_reads()?;
    let mut linked = unlinked.clone();
    linked.corrective_of = Some(original.clone());
    let link = revise(&repair, linked);
    let batch = |changes| TaskBatch {
        expected_generation: before.generation,
        changes,
    };
    // The failed optional work is already at its limit. Linking a live
    // repair makes that spending relevant again before Continue runs.
    assert!(matches!(
        control.edit(&actor, "link", id, batch(vec![link.clone(), TaskChange::Continue])),
        Err(ControlError::Runtime(RuntimeError::InvalidCommand(message))) if message.contains(original.as_str())
    ));
    only_related(&faults, &related)?;
    assert!(
        store
            .workflow_receipt(actor.actor().as_str(), "link")?
            .is_none()
    );
    assert_eq!(runtime.workflow(id)?.as_ref(), Some(&before));
    faults.take_reads()?;

    // Continue can run first. The final state still enforces the limit.
    let receipt = control.edit(&actor, "link", id, batch(vec![TaskChange::Continue, link]))?;
    only_related(&faults, &related)?;
    drop((runtime, control, store, faults));

    let ((runtime, _, control, store), faults) = open(root.path())?;
    let held = runtime.workflow(id)?.ok_or("missing workflow")?;
    assert_eq!(held.generation, receipt.generation);
    check_failure_limit(&held, &original, 1)?;
    verify(&store, id)?;
    faults.take_reads()?;
    control.edit(
        &actor,
        "unlink",
        id,
        TaskBatch {
            expected_generation: held.generation,
            changes: vec![
                TaskChange::Revise {
                    task: repair.clone(),
                    expected_version: 2,
                    definition: unlinked,
                },
                TaskChange::Continue,
            ],
        },
    )?;
    only_related(&faults, &related)?;
    let detached = runtime.workflow(id)?.ok_or("missing workflow")?;
    assert!(detached.wait_question.is_none());
    assert_eq!(detached.committed_allowance, before.committed_allowance);
    assert_eq!(detached.tasks.get(&child), before.tasks.get(&child));
    assert_eq!(detached.tasks.get(&original), before.tasks.get(&original));
    verify(&store, id)
}
