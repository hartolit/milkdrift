//! Supplied values at acceptance, at a frozen start and at offline cutover.
use std::collections::BTreeMap;
use std::sync::{Arc, atomic::AtomicBool};

use milkdrift_blueprint::{TaskActionPolicy, TaskBatch, TaskChange, TaskId, TaskInputValue};
use milkdrift_capability::CapabilityDescriptorDocument;
use milkdrift_control::TaskControlService;
use milkdrift_persistence::{
    WorkflowInputBinding, WorkflowInputPosition, WorkflowReader, WorkflowSnapshot, WorkflowStore,
};
use milkdrift_redb_store::{RedbStore, RedbStoreConfig};
use milkdrift_runtime::{
    DeterministicExecutor, ManualClock, RuntimeError, SequentialIdGenerator, TaskRuntime,
    TaskSelection, WorkflowRecord, WorkflowState,
};

use super::{
    RevocableAuthority, StoredTaskRuntime, TaskStoreClock, TestResult, context, request,
    runtime_and_store,
};

fn open(root: &std::path::Path) -> TestResult<StoredTaskRuntime> {
    runtime_and_store(
        root,
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        Arc::new(ManualClock::new(1000)),
        1,
    )
}

fn position(generation: u64, ordinal: u16) -> WorkflowInputPosition {
    WorkflowInputPosition {
        generation,
        ordinal,
        cutover: false,
    }
}

fn bind(name: &str, value: TaskInputValue) -> TaskChange {
    TaskChange::BindInput {
        name: name.into(),
        value,
    }
}

#[test]
fn repeated_bindings_keep_command_order_and_only_change_unstarted_consumers() -> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, executor, control, store) = open(root.path())?;
    let actor = context()?;
    let original = TaskInputValue::text_file("Cargo.toml".into(), "one".into())?;
    let replacement = TaskInputValue::text_file("Cargo.toml".into(), "two".into())?;
    let mut create = request()?;
    let mut second = create.tasks.first().ok_or("missing task")?.clone();
    second.alias = TaskId::new("other")?;
    create.tasks.push(second);
    create.inputs.insert("manifest".into(), original.clone());
    create
        .inputs
        .insert("author".into(), TaskInputValue::Absent);
    let created = control.create(&actor, "create", create)?;
    let id = &created.workflow;
    let first = runtime.tick(1)?.pop().ok_or("first start absent")?;
    let started = runtime.workflow(id)?.ok_or("workflow absent")?;
    let batch = TaskBatch {
        expected_generation: started.generation,
        changes: vec![
            bind("manifest", TaskInputValue::Absent),
            TaskChange::Finish,
            bind("manifest", replacement.clone()),
            bind("manifest", replacement.clone()),
        ],
    };
    let edited = control.edit(&actor, "replace", id, batch.clone())?;
    let usage = store.workflow_storage_usage()?;
    assert_eq!(control.edit(&actor, "replace", id, batch)?, edited);
    assert_eq!(store.workflow_storage_usage()?, usage);
    for (generation, ordinal, name, value) in [
        (created.generation, 0, "author", TaskInputValue::Absent),
        (created.generation, 1, "manifest", original.clone()),
        (edited.generation, 0, "manifest", TaskInputValue::Absent),
        (edited.generation, 1, "manifest", replacement.clone()),
        (edited.generation, 2, "manifest", replacement.clone()),
    ] {
        assert_eq!(
            store.input_binding(id, position(generation, ordinal))?,
            Some(WorkflowInputBinding {
                name: name.into(),
                value
            })
        );
    }
    let snapshot = store.workflow(id)?.ok_or("snapshot absent")?;
    assert!(snapshot.document.get("inputs").is_none());
    assert_eq!(
        snapshot.input_heads,
        BTreeMap::from([
            ("author".into(), position(created.generation, 0)),
            ("manifest".into(), position(edited.generation, 2)),
        ])
    );
    let first_id = TaskId::new(first.node().as_str())?;
    let window = runtime
        .task_window(id, TaskSelection::One(&first_id))?
        .ok_or("window absent")?;
    assert_eq!(window.inputs.get("manifest"), Some(&replacement));
    assert_eq!(window.tasks.get(&first_id), started.tasks.get(&first_id));
    runtime.execute(first)?;
    let next = runtime.tick(1)?.pop().ok_or("second start absent")?;
    let next_id = TaskId::new(next.node().as_str())?;
    assert_ne!(first_id, next_id);
    runtime.execute(next)?;
    let complete = runtime.workflow(id)?.ok_or("workflow absent")?;
    assert_eq!(complete.state, WorkflowState::Completed);
    for (task, expected) in [(first_id, original), (next_id, replacement)] {
        let frozen = complete
            .tasks
            .get(&task)
            .and_then(|task| task.frozen.as_ref())
            .ok_or("start absent")?;
        assert_eq!(frozen.inputs.get("manifest"), Some(&expected));
    }
    assert_eq!(executor.entry_count(), 2);
    assert_eq!(
        store.workflow(id)?.ok_or("snapshot absent")?.input_heads,
        snapshot.input_heads
    );
    Ok(())
}

