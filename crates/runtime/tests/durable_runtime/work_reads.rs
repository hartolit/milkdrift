//! Observe the task rows fetched through the production scheduler and worker
//! boundaries, including every row returned by a page read.
#[path = "work_reads/fanout.rs"]
mod fanout;
#[path = "work_reads/slice.rs"]
mod slice;

use super::{
    InvocationAllowance, TaskId, TestResult, context,
    read_faults::{ReadFaults, fixture},
    request,
    task_reads::next_commit,
};
use milkdrift_blueprint::{
    NewTask, TaskBatch, TaskChange, TaskInputBinding, TaskInputValue, TaskOutputDeclaration,
};
use milkdrift_capability::{
    ErrorClass, InvocationEventKind, InvocationFailure, InvocationTerminal, OperationId,
    SideEffectClass, TerminalStatus,
};
use milkdrift_control::ControlError;
use milkdrift_persistence::{PersistenceError, WorkflowStore, WorkflowWakeReason};
use milkdrift_runtime::{ManualClock, RuntimeError, TaskState, WorkflowRecord, WorkflowState};
use std::{collections::BTreeSet, sync::Arc};

fn check_reads(faults: &ReadFaults, tasks: &[&TaskId], maximum: usize) -> TestResult {
    let reads = faults.take_reads()?;
    assert_eq!(
        reads.keys().collect::<BTreeSet<_>>(),
        tasks.iter().copied().collect(),
        "unexpected task selection: {reads:?}"
    );
    assert!(
        reads.values().sum::<usize>() <= maximum,
        "excess task reads: {reads:?}"
    );
    Ok(())
}

fn remove_wake_hints(snapshot: &mut milkdrift_persistence::WorkflowSnapshot) -> TestResult {
    // Both the header and the workflow reserve the unused part of their
    // activity payload. An older projection has neither set of times.
    let before = serde_json::to_vec(&snapshot.activity)?.len();
    snapshot.activity.wakes = None;
    let after = serde_json::to_vec(&snapshot.activity)?.len();
    snapshot.reserved_bytes +=
        2 * u64::try_from(before.checked_sub(after).ok_or("shorter activity")?)?;
    Ok(())
}

