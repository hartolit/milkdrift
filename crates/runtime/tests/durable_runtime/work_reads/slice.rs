//! Count reads through the production scheduler, including pages that
//! overlap earlier point reads and inputs whose names no task uses.
use super::super::{
    addition_reads::{add, allocated, initial},
    control_reads::model_fixture,
};
use super::{InvocationAllowance, ReadFaults, TestResult, context, fixture, request};
use milkdrift_blueprint::{
    NewTask, TaskActionPolicy, TaskBatch, TaskChange, TaskId, TaskInputValue,
};
use milkdrift_persistence::{MAX_WORKFLOW_DOCUMENT_BYTES, WorkflowStore, WorkflowWakeReason};
use milkdrift_runtime::{ManualClock, TaskState, WorkflowRecord};
use std::sync::Arc;

fn charge(faults: &ReadFaults) -> TestResult<usize> {
    let (rows, bytes) = faults.take_scheduling_charge()?;
    assert!(rows <= 200, "selection used {rows} rows");
    assert!(bytes <= 2 * MAX_WORKFLOW_DOCUMENT_BYTES as u64 + 4 * 1024 * 1024);
    assert_ne!(bytes, 0);
    Ok(rows)
}

#[test]
fn a_full_join_checks_every_source_and_leaves_a_turn_for_its_neighbor() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let ((runtime, executor, control, store), faults) = fixture(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        clock.clone(),
        2,
    )?;
    let actor = context()?;
    let (mut create, mut definition) = initial()?;
    definition.inputs.clear();
    definition.required = false;
    create.limits.tasks = 258;
    create
        .tasks
        .first_mut()
        .ok_or("missing producer")?
        .definition = definition.clone();
    let created = control.create(&actor, "initial", create)?;
    let original = allocated(&created, "inspect")?;
    let id = created.workflow;
    let edit = |key: &str, changes| -> TestResult<_> {
        let expected_generation = store.workflow(&id)?.ok_or("missing workflow")?.generation;
        Ok(control.edit(
            &actor,
            key,
            &id,
            TaskBatch {
                expected_generation,
                changes,
            },
        )?)
    };
    edit(
        "stop-original",
        vec![TaskChange::Stop {
            task: original.clone(),
        }],
    )?;
    let mut join = definition.clone();
    join.corrective_of = Some(original);
    // The correction origin is independent of the 256 ordering edges.
    // A stopped producer must block execution, even across a page break.
    for batch in 0..8 {
        let mut changes = Vec::new();
        for i in 0..32 {
            changes.push(add(TaskId::new(format!("source-{i}"))?, definition.clone()));
        }
        let receipt = edit(&format!("add-{batch}"), changes)?;
        let mut stops = Vec::new();
        for i in 0..32 {
            let task = allocated(&receipt, &format!("source-{i}"))?;
            join.dependencies.insert(task.clone());
            stops.push(TaskChange::Stop { task });
        }
        edit(&format!("stop-{batch}"), stops)?;
    }
    let receipt = edit("join", vec![add(TaskId::new("join")?, join)])?;
    let join = allocated(&receipt, "join")?;
    let before = store.workflow(&id)?;
    clock.advance(1)?;
    let mut other = request()?;
    other
        .tasks
        .first_mut()
        .ok_or("missing neighbor")?
        .definition = definition;
    let neighbor = control.create(&actor, "neighbor", other)?.workflow;
    faults.take_reads()?;
    assert!(runtime.tick_due(2)?.is_empty());
    assert_eq!(charge(&faults)?, 200);
    assert_eq!(store.workflow(&id)?, before);
    assert!(
        store
            .next_workflow_wake(WorkflowWakeReason::Schedule)?
            .is_some()
    );
    let starts = runtime.tick_due(2)?;
    let [start] = starts.as_slice() else {
        return Err("neighbor did not start".into());
    };
    assert_eq!(start.run().as_str(), neighbor.as_str());
    // Remaining 59 task rows, both snapshots and the neighbor's own row.
    assert_eq!(charge(&faults)?, 62);
    let rows = faults.take_reads()?;
    assert_eq!(rows.len(), 259);
    assert!(rows.values().all(|count| *count == 1));
    let record = runtime.workflow(&id)?.ok_or("missing join workflow")?;
    let blocked = record.tasks.get(&join).ok_or("missing join")?;
    assert!(
        blocked
            .reason
            .as_deref()
            .is_some_and(|reason| reason.ends_with("is Stopped"))
    );
    assert!(blocked.frozen.is_none());
    runtime.execute(start.clone())?;
    assert_eq!(executor.entry_count(), 1);
    Ok(())
}

