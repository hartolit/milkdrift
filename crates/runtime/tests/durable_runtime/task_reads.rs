//! Partial views must stay separate from execution and preserve discovery checks.
use super::{
    RevocableAuthority, TaskStoreClock, TestResult, context, request, runtime, runtime_and_store,
};
use milkdrift_blueprint::{
    MAX_TASK_BATCH_ACTIONS, TaskBatch, TaskChange, TaskId, TaskInputValue, WorkflowCreate,
    WorkflowId,
};
use milkdrift_control::TaskControlService;
use milkdrift_persistence::{PersistenceError, TimestampMillis, WorkflowCommit, WorkflowStore};
use milkdrift_redb_store::{RedbStore, RedbStoreConfig};
use milkdrift_runtime::{
    EffectAction, ExecutionDispatch, ManualClock, RuntimeError, SequentialIdGenerator, TaskRuntime,
    TaskSelection, TaskState, WorkflowCapacity,
};
use std::collections::BTreeMap;
use std::sync::{Arc, atomic::AtomicBool};

pub(super) fn capacity(runtime: &TaskRuntime, id: &WorkflowId) -> TestResult<WorkflowCapacity> {
    let page = runtime
        .task_window(
            id,
            TaskSelection::Page {
                after: None,
                limit: 1,
            },
        )?
        .ok_or("missing workflow page")?;
    Ok(page.capacity)
}

pub(super) fn next_commit(store: &RedbStore, id: &WorkflowId) -> TestResult<WorkflowCommit> {
    let mut snapshot = store.workflow(id)?.ok_or("workflow absent")?;
    let expected = snapshot.generation;
    snapshot.generation = expected.checked_add(1).ok_or("generation overflow")?;
    snapshot
        .document
        .as_object_mut()
        .ok_or("metadata absent")?
        .insert("generation".into(), snapshot.generation.into());
    snapshot.input_heads.clear();
    Ok(WorkflowCommit {
        method_activation: None,
        project_guard: None,
        project_id: None,
        released_pins: Default::default(),
        lineage_changes: BTreeMap::new(),
        input_bindings: Vec::new(),
        task_rows: BTreeMap::new(),
        expected_generation: Some(expected),
        snapshot,
        command: None,
    })
}

fn ready_request() -> TestResult<WorkflowCreate> {
    let mut create = request()?;
    create
        .tasks
        .first_mut()
        .ok_or("missing task")?
        .definition
        .inputs
        .clear();
    Ok(create)
}

fn request_stop(
    runtime: &TaskRuntime,
    control: &TaskControlService,
    start: &ExecutionDispatch,
) -> TestResult {
    let workflow = WorkflowId::new(start.run().as_str())?;
    let task = TaskId::new(start.node().as_str())?;
    let rows = runtime
        .task_rows(&workflow, None, TaskSelection::One(&task))?
        .ok_or("missing workflow")?;
    control.edit(
        &context()?,
        &format!("stop-{task}"),
        &workflow,
        TaskBatch {
            expected_generation: rows.header.generation,
            changes: vec![TaskChange::Stop { task }],
        },
    )?;
    Ok(())
}

#[test]
fn cancellation_reaches_a_later_workflow_in_one_turn_despite_two_hundred_idle_neighbors()
-> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, _, control) = runtime(
        root.path(),
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        Arc::new(ManualClock::new(1000)),
    )?;
    let actor = context()?;
    let mut keys = (0..201)
        .map(|index| {
            let key = format!("candidate-{index}");
            Ok((
                TaskRuntime::workflow_identity(actor.actor().as_str(), &key)?,
                key,
            ))
        })
        .collect::<TestResult<BTreeMap<_, _>>>()?;
    let (last, key) = keys.pop_last().ok_or("missing last workflow")?;
    control.create(&actor, &key, ready_request()?)?;
    let start = runtime.tick(1)?.pop().ok_or("missing start")?;
    request_stop(&runtime, &control, &start)?;
    for key in keys.values() {
        control.create(&actor, key, ready_request()?)?;
    }

    assert!(runtime.cancellation_actions(0).is_err());
    let actions = runtime.cancellation_actions(200)?;
    assert!(matches!(actions.as_slice(), [EffectAction::Cancel(stop)]
        if stop.run().as_str() == last.as_str() && stop.attempt() == start.attempt()));
    Ok(())
}

