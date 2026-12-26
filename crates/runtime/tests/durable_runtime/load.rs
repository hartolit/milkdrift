//! Active capacity applies to the whole store. A worker can consume the
//! space already promised to it even after an operator lowers the ceilings.

use super::{
    InvocationAllowance, StoredTaskRuntime, TaskStoreClock, TestResult,
    addition_reads::{allocated, initial, report},
    context,
    read_faults::ReadFaults,
    request, start_runtime,
    task_reads::{capacity, next_commit},
};
use milkdrift_blueprint::{
    NewTask, TaskBatch, TaskChange, TaskId, TaskInputBinding, TaskInputValue, WorkflowCreate,
    WorkflowId,
};
use milkdrift_control::ControlError;
use milkdrift_persistence::{PersistenceError, WorkflowLoad, WorkflowReader, WorkflowStore};
use milkdrift_redb_store::{RedbStore, RedbStoreConfig};
use milkdrift_runtime::{ManualClock, RuntimeError, WorkflowRecord};
use std::sync::Arc;

fn open(
    root: &std::path::Path,
    limits: WorkflowLoad,
) -> TestResult<(StoredTaskRuntime, Arc<ReadFaults>)> {
    let clock = Arc::new(ManualClock::new(1_000));
    let store = Arc::new(RedbStore::open_with_config(
        RedbStoreConfig::new(root)
            .with_clock(Arc::new(TaskStoreClock(clock.clone())))
            .with_active_limits(limits),
    )?);
    let faults = Arc::new(ReadFaults::new(store.clone()));
    Ok((
        start_runtime(
            store,
            faults.clone(),
            Arc::new(InvocationAllowance(Some(8))),
            clock,
            2,
        )?,
        faults,
    ))
}

fn joined() -> TestResult<WorkflowCreate> {
    let (mut create, mut consumer) = initial()?;
    let producer = create.tasks.first_mut().ok_or("missing producer")?;
    producer.definition.inputs.clear();
    producer
        .definition
        .outputs
        .insert("report".into(), report());
    consumer.dependencies.insert(producer.alias.clone());
    consumer.corrective_of = Some(producer.alias.clone());
    consumer.inputs.insert(
        "optional".into(),
        TaskInputBinding::Supplied {
            name: "manifest".into(),
            optional: true,
        },
    );
    consumer.inputs.insert(
        "report".into(),
        TaskInputBinding::TaskOutput {
            task: producer.alias.clone(),
            output: "report".into(),
            optional: true,
        },
    );
    create.tasks.push(NewTask {
        alias: TaskId::new("consume")?,
        definition: consumer,
    });
    create.inputs.insert(
        "manifest".into(),
        TaskInputValue::Text {
            text: "ready".into(),
        },
    );
    Ok(create)
}

fn checked(store: &RedbStore, id: &WorkflowId) -> TestResult<WorkflowLoad> {
    let snapshot = store.workflow(id)?.ok_or("workflow absent")?;
    let load = snapshot.load.ok_or("missing active charges")?;
    WorkflowRecord::verify_import(store, snapshot)?;
    assert_eq!(store.workflow_storage_usage()?.active, load);
    Ok(load)
}