#[test]
fn scheduling_entry_and_reports_skip_settled_waiting_and_unselected_tasks() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let ((runtime, executor, control, store), faults) = fixture(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        clock.clone(),
        4,
    )?;
    let actor = context()?;
    let mut create = request()?;
    let mut ready = create
        .tasks
        .first()
        .ok_or("missing task")?
        .definition
        .clone();
    for i in 1..24 {
        create.tasks.push(NewTask {
            alias: TaskId::new(format!("waiting-{i}"))?,
            definition: ready.clone(),
        });
    }
    ready.inputs.insert(
        "manifest".into(),
        TaskInputBinding::Supplied {
            name: "available".into(),
            optional: false,
        },
    );
    create.inputs.insert(
        "available".into(),
        TaskInputValue::Text {
            text: "ready".into(),
        },
    );
    create.tasks.push(NewTask {
        alias: TaskId::new("earlier")?,
        definition: ready.clone(),
    });
    let id = control.create(&actor, "initial", create)?.workflow;
    runtime.execute(runtime.tick(32)?.pop().ok_or("initial task absent")?)?;
    assert!(runtime.tick(32)?.is_empty());
    let record = runtime.workflow(&id)?.ok_or("workflow absent")?;
    assert_eq!(
        record
            .tasks
            .values()
            .filter(|task| {
                task.state == TaskState::Queued
                    && task.reason.as_deref() == Some("missing supplied input manifest")
            })
            .count(),
        24
    );
    faults.take_reads()?;
    let before_poll = faults.input_reads();
    assert_eq!(
        store.next_workflow_wake(WorkflowWakeReason::Schedule)?,
        None
    );
    assert_eq!(
        store.next_workflow_wake(WorkflowWakeReason::Deadline)?,
        None
    );
    assert!(runtime.tick_due(32)?.is_empty());
    runtime.process_deadlines(32)?;
    assert!(runtime.tick(32)?.is_empty());
    check_reads(&faults, &[], 0)?;
    assert_eq!(faults.input_reads(), before_poll);

    control.edit(
        &actor,
        "more",
        &id,
        TaskBatch {
            expected_generation: record.generation,
            changes: vec![
                TaskChange::Add {
                    alias: TaskId::new("first")?,
                    definition: ready.clone(),
                },
                TaskChange::Add {
                    alias: TaskId::new("second")?,
                    definition: ready,
                },
            ],
        },
    )?;
    faults.take_reads()?;
    let first = runtime.tick(1)?.pop().ok_or("first start absent")?;
    let open = TaskId::new(first.node().as_str())?;
    check_reads(&faults, &[&open], 1)?;
    let operation = OperationId::new("model.generate")?;
    executor.set_script(
        operation.clone(),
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
    runtime.execute(first)?;
    // Preparation, entry, terminal observation, and return each need
    // the selected task. The next ready task has no role in these decisions.
    check_reads(&faults, &[&open], 4)?;
    clock.advance(17)?;
    let before_start = faults.input_reads();
    let second = runtime.tick(1)?.pop().ok_or("second start absent")?;
    let after_start = faults.input_reads();
    assert_eq!(after_start, before_start + 1);
    let selected = TaskId::new(second.node().as_str())?;
    assert_ne!(open, selected);
    check_reads(&faults, &[&open, &selected], 2)?;
    executor.set_script(
        operation,
        vec![
            InvocationEventKind::Progress {
                message: "checking".into(),
                completed_units: None,
                total_units: None,
            },
            InvocationEventKind::Terminal {
                terminal: InvocationTerminal::new(
                    TerminalStatus::Success,
                    Vec::new(),
                    None,
                    None,
                    SideEffectClass::None,
                )?,
            },
        ],
    )?;
    clock.advance(5)?;
    runtime.execute(second)?;
    // Entry and both reports also need the unresolved clock. The two
    // worker ownership checks still read only their own task.
    check_reads(&faults, &[&open, &selected], 8)?;
    assert_eq!(faults.input_reads(), after_start);
    clock.advance(3)?;
    assert!(runtime.tick_due(1)?.is_empty());
    runtime.process_deadlines(1)?;
    check_reads(&faults, &[], 0)?;
    assert!(runtime.tick(1)?.is_empty());
    check_reads(&faults, &[&open], 1)?;
    assert_eq!(faults.input_reads(), after_start);
    let record = runtime.workflow(&id)?.ok_or("workflow absent")?;
    assert_eq!(record.state, WorkflowState::Blocked);
    assert_eq!(record.active_execution_ms, 25);
    assert_eq!(record.committed_allowance.invocations, Some(3));
    let unresolved = record.tasks.get(&open).ok_or("unresolved task absent")?;
    assert_eq!(unresolved.state, TaskState::Uncertain);
    assert!(unresolved.ended_at.is_none());
    let done = record.tasks.get(&selected).ok_or("settled task absent")?;
    assert_eq!(done.state, TaskState::Completed);
    assert_eq!(done.frozen.as_ref().ok_or("start absent")?.reports.len(), 2);
    assert_eq!(executor.entry_count(), 3);
    WorkflowRecord::verify_import(
        store.as_ref(),
        store.workflow(&id)?.ok_or("snapshot absent")?,
    )?;
    Ok(())
}