#[test]
fn cancellation_reaches_the_last_stop_without_reading_settled_history() -> TestResult {
    for preceding in [0, 1] {
        let root = tempfile::tempdir()?;
        let ((runtime, executor, control, _), faults) = super::read_faults::fixture(
            root.path(),
            Arc::new(RevocableAuthority(AtomicBool::new(false))),
            Arc::new(ManualClock::new(1000)),
            2,
        )?;
        let actor = context()?;
        let mut workflows = (0..=preceding)
            .map(|index| {
                Ok(control
                    .create(&actor, &format!("workflow-{index}"), ready_request()?)?
                    .workflow)
            })
            .collect::<TestResult<Vec<_>>>()?;
        workflows.sort();
        let last = workflows.last().ok_or("missing workflow")?;
        let mut generation = runtime
            .workflow(last)?
            .ok_or("missing workflow")?
            .generation;
        let mut apply = |key: &str, changes: Vec<TaskChange>| -> TestResult {
            for (index, batch) in changes.chunks(MAX_TASK_BATCH_ACTIONS).enumerate() {
                generation = control
                    .edit(
                        &actor,
                        &format!("{key}-{index}"),
                        last,
                        TaskBatch {
                            expected_generation: generation,
                            changes: batch.to_vec(),
                        },
                    )?
                    .generation;
            }
            Ok(())
        };
        // The last stop is the 201st retained row, just beyond a full task page.
        let definition = ready_request()?
            .tasks
            .pop()
            .ok_or("missing task")?
            .definition;
        let count = 200 - preceding;
        apply(
            "add",
            (0..count)
                .map(|index| {
                    Ok(TaskChange::Add {
                        alias: TaskId::new(format!("extra-{index}"))?,
                        definition: definition.clone(),
                    })
                })
                .collect::<TestResult<_>>()?,
        )?;
        let record = runtime.workflow(last)?.ok_or("missing workflow")?;
        apply(
            "stop",
            record
                .tasks
                .keys()
                .take(count)
                .cloned()
                .map(|task| TaskChange::Stop { task })
                .collect(),
        )?;
        let starts = runtime.tick(2)?;
        assert_eq!(starts.len(), workflows.len());
        for start in &starts {
            request_stop(&runtime, &control, start)?;
        }

        faults.take_reads()?;
        let inputs = faults.input_reads();
        let actions = runtime.cancellation_actions(200)?;
        assert_eq!(actions.len(), starts.len());
        let reads = starts
            .iter()
            .map(|start| Ok((TaskId::new(start.node().as_str())?, 1)))
            .collect::<TestResult<BTreeMap<_, _>>>()?;
        assert_eq!(faults.take_reads()?, reads);
        assert_eq!(faults.input_reads(), inputs);
        let Some(EffectAction::Cancel(stop)) = actions.last() else {
            return Err("missing cancellation beyond the retained page".into());
        };
        assert_eq!(stop.run().as_str(), last.as_str());
        runtime.execute_cancellation(stop)?;
        assert!(
            runtime
                .workflow(last)?
                .ok_or("missing workflow")?
                .tasks
                .values()
                .all(|task| task.state == TaskState::Stopped)
        );
        assert_eq!(executor.entry_count(), 0);
    }
    Ok(())
}