#[test]
fn lowering_active_limits_preserves_replay_fanout_and_reserved_controls() -> TestResult {
    let root = tempfile::tempdir()?;
    let actor = context()?;
    let (receipt, initial) = {
        let ((_, _, control, store), _) = open(root.path(), WorkflowLoad::DEFAULT_LIMITS)?;
        let receipt = control.create(&actor, "initial", joined()?)?;
        let load = checked(&store, &receipt.workflow)?;
        // Two tasks, one workflow, two links to the same producer,
        // three inputs, one declared output and two required outcomes.
        assert_eq!(
            (load.rows, load.edges, load.checks, load.reservations),
            (3, 2, 8, 2)
        );
        assert!(load.bytes > 2 * WorkflowLoad::RELEASE_BYTES);
        (receipt, load)
    };
    let id = &receipt.workflow;
    let reduced = WorkflowLoad {
        rows: 1,
        edges: 1,
        checks: 1,
        reservations: 1,
        bytes: 1,
    };
    let ((runtime, executor, control, store), faults) = open(root.path(), reduced)?;
    runtime.recover()?;
    assert_eq!(checked(&store, id)?, initial);
    assert_eq!(control.create(&actor, "initial", joined()?)?, receipt);
    assert!(matches!(
        control.create(&actor, "initial", request()?),
        Err(ControlError::Runtime(RuntimeError::Persistence(
            PersistenceError::WorkflowIdempotencyConflict { .. }
        )))
    ));
    let before = store.workflow_storage_usage()?;
    assert!(matches!(
        control.create(&actor, "neighbor", request()?),
        Err(ControlError::Runtime(RuntimeError::Persistence(
            PersistenceError::Bounds { .. }
        )))
    ));
    assert_eq!(store.workflow_storage_usage()?, before);
    assert!(
        store
            .workflow_receipt(actor.actor().as_str(), "neighbor")?
            .is_none()
    );
    faults.take_reads()?;
    let bound = control.edit(
        &actor,
        "replace",
        id,
        TaskBatch {
            expected_generation: receipt.generation,
            changes: vec![TaskChange::BindInput {
                name: "manifest".into(),
                value: TaskInputValue::Text {
                    text: "next".into(),
                },
            }],
        },
    )?;
    assert!(faults.take_reads()?.is_empty());
    assert_eq!(checked(&store, id)?, initial);
    let start = runtime.tick_due(1)?.pop().ok_or("producer absent")?;
    assert_eq!(checked(&store, id)?, initial);
    runtime.execute(start)?;
    let consumer = checked(&store, id)?;
    assert_eq!(
        (
            consumer.rows,
            consumer.edges,
            consumer.checks,
            consumer.reservations
        ),
        (2, 2, 6, 1)
    );
    assert!(consumer.bytes < initial.bytes);
    // Settlement leaves one fan-out page. Processing it must preserve the
    // declared links even when every actual predicate is now satisfied.
    let deferred = capacity(&runtime, id)?;
    assert_eq!(deferred.active, consumer);
    assert_eq!(deferred.dependencies, 1);
    assert_eq!(deferred.missing_input, 0);
    let start = runtime.tick_due(1)?.pop().ok_or("consumer absent")?;
    assert_eq!(capacity(&runtime, id)?.dependencies, 0);
    assert_eq!(checked(&store, id)?, consumer);
    let running = store.workflow(id)?.ok_or("missing running workflow")?;
    assert!(running.generation > bound.generation);
    let stop = TaskBatch {
        expected_generation: running.generation,
        changes: vec![TaskChange::Stop {
            task: allocated(&receipt, "consume")?,
        }],
    };
    let stopped = control.edit(&actor, "stop", id, stop.clone())?;
    assert_eq!(checked(&store, id)?, consumer);
    runtime.execute(start)?;
    assert_eq!(executor.entry_count(), 1);
    assert_eq!(control.edit(&actor, "stop", id, stop)?, stopped);
    let unmet = checked(&store, id)?;
    assert_eq!(
        (unmet.rows, unmet.edges, unmet.checks, unmet.reservations),
        (1, 0, 1, 0)
    );
    assert!(unmet.bytes > 0 && unmet.bytes < consumer.bytes);
    Ok(())
}