#[test]
fn older_activity_is_checked_once_and_rebuilt_on_the_next_change() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, executor, control, store), faults) = fixture(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1_000)),
        1,
    )?;
    let actor = context()?;
    let mut create = request()?;
    create
        .inputs
        .insert("manifest".into(), TaskInputValue::Absent);
    let id = control.create(&actor, "initial", create)?.workflow;
    assert!(runtime.tick_due(1)?.is_empty());
    // The pre-wake header marked any queued task as potentially runnable.
    // It retained the predicate and its explanation in the same work index.
    let mut earlier = next_commit(&store, &id)?;
    assert!(earlier.snapshot.activity.schedule);
    remove_wake_hints(&mut earlier.snapshot)?;
    store.commit_workflow(earlier)?;
    let before = store.workflow(&id)?.ok_or("missing snapshot")?;
    WorkflowRecord::verify_import(store.as_ref(), before.clone())?;
    assert_eq!(
        store.next_workflow_wake(WorkflowWakeReason::Schedule)?,
        Some(before.updated_at)
    );
    faults.take_reads()?;
    assert!(runtime.tick_due(1)?.is_empty());
    assert_eq!(
        store.next_workflow_wake(WorkflowWakeReason::Schedule)?,
        None
    );
    assert_eq!(store.workflow(&id)?.as_ref(), Some(&before));
    assert!(runtime.tick_due(1)?.is_empty());
    check_reads(&faults, &[], 0)?;
    control.edit(
        &actor,
        "supply",
        &id,
        TaskBatch {
            expected_generation: before.generation,
            changes: vec![TaskChange::BindInput {
                name: "manifest".into(),
                value: TaskInputValue::Text {
                    text: "ready".into(),
                },
            }],
        },
    )?;
    let dispatch = runtime.tick_due(1)?.pop().ok_or("input wake absent")?;
    // A conservative deadline for a start still in preparation cannot
    // charge execution, even when it wakes before the worker arrives.
    let mut preparing = next_commit(&store, &id)?;
    remove_wake_hints(&mut preparing.snapshot)?;
    store.commit_workflow(preparing)?;
    assert!(
        store
            .next_workflow_wake(WorkflowWakeReason::Deadline)?
            .is_some()
    );
    runtime.process_deadlines(1)?;
    assert_eq!(
        store.next_workflow_wake(WorkflowWakeReason::Deadline)?,
        None
    );
    assert_eq!(
        store.next_workflow_wake(WorkflowWakeReason::Schedule)?,
        None
    );
    let checked = runtime.workflow(&id)?.ok_or("missing workflow")?;
    assert_eq!(checked.active_execution_ms, 0);
    assert_eq!(store.active_workflow_starts()?, 1);
    runtime.execute(dispatch)?;
    assert_eq!(executor.entry_count(), 1);
    Ok(())
}

#[test]
fn newly_supplied_input_joins_behind_an_older_ready_neighbor() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, executor, control, store), faults) = fixture(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1_000)),
        1,
    )?;
    let actor = context()?;
    let mut create = request()?;
    let mut older = create.tasks.first().ok_or("missing task")?.clone();
    older.alias = TaskId::new("already-ready")?;
    older.definition.inputs.clear();
    create.tasks.push(older);
    let created = control.create(&actor, "initial", create)?;
    let id = &created.workflow;
    let before = runtime.workflow(id)?.ok_or("workflow absent")?;
    let (waiting, _) = before
        .tasks
        .first_key_value()
        .ok_or("waiting task absent")?;
    let (ready, task) = before.tasks.last_key_value().ok_or("ready task absent")?;
    assert!(waiting < ready && task.definition.inputs.is_empty());
    control.edit(
        &actor,
        "unblock",
        id,
        TaskBatch {
            expected_generation: created.generation,
            changes: vec![TaskChange::BindInput {
                name: "manifest".into(),
                value: TaskInputValue::Text {
                    text: "ready".into(),
                },
            }],
        },
    )?;
    WorkflowRecord::verify_import(
        store.as_ref(),
        store.workflow(id)?.ok_or("snapshot absent")?,
    )?;
    faults.take_reads()?;
    let first = runtime.tick_due(1)?.pop().ok_or("older task absent")?;
    assert_eq!(first.node().as_str(), ready.as_str());
    check_reads(&faults, &[ready], 1)?;
    assert!(runtime.tick_due(1)?.is_empty());
    check_reads(&faults, &[], 0)?;
    runtime.execute(first)?;
    let next = runtime
        .tick_due(1)?
        .pop()
        .ok_or("newly ready task absent")?;
    assert_eq!(next.node().as_str(), waiting.as_str());
    runtime.execute(next)?;
    assert_eq!(executor.entry_count(), 2);
    Ok(())
}

