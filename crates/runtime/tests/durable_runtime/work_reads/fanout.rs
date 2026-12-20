//! A wide join should read producers, never fetch all the consumers'
//! histories, and keep turning even if nobody is ready on the first page.
use super::super::addition_reads::{add, allocated, initial};
use super::{InvocationAllowance, TestResult, check_reads, context, fixture, next_commit};
use milkdrift_blueprint::{
    NewTask, TaskBatch, TaskChange, TaskDefinition, TaskId, TaskInputBinding, TaskInputValue,
    WorkflowId,
};
use milkdrift_control::{ControlError, TaskControlService};
use milkdrift_persistence::{
    PersistenceError, WorkflowSnapshot, WorkflowStore, WorkflowWakeReason,
};
use milkdrift_redb_store::RedbStore;
use milkdrift_runtime::{ManualClock, RuntimeError, TaskState, WorkflowRecord};
use std::sync::Arc;

fn snapshot(store: &RedbStore, id: &WorkflowId) -> TestResult<WorkflowSnapshot> {
    let snapshot = store.workflow(id)?.ok_or("missing workflow")?;
    WorkflowRecord::verify_import(store, snapshot.clone())?;
    Ok(snapshot)
}

fn position(snapshot: &WorkflowSnapshot, source: &TaskId) -> Option<TaskId> {
    let page = snapshot
        .work_index
        .as_ref()?
        .pointer("/0/fanout/pages")?
        .get(source.as_str())?;
    TaskId::new(page.get("next")?.as_str()?).ok()
}

fn append(
    control: &TaskControlService,
    store: &RedbStore,
    id: &WorkflowId,
    definition: &TaskDefinition,
    batches: usize,
) -> TestResult<Vec<TaskId>> {
    let mut ids = Vec::new();
    for batch in 0..batches {
        let aliases: Vec<_> = (0..32)
            .map(|row| format!("consumer-{batch}-{row}"))
            .collect();
        let mut changes = Vec::new();
        for alias in &aliases {
            changes.push(add(TaskId::new(alias)?, definition.clone()));
        }
        let expected_generation = store.workflow(id)?.ok_or("missing workflow")?.generation;
        let receipt = control.edit(
            &context()?,
            &format!("append-{batch}"),
            id,
            TaskBatch {
                expected_generation,
                changes,
            },
        )?;
        for alias in aliases {
            ids.push(allocated(&receipt, &alias)?);
        }
    }
    ids.sort();
    Ok(ids)
}