#[test]
fn creation_and_rebinding_share_name_and_count_limits_without_partial_history() -> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, _, control, store) = open(root.path())?;
    let actor = context()?;
    let mut create = request()?;
    create.inputs = (0..255)
        .map(|index| (format!("item-{index}"), TaskInputValue::Absent))
        .collect();
    let longest = "a".repeat(128);
    create
        .inputs
        .insert(longest.clone(), TaskInputValue::Absent);
    let oversized = "é".repeat(65);
    for name in ["", oversized.as_str(), "one-too-many"] {
        let mut bad = create.clone();
        if name != "one-too-many" {
            bad.inputs.clear();
        }
        bad.inputs.insert(name.into(), TaskInputValue::Absent);
        assert!(matches!(
            control.create(&actor, "create", bad),
            Err(milkdrift_control::ControlError::Runtime(
                RuntimeError::InvalidCommand(_)
            ))
        ));
    }
    let created = control.create(&actor, "create", create)?;
    let id = &created.workflow;
    let initial = runtime.workflow(id)?.ok_or("workflow absent")?;
    assert_eq!(initial.inputs.len(), 256);
    let usage = store.workflow_storage_usage()?;
    let replacement = bind(
        &longest,
        TaskInputValue::Json {
            value: serde_json::Value::Null,
        },
    );
    for name in ["", oversized.as_str(), "one-too-many"] {
        let batch = TaskBatch {
            expected_generation: created.generation,
            changes: vec![replacement.clone(), bind(name, TaskInputValue::Absent)],
        };
        assert!(matches!(
            control.edit(&actor, "edit", id, batch),
            Err(milkdrift_control::ControlError::Runtime(
                RuntimeError::InvalidCommand(_)
            ))
        ));
    }
    assert_eq!(runtime.workflow(id)?.as_ref(), Some(&initial));
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert!(store.input_binding(id, position(2, 0))?.is_none());
    let edited = control.edit(
        &actor,
        "edit",
        id,
        TaskBatch {
            expected_generation: created.generation,
            changes: vec![replacement],
        },
    )?;
    assert_eq!(edited.generation, 2);
    assert_eq!(
        runtime
            .workflow(id)?
            .ok_or("workflow absent")?
            .inputs
            .get(&longest),
        Some(&TaskInputValue::Json {
            value: serde_json::Value::Null
        })
    );
    Ok(())
}

fn version_five(
    current: &WorkflowSnapshot,
    observed: &BTreeMap<String, TaskInputValue>,
) -> TestResult<WorkflowSnapshot> {
    let mut historical = current.clone();
    historical.input_heads.clear();
    let document = historical
        .document
        .as_object_mut()
        .ok_or("metadata absent")?;
    document.insert("schema_version".into(), 5.into());
    document.insert("inputs".into(), serde_json::to_value(observed)?);
    Ok(historical)
}