#[test]
fn a_single_free_slot_rotates_between_workflows_at_the_same_time() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, executor, control, store), _) = fixture(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1_000)),
        1,
    )?;
    let mut create = request()?;
    create.inputs.insert(
        "manifest".into(),
        TaskInputValue::Text {
            text: "ready".into(),
        },
    );
    let mut second = create.tasks.first().ok_or("task absent")?.clone();
    second.alias = TaskId::new("second")?;
    create.tasks.push(second);
    for key in ["a", "b", "c"] {
        control.create(&context()?, key, create.clone())?;
    }
    let mut seen = Vec::new();
    for _ in 0..6 {
        let starts = runtime.tick_due(200)?;
        let [start] = starts.as_slice() else {
            return Err("expected one due dispatch".into());
        };
        seen.push(start.run().clone());
        assert_eq!(store.active_workflow_starts()?, 1);
        runtime.execute(start.clone())?;
    }
    assert_eq!(seen.iter().take(3).collect::<BTreeSet<_>>().len(), 3);
    assert_eq!(seen.get(..3), seen.get(3..));
    assert_eq!(executor.entry_count(), 6);
    assert_eq!(store.active_workflow_starts()?, 0);
    assert_eq!(
        store.next_workflow_wake(WorkflowWakeReason::Schedule)?,
        None
    );
    Ok(())
}

#[test]
fn non_growing_rebinding_blocks_a_required_slot_and_replay_cannot_block_it_again() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, executor, control, store), faults) = fixture(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1_000)),
        2,
    )?;
    let actor = context()?;
    let mut create = request()?;
    let mut optional = create.tasks.first().ok_or("task absent")?.clone();
    optional.alias = TaskId::new("optional")?;
    optional.definition.inputs.insert(
        "manifest".into(),
        TaskInputBinding::Supplied {
            name: "manifest".into(),
            optional: true,
        },
    );
    create.tasks.push(optional);
    // Both replacements fit the previous escaped value, so neither needs a
    // graph read. Presence must still affect the required slot's readiness.
    create.inputs.insert(
        "manifest".into(),
        TaskInputValue::Text {
            text: "x".repeat(64),
        },
    );
    let created = control.create(&actor, "initial", create)?;
    let id = &created.workflow;
    let bind = |expected_generation, value| TaskBatch {
        expected_generation,
        changes: vec![TaskChange::BindInput {
            name: "manifest".into(),
            value,
        }],
    };
    let withdraw = bind(created.generation, TaskInputValue::Absent);
    let receipt = control.edit(&actor, "withdraw", id, withdraw.clone())?;
    check_reads(&faults, &[], 0)?;
    let starts = runtime.tick(2)?;
    let [first] = starts.as_slice() else {
        return Err("only the optional consumer may start".into());
    };
    let first_id = TaskId::new(first.node().as_str())?;
    runtime.execute(first.clone())?;
    assert!(runtime.tick(2)?.is_empty());
    let record = runtime.workflow(id)?.ok_or("workflow absent")?;
    let required = record
        .tasks
        .values()
        .find(|row| row.id != first_id)
        .ok_or("required task absent")?;
    assert_eq!(required.state, TaskState::Queued);
    assert_eq!(
        required.reason.as_deref(),
        Some("missing supplied input manifest")
    );
    assert!(required.frozen.is_none());
    faults.take_reads()?;
    let supplied = TaskInputValue::Text {
        text: String::new(),
    };
    control.edit(
        &actor,
        "supply",
        id,
        bind(record.generation, supplied.clone()),
    )?;
    let ready = store.workflow(id)?.ok_or("snapshot absent")?;
    let usage = store.workflow_storage_usage()?;
    assert_eq!(
        store.next_workflow_wake(WorkflowWakeReason::Schedule)?,
        Some(ready.updated_at)
    );
    assert_eq!(control.edit(&actor, "withdraw", id, withdraw)?, receipt);
    assert!(matches!(
        control.edit(
            &actor,
            "withdraw",
            id,
            bind(created.generation, supplied.clone())
        ),
        Err(ControlError::Runtime(RuntimeError::Persistence(
            PersistenceError::WorkflowIdempotencyConflict { .. }
        )))
    ));
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert_eq!(store.workflow(id)?.as_ref(), Some(&ready));
    check_reads(&faults, &[], 0)?;
    let next = runtime
        .tick_due(1)?
        .pop()
        .ok_or("required task did not wake")?;
    assert_eq!(next.node().as_str(), required.id.as_str());
    check_reads(&faults, &[&required.id], 1)?;

    // Recovery defers the accepted start. Removing its required input now
    // affects future work only, even when the dispatch returns to the queue.
    runtime.recover()?;
    let deferred = runtime.workflow(id)?.ok_or("workflow absent")?;
    assert_eq!(
        deferred
            .tasks
            .get(&required.id)
            .ok_or("required task absent")?
            .state,
        TaskState::Queued
    );
    control.edit(
        &actor,
        "withdraw-again",
        id,
        bind(deferred.generation, TaskInputValue::Absent),
    )?;
    let before_retry = faults.input_reads();
    let retry = runtime
        .tick(1)?
        .pop()
        .ok_or("deferred task did not return")?;
    assert_eq!(retry, next);
    runtime.execute(retry)?;
    assert_eq!(faults.input_reads(), before_retry);
    let done = runtime.workflow(id)?.ok_or("workflow absent")?;
    assert_eq!(done.state, WorkflowState::Completed);
    assert_eq!(done.inputs.get("manifest"), Some(&TaskInputValue::Absent));
    for (task, value) in [
        (&first_id, TaskInputValue::Absent),
        (&required.id, supplied),
    ] {
        let row = done.tasks.get(task).ok_or("consumer absent")?;
        assert_eq!(
            row.frozen
                .as_ref()
                .and_then(|start| start.inputs.get("manifest")),
            Some(&value)
        );
        assert!(row.reason.is_none());
    }
    assert_eq!(executor.entry_count(), 2);
    Ok(())
}