#[test]
fn each_dimension_refuses_the_whole_definition_batch_before_publication() -> TestResult {
    let actor = context()?;
    let defaults = WorkflowLoad::DEFAULT_LIMITS;
    for (limits, expected) in [
        (
            WorkflowLoad {
                rows: 2,
                ..defaults
            },
            "workflow.active.rows",
        ),
        (
            WorkflowLoad {
                edges: 1,
                ..defaults
            },
            "workflow.active.edges",
        ),
        (
            WorkflowLoad {
                checks: 7,
                ..defaults
            },
            "workflow.active.checks",
        ),
        (
            WorkflowLoad {
                reservations: 1,
                ..defaults
            },
            "workflow.active.reservations",
        ),
        (
            WorkflowLoad {
                bytes: 1,
                ..defaults
            },
            "workflow.active.bytes",
        ),
    ] {
        let root = tempfile::tempdir()?;
        let ((runtime, _, control, store), _) = open(root.path(), limits)?;
        let before = store.workflow_storage_usage()?;
        assert!(
            matches!(
                control.create(&actor, "initial", joined()?),
                Err(ControlError::Runtime(RuntimeError::Persistence(PersistenceError::Bounds { location, .. }))) if location == expected
            ),
            "{expected}"
        );
        assert_eq!(store.workflow_storage_usage()?, before);
        assert!(
            store
                .workflow_receipt(actor.actor().as_str(), "initial")?
                .is_none()
        );
        assert!(runtime.tick(1)?.is_empty());
    }
    Ok(())
}

#[test]
fn same_definition_revision_charges_the_retained_version_until_removal() -> TestResult {
    let root = tempfile::tempdir()?;
    let actor = context()?;
    let (created, limits) = {
        let ((_, _, control, store), _) = open(root.path(), WorkflowLoad::DEFAULT_LIMITS)?;
        let created = control.create(&actor, "initial", request()?)?;
        let bytes = checked(&store, &created.workflow)?.bytes;
        (
            created,
            WorkflowLoad {
                bytes,
                ..WorkflowLoad::DEFAULT_LIMITS
            },
        )
    };
    let id = &created.workflow;
    let task = allocated(&created, "inspect")?;
    let edit = TaskBatch {
        expected_generation: created.generation,
        changes: vec![TaskChange::Revise {
            task: task.clone(),
            expected_version: 1,
            definition: initial()?.1,
        }],
    };
    {
        let ((_, _, control, store), _) = open(root.path(), limits)?;
        let before = store.workflow_storage_usage()?;
        assert!(matches!(
            control.edit(&actor, "version", id, edit.clone()),
            Err(ControlError::Runtime(RuntimeError::Persistence(
                PersistenceError::Bounds {
                    location: "workflow.active.bytes",
                    ..
                }
            )))
        ));
        assert_eq!(store.workflow_storage_usage()?, before);
        assert!(
            store
                .workflow_receipt(actor.actor().as_str(), "version")?
                .is_none()
        );
    }
    let ((_, _, control, store), _) = open(root.path(), WorkflowLoad::DEFAULT_LIMITS)?;
    let revised = control.edit(&actor, "version", id, edit)?;
    assert!(checked(&store, id)?.bytes > limits.bytes);
    let removed = control.edit(
        &actor,
        "remove",
        id,
        TaskBatch {
            expected_generation: revised.generation,
            changes: vec![
                TaskChange::Remove {
                    task,
                    expected_version: 2,
                },
                TaskChange::Wait {
                    question: "Keep waiting?".into(),
                },
            ],
        },
    )?;
    let held = checked(&store, id)?;
    assert_eq!(
        (held.rows, held.edges, held.checks, held.reservations),
        (1, 0, 0, 0)
    );
    assert!(held.bytes > 0);
    control.edit(
        &actor,
        "resume",
        id,
        TaskBatch {
            expected_generation: removed.generation,
            changes: vec![TaskChange::Resume {
                pause_generation: removed.generation,
            }],
        },
    )?;
    assert_eq!(checked(&store, id)?, WorkflowLoad::default());
    Ok(())
}

