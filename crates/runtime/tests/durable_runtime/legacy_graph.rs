//! Verify actual starts and future edits, then challenge what the import reader returns.

use super::{
    InvocationAllowance, StoredTaskRuntime, TestResult, context, read_faults::ReadFaults, request,
    runtime_and_store,
};
use milkdrift_blueprint::{
    NewTask, TaskBatch, TaskChange, TaskId, TaskInputBinding, TaskInputValue,
    TaskOutputDeclaration, WorkflowId,
};
use milkdrift_persistence::WorkflowStore;
use milkdrift_redb_store::RedbStore;
use milkdrift_runtime::{ManualClock, RuntimeError, TaskRecord, TaskState, WorkflowRecord};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

fn open(root: &std::path::Path) -> TestResult<StoredTaskRuntime> {
    runtime_and_store(
        root,
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1000)),
        4,
    )
}

fn verify(store: &RedbStore, id: &WorkflowId) -> TestResult {
    let snapshot = store.workflow(id)?.ok_or("workflow absent")?;
    WorkflowRecord::verify_import(store, snapshot)?;
    Ok(())
}

fn refuses(store: &Arc<RedbStore>, id: &WorkflowId, task: &TaskRecord, reason: &str) -> TestResult {
    let snapshot = store.workflow(id)?.ok_or("workflow absent")?;
    let faults = ReadFaults::new(store.clone());
    faults.replace_on_read(id, task)?;
    let result = WorkflowRecord::verify_import(&faults, snapshot);
    assert!(
        matches!(&result, Err(RuntimeError::InvalidHistory(error)) if error.contains(reason)),
        "{reason}: {result:?}"
    );
    Ok(())
}

#[test]
fn returned_starts_keep_their_own_captures_selection_and_per_start_limits() -> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, executor, control, store) = open(root.path())?;
    let mut create = request()?;
    let value = TaskInputValue::text_file("Cargo.toml".into(), "first".into())?;
    create.inputs.insert("manifest".into(), value.clone());
    let mut second = create.tasks.first().ok_or("task absent")?.clone();
    second.alias = TaskId::new("other")?;
    create.tasks.push(second);
    let id = control.create(&context()?, "start", create)?.workflow;
    let dispatches = runtime.tick(2)?;
    let [first, other] = dispatches.as_slice() else {
        return Err("missing starts".into());
    };
    runtime.recover()?;
    let record = runtime.workflow(&id)?.ok_or("workflow absent")?;
    let mut limits = record.limits;
    limits.tool_calls_per_task = 1;
    limits.tasks = 8;
    let replacement = TaskInputValue::text_file("Cargo.toml".into(), "later".into())?;
    control.edit(
        &context()?,
        "rebind",
        &id,
        TaskBatch {
            expected_generation: record.generation,
            changes: vec![
                TaskChange::SetLimits { limits },
                TaskChange::BindInput {
                    name: "manifest".into(),
                    value: replacement.clone(),
                },
            ],
        },
    )?;
    let record = runtime.workflow(&id)?.ok_or("workflow absent")?;
    let task = record
        .tasks
        .get(&TaskId::new(first.node().as_str())?)
        .ok_or("task absent")?;
    assert_eq!(task.state, TaskState::Queued);
    assert_eq!(
        task.frozen
            .as_ref()
            .and_then(|start| start.inputs.get("manifest")),
        Some(&value)
    );
    verify(&store, &id)?;
    assert_eq!(executor.entry_count(), 0);

    let mut bad = task.clone();
    bad.frozen
        .as_mut()
        .ok_or("start absent")?
        .inputs
        .insert("manifest".into(), replacement);
    refuses(&store, &id, &bad, "dispatch request")?;

    let mut bad = task.clone();
    bad.definition.title.push_str(" changed");
    refuses(&store, &id, &bad, "frozen start differs")?;
    bad.frozen.as_mut().ok_or("start absent")?.definition = bad.definition.clone();
    refuses(&store, &id, &bad, "dispatch differs")?;

    let mut bad = task.clone();
    let start = bad.frozen.as_mut().ok_or("start absent")?;
    start.dispatch = start.dispatch.clone().for_task(
        milkdrift_workspace::WorkspaceBudget::new(
            1,
            1,
            milkdrift_blueprint::MAX_TASK_OUTPUT_BYTES,
        )?,
        Vec::new(),
    );
    refuses(&store, &id, &bad, "inconsistent task artifact budget")?;

    let mut bad = task.clone();
    let start = bad.frozen.as_mut().ok_or("start absent")?;
    start.dispatch = start.dispatch.clone().with_task_tools(Vec::new(), u32::MAX);
    refuses(&store, &id, &bad, "workflow limits")?;

    // Both decisions are genuine. Neither grants the other task's attempt.
    for (field, decision, reason) in [
        (
            "resolution_authorization",
            other.resolution_authorization(),
            "selection decision",
        ),
        (
            "entry_authorization",
            other.entry_authorization(),
            "entry decision",
        ),
    ] {
        let mut bad = task.clone();
        let start = bad.frozen.as_mut().ok_or("start absent")?;
        let mut dispatch = serde_json::to_value(&start.dispatch)?;
        *dispatch.get_mut(field).ok_or("decision absent")? = serde_json::to_value(decision)?;
        start.dispatch = serde_json::from_value(dispatch)?;
        refuses(&store, &id, &bad, reason)?;
    }
    verify(&store, &id)?;
    let recovered = runtime.tick(2)?;
    assert_eq!(recovered.len(), 2);
    assert!(recovered.contains(first) && recovered.contains(other));
    Ok(())
}