#[test]
fn planner_pages_share_the_allowance_with_inputs_open_starts_and_fanout() -> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, control, store, faults) = model_fixture(root.path())?;
    let (mut create, mut ready) = initial()?;
    ready.inputs.clear();
    create
        .tasks
        .first_mut()
        .ok_or("missing producer")?
        .definition = ready.clone();
    create.tasks.push(NewTask {
        alias: TaskId::new("other")?,
        definition: ready.clone(),
    });
    let mut planner = ready;
    planner.actions = Some(TaskActionPolicy {
        automatic_repair: false,
    });
    planner.dependencies.insert(TaskId::new("inspect")?);
    create.tasks.push(NewTask {
        alias: TaskId::new("planner")?,
        definition: planner,
    });
    for i in 0..29 {
        create.tasks.push(NewTask {
            alias: TaskId::new(format!("waiting-{i}"))?,
            definition: initial()?.1,
        });
    }
    for i in 0..180 {
        create
            .inputs
            .insert(format!("unused-{i}"), TaskInputValue::Absent);
    }
    let accepted = control.create(&context()?, "initial", create)?;
    let id = &accepted.workflow;
    let producer = allocated(&accepted, "inspect")?;
    let planner = allocated(&accepted, "planner")?;
    let mut starts = runtime.tick_due(2)?;
    assert_eq!(starts.len(), 2);
    let pos = starts
        .iter()
        .position(|start| start.node().as_str() == producer.as_str())
        .ok_or("missing producer start")?;
    runtime.execute(starts.remove(pos))?;
    let before = store.workflow(id)?.ok_or("missing workflow")?;
    assert_eq!(before.activity.active_starts, 1);
    faults.take_scheduling_charge()?;
    faults.take_reads()?;
    assert!(runtime.tick_due(1)?.is_empty());
    // The remaining visit is the one live edge, charged by runtime.
    assert_eq!(charge(&faults)?, 199);
    assert_eq!(store.workflow(id)?.as_ref(), Some(&before));
    let dispatch = runtime.tick_due(1)?.pop().ok_or("planner did not resume")?;
    assert_eq!(dispatch.node().as_str(), planner.as_str());
    // A fresh snapshot and the remaining 17 authoring rows.
    assert_eq!(charge(&faults)?, 18);
    let reads = faults.take_reads()?;
    assert_eq!(reads.len(), 32);
    assert_eq!(reads.values().sum::<usize>(), 35);
    assert_eq!(reads.get(&producer), Some(&2));
    assert_eq!(reads.get(&planner), Some(&2));
    WorkflowRecord::verify_import(
        store.as_ref(),
        store.workflow(id)?.ok_or("missing workflow")?,
    )?;
    runtime.execute(dispatch)?;
    runtime.execute(starts.pop().ok_or("missing sibling")?)?;
    Ok(())
}

#[test]
fn an_interrupted_input_page_cannot_freeze_old_values_after_edit_or_restart() -> TestResult {
    let root = tempfile::tempdir()?;
    let open = || {
        fixture(
            root.path(),
            Arc::new(InvocationAllowance(Some(8))),
            Arc::new(ManualClock::new(1_000)),
            2,
        )
    };
    let actor = context()?;
    let current = TaskInputValue::Text {
        text: "replacement".into(),
    };
    let id = {
        let ((runtime, _, control, store), faults) = open()?;
        let mut create = request()?;
        create.inputs.insert(
            "manifest".into(),
            TaskInputValue::Text {
                text: "obsolete".into(),
            },
        );
        for i in 0..255 {
            create
                .inputs
                .insert(format!("unused-{i}"), TaskInputValue::Absent);
        }
        let accepted = control.create(&actor, "create", create)?;
        let id = accepted.workflow;
        assert!(runtime.tick_due(1)?.is_empty());
        assert_eq!(charge(&faults)?, 200);
        let changed = control.edit(
            &actor,
            "replace",
            &id,
            TaskBatch {
                expected_generation: accepted.generation,
                changes: vec![TaskChange::BindInput {
                    name: "manifest".into(),
                    value: current.clone(),
                }],
            },
        )?;
        // The first attempt discards the obsolete generation. The next
        // begins another prefix, which is lost with this runtime.
        assert!(runtime.tick_due(1)?.is_empty());
        assert_eq!(charge(&faults)?, 1);
        assert!(runtime.tick_due(1)?.is_empty());
        assert_eq!(charge(&faults)?, 200);
        assert_eq!(
            store.workflow(&id)?.ok_or("missing workflow")?.generation,
            changed.generation
        );
        id
    };
    let ((runtime, executor, _, _), faults) = open()?;
    runtime.recover()?;
    assert!(runtime.tick(1)?.is_empty());
    assert_eq!(charge(&faults)?, 200);
    let dispatch = runtime.tick(1)?.pop().ok_or("input selection stalled")?;
    assert_eq!(charge(&faults)?, 59);
    let record = runtime.workflow(&id)?.ok_or("missing workflow")?;
    let row = record.tasks.values().next().ok_or("missing task")?;
    assert_eq!(row.state, TaskState::Running);
    assert_eq!(
        row.frozen
            .as_ref()
            .and_then(|start| start.inputs.get("manifest")),
        Some(&current)
    );
    runtime.execute(dispatch)?;
    assert_eq!(executor.entry_count(), 1);
    Ok(())
}