#[test]
fn settlement_updates_the_blocking_reason_and_a_revision_can_accept_absence() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, executor, control, _), faults) = fixture(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1_000)),
        4,
    )?;
    let mut create = request()?;
    let mut source = create.tasks.first().ok_or("missing task")?.clone();
    source.alias = TaskId::new("producer")?;
    source.definition.inputs.clear();
    source.definition.outputs.insert(
        "report".into(),
        TaskOutputDeclaration {
            required: false,
            media_type: None,
            max_bytes: 4096,
        },
    );
    let mut consumer = source.clone();
    consumer.alias = TaskId::new("consumer")?;
    consumer.definition.outputs.clear();
    consumer
        .definition
        .dependencies
        .insert(source.alias.clone());
    consumer.definition.inputs.insert(
        "result".into(),
        TaskInputBinding::TaskOutput {
            task: source.alias.clone(),
            output: "report".into(),
            optional: false,
        },
    );
    create.tasks.extend([source, consumer]);
    let actor = context()?;
    let id = control.create(&actor, "create", create)?.workflow;
    let starts = runtime.tick(4)?;
    let [start] = starts.as_slice() else {
        return Err("expected only the producer".into());
    };
    let producer = TaskId::new(start.node().as_str())?;
    assert!(runtime.tick(4)?.is_empty());
    let running = runtime.workflow(&id)?.ok_or("workflow absent")?;
    let dependent = running
        .tasks
        .values()
        .find(|row| row.definition.dependencies.contains(&producer))
        .ok_or("dependent absent")?;
    assert_eq!(
        dependent.reason,
        Some(format!("dependency {producer} is Running"))
    );
    faults.take_reads()?;
    runtime.execute(start.clone())?;
    check_reads(&faults, &[&producer], 4)?;
    assert!(runtime.tick(4)?.is_empty());
    let blocked = runtime.workflow(&id)?.ok_or("workflow absent")?;
    let row = blocked.tasks.get(&dependent.id).ok_or("dependent absent")?;
    assert_eq!(row.state, TaskState::Queued);
    assert_eq!(
        row.reason,
        Some(format!("missing output {producer}/report"))
    );
    assert!(row.frozen.is_none());
    faults.take_reads()?;
    assert!(runtime.tick(4)?.is_empty());
    check_reads(&faults, &[], 0)?;

    let mut definition = row.definition.clone();
    let Some(TaskInputBinding::TaskOutput { optional, .. }) = definition.inputs.get_mut("result")
    else {
        return Err("missing output binding".into());
    };
    *optional = true;
    control.edit(
        &actor,
        "allow-absence",
        &id,
        TaskBatch {
            expected_generation: blocked.generation,
            changes: vec![TaskChange::Revise {
                task: row.id.clone(),
                expected_version: row.version,
                definition,
            }],
        },
    )?;
    faults.take_reads()?;
    let next = runtime.tick(1)?.pop().ok_or("revised task did not wake")?;
    assert_eq!(next.node().as_str(), row.id.as_str());
    check_reads(&faults, &[&row.id, &producer], 2)?;
    runtime.execute(next)?;
    check_reads(&faults, &[&row.id], 4)?;
    let record = runtime.workflow(&id)?.ok_or("workflow absent")?;
    let result = record.tasks.get(&row.id).ok_or("consumer absent")?;
    assert_eq!(result.state, TaskState::Completed);
    assert_eq!(
        result
            .frozen
            .as_ref()
            .and_then(|start| start.inputs.get("result")),
        Some(&TaskInputValue::Absent)
    );
    assert_eq!(record.state, WorkflowState::Waiting);
    assert_eq!(executor.entry_count(), 2);
    Ok(())
}