#[test]
fn cancellation_retries_discard_obsolete_actions_and_share_the_200_row_limit() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let authority = Arc::new(RevocableAuthority(AtomicBool::new(false)));
    let (writer, executor, control, store) =
        runtime_and_store(root.path(), authority.clone(), clock.clone(), 204)?;
    let actor = context()?;
    let mut create = ready_request()?;
    for i in 1..4 {
        let mut task = create.tasks.first().ok_or("missing task")?.clone();
        task.alias = TaskId::new(format!("task-{i}"))?;
        create.tasks.push(task);
    }
    let mut workflows = Vec::new();
    for i in 0..51 {
        workflows.push(
            control
                .create(&actor, &format!("busy-{i}"), create.clone())?
                .workflow,
        );
    }
    workflows.sort();
    assert_eq!(writer.tick(200)?.len() + writer.tick(200)?.len(), 204);
    let mut expected = Vec::new();
    for (i, id) in workflows.iter().enumerate() {
        let record = writer.workflow(id)?.ok_or("missing running tasks")?;
        // Leave two starts alone. The final workflow gets two lookups.
        let mut changes = Vec::new();
        for task in record.tasks.values().skip(if i == 0 { 2 } else { 0 }) {
            let start = task.frozen.as_ref().ok_or("missing frozen start")?;
            expected.push(start.dispatch.request().invocation().clone());
            changes.push(TaskChange::Stop {
                task: task.id.clone(),
            });
        }
        control.edit(
            &actor,
            &format!("stops-{i}"),
            id,
            TaskBatch {
                expected_generation: record.generation,
                changes,
            },
        )?;
    }

    // Settle stop 199 immediately after its read. The 200th lookup sees a
    // generation conflict. Retrying must discard the obsolete action and
    // continue on the next poll without issuing a 201st lookup.
    let Some(EffectAction::Cancel(stop)) = writer.cancellation_actions(199)?.pop() else {
        return Err("missing stop before the boundary".into());
    };
    assert_eq!(Some(stop.request().invocation()), expected.get(198));
    expected.retain(|invocation| invocation != stop.request().invocation());
    let mut faults = super::read_faults::ReadFaults::new(store.clone());
    let settled = AtomicBool::new(false);
    faults.write_after_task(Box::new(move |workflow, _| {
        if workflow.as_str() == stop.run().as_str()
            && !settled.swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            writer.execute_cancellation(&stop)?;
        }
        Ok(())
    }));
    let faults = Arc::new(faults);
    let (reader, _, _, _) = super::start_runtime(store, faults.clone(), authority, clock, 204)?;
    let first = reader.cancellation_actions(u16::MAX)?;
    assert_eq!(first.len(), 198);
    assert_eq!(faults.take_reads()?.values().sum::<usize>(), 199);
    let tail = reader.cancellation_actions(u16::MAX)?;
    assert_eq!(tail.len(), 3);
    assert_eq!(faults.take_reads()?.values().sum::<usize>(), 3);
    assert_eq!(expected.len(), 201);
    for (action, invocation) in first.iter().chain(&tail).zip(&expected) {
        assert!(
            matches!(action, EffectAction::Cancel(stop) if stop.request().invocation() == invocation)
        );
    }
    assert_eq!(executor.entry_count(), 0);
    Ok(())
}

#[test]
fn cancellation_rechecks_one_row_and_settlement_needs_only_open_attempts() -> TestResult {
    for maximum in [1, 2] {
        cancel_beside_unreadable_task(maximum)?;
    }
    Ok(())
}

