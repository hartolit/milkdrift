//! Observe every task row fetched by an input edit, including page reads.
use super::super::{RevocableAuthority, TestResult, context, read_faults::fixture, request};
use super::{bind, text};
use milkdrift_blueprint::{NewTask, TaskBatch, TaskChange, TaskId, TaskInputBinding};
use milkdrift_control::ControlError;
use milkdrift_persistence::{WorkflowCommandReceipt, WorkflowReader, WorkflowStore};
use milkdrift_runtime::{ManualClock, RuntimeError, WorkflowRecord};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

fn allocated(receipt: &WorkflowCommandReceipt) -> TestResult<BTreeMap<String, TaskId>> {
    let aliases = receipt
        .acceptance
        .result
        .get("aliases")
        .ok_or("missing aliases")?;
    Ok(serde_json::from_value(aliases.clone())?)
}

fn supplied(name: &str, optional: bool) -> TaskInputBinding {
    TaskInputBinding::Supplied {
        name: name.into(),
        optional,
    }
}

#[test]
fn first_supply_checks_open_attempts_and_only_the_consumers_of_new_names() -> TestResult {
    let root = tempfile::tempdir()?;
    let authority = Arc::new(RevocableAuthority(AtomicBool::new(false)));
    let ((runtime, _, control, store), faults) = fixture(
        root.path(),
        authority.clone(),
        Arc::new(ManualClock::new(1_000)),
        4,
    )?;
    let actor = context()?;
    let mut create = request()?;
    let initial = create.tasks.first_mut().ok_or("missing task")?;
    initial
        .definition
        .inputs
        .insert("copy".into(), supplied("manifest", true));
    initial
        .definition
        .inputs
        .insert("notes".into(), supplied("notes", true));
    let mut other = initial.definition.clone();
    create.tasks.push(NewTask {
        alias: TaskId::new("removed")?,
        definition: other.clone(),
    });
    for (alias, inputs) in [
        (
            "stopped",
            BTreeMap::from([("extra".into(), supplied("notes", true))]),
        ),
        (
            "unrelated",
            BTreeMap::from([("later".into(), supplied("later", false))]),
        ),
        ("ready", BTreeMap::new()),
    ] {
        other.inputs = inputs;
        create.tasks.push(NewTask {
            alias: TaskId::new(alias)?,
            definition: other.clone(),
        });
    }
    let created = control.create(&actor, "initial", create)?;
    let id = &created.workflow;
    let mut tasks = allocated(&created)?;
    let consumer = tasks.remove("inspect").ok_or("missing consumer")?;
    let stopped = tasks.remove("stopped").ok_or("missing stopped task")?;
    let open = tasks.remove("ready").ok_or("missing independent task")?;
    control.edit(
        &actor,
        "withdraw",
        id,
        TaskBatch {
            expected_generation: created.generation,
            changes: vec![
                TaskChange::Stop {
                    task: stopped.clone(),
                },
                TaskChange::Remove {
                    task: tasks.remove("removed").ok_or("missing removed task")?,
                    expected_version: 1,
                },
            ],
        },
    )?;
    let start = runtime.tick(1)?.pop().ok_or("independent start absent")?;
    assert_eq!(start.node().as_str(), open.as_str());
    let before = runtime.workflow(id)?.ok_or("missing workflow")?;
    let usage = store.workflow_storage_usage()?;
    let batch = TaskBatch {
        expected_generation: before.generation,
        changes: vec![bind("manifest", text("abc")), bind("notes", text("note"))],
    };
    faults.take_reads()?;
    authority.0.store(true, Ordering::SeqCst);
    assert!(matches!(
        control.edit(&actor, "first", id, batch.clone()),
        Err(ControlError::AuthorizationDenied { .. })
    ));
    authority.0.store(false, Ordering::SeqCst);
    assert!(faults.take_reads()?.is_empty());
    assert_eq!(store.workflow_storage_usage()?, usage);
    let receipt = control.edit(&actor, "first", id, batch.clone())?;
    assert_eq!(
        faults.take_reads()?,
        BTreeMap::from([(open, 1), (consumer.clone(), 1), (stopped.clone(), 1)])
    );
    let after = runtime.workflow(id)?.ok_or("missing workflow")?;
    assert_eq!(after.tasks, before.tasks);
    let charged = store.workflow_storage_usage()?;
    faults.take_reads()?;
    assert_eq!(control.edit(&actor, "first", id, batch.clone())?, receipt);
    assert!(matches!(
        control.edit(&actor, "stale", id, batch),
        Err(ControlError::Runtime(RuntimeError::InvalidTransition(_)))
    ));
    assert!(faults.take_reads()?.is_empty());
    assert_eq!(store.workflow_storage_usage()?, charged);

    // Both slots still count when the second one is optional. Only the
    // final size matters, including escapes. No earlier start uses a new value.
    let change = |last: &str| TaskBatch {
        expected_generation: receipt.generation,
        changes: vec![
            bind("manifest", text(&"\0".repeat(2200))),
            bind("manifest", text(last)),
        ],
    };
    let refused = control.edit(&actor, "growth", id, change(&"\0".repeat(2100)));
    assert!(matches!(
        refused,
        Err(ControlError::Runtime(RuntimeError::InvalidCommand(message))) if message.contains("24 KiB")
    ));
    assert_eq!(
        faults.take_reads()?,
        BTreeMap::from([(consumer.clone(), 1)])
    );
    assert_eq!(store.workflow_storage_usage()?, charged);
    assert!(
        store
            .workflow_receipt(actor.actor().as_str(), "growth")?
            .is_none()
    );
    control.edit(&actor, "growth", id, change("longer"))?;
    assert_eq!(
        faults.take_reads()?,
        BTreeMap::from([(consumer.clone(), 1)])
    );
    let next = runtime
        .tick(1)?
        .pop()
        .ok_or("new input did not wake the task")?;
    assert_eq!(next.node().as_str(), consumer.as_str());
    let frozen = runtime.workflow(id)?.ok_or("missing workflow")?;
    let capture = frozen
        .tasks
        .get(&consumer)
        .and_then(|task| task.frozen.as_ref())
        .ok_or("missing start")?;
    assert_eq!(capture.inputs.get("manifest"), Some(&text("longer")));
    assert_eq!(capture.inputs.get("copy"), Some(&text("longer")));
    faults.take_reads()?;
    control.edit(
        &actor,
        "after-start",
        id,
        TaskBatch {
            expected_generation: frozen.generation,
            changes: vec![
                bind("notes", text("larger notes")),
                bind("manifest", text("new value")),
            ],
        },
    )?;
    assert_eq!(faults.take_reads()?, BTreeMap::from([(stopped, 1)]));
    let replaced = runtime.workflow(id)?.ok_or("missing workflow")?;
    assert_eq!(replaced.tasks, frozen.tasks);
    WorkflowRecord::verify_import(
        store.as_ref(),
        store.workflow(id)?.ok_or("missing snapshot")?,
    )?;
    Ok(())
}