#[test]
fn offline_v5_splits_only_the_observed_values_and_preserves_a_refused_source() -> TestResult {
    let root = tempfile::tempdir()?;
    let (_, _, control, store) = open(root.path())?;
    let mut create = request()?;
    let original = TaskInputValue::text_file("Cargo.toml".into(), "observed".into())?;
    create.inputs.insert("manifest".into(), original);
    create.inputs.insert("notes".into(), TaskInputValue::Absent);
    let observed = create.inputs.clone();
    let id = control.create(&context()?, "create", create)?.workflow;
    let current = store.workflow(&id)?.ok_or("snapshot absent")?;
    let rows: BTreeMap<_, _> = store
        .workflow_tasks(&id, current.generation, None, 1)?
        .items
        .into_iter()
        .collect();
    let historical = version_five(&current, &observed)?;
    assert!(matches!(
        WorkflowRecord::from_snapshot(store.as_ref(), historical.clone()),
        Err(RuntimeError::InvalidHistory(_))
    ));
    let mut ambiguous = current.clone();
    ambiguous
        .document
        .as_object_mut()
        .ok_or("metadata absent")?
        .insert("inputs".into(), serde_json::to_value(&observed)?);
    assert!(matches!(
        WorkflowRecord::from_snapshot(store.as_ref(), ambiguous),
        Err(RuntimeError::InvalidHistory(_))
    ));
    let mut missing = current.clone();
    missing.input_heads.clear();
    assert!(matches!(
        WorkflowRecord::from_snapshot(store.as_ref(), missing),
        Err(RuntimeError::InvalidHistory(_))
    ));

    for bad_field in [
        "version",
        "tasks",
        "missing",
        "name",
        "count",
        "digest",
        "heads",
        "generation",
        "task_count",
        "assess",
        "schedule",
        "cancel",
        "active_starts",
    ] {
        let mut bad = historical.clone();
        let fields = bad.document.as_object_mut().ok_or("metadata absent")?;
        match bad_field {
            "version" => {
                fields.insert("schema_version".into(), 4.into());
            }
            "tasks" => {
                fields.insert("tasks".into(), serde_json::json!({}));
            }
            "missing" => {
                fields.remove("inputs");
            }
            "name" => {
                fields.insert("inputs".into(), serde_json::json!({"":{"kind":"absent"}}));
            }
            "count" => {
                let inputs: BTreeMap<_, _> = (0..257)
                    .map(|i| (i.to_string(), TaskInputValue::Absent))
                    .collect();
                fields.insert("inputs".into(), serde_json::to_value(inputs)?);
            }
            "digest" => {
                let digest = fields
                    .get_mut("inputs")
                    .and_then(|inputs| inputs.pointer_mut("/manifest/digest"))
                    .ok_or("file digest missing")?;
                *digest = "changed".into();
            }
            "heads" => bad.input_heads.clone_from(&current.input_heads),
            "generation" => bad.generation += 1,
            "task_count" => bad.activity.task_count += 1,
            "assess" => bad.activity.assess = true,
            "schedule" => bad.activity.schedule = false,
            "cancel" => bad.activity.cancel = true,
            "active_starts" => bad.activity.active_starts = 1,
            _ => unreachable!(),
        }
        assert!(
            WorkflowRecord::project_addressed(bad, rows.clone()).is_err(),
            "{bad_field}"
        );
    }

    let (task, value) = rows.first_key_value().ok_or("missing task")?;
    let other = TaskId::new("other")?;
    let mut extra = rows.clone();
    extra.insert(other.clone(), value.clone());
    for bad_rows in [
        BTreeMap::new(),
        extra,
        BTreeMap::from([(other, value.clone())]),
        BTreeMap::from([(task.clone(), serde_json::Value::Null)]),
    ] {
        assert!(WorkflowRecord::project_addressed(historical.clone(), bad_rows).is_err());
    }

    let projected = WorkflowRecord::project_addressed(historical, rows.clone())?;
    assert_eq!(projected.inputs, observed);
    assert_eq!(projected.task_rows, rows);
    assert_eq!(store.workflow(&id)?.as_ref(), Some(&current));
    let mut expected = current;
    expected.input_heads.clear();
    assert_eq!(projected.snapshot, expected);
    assert!(WorkflowRecord::project_addressed(projected.snapshot, projected.task_rows).is_err());
    Ok(())
}