#[test]
fn joined_pages_rotate_across_producers_and_resume_after_a_pause_edit_and_restart() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let open = || {
        fixture(
            root.path(),
            Arc::new(InvocationAllowance(Some(16))),
            clock.clone(),
            2,
        )
    };
    let actor = context()?;
    let (id, left, right, consumers, pause, edit, edited) = {
        let ((runtime, _, control, store), faults) = open()?;
        let (mut create, mut definition) = initial()?;
        definition.inputs.clear();
        create
            .tasks
            .first_mut()
            .ok_or("missing producer")?
            .definition = definition.clone();
        create.tasks.push(NewTask {
            alias: TaskId::new("other")?,
            definition: definition.clone(),
        });
        let created = control.create(&actor, "initial", create)?;
        let left = allocated(&created, "inspect")?;
        let right = allocated(&created, "other")?;
        let id = created.workflow;
        definition
            .dependencies
            .extend([left.clone(), right.clone()]);
        let consumers = append(&control, &store, &id, &definition, 3)?;
        let starts = runtime.tick_due(2)?;
        assert_eq!(starts.len(), 2);
        faults.take_reads()?;
        for start in starts {
            runtime.execute(start)?;
        }
        check_reads(&faults, &[&left, &right], 10)?;
        let before = snapshot(&store, &id)?;
        assert_eq!(position(&before, &left).as_ref(), consumers.first());
        assert_eq!(position(&before, &right).as_ref(), consumers.first());
        assert!(runtime.tick_due(1)?.is_empty());
        check_reads(&faults, &[&left], 1)?;
        let progress = snapshot(&store, &id)?;
        assert_eq!(position(&progress, &left).as_ref(), consumers.get(32));
        assert_eq!(position(&progress, &right).as_ref(), consumers.first());
        assert_eq!(progress.activity.active_starts, 0);

        // Change the next unread definition and close the original upper
        // endpoint. Neither can be started by the pending source updates.
        let edit = TaskBatch {
            expected_generation: progress.generation,
            changes: vec![
                TaskChange::Revise {
                    task: consumers.get(32).ok_or("missing consumer")?.clone(),
                    expected_version: 1,
                    definition: initial()?.1,
                },
                TaskChange::Stop {
                    task: consumers.last().ok_or("missing consumer")?.clone(),
                },
            ],
        };
        let edited = control.edit(&actor, "revise", &id, edit.clone())?;
        let pause = control.edit(
            &actor,
            "pause",
            &id,
            TaskBatch {
                expected_generation: edited.generation,
                changes: vec![TaskChange::Wait {
                    question: "Review the join".into(),
                }],
            },
        )?;
        assert_eq!(
            store.next_workflow_wake(WorkflowWakeReason::Schedule)?,
            None
        );
        let held = snapshot(&store, &id)?;
        assert_eq!(position(&held, &left), position(&progress, &left));
        (id, left, right, consumers, pause, edit, edited)
    };

    let ((runtime, executor, control, store), faults) = open()?;
    runtime.recover()?;
    let held = snapshot(&store, &id)?;
    let usage = store.workflow_storage_usage()?;
    assert!(runtime.tick_due(1)?.is_empty());
    assert_eq!(control.edit(&actor, "revise", &id, edit.clone())?, edited);
    let mut changed = edit;
    changed.changes.reverse();
    assert!(matches!(
        control.edit(&actor, "revise", &id, changed),
        Err(ControlError::Runtime(RuntimeError::Persistence(
            PersistenceError::WorkflowIdempotencyConflict { .. }
        )))
    ));
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert_eq!(snapshot(&store, &id)?, held);
    control.edit(
        &actor,
        "resume",
        &id,
        TaskBatch {
            expected_generation: held.generation,
            changes: vec![TaskChange::Resume {
                pause_generation: pause.generation,
            }],
        },
    )?;
    faults.take_reads()?;
    let start = runtime
        .tick_due(1)?
        .pop()
        .ok_or("second producer did not advance")?;
    let first = consumers.first().ok_or("missing consumer")?;
    assert_eq!(start.node().as_str(), first.as_str());
    check_reads(&faults, &[first, &left, &right], 3)?;
    let resumed = snapshot(&store, &id)?;
    assert_eq!(position(&resumed, &left), position(&held, &left));
    assert_eq!(position(&resumed, &right).as_ref(), consumers.get(32));
    runtime.execute(start)?;
    for _ in 0..6 {
        let current = snapshot(&store, &id)?;
        if position(&current, &left).is_none() && position(&current, &right).is_none() {
            break;
        }
        runtime.execute(
            runtime
                .tick_due(1)?
                .pop()
                .ok_or("ready neighbor did not advance")?,
        )?;
    }
    let done = snapshot(&store, &id)?;
    let work = done.work_index.as_ref().ok_or("missing index")?;
    assert!(work.pointer("/0/fanout").is_none());
    let live = work.pointer("/0/live").ok_or("missing live tasks")?;
    let revised = consumers.get(32).ok_or("missing revised task")?;
    let tail = consumers.get(94).ok_or("missing tail")?;
    assert!(
        live.get(revised.as_str())
            .ok_or("missing revised work")?
            .get("ready_since")
            .is_none()
    );
    assert!(
        live.get(tail.as_str())
            .ok_or("missing tail work")?
            .get("ready_since")
            .is_some()
    );
    let record = runtime.workflow(&id)?.ok_or("missing workflow")?;
    assert_eq!(
        record
            .tasks
            .get(revised)
            .ok_or("missing revised task")?
            .version,
        2
    );
    let stopped = record
        .tasks
        .get(consumers.last().ok_or("missing consumer")?)
        .ok_or("missing stopped task")?;
    assert_eq!(stopped.state, TaskState::Stopped);
    assert!(stopped.frozen.is_none());
    assert!(executor.entry_count() > 0);
    Ok(())
}