#[test]
fn queued_edits_validate_only_current_edges_and_preserve_removed_producers() -> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, _, control, store) = open(root.path())?;
    let mut create = request()?;
    let mut producer = create.tasks.first().ok_or("task absent")?.clone();
    producer.alias = TaskId::new("replace")?;
    producer.definition.title = "Old".into();
    let mut consumer = producer.clone();
    consumer.alias = TaskId::new("consumer")?;
    consumer.definition.title = "Consumer".into();
    consumer
        .definition
        .dependencies
        .insert(producer.alias.clone());
    create.tasks.extend([producer, consumer]);
    create.inputs.insert(
        "oversize".into(),
        TaskInputValue::Text {
            text: "\"".repeat(16_000),
        },
    );
    let id = control.create(&context()?, "create", create)?.workflow;
    let before = runtime.workflow(&id)?.ok_or("workflow absent")?;
    let original = before
        .tasks
        .values()
        .find(|t| t.definition.title == "Old")
        .ok_or("old task absent")?;
    let consumer = before
        .tasks
        .values()
        .find(|t| t.definition.title == "Consumer")
        .ok_or("consumer absent")?;
    let next = before
        .tasks
        .values()
        .find(|t| t.id != original.id && t.id != consumer.id)
        .ok_or("replacement absent")?;
    let mut definition = consumer.definition.clone();
    definition.dependencies = BTreeSet::from([next.id.clone()]);
    definition.dependency_predicates = BTreeMap::from([(
        next.id.clone(),
        milkdrift_blueprint::DependencyPredicate::Success,
    )]);
    control.edit(
        &context()?,
        "replace",
        &id,
        TaskBatch {
            expected_generation: before.generation,
            changes: vec![
                TaskChange::Revise {
                    task: consumer.id.clone(),
                    expected_version: consumer.version,
                    definition,
                },
                TaskChange::Remove {
                    task: original.id.clone(),
                    expected_version: original.version,
                },
            ],
        },
    )?;
    let after = runtime.workflow(&id)?.ok_or("workflow absent")?;
    let edited = after
        .tasks
        .get(&consumer.id)
        .ok_or("edited consumer absent")?;
    assert_eq!(
        edited.previous_definitions,
        std::slice::from_ref(&consumer.definition)
    );
    assert!(
        after
            .tasks
            .get(&original.id)
            .is_some_and(|task| task.removed)
    );
    verify(&store, &id)?;

    // Equal-size mutations leave the capacity projection unchanged.
    for id_to_reject in [&edited.id, &original.id] {
        let mut bad = edited.clone();
        bad.definition.dependencies = BTreeSet::from([id_to_reject.clone()]);
        bad.definition.dependency_predicates = BTreeMap::from([(
            id_to_reject.clone(),
            milkdrift_blueprint::DependencyPredicate::Success,
        )]);
        refuses(&store, &id, &bad, "missing or self dependency")?;
    }
    let mut bad = edited.clone();
    bad.previous_definitions
        .first_mut()
        .ok_or("previous definition absent")?
        .instructions
        .clear();
    refuses(&store, &id, &bad, "task instructions")?;

    let mut bad = edited.clone();
    bad.definition.inputs.insert(
        "manifest".into(),
        TaskInputBinding::Supplied {
            name: "oversize".into(),
            optional: false,
        },
    );
    refuses(&store, &id, &bad, "24 KiB")?;
    Ok(())
}