#[test]
fn offline_v5_adds_only_missing_planner_holds_before_any_reply() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1000));
    let store = Arc::new(RedbStore::open_with_config(
        RedbStoreConfig::new(root.path()).with_clock(Arc::new(TaskStoreClock(clock.clone()))),
    )?);
    let descriptor = CapabilityDescriptorDocument::from_json(include_bytes!(
        "../../../capability/tests/fixtures/descriptor-v1.json"
    ))?;
    let authority = Arc::new(RevocableAuthority(AtomicBool::new(false)));
    let runtime = Arc::new(TaskRuntime::new(
        store.clone(),
        Arc::new(DeterministicExecutor::new(descriptor.body().clone())),
        authority.clone(),
        clock.clone(),
        Arc::new(SequentialIdGenerator::new("planner-cutover", 1)?),
    ));
    let control = TaskControlService::new(runtime.clone(), authority, clock, store.clone());
    let mut create = request()?;
    let mut planner = create.tasks.first().ok_or("missing task")?.clone();
    planner.alias = TaskId::new("planner")?;
    planner.definition.inputs.clear();
    planner.definition.actions = Some(TaskActionPolicy {
        automatic_repair: true,
    });
    create.tasks.push(planner);
    let id = control.create(&context()?, "create", create)?.workflow;
    for frozen in [false, true] {
        if frozen {
            assert_eq!(runtime.tick(1)?.len(), 1);
        }
        let current = store.workflow(&id)?.ok_or("missing workflow")?;
        let historical = version_five(&current, &BTreeMap::new())?;
        let mut rows: BTreeMap<_, _> = store
            .workflow_tasks(&id, current.generation, None, 2)?
            .items
            .into_iter()
            .collect();
        assert_eq!(rows.len(), 2);
        let source = runtime
            .workflow(&id)?
            .ok_or("missing workflow")?
            .tasks
            .values()
            .find(|task| task.definition.actions.is_some() && task.frozen.is_some() == frozen)
            .ok_or("missing planner")?
            .id
            .clone();
        let fields = rows
            .get_mut(&source)
            .and_then(serde_json::Value::as_object_mut)
            .ok_or("missing planner")?;
        // An omitted optional field must not turn into an explicit null on conversion.
        assert_eq!(fields.remove("reason"), Some(serde_json::Value::Null));
        let projected = WorkflowRecord::project_addressed(historical.clone(), rows.clone())?;
        assert_eq!(projected.snapshot, current);
        let fields = rows
            .get_mut(&source)
            .and_then(serde_json::Value::as_object_mut)
            .ok_or("missing planner")?;
        assert!(
            fields
                .insert("legacy_planner".into(), true.into())
                .is_none()
        );
        assert_eq!(projected.task_rows, rows);
        let held = WorkflowRecord::project_addressed(historical.clone(), projected.task_rows)?;
        assert_eq!(held.task_rows, rows);
        *rows
            .get_mut(&source)
            .and_then(|row| row.get_mut("legacy_planner"))
            .ok_or("missing flag")? = false.into();
        assert!(WorkflowRecord::project_addressed(historical, rows).is_err());
    }
    Ok(())
}