#[test]
fn first_supply_installs_an_outstanding_policy_hold_beside_a_pause() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, _, control, store), faults) = fixture(
        root.path(),
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        Arc::new(ManualClock::new(1_000)),
        1,
    )?;
    let actor = context()?;
    let mut create = request()?;
    let mut ready = create.tasks.first().ok_or("missing task")?.clone();
    ready.alias = TaskId::new("other")?;
    ready.definition.inputs.clear();
    create.tasks.push(ready);
    let id = control.create(&actor, "initial", create)?.workflow;
    let start = runtime.tick(1)?.pop().ok_or("missing start")?;
    let open = TaskId::new(start.node().as_str())?;
    let running = store.workflow(&id)?.ok_or("missing snapshot")?;
    control.edit(
        &actor,
        "pause",
        &id,
        TaskBatch {
            expected_generation: running.generation,
            changes: vec![TaskChange::Wait {
                question: "Review?".into(),
            }],
        },
    )?;
    let before = runtime.workflow(&id)?.ok_or("missing workflow")?;
    assert!(before.pause.is_some());
    assert!(before.wait_question.is_none());
    // Simulate the policy observation at cutover. No accepted input proves
    // the current owner has already enforced this limit.
    let mut snapshot = store.workflow(&id)?.ok_or("missing snapshot")?;
    assert!(snapshot.input_heads.is_empty());
    *snapshot
        .document
        .get_mut("rejected_responses")
        .ok_or("missing rejection count")? = before.limits.rejected_responses.into();
    faults.next_document(snapshot.document)?;
    control.edit(
        &actor,
        "first",
        &id,
        TaskBatch {
            expected_generation: before.generation,
            changes: vec![bind("manifest", text("supplied"))],
        },
    )?;
    let held = runtime.workflow(&id)?.ok_or("missing workflow")?;
    assert_eq!(held.pause, before.pause);
    assert!(
        held.wait_question
            .as_deref()
            .is_some_and(|reason| reason.contains("allowance exhausted"))
    );
    assert!(
        held.tasks
            .get(&open)
            .ok_or("missing open attempt")?
            .stop_requested
    );
    assert_eq!(held.inputs.get("manifest"), Some(&text("supplied")));
    assert_eq!(held.active_execution_ms, before.active_execution_ms);
    assert_eq!(held.committed_allowance, before.committed_allowance);
    WorkflowRecord::verify_import(
        store.as_ref(),
        store.workflow(&id)?.ok_or("missing snapshot")?,
    )?;
    Ok(())
}