#[test]
fn a_stale_ready_index_cannot_hide_an_open_attempt_or_dispatch_it_twice() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, executor, control, store), _) = fixture(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1_000)),
        2,
    )?;
    let mut create = request()?;
    create.inputs.insert(
        "manifest".into(),
        TaskInputValue::Text {
            text: "ready".into(),
        },
    );
    let id = control.create(&context()?, "initial", create)?.workflow;
    let ready = store.workflow(&id)?.ok_or("snapshot absent")?;
    let start = runtime.tick(1)?.pop().ok_or("start absent")?;
    let mut running = store.workflow(&id)?.ok_or("snapshot absent")?;
    let accepted = running.work_index.take().ok_or("missing work index")?;
    assert!(matches!(
        WorkflowRecord::from_snapshot(store.as_ref(), running.clone()),
        Err(RuntimeError::InvalidHistory(_))
    ));
    let projected = WorkflowRecord::project_work_index(store.as_ref(), running)?;
    assert_eq!(projected.as_ref(), Some(&accepted));
    assert_ne!(projected, ready.work_index);

    // Both indexes came from healthy commits. Moving one beside another
    // generation's task rows must fail before the scheduler changes anything.
    let mut stale = next_commit(&store, &id)?;
    stale.snapshot.work_index = ready.work_index;
    store.commit_workflow(stale)?;
    let damaged = store.workflow(&id)?.ok_or("snapshot absent")?;
    assert!(matches!(
        runtime.workflow(&id),
        Err(RuntimeError::InvalidHistory(_))
    ));
    assert!(matches!(
        WorkflowRecord::verify_import(store.as_ref(), damaged.clone()),
        Err(RuntimeError::InvalidHistory(_))
    ));
    assert!(matches!(
        runtime.tick(1),
        Err(RuntimeError::InvalidHistory(_))
    ));
    assert_eq!(store.workflow(&id)?.as_ref(), Some(&damaged));
    assert_eq!(executor.entry_count(), 0);

    let mut repaired = next_commit(&store, &id)?;
    repaired.snapshot.work_index = projected;
    store.commit_workflow(repaired)?;
    assert!(runtime.tick(1)?.is_empty());
    runtime.execute(start)?;
    assert_eq!(executor.entry_count(), 1);
    assert_eq!(
        runtime.workflow(&id)?.ok_or("workflow absent")?.state,
        WorkflowState::Completed
    );
    Ok(())
}