#[test]
fn stale_continuation_cannot_hide_a_stop_or_release_a_success_edge() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, executor, control, store), faults) = fixture(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1_000)),
        2,
    )?;
    let (create, mut definition) = initial()?;
    let created = control.create(&context()?, "initial", create)?;
    let producer = allocated(&created, "inspect")?;
    let id = created.workflow;
    definition.inputs.clear();
    definition.dependencies.insert(producer.clone());
    let consumers = append(&control, &store, &id, &definition, 2)?;
    let mut correction = definition.clone();
    correction.dependencies.clear();
    correction.corrective_of = Some(producer.clone());
    let mut outcome = definition;
    outcome.inputs.insert(
        "result".into(),
        TaskInputBinding::SettledOutcome {
            task: producer.clone(),
        },
    );
    let extra = control.edit(
        &context()?,
        "extra",
        &id,
        TaskBatch {
            expected_generation: snapshot(&store, &id)?.generation,
            changes: vec![
                add(TaskId::new("repair")?, correction),
                add(TaskId::new("outcome")?, outcome),
            ],
        },
    )?;
    faults.take_reads()?;
    control.edit(
        &context()?,
        "stop",
        &id,
        TaskBatch {
            expected_generation: extra.generation,
            changes: vec![TaskChange::Stop {
                task: producer.clone(),
            }],
        },
    )?;
    check_reads(&faults, &[&producer], 1)?;
    // Input-only updates also advance the page guard. Cross a decimal
    // boundary while leaving the consumer positions untouched.
    let stopped = snapshot(&store, &id)?;
    assert!(stopped.generation < 10);
    for expected_generation in stopped.generation..10 {
        control.edit(
            &context()?,
            &format!("binding-{expected_generation}"),
            &id,
            TaskBatch {
                expected_generation,
                changes: vec![TaskChange::BindInput {
                    name: "manifest".into(),
                    value: TaskInputValue::Text {
                        text: expected_generation.to_string(),
                    },
                }],
            },
        )?;
    }
    let pending = snapshot(&store, &id)?;
    assert_eq!(position(&pending, &producer), position(&stopped, &producer));
    assert!(position(&pending, &producer).is_some());
    for start in runtime.tick_due(2)? {
        assert!(
            !consumers
                .iter()
                .any(|id| id.as_str() == start.node().as_str())
        );
    }
    let progress = snapshot(&store, &id)?;
    assert!(position(&progress, &producer) > position(&pending, &producer));
    // Both indexes have the same authoring generation. An earlier cursor
    // cannot be transplanted beside a later progress commit.
    let mut stale = next_commit(&store, &id)?;
    stale.snapshot.work_index = pending.work_index;
    store.commit_workflow(stale)?;
    let damaged = store.workflow(&id)?.ok_or("missing snapshot")?;
    assert!(matches!(
        WorkflowRecord::verify_import(store.as_ref(), damaged.clone()),
        Err(RuntimeError::InvalidHistory(_))
    ));
    assert!(matches!(
        runtime.workflow(&id),
        Err(RuntimeError::InvalidHistory(_))
    ));
    faults.take_reads()?;
    assert!(matches!(
        runtime.tick_due(1),
        Err(RuntimeError::InvalidHistory(_))
    ));
    check_reads(&faults, &[], 0)?;
    assert_eq!(store.workflow(&id)?.as_ref(), Some(&damaged));
    assert_eq!(executor.entry_count(), 0);
    Ok(())
}
