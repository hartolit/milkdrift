//! Supplied values at acceptance, at a frozen start and at offline cutover.
#[path = "input_history/consumers.rs"]
mod consumers;

use std::collections::BTreeMap;
use std::sync::{Arc, atomic::AtomicBool};

use milkdrift_blueprint::{TaskActionPolicy, TaskBatch, TaskChange, TaskId, TaskInputValue};
use milkdrift_capability::CapabilityDescriptorDocument;
use milkdrift_control::{ControlError, TaskControlService};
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

fn text(value: &str) -> TaskInputValue {
    TaskInputValue::Text { text: value.into() }
}

#[test]
fn input_only_edits_preserve_a_paused_start_without_reading_unrelated_history() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1000));
    let (runtime, executor, control, store) = runtime_and_store(
        root.path(),
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        clock.clone(),
        1,
    )?;
    let actor = context()?;
    let mut create = request()?;
    let mut other = create.tasks.first().ok_or("missing task")?.clone();
    other.definition.dependencies.insert(other.alias.clone());
    other.alias = TaskId::new("other")?;
    other.definition.inputs.clear();
    create.tasks.push(other);
    create.inputs.insert("manifest".into(), text("\0"));
    create.inputs.insert("notes".into(), text("longer"));
    let id = control.create(&actor, "create", create)?.workflow;
    let start = runtime.tick(1)?.pop().ok_or("missing start")?;
    let started = TaskId::new(start.node().as_str())?;
    let record = runtime.workflow(&id)?.ok_or("missing workflow")?;
    let neighbor = record
        .tasks
        .keys()
        .find(|id| **id != started)
        .ok_or("missing neighbor")?;
    let pause = control.edit(
        &actor,
        "hold",
        &id,
        TaskBatch {
            expected_generation: record.generation,
            changes: vec![TaskChange::Wait {
                question: "Review before entry".into(),
            }],
        },
    )?;

    // Damage only the unrelated runtime payload. Loading the task set now fails,
    // but existing inputs, their addresses and the accepted start remain readable.
    let intact = record.tasks.get(neighbor).ok_or("missing task")?;
    let mut broken = super::task_reads::next_commit(&store, &id)?;
    broken
        .task_rows
        .insert(neighbor.clone(), super::without_state(intact)?);
    store.commit_workflow(broken)?;
    assert!(matches!(runtime.workflow(&id), Err(RuntimeError::Json(_))));
    let mut expected = store.workflow(&id)?.ok_or("missing snapshot")?;
    assert_eq!(expected.activity.active_starts, 1);
    let before = store.workflow_storage_usage()?;
    let edit = |key, changes| {
        control.edit(
            &actor,
            key,
            &id,
            TaskBatch {
                expected_generation: expected.generation,
                changes,
            },
        )
    };
    // A mixed edit must still load a named subject. A failed stop cannot
    // leave the preceding binding behind.
    assert!(matches!(
        edit(
            "mixed",
            vec![
                bind("manifest", text("x")),
                TaskChange::Stop {
                    task: neighbor.clone()
                }
            ]
        ),
        Err(ControlError::Runtime(RuntimeError::Json(_)))
    ));
    assert!(
        store
            .workflow_receipt(actor.actor().as_str(), "mixed")?
            .is_none()
    );
    assert_eq!(store.workflow_storage_usage()?, before);

    // One escaped NUL and six plain characters use the same rendered space.
    // A larger intermediate value counts in history, but no start can select it.
    let file = TaskInputValue::text_file("Cargo.toml".into(), "123456".into())?;
    let draft = text(&"\0".repeat(5000));
    let changes = vec![
        bind("notes", draft.clone()),
        bind("manifest", file.clone()),
        bind("notes", text("ok")),
    ];
    let now = clock.advance(10)?;
    let accepted = edit("replace", changes.clone())?;
    let charged = store.workflow_storage_usage()?;
    assert!(charged.history_bytes > before.history_bytes);
    assert_eq!(charged.receipt_entries, before.receipt_entries + 1);
    assert_eq!(edit("replace", changes)?, accepted);
    assert_eq!(store.workflow_storage_usage()?, charged);
    assert_eq!(accepted.generation, expected.generation + 1);
    expected.generation = accepted.generation;
    expected.updated_at = now;
    expected.document.get_mut("recent_acceptances").and_then(serde_json::Value::as_array_mut)
        .ok_or("missing acceptance history")?.push(serde_json::json!({"actor":actor.actor().as_str(),"key":"replace","generation":accepted.generation}));
    expected
        .document
        .as_object_mut()
        .ok_or("missing metadata")?
        .insert("feedback_basis".into(), accepted.generation.into());
    for (field, value) in [
        ("generation", accepted.generation.into()),
        ("decision_generation", accepted.generation.into()),
        ("updated_at", serde_json::to_value(now)?),
    ] {
        *expected
            .document
            .get_mut(field)
            .ok_or("missing acceptance field")? = value;
    }
    for (ordinal, name, value) in [
        (0, "notes", draft),
        (1, "manifest", file.clone()),
        (2, "notes", text("ok")),
    ] {
        let address = position(accepted.generation, ordinal);
        assert_eq!(
            store.input_binding(&id, address)?,
            Some(WorkflowInputBinding {
                name: name.into(),
                value
            })
        );
        expected.input_heads.insert(name.into(), address);
    }
    // Rebuild independently at the new decision generation. Only this
    // verification reader sees the intact neighbor from before the fault.
    let healthy = super::read_faults::ReadFaults::new(store.clone());
    healthy.replace_on_read(&id, intact)?;
    let actual = store.workflow(&id)?.ok_or("edited snapshot absent")?;
    WorkflowRecord::verify_import(&healthy, actual.clone())?;
    // The edit advances the index digest but leaves both tasks in place.
    assert_eq!(
        expected.work_index.as_ref().and_then(|v| v.get(0)),
        actual.work_index.as_ref().and_then(|v| v.get(0))
    );
    assert_ne!(expected.work_index, actual.work_index);
    expected.work_index.clone_from(&actual.work_index);
    assert_eq!(actual, expected);
    let window = runtime
        .task_window(&id, TaskSelection::One(&started))?
        .ok_or("missing start")?;
    assert_eq!(
        window.pause.as_ref().map(|p| p.generation),
        Some(pause.generation)
    );
    assert_eq!(window.tasks.get(&started), record.tasks.get(&started));
    assert_eq!(window.inputs.get("manifest"), Some(&file));
    assert_eq!(window.inputs.get("notes"), Some(&text("ok")));
    // Neither the new name nor the growing value can affect a frozen start.
    // The damaged neighbor has no slots and does not participate in this edit.
    control.edit(
        &actor,
        "growth",
        &id,
        TaskBatch {
            expected_generation: accepted.generation,
            changes: vec![bind("manifest", text("1234567")), bind("new", text(""))],
        },
    )?;
    let updated = runtime
        .task_window(&id, TaskSelection::One(&started))?
        .ok_or("missing start")?;
    assert_eq!(updated.pause, window.pause);
    assert_eq!(updated.tasks, window.tasks);
    assert_eq!(updated.inputs.get("manifest"), Some(&text("1234567")));
    assert_eq!(updated.inputs.get("new"), Some(&text("")));
    assert_eq!(executor.entry_count(), 0);
    Ok(())
}