fn cancel_beside_unreadable_task(maximum: u16) -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, executor, control, store), faults) = super::read_faults::fixture(
        root.path(),
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        Arc::new(ManualClock::new(1000)),
        u32::from(maximum),
    )?;
    let mut create = ready_request()?;
    let mut other = create.tasks.first().ok_or("missing task")?.clone();
    other.alias = TaskId::new("other")?;
    create.tasks.push(other);
    let id = control.create(&context()?, "stop-check", create)?.workflow;
    let mut starts = runtime.tick(maximum)?;
    assert_eq!(starts.len(), usize::from(maximum));
    let start = starts.pop().ok_or("missing start")?;
    let before_stop = store.workflow(&id)?.ok_or("missing workflow")?;
    request_stop(&runtime, &control, &start)?;
    let mut stale = next_commit(&store, &id)?;
    let accepted = std::mem::replace(&mut stale.snapshot.work_index, before_stop.work_index);
    store.commit_workflow(stale)?;
    faults.take_reads()?;
    assert!(matches!(
        runtime.cancellation_actions(2),
        Err(RuntimeError::InvalidHistory(_))
    ));
    assert!(faults.take_reads()?.is_empty());
    let mut repair = next_commit(&store, &id)?;
    repair.snapshot.work_index = accepted;
    store.commit_workflow(repair)?;
    let actions = runtime.cancellation_actions(2)?;
    let [EffectAction::Cancel(stop)] = actions.as_slice() else {
        return Err("missing stop".into());
    };
    let record = runtime.workflow(&id)?.ok_or("missing workflow")?;
    let task = TaskId::new(start.node().as_str())?;
    let original = record.tasks.get(&task).ok_or("missing target")?;
    let unrelated = record
        .tasks
        .values()
        .find(|row| row.id != task)
        .ok_or("missing other task")?;

    // Break the unrelated row. Obsolete dispatches must be dismissed using just
    // the addressed task, including when a single coordinate has changed.
    let mut broken = next_commit(&store, &id)?;
    broken
        .task_rows
        .insert(unrelated.id.clone(), super::without_state(unrelated)?);
    store.commit_workflow(broken)?;
    assert!(runtime.workflow(&id).is_err());
    faults.take_reads()?;
    assert_eq!(runtime.cancellation_actions(2)?, actions);
    assert_eq!(faults.take_reads()?, BTreeMap::from([(task.clone(), 1)]));
    for (field, replacement) in [
        ("/frozen/dispatch/run", "other-run".into()),
        ("/frozen/dispatch/node", "other-task".into()),
        ("/frozen/dispatch/attempt", "other-attempt".into()),
        (
            "/frozen/dispatch/request/invocation",
            "other-invocation".into(),
        ),
        ("/stop_requested", false.into()),
    ] {
        let mut row = serde_json::to_value(original)?;
        *row.pointer_mut(field).ok_or("missing stop coordinate")? = replacement;
        let generation = store.workflow(&id)?.ok_or("missing workflow")?.generation;
        faults.replace_on_read(&id, &serde_json::from_value(row)?)?;
        if field == "/stop_requested" {
            assert!(runtime.cancellation_actions(2)?.is_empty());
        } else {
            assert!(matches!(
                runtime.cancellation_actions(2),
                Err(RuntimeError::InvalidHistory(_))
            ));
        }
        runtime.execute_cancellation(stop)?;
        assert_eq!(
            store.workflow(&id)?.ok_or("missing workflow")?.generation,
            generation
        );
    }

    faults.clear()?;
    if maximum == 2 {
        assert_eq!(unrelated.state, TaskState::Running);
        assert!(runtime.execute_cancellation(stop).is_err());
        super::replace_task(&store, &id, unrelated)?;
        assert_eq!(
            runtime.workflow(&id)?.ok_or("missing workflow")?.tasks,
            record.tasks
        );
    } else {
        assert_eq!(unrelated.state, TaskState::Queued);
        runtime.execute_cancellation(stop)?;
        let rows = runtime
            .task_rows(&id, None, TaskSelection::One(&task))?
            .ok_or("missing workflow")?;
        assert_eq!(
            rows.tasks.get(&task).ok_or("missing target")?.state,
            TaskState::Stopped
        );
        assert!(runtime.workflow(&id).is_err());
        super::replace_task(&store, &id, unrelated)?;
    }
    runtime.execute_cancellation(stop)?;
    let settled = runtime.workflow(&id)?.ok_or("missing workflow")?;
    assert_eq!(
        settled.tasks.get(&task).ok_or("missing target")?.state,
        TaskState::Stopped
    );
    assert_eq!(settled.tasks.get(&unrelated.id), Some(unrelated));
    assert_eq!(executor.entry_count(), 0);
    Ok(())
}