#[test]
fn adopted_success_preserves_the_original_stopped_outcome_and_required_edges() -> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, _, control, store) = open(root.path())?;
    let mut create = request()?;
    let producer = create.tasks.first_mut().ok_or("task absent")?;
    producer.definition.outputs.insert(
        "partial".into(),
        TaskOutputDeclaration {
            required: false,
            media_type: None,
            max_bytes: 128,
        },
    );
    let mut correction = producer.definition.clone();
    correction.corrective_of = Some(producer.alias.clone());
    correction.inputs.clear();
    let mut consumer = correction.clone();
    consumer.corrective_of = None;
    consumer.dependencies.insert(producer.alias.clone());
    consumer.inputs = BTreeMap::from([
        (
            "outcome".into(),
            TaskInputBinding::SettledOutcome {
                task: producer.alias.clone(),
            },
        ),
        (
            "partial".into(),
            TaskInputBinding::TaskOutput {
                task: producer.alias.clone(),
                output: "partial".into(),
                optional: true,
            },
        ),
    ]);
    create.tasks.extend([
        NewTask {
            alias: TaskId::new("correct")?,
            definition: correction,
        },
        NewTask {
            alias: TaskId::new("consumer")?,
            definition: consumer,
        },
    ]);
    let id = control.create(&context()?, "create", create)?.workflow;
    let before = runtime.workflow(&id)?.ok_or("workflow absent")?;
    let original = before
        .tasks
        .values()
        .find(|task| task.definition.inputs.contains_key("manifest"))
        .ok_or("producer absent")?;
    control.edit(
        &context()?,
        "stop",
        &id,
        TaskBatch {
            expected_generation: before.generation,
            changes: vec![TaskChange::Stop {
                task: original.id.clone(),
            }],
        },
    )?;
    for dispatch in runtime.tick(3)? {
        runtime.execute(dispatch)?;
    }
    let observed = runtime.workflow(&id)?.ok_or("workflow absent")?;
    let correction = observed
        .tasks
        .values()
        .find(|task| task.definition.corrective_of.is_some())
        .ok_or("correction absent")?;
    control.edit(
        &context()?,
        "adopt",
        &id,
        TaskBatch {
            expected_generation: observed.generation,
            changes: vec![TaskChange::AdoptCorrection {
                task: original.id.clone(),
                correction: correction.id.clone(),
                redirects: Vec::new(),
            }],
        },
    )?;
    verify(&store, &id)?;
    let after = runtime.workflow(&id)?.ok_or("workflow absent")?;
    let consumer = after
        .tasks
        .values()
        .find(|task| task.definition.inputs.contains_key("outcome"))
        .ok_or("consumer absent")?;
    let mut bad = after
        .tasks
        .get(&original.id)
        .ok_or("producer absent")?
        .clone();
    bad.adopted_correction = Some(consumer.id.clone());
    refuses(&store, &id, &bad, "explicitly linked correction")?;

    let mut bad = consumer.clone();
    let Some(TaskInputBinding::TaskOutput { optional, .. }) =
        bad.definition.inputs.get_mut("partial")
    else {
        return Err("partial binding absent".into());
    };
    *optional = false;
    bad.frozen
        .as_mut()
        .ok_or("consumer start absent")?
        .definition = bad.definition.clone();
    refuses(&store, &id, &bad, "needs a successful producer")?;
    Ok(())
}