#[test]
fn an_old_wait_cannot_hide_a_revised_ready_task_with_the_same_task_reservation() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, executor, control, store), faults) = fixture(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1_000)),
        1,
    )?;
    let mut create = request()?;
    let supplied = TaskInputValue::Text {
        text: "ready".into(),
    };
    create.inputs.insert("provided".into(), supplied.clone());
    let actor = context()?;
    let id = control.create(&actor, "initial", create)?.workflow;
    assert!(runtime.tick(1)?.is_empty());
    let blocked = store.workflow(&id)?.ok_or("snapshot absent")?;
    let record = runtime.workflow(&id)?.ok_or("workflow absent")?;
    let row = record.tasks.values().next().ok_or("task absent")?;
    assert_eq!(
        row.reason.as_deref(),
        Some("missing supplied input manifest")
    );
    let mut definition = row.definition.clone();
    let Some(TaskInputBinding::Supplied { name, .. }) = definition.inputs.get_mut("manifest")
    else {
        return Err("required slot absent".into());
    };
    // Equal-length names preserve the reservation. The old index already
    // has its waiting reason, so it would select no task for rechecking.
    *name = "provided".into();
    control.edit(
        &actor,
        "revise",
        &id,
        TaskBatch {
            expected_generation: blocked.generation,
            changes: vec![TaskChange::Revise {
                task: row.id.clone(),
                expected_version: row.version,
                definition,
            }],
        },
    )?;
    let ready = store.workflow(&id)?.ok_or("snapshot absent")?;
    let mut expected = blocked.activity.clone();
    let times = expected.wakes.as_mut().ok_or("missing wake projection")?;
    assert_eq!(times.schedule, None);
    times.schedule = Some(ready.updated_at);
    assert_eq!(ready.activity, expected);
    let task_reserve = |snapshot: &milkdrift_persistence::WorkflowSnapshot| {
        snapshot
            .work_index
            .as_ref()?
            .pointer("/0/live")?
            .get(row.id.as_str())?
            .pointer("/stage/queued/reserved")?
            .as_u64()
    };
    assert_eq!(
        task_reserve(&ready).ok_or("missing ready reservation")?,
        task_reserve(&blocked).ok_or("missing blocked reservation")?
    );
    // Clearing the old explanation returns room for its next diagnostic.
    assert!(ready.reserved_bytes > blocked.reserved_bytes);
    WorkflowRecord::verify_import(store.as_ref(), ready.clone())?;
    let mut stale = next_commit(&store, &id)?;
    stale.snapshot.work_index = blocked.work_index;
    store.commit_workflow(stale)?;
    let damaged = store.workflow(&id)?.ok_or("snapshot absent")?;
    faults.take_reads()?;
    assert!(matches!(
        runtime.tick(1),
        Err(RuntimeError::InvalidHistory(_))
    ));
    check_reads(&faults, &[], 0)?;
    assert_eq!(store.workflow(&id)?.as_ref(), Some(&damaged));
    assert_eq!(executor.entry_count(), 0);

    let mut repaired = next_commit(&store, &id)?;
    repaired.snapshot.work_index = ready.work_index;
    store.commit_workflow(repaired)?;
    runtime.execute(runtime.tick(1)?.pop().ok_or("revised task absent")?)?;
    let done = runtime.workflow(&id)?.ok_or("workflow absent")?;
    assert_eq!(done.state, WorkflowState::Completed);
    assert_eq!(
        done.tasks
            .get(&row.id)
            .and_then(|task| task.frozen.as_ref())
            .and_then(|start| start.inputs.get("manifest")),
        Some(&supplied)
    );
    assert_eq!(executor.entry_count(), 1);
    Ok(())
}