#[test]
fn a_commit_during_page_assembly_cannot_invalidate_already_selected_inputs() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let authority = Arc::new(RevocableAuthority(AtomicBool::new(false)));
    let (_, _, writer, store) =
        runtime_and_store(root.path(), authority.clone(), clock.clone(), 1)?;
    let mut create = request()?;
    let supplied = TaskInputValue::Text {
        text: "initial value".into(),
    };
    create.inputs.insert("manifest".into(), supplied.clone());
    let receipt = writer.create(&context()?, "initial", create)?;
    let mut faults = super::read_faults::ReadFaults::new(store.clone());
    // Let the writer win immediately after every page transaction, before
    // runtime can decode its task rows. Any subsequent input lookup at that
    // generation would race again on every retry.
    faults.write_after_page(Box::new(move |id, generation| {
        writer.edit(
            &context()?,
            &format!("withdraw-{generation}"),
            id,
            TaskBatch {
                expected_generation: generation,
                changes: vec![TaskChange::BindInput {
                    name: "manifest".into(),
                    value: TaskInputValue::Absent,
                }],
            },
        )?;
        Ok(())
    }));
    let faults = Arc::new(faults);
    let (reader, _, _, _) = super::start_runtime(store, faults.clone(), authority, clock, 1)?;
    let page = reader
        .task_window(
            &receipt.workflow,
            TaskSelection::Page {
                after: None,
                limit: 1,
            },
        )?
        .ok_or("missing workflow page")?;
    assert_eq!(page.header.generation, receipt.generation);
    assert_eq!(page.inputs.get("manifest"), Some(&supplied));
    assert_eq!(page.capacity.missing_input, 0);
    assert_eq!(page.tasks.len(), 1);
    assert_eq!(faults.input_reads(), 1);
    let task = page.tasks.keys().next().ok_or("missing task")?;
    let latest = reader
        .task_window(&receipt.workflow, TaskSelection::One(task))?
        .ok_or("missing latest workflow")?;
    assert_eq!(latest.header.generation, receipt.generation + 1);
    assert_eq!(latest.inputs.get("manifest"), Some(&TaskInputValue::Absent));
    assert_eq!(latest.capacity.missing_input, 1);
    Ok(())
}

#[test]
fn task_windows_do_not_decode_unselected_history_or_feed_partial_state_to_execution() -> TestResult
{
    let root = tempfile::tempdir()?;
    let (runtime, executor, control, store) = runtime_and_store(
        root.path(),
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        Arc::new(ManualClock::new(1000)),
        1,
    )?;
    let mut create = request()?;
    let mut second = create.tasks.first().ok_or("task absent")?.clone();
    second.alias = TaskId::new("second")?;
    // The damaged row is the only ready candidate. A healthy page with
    // the waiting task cannot substitute for its scheduling evidence.
    second.definition.inputs.clear();
    create.tasks.push(second);
    let id = control.create(&context()?, "window", create)?.workflow;
    let page = |after| runtime.task_window(&id, TaskSelection::Page { after, limit: 1 });
    let head = page(None)?.ok_or("first page absent")?;
    assert_eq!(head.header.activity.task_count, 2);
    assert_eq!(head.tasks.len(), 1);
    let first = head.next.as_ref().ok_or("missing continuation")?;
    let tail = page(Some(first))?.ok_or("last page absent")?;
    assert_eq!(tail.tasks.len(), 1);
    assert_eq!(head.capacity, tail.capacity);
    assert_eq!(head.capacity.live_tasks, 2);
    assert_eq!(head.capacity.missing_input, 1);
    assert!(tail.next.is_none());
    let last = tail.tasks.keys().next().ok_or("second task absent")?;
    assert!(last > first);
    let selection = TaskSelection::Page {
        after: None,
        limit: 1,
    };
    let rows = runtime
        .task_rows(&id, None, selection)?
        .ok_or("missing first page")?;
    assert_eq!(rows.header, head.header);
    assert_eq!(rows.tasks, head.tasks);
    assert_eq!(rows.next, head.next);
    let expected = rows.header.generation;
    let after_first = TaskSelection::Page {
        after: Some(first),
        limit: 1,
    };
    let last_rows = runtime
        .task_rows(&id, Some(expected), after_first)?
        .ok_or("missing last page")?;
    assert_eq!(last_rows.tasks, tail.tasks);
    assert!(last_rows.next.is_none());

    // Keep the storage envelope valid and damage only the runtime payload of the second task.
    let mut commit = next_commit(&store, &id)?;
    commit.task_rows.insert(
        last.clone(),
        super::without_state(last_rows.tasks.get(last).ok_or("missing last task")?)?,
    );
    store.commit_workflow(commit)?;
    for selected in [selection, after_first, TaskSelection::One(first)] {
        assert!(matches!(
            runtime.task_rows(&id, Some(expected), selected),
            Err(RuntimeError::Persistence(PersistenceError::WorkflowGenerationConflict {
                workflow, expected: Some(prior), actual: Some(actual)
            })) if workflow == id && prior == expected && actual == expected + 1
        ));
    }
    let current = runtime
        .task_rows(&id, None, selection)?
        .ok_or("missing selected rows")?;
    assert_eq!(current.tasks, rows.tasks);
    assert_eq!(current.header.generation, expected + 1);
    assert!(runtime.task_rows(&id, None, after_first).is_err());
    assert!(
        runtime
            .task_rows(&id, None, TaskSelection::One(last))
            .is_err()
    );
    assert_eq!(page(None)?.ok_or("first page absent")?.tasks, head.tasks);
    let point = runtime
        .task_window(&id, TaskSelection::One(first))?
        .ok_or("point absent")?;
    assert_eq!(point.tasks, head.tasks);
    assert_eq!(point.header.generation, expected + 1);
    let selected = runtime
        .task_rows(
            &id,
            Some(point.header.generation),
            TaskSelection::One(first),
        )?
        .ok_or("missing selected task")?;
    assert_eq!(selected.header, point.header);
    assert_eq!(selected.tasks, point.tasks);
    assert!(selected.next.is_none());
    assert!(runtime.task_window(&id, TaskSelection::One(last)).is_err());
    assert!(page(Some(first)).is_err());
    assert!(runtime.workflow(&id).is_err());
    assert!(runtime.tick(1).is_err());
    assert_eq!(executor.entry_count(), 0);
    Ok(())
}