#[test]
fn load_is_bound_to_the_index_before_selecting_tasks() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, _, control, store), faults) = open(root.path(), WorkflowLoad::DEFAULT_LIMITS)?;
    let id = control.create(&context()?, "initial", joined()?)?.workflow;
    let mut stale = next_commit(&store, &id)?;
    stale.snapshot.load.as_mut().ok_or("missing charges")?.edges -= 1;
    store.commit_workflow(stale)?;
    let damaged = store.workflow(&id)?.ok_or("missing workflow")?;
    assert!(WorkflowRecord::verify_import(store.as_ref(), damaged.clone()).is_err());
    assert!(runtime.workflow(&id).is_err());
    faults.take_reads()?;
    let selection = milkdrift_runtime::TaskSelection::Page {
        after: None,
        limit: 1,
    };
    assert!(matches!(
        runtime.task_window(&id, selection),
        Err(RuntimeError::InvalidHistory(_))
    ));
    assert!(matches!(
        runtime.tick_due(1),
        Err(RuntimeError::InvalidHistory(_))
    ));
    assert!(faults.take_reads()?.is_empty());
    assert_eq!(store.workflow(&id)?, Some(damaged));
    Ok(())
}

#[test]
fn physical_36_verifies_the_old_index_and_credits_even_without_wake_hints() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((_, _, control, store), _) = open(root.path(), WorkflowLoad::DEFAULT_LIMITS)?;
    let id = control.create(&context()?, "initial", request()?)?.workflow;
    let current = super::before_steering(store.workflow(&id)?.ok_or("missing workflow")?)?;
    let queued = current
        .work_index
        .as_ref()
        .and_then(|index| index.pointer("/0/live/task-tests-task-1"))
        .ok_or("missing task")?;
    let reserved = queued
        .pointer("/stage/queued/reserved")
        .and_then(serde_json::Value::as_u64)
        .ok_or("missing queued reservation")?;
    // Physical 36 hashed the Rust field order. The old task had no load
    // entry. Its smaller representation left that many more bytes free
    // for a future retry in the existing scheduling reservation.
    let old = r#"{"live":{"task-tests-task-1":{"stage":{"queued":{"version":1,"required":true,"reserved":BYTES,"readiness":[{"supplied":["manifest",true]}]}}}},"settled":{"count":0,"non_stopped":false,"lineages":{}},"pending":[]}"#
        .replace("BYTES", &reserved.to_string());
    let digest = blake3::hash(format!(r#"["{id}",1,{old}]"#).as_bytes()).to_string();
    let prior = serde_json::from_str::<serde_json::Value>(&old)?;
    let previous = prior
        .pointer("/live/task-tests-task-1")
        .ok_or("missing prior task")?;
    let additional =
        u64::try_from(serde_json::to_vec(queued)?.len() - serde_json::to_vec(previous)?.len())?;
    assert!(additional > 0);
    for keep_wakes in [true, false] {
        let mut source = current.clone();
        source.load = None;
        source.work_index = Some(serde_json::json!([prior, digest]));
        if !keep_wakes {
            let before = serde_json::to_vec(&source.activity)?.len();
            source.activity.wakes = None;
            source.reserved_bytes +=
                2 * u64::try_from(before - serde_json::to_vec(&source.activity)?.len())?;
        }
        // The current owner also reserves a proof for this live root.
        source.reserved_bytes += additional;
        source.reserved_bytes -= 512;
        let result = WorkflowRecord::upgrade_work_index(store.as_ref(), source.clone(), 36)?;
        assert_eq!(result.previous, source.work_index);
        assert_eq!(
            result.reserved_bytes + additional,
            source.reserved_bytes + 512
        );
        assert_eq!(result.reserved_receipts, source.reserved_receipts);
        assert_eq!(result.work_index, current.work_index);
        assert_eq!(Some(result.load), current.load);
        assert!(WorkflowRecord::upgrade_work_index(store.as_ref(), source.clone(), 35).is_err());
        source.reserved_bytes -= 1;
        assert!(WorkflowRecord::upgrade_work_index(store.as_ref(), source.clone(), 36).is_err());
        source.reserved_bytes += 1;
        source.work_index = current.work_index.clone();
        assert!(WorkflowRecord::upgrade_work_index(store.as_ref(), source, 36).is_err());
    }
    Ok(())
}