#[test]
fn malformed_reverse_pages_cannot_change_an_input_or_consume_a_receipt() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((_, _, control, store), faults) = fixture(
        root.path(),
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        Arc::new(ManualClock::new(1_000)),
        1,
    )?;
    let actor = context()?;
    let mut create = request()?;
    create.inputs.insert("manifest".into(), text("x"));
    let mut other = create.tasks.first().ok_or("missing task")?.clone();
    other.alias = TaskId::new("other")?;
    other.definition.inputs.clear();
    create.tasks.push(other);
    let created = control.create(&actor, "initial", create)?;
    let id = &created.workflow;
    let mut tasks = allocated(&created)?;
    let first = tasks.remove("inspect").ok_or("missing consumer")?;
    let second = tasks.remove("other").ok_or("missing neighbor")?;
    let saved = store.workflow(id)?;
    let usage = store.workflow_storage_usage()?;
    let batch = TaskBatch {
        expected_generation: created.generation,
        changes: vec![bind("manifest", text("larger"))],
    };
    for page in [
        vec![first.clone(); 201],
        vec![first.clone(), first.clone()],
        vec![second.clone(), first],
        vec![second],
        vec![TaskId::new("missing")?],
    ] {
        faults.next_dependents(page)?;
        assert!(matches!(
            control.edit(&actor, "grow", id, batch.clone()),
            Err(ControlError::Runtime(RuntimeError::InvalidHistory(_)))
        ));
        assert_eq!(store.workflow(id)?, saved);
        assert_eq!(store.workflow_storage_usage()?, usage);
        assert!(
            store
                .workflow_receipt(actor.actor().as_str(), "grow")?
                .is_none()
        );
    }
    control.edit(&actor, "grow", id, batch)?;
    Ok(())
}

#[test]
fn supplied_validation_follows_the_cursor_past_two_hundred_consumers() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((_, _, control, store), faults) = fixture(
        root.path(),
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        Arc::new(ManualClock::new(1_000)),
        1,
    )?;
    let actor = context()?;
    let mut create = request()?;
    let template = create
        .tasks
        .first()
        .ok_or("missing task")?
        .definition
        .clone();
    for i in 1..32 {
        create.tasks.push(NewTask {
            alias: TaskId::new(format!("initial-{i}"))?,
            definition: template.clone(),
        });
    }
    let mut added = control.create(&actor, "initial", create)?;
    let id = added.workflow.clone();
    let mut expected = BTreeMap::new();
    // Keep a small number of reservations open. A stop leaves an accepted,
    // unstarted definition subject to the supplied size check.
    for group in 1..=6 {
        let prior = allocated(&added)?;
        expected.extend(prior.values().cloned().map(|id| (id, 1)));
        let stopped = control.edit(
            &actor,
            &format!("stop-{group}"),
            &id,
            TaskBatch {
                expected_generation: added.generation,
                changes: prior
                    .into_values()
                    .map(|task| TaskChange::Stop { task })
                    .collect(),
            },
        )?;
        let mut changes = Vec::new();
        for i in 0..32 {
            changes.push(TaskChange::Add {
                alias: TaskId::new(format!("group-{group}-{i}"))?,
                definition: template.clone(),
            });
        }
        added = control.edit(
            &actor,
            &format!("add-{group}"),
            &id,
            TaskBatch {
                expected_generation: stopped.generation,
                changes,
            },
        )?;
    }
    expected.extend(allocated(&added)?.into_values().map(|id| (id, 1)));
    assert_eq!(expected.len(), 224);
    faults.take_reads()?;
    control.edit(
        &actor,
        "first",
        &id,
        TaskBatch {
            expected_generation: added.generation,
            changes: vec![bind("manifest", text("fits"))],
        },
    )?;
    assert_eq!(faults.take_reads()?, expected);
    WorkflowRecord::verify_import(
        store.as_ref(),
        store.workflow(&id)?.ok_or("missing snapshot")?,
    )?;
    Ok(())
}