#[test]
fn task_rows_distinguish_missing_workflow_and_task_and_refuse_unknown_headers() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, _, control, store), faults) = super::read_faults::fixture(
        root.path(),
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        Arc::new(ManualClock::new(1000)),
        1,
    )?;
    let absent = WorkflowId::new("absent")?;
    let task = TaskId::new("absent")?;
    let point = TaskSelection::One(&task);
    assert!(runtime.task_rows(&absent, None, point)?.is_none());
    assert!(matches!(
        runtime.task_rows(&absent, Some(1), point),
        Err(RuntimeError::Persistence(PersistenceError::WorkflowGenerationConflict {
            workflow, expected: Some(1), actual: None
        })) if workflow == absent
    ));
    let id = control
        .create(&context()?, "header", ready_request()?)?
        .workflow;
    let empty = runtime
        .task_rows(&id, None, point)?
        .ok_or("workflow absent")?;
    assert!(empty.tasks.is_empty() && empty.next.is_none());
    assert_eq!(empty.header.activity.task_count, 1);
    for limit in [0, 201] {
        assert!(
            runtime
                .task_rows(&id, None, TaskSelection::Page { after: None, limit })
                .is_err()
        );
    }

    // The compact reader can still select task rows when the full metadata
    // contains an unreadable admission. The richer view must refuse it.
    let mut broken = store.workflow(&id)?.ok_or("missing workflow")?;
    broken
        .document
        .as_object_mut()
        .ok_or("metadata absent")?
        .insert("admissions".into(), serde_json::Value::Null);
    faults.next_document(broken.document)?;
    let page = TaskSelection::Page {
        after: None,
        limit: 1,
    };
    let rows = runtime.task_rows(&id, None, page)?.ok_or("rows absent")?;
    assert_eq!(rows.tasks.len(), 1);
    assert!(runtime.task_window(&id, page).is_err());
    // Only workflows with pending stops are considered by cancellation.
    let start = runtime.tick_due(1)?.pop().ok_or("missing start")?;
    request_stop(&runtime, &control, &start)?;
    for version in [Some(5), Some(6), Some(9), None] {
        let mut commit = next_commit(&store, &id)?;
        let metadata = commit
            .snapshot
            .document
            .as_object_mut()
            .ok_or("metadata absent")?;
        if let Some(version) = version {
            metadata.insert("schema_version".into(), version.into());
        } else {
            metadata.remove("schema_version");
        }
        faults.next_document(commit.snapshot.document.clone())?;
        assert!(store.commit_workflow(commit).is_err());
        faults.replace_header_version(version)?;
        assert!(matches!(
            runtime.cancellation_actions(1),
            Err(RuntimeError::InvalidHistory(_))
        ));
        for selected in [page, point] {
            assert!(matches!(
                runtime.task_rows(&id, None, selected),
                Err(RuntimeError::InvalidHistory(_))
            ));
        }
    }
    Ok(())
}