#[test]
fn binding_checks_every_value_and_each_consumers_combined_escaped_budget() -> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, _, control, store) = open(root.path())?;
    let actor = context()?;
    let mut create = request()?;
    let slots = &mut create
        .tasks
        .first_mut()
        .ok_or("missing task")?
        .definition
        .inputs;
    let manifest = slots.get("manifest").ok_or("missing slot")?.clone();
    slots.insert("copy".into(), manifest);
    create
        .inputs
        .insert("manifest".into(), text(&"a".repeat(12_000)));
    create
        .inputs
        .insert("notes".into(), text(&"b".repeat(10_000)));
    let created = control.create(&actor, "create", create)?;
    let id = &created.workflow;
    let before = runtime.workflow(id)?.ok_or("missing workflow")?;
    let usage = store.workflow_storage_usage()?;
    // A shorter raw value can overflow two slots after escaping. Shrinking
    // an unrelated value cannot make room in this consumer.
    for (key, changes, reason) in [
        (
            "oversized",
            vec![
                bind("manifest", text(&"x".repeat(16_385))),
                bind("manifest", text("ok")),
            ],
            "16 KiB",
        ),
        (
            "overflow",
            vec![
                bind("manifest", text(&"\0".repeat(2100))),
                bind("notes", text("")),
            ],
            "24 KiB",
        ),
    ] {
        let result = control.edit(
            &actor,
            key,
            id,
            TaskBatch {
                expected_generation: created.generation,
                changes,
            },
        );
        assert!(
            matches!(&result, Err(ControlError::Runtime(RuntimeError::InvalidCommand(error))) if error.contains(reason)),
            "{key}: {result:?}"
        );
        assert!(
            store
                .workflow_receipt(actor.actor().as_str(), key)?
                .is_none()
        );
    }
    assert_eq!(runtime.workflow(id)?.as_ref(), Some(&before));
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert!(store.input_binding(id, position(2, 0))?.is_none());
    Ok(())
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
    historical.work_index = None;
    historical.load = None;
    // The version 5 owner reserved one stop per unfinished task, plus
    // growth for its frozen inputs, reports and terminal record. The only
    // frozen planner in these fixtures has no reports or tools.
    historical.reserved_receipts = 0;
    historical.reserved_bytes = 0;
    for work in current
        .work_index
        .as_ref()
        .and_then(|index| index.pointer("/0/live"))
        .and_then(serde_json::Value::as_object)
        .ok_or("missing live index")?
        .values()
    {
        historical.reserved_receipts += 1;
        historical.reserved_bytes += if let Some(reserved) = work.pointer("/stage/queued/reserved")
        {
            reserved.as_u64().ok_or("missing queue reservation")?
        } else {
            assert!(work.pointer("/stage/frozen").is_some());
            2 * 262_144 - 2
        };
    }
    let document = historical
        .document
        .as_object_mut()
        .ok_or("metadata absent")?;
    document.insert("schema_version".into(), 5.into());
    document
        .remove("recent_acceptances")
        .ok_or("missing acceptance history")?;
    document.remove("account").ok_or("missing account")?;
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
        "account",
        "tasks",
        "missing",
        "name",
        "count",
        "digest",
        "heads",
        "index",
        "load",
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
            "account" => {
                fields.insert("account".into(), serde_json::Value::Null);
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
            "index" => bad.work_index.clone_from(&current.work_index),
            "load" => bad.load = current.load,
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
    assert!(projected.snapshot.input_heads.is_empty());
    let mut destination = projected.snapshot.clone();
    // At indexing time the copied input rows already have addresses.
    destination.input_heads.clone_from(&current.input_heads);
    let upgrade = WorkflowRecord::upgrade_work_index(store.as_ref(), destination.clone(), 25)?;
    assert_eq!(upgrade.previous, destination.work_index);
    destination.work_index = upgrade.work_index;
    destination.load = Some(upgrade.load);
    destination.reserved_receipts = upgrade.reserved_receipts;
    destination.reserved_bytes = upgrade.reserved_bytes;
    assert_eq!(destination, super::before_steering(current.clone())?);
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
        require_project_check: false,
    });
    create.tasks.push(planner);
    let id = control.create(&context()?, "create", create)?.workflow;
    for frozen in [false, true] {
        if frozen {
            assert_eq!(runtime.tick(1)?.len(), 1);
        }
        let current = store.workflow(&id)?.ok_or("missing workflow")?;
        let historical = version_five(&current, &BTreeMap::new())?;
        assert_eq!(historical.reserved_receipts, 2);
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
        let mut destination = projected.snapshot.clone();
        let upgrade = WorkflowRecord::upgrade_work_index(store.as_ref(), destination.clone(), 25)?;
        assert_eq!(upgrade.previous, destination.work_index);
        destination.work_index = upgrade.work_index;
        destination.load = Some(upgrade.load);
        destination.reserved_receipts = upgrade.reserved_receipts;
        destination.reserved_bytes = upgrade.reserved_bytes;
        assert_eq!(destination, super::before_steering(current.clone())?);
        assert_eq!(destination.reserved_receipts, 3);
        assert!(destination.reserved_bytes > projected.snapshot.reserved_bytes);
        let mut wrong = projected.snapshot.clone();
        wrong.reserved_receipts = destination.reserved_receipts;
        assert!(WorkflowRecord::upgrade_work_index(store.as_ref(), wrong, 25).is_err());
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