#[test]
fn worker_checks_selected_ownership_and_capacity_before_preparation() -> TestResult {
    for missing in ["active", "schedule", "output", "entry", "managed"] {
        let root = tempfile::tempdir()?;
        let ((runtime, executor, control, store), faults) = super::read_faults::fixture(
            root.path(),
            Arc::new(RevocableAuthority(AtomicBool::new(false))),
            Arc::new(ManualClock::new(1000)),
            1,
        )?;
        let id = control
            .create(&context()?, "proof", ready_request()?)?
            .workflow;
        let dispatch = runtime.tick(1)?.pop().ok_or("missing start")?;
        let mut commit = next_commit(&store, &id)?;
        let snapshot = &mut commit.snapshot;
        match missing {
            "active" => snapshot.activity.active_starts = 0,
            "schedule" => snapshot.activity.schedule = false,
            "output" => snapshot.unentered_output_bytes = 0,
            "entry" | "managed" => {
                // Neither entry without output credit nor a fabricated
                // managed selection can reach the worker.
                if missing == "entry" {
                    snapshot
                        .entered_invocations
                        .push(dispatch.request().invocation().clone());
                } else {
                    snapshot.managed_executions.push(
                        milkdrift_persistence::WorkflowManagedExecution {
                            task: TaskId::new(dispatch.node().as_str())?,
                            invocation: milkdrift_capability::InvocationId::new("other")?,
                            accepted_generation: snapshot.generation,
                            selection: dispatch.resolution().clone(),
                            entered: false,
                            settled: false,
                        },
                    );
                }
                let expected = commit.expected_generation.ok_or("no prior generation")?;
                assert!(matches!(
                    store.commit_workflow(commit),
                    Err(PersistenceError::InvalidDocument(message)) if message.contains("outstanding task entries")
                ));
                assert_eq!(
                    store.workflow(&id)?.ok_or("missing workflow")?.generation,
                    expected
                );
                assert_eq!(executor.entry_count(), 0);
                continue;
            }
            _ => unreachable!(),
        }
        let generation = if missing == "output" {
            // The writer refuses a mismatch between live charges and output
            // credit. Also check the worker against a damaged observation.
            let expected = commit.expected_generation.ok_or("no prior generation")?;
            assert!(matches!(
                store.commit_workflow(commit),
                Err(PersistenceError::InvalidDocument(message)) if message.contains("live task reservations")
            ));
            // Both the worker and its reconciliation read must see the
            // damage. A healthy second read would allow a safe deferral.
            faults.hide_output_credit();
            expected
        } else {
            let generation = snapshot.generation;
            store.commit_workflow(commit)?;
            generation
        };
        let result = runtime.execute(dispatch);
        assert!(
            matches!(&result, Err(RuntimeError::InvalidHistory(message)) if message.contains("worker start differs")),
            "{missing}: {result:?}"
        );
        assert_eq!(executor.entry_count(), 0);
        assert_eq!(
            store.workflow(&id)?.ok_or("missing workflow")?.generation,
            generation
        );
    }
    Ok(())
}

#[test]
fn worker_distinguishes_a_required_json_null_from_a_missing_capture() -> TestResult {
    for damage in [false, true] {
        let root = tempfile::tempdir()?;
        let ((runtime, executor, control, _), faults) = super::read_faults::fixture(
            root.path(),
            Arc::new(RevocableAuthority(AtomicBool::new(false))),
            Arc::new(ManualClock::new(1000)),
            1,
        )?;
        let mut create = request()?;
        let supplied = TaskInputValue::Json {
            value: serde_json::Value::Null,
        };
        create.inputs.insert("manifest".into(), supplied.clone());
        let id = control.create(&context()?, "null", create)?.workflow;
        let dispatch = runtime.tick(1)?.pop().ok_or("missing start")?;
        if damage {
            // Both inputs produce a null process argument. The captured slot
            // must still satisfy the required binding before preparation.
            let record = runtime.workflow(&id)?.ok_or("missing workflow")?;
            let mut task = record.tasks.values().next().ok_or("missing task")?.clone();
            let frozen = task.frozen.as_mut().ok_or("missing start")?;
            assert_eq!(
                frozen
                    .inputs
                    .insert("manifest".into(), TaskInputValue::Absent),
                Some(supplied)
            );
            assert_eq!(frozen.dispatch, dispatch);
            faults.replace_on_read(&id, &task)?;
            let result = runtime.execute(dispatch);
            assert!(
                matches!(&result, Err(RuntimeError::InvalidHistory(message)) if message.contains("frozen inputs")),
                "{result:?}"
            );
            assert_eq!(executor.entry_count(), 0);
            assert!(matches!(
                runtime.recover(),
                Err(RuntimeError::InvalidHistory(_))
            ));
        } else {
            runtime.execute(dispatch)?;
            assert_eq!(executor.entry_count(), 1);
        }
    }
    Ok(())
}

#[test]
fn selected_rows_reject_an_entered_start_without_a_time_account() -> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, executor, control, store) = runtime_and_store(
        root.path(),
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        Arc::new(ManualClock::new(1000)),
        1,
    )?;
    let mut create = request()?;
    create.inputs.insert(
        "manifest".into(),
        TaskInputValue::Text {
            text: "ready".into(),
        },
    );
    let id = control.create(&context()?, "timing", create)?.workflow;
    let dispatch = runtime.tick(1)?.pop().ok_or("missing start")?;
    let task = TaskId::new(dispatch.node().as_str())?;
    let point = TaskSelection::One(&task);
    let started = runtime.task_rows(&id, None, point)?.ok_or("missing task")?;
    let mut value = serde_json::to_value(started.tasks.get(&task).ok_or("missing start")?)?;
    *value
        .pointer_mut("/frozen/entered")
        .ok_or("missing entry")? = true.into();
    let mut commit = next_commit(&store, &id)?;
    // Present the matching entry and credit so runtime must independently
    // refuse the missing time account after the proof check succeeds.
    let snapshot = &mut commit.snapshot;
    let invocation = dispatch.request().invocation().clone();
    snapshot.entered_invocations.push(invocation.clone());
    snapshot.open_outputs.insert(
        invocation,
        std::mem::take(&mut snapshot.unentered_output_bytes),
    );
    commit.task_rows.insert(task.clone(), value);
    store.commit_workflow(commit)?;
    for selection in [
        point,
        TaskSelection::Page {
            after: None,
            limit: 1,
        },
    ] {
        assert!(matches!(
            runtime.task_rows(&id, None, selection),
            Err(RuntimeError::InvalidHistory(_))
        ));
        assert!(matches!(
            runtime.task_window(&id, selection),
            Err(RuntimeError::InvalidHistory(_))
        ));
    }
    assert_eq!(executor.entry_count(), 0);
    Ok(())
}

#[test]
fn discovery_fields_cannot_contradict_the_authoritative_workflow_document() -> TestResult {
    for field in ["title", "description", "updated_at"] {
        let root = tempfile::tempdir()?;
        let clock = Arc::new(ManualClock::new(1000));
        let authority = Arc::new(RevocableAuthority(AtomicBool::new(false)));
        let (runtime, executor, control) = runtime(root.path(), authority.clone(), clock.clone())?;
        let receipt = control.create(&context()?, "discovery-proof", request()?)?;
        drop(control);
        drop(runtime);
        let store = Arc::new(RedbStore::open_with_config(
            RedbStoreConfig::new(root.path()).with_clock(Arc::new(TaskStoreClock(clock.clone()))),
        )?);
        let mut commit = next_commit(&store, &receipt.workflow)?;
        let snapshot = &mut commit.snapshot;
        match field {
            "title" => snapshot.title = "Different discovery title".into(),
            "description" => snapshot.description = "Different discovery description".into(),
            "updated_at" => snapshot.updated_at = TimestampMillis::new(1001),
            _ => unreachable!(),
        }
        store.commit_workflow(commit)?;
        let runtime = TaskRuntime::new(
            store.clone(),
            executor,
            authority,
            clock,
            Arc::new(SequentialIdGenerator::new("discovery-test", 1)?),
        );
        assert!(
            matches!(
                runtime.workflow(&receipt.workflow),
                Err(RuntimeError::InvalidHistory(_))
            ),
            "discovery field {field} was accepted despite contradiction"
        );
        assert!(matches!(
            runtime.task_window(
                &receipt.workflow,
                TaskSelection::Page {
                    after: None,
                    limit: 1
                }
            ),
            Err(RuntimeError::InvalidHistory(_))
        ));
    }
    Ok(())
}
