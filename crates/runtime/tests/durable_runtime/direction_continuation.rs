//! Exercise renewal and the automatic queue through ordinary Control edits.
use super::super::{addition_reads::allocated, claim};
use super::{
    CAPABILITY, ManualClock, RevocableAuthority, TaskBatch, TaskChange, TaskControlService, TaskId,
    TestResult, WorkflowDecision, WorkflowId, WorkflowOperation, WorkflowStore, context, ready,
    replacement, runtime_and_store,
};
use milkdrift_authority::ActorRef;
use milkdrift_blueprint::{ProtectedCheck, WorkflowCreate, WorkflowRenewal};
use milkdrift_control::ActorAuthorityContext;
use milkdrift_persistence::WorkflowCommandReceipt;
use milkdrift_runtime::TaskSelection;
use std::sync::{Arc, atomic::AtomicBool};

const AFTER_RETENTION: u64 = 31 * 86_400 * 1_000;

fn optional() -> TestResult<WorkflowCreate> {
    let mut create = ready()?;
    create
        .tasks
        .first_mut()
        .ok_or("missing source")?
        .definition
        .required = false;
    Ok(create)
}

fn guide(
    control: &TaskControlService,
    key: &str,
    prior: &WorkflowCommandReceipt,
    decision: WorkflowDecision,
) -> TestResult<WorkflowCommandReceipt> {
    let actor = context()?;
    let review = control.preview_direction(&actor, &prior.workflow, prior.generation, &decision)?;
    Ok(control.edit(
        &actor,
        key,
        &prior.workflow,
        TaskBatch {
            expected_generation: prior.generation,
            changes: vec![TaskChange::Guide {
                decision,
                preview: review.proof,
            }],
        },
    )?)
}

fn enroll(
    control: &TaskControlService,
    prior: &WorkflowCommandReceipt,
) -> TestResult<WorkflowCommandReceipt> {
    guide(
        control,
        "enroll",
        prior,
        enrollment(vec![allocated(prior, "inspect")?], Vec::new()),
    )
}

fn enrollment(carry: Vec<TaskId>, checks: Vec<ProtectedCheck>) -> WorkflowDecision {
    WorkflowDecision::Enroll {
        objective: "Inspect both manifests".into(),
        reason: "Confirm the relevant dependencies".into(),
        operations: vec![WorkflowOperation {
            capability: CAPABILITY.into(),
            operation: "model.generate".into(),
            generation: 3,
            allow_tools: false,
            allow_writes: false,
        }],
        checks,
        carry,
    }
}

fn stop(
    control: &TaskControlService,
    id: &WorkflowId,
    generation: u64,
    task: TaskId,
) -> TestResult<WorkflowCommandReceipt> {
    Ok(control.edit(
        &context()?,
        "stop",
        id,
        TaskBatch {
            expected_generation: generation,
            changes: vec![TaskChange::Stop { task }],
        },
    )?)
}

#[test]
fn released_steering_pin() -> TestResult {
    for restart_before_release in [true, false] {
        let dir = tempfile::tempdir()?;
        let clock = Arc::new(ManualClock::new(1_000));
        let open = || {
            runtime_and_store(
                dir.path(),
                Arc::new(RevocableAuthority(AtomicBool::new(false))),
                clock.clone(),
                1,
            )
        };
        let (runtime, executor, control, store) = open()?;
        let created = control.create(&context()?, "create", optional()?)?;
        let id = &created.workflow;
        let task = allocated(&created, "inspect")?;
        let enrolled = enroll(&control, &created)?;
        let carried = guide(
            &control,
            "carry",
            &enrolled,
            replacement(vec![task.clone()]),
        )?;
        let stopped = stop(&control, id, carried.generation, task.clone())?;
        clock.advance(AFTER_RETENTION)?;
        assert!(runtime.process_expiry()?);
        assert!(store.next_workflow_expiry()?.is_none());
        assert!(!runtime.collect_workflow_task(id, stopped.generation, &task)?);
        let release = |control: &TaskControlService| {
            guide(control, "release", &stopped, replacement(Vec::new()))
        };
        if !restart_before_release {
            release(&control)?;
        }
        drop((runtime, executor, control, store));
        let (runtime, _, control, store) = open()?;
        runtime.recover()?;
        if restart_before_release {
            assert!(!runtime.process_expiry()?);
            release(&control)?;
        }
        assert!(
            runtime.process_expiry()?,
            "a released settlement must become due again"
        );
        assert!(!runtime.process_expiry()?);
        let snapshot = store.workflow(id)?.ok_or("workflow absent")?;
        assert_eq!(snapshot.activity.task_count, 0);
        assert_eq!(snapshot.activity.expired_tasks, 1);
    }
    Ok(())
}

#[test]
fn steered_growth() -> TestResult {
    compare_growth(true)
}

#[test]
fn plain_growth() -> TestResult {
    compare_growth(false)
}

fn compare_growth(steered: bool) -> TestResult {
    let dir = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let (runtime, _, control, store) = runtime_and_store(
        dir.path(),
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        clock.clone(),
        1,
    )?;
    let mut create = optional()?;
    create.limits.tasks = 4096;
    let definition = create
        .tasks
        .first()
        .ok_or("missing source")?
        .definition
        .clone();
    let actor = context()?;
    let created = control.create(&actor, "initial", create)?;
    let id = &created.workflow;
    let initial = allocated(&created, "inspect")?;
    let generation = if steered {
        enroll(&control, &created)?.generation
    } else {
        created.generation
    };
    let stopped = stop(&control, id, generation, initial.clone())?;
    clock.advance(AFTER_RETENTION)?;
    assert!(runtime.collect_workflow_task(id, stopped.generation, &initial)?);
    let mut generation = store.workflow(id)?.ok_or("workflow absent")?.generation;
    let additions = (0..32)
        .map(|i| {
            Ok(TaskChange::Add {
                alias: TaskId::new(format!("alias{i}"))?,
                definition: definition.clone(),
            })
        })
        .collect::<TestResult<Vec<_>>>()?;
    for batch in 0..128 {
        let width = if batch == 127 { 31 } else { 32 };
        let added = control.edit(
            &actor,
            &format!("add{batch}"),
            id,
            TaskBatch {
                expected_generation: generation,
                changes: additions.iter().take(width).cloned().collect(),
            },
        )?;
        let changes = (0..width)
            .map(|i| {
                Ok(TaskChange::Stop {
                    task: allocated(&added, &format!("alias{i}"))?,
                })
            })
            .collect::<TestResult<Vec<_>>>()?;
        generation = control
            .edit(
                &actor,
                &format!("stop{batch}"),
                id,
                TaskBatch {
                    expected_generation: added.generation,
                    changes,
                },
            )?
            .generation;
    }
    assert_eq!(store.workflow_storage_usage()?.active.rows, 0);
    let approver = ActorAuthorityContext::new(ActorRef::new("human:approver")?, claim()?);
    let renewed = control.edit(
        &approver,
        "renew",
        id,
        TaskBatch {
            expected_generation: generation,
            changes: vec![TaskChange::Renew {
                renewal: WorkflowRenewal {
                    grant: None,
                    expected_account: 1,
                    tasks: 4096,
                    model_batches: 0,
                    active_execution_ms: 0,
                    currency: None,
                    reason: "Continue the same investigation".into(),
                },
            }],
        },
    )?;
    assert_eq!(
        renewed
            .acceptance
            .result
            .pointer("/renewal/after/tasks")
            .and_then(serde_json::Value::as_u64),
        Some(8192)
    );
    let admitted = control.edit(
        &actor,
        "one-more",
        id,
        TaskBatch {
            expected_generation: renewed.generation,
            changes: additions.into_iter().take(1).collect(),
        },
    )?;
    let task = allocated(&admitted, "alias0")?;
    let window = runtime
        .task_window(id, TaskSelection::One(&task))?
        .ok_or("missing work")?;
    assert_eq!(window.admitted_tasks, 4097);
    assert!(window.tasks.contains_key(&task));
    Ok(())
}

#[test]
fn releasing_carry_leaves_dissent_protected_until_its_own_release() -> TestResult {
    let dir = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let (runtime, _, control, store) = runtime_and_store(
        dir.path(),
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        clock.clone(),
        1,
    )?;
    let created = control.create(&context()?, "initial", optional()?)?;
    let id = &created.workflow;
    let task = allocated(&created, "inspect")?;
    enroll(&control, &created)?;
    runtime.execute(runtime.tick_due(1)?.pop().ok_or("missing producer")?)?;
    let continued = control.edit(
        &context()?,
        "continue",
        id,
        TaskBatch {
            expected_generation: store.workflow(id)?.ok_or("workflow")?.generation,
            changes: vec![TaskChange::Continue],
        },
    )?;
    let challenge = |carry| WorkflowDecision::Redirect {
        objective: "Investigate the unexpected measurement".into(),
        reason: "First result contradicts the premise".into(),
        carry,
        dissent: Some(task.clone()),
    };
    let both = guide(&control, "both", &continued, challenge(vec![task.clone()]))?;
    clock.advance(AFTER_RETENTION)?;
    assert!(runtime.process_expiry()?);
    let held = guide(&control, "keep-dissent", &both, challenge(Vec::new()))?;
    assert!(!runtime.process_expiry()?);
    assert!(!runtime.collect_workflow_task(id, held.generation, &task)?);
    let sample = || runtime.preview_workflow_retention(Some(30 * 86_400));
    assert_eq!(sample()?.protected_tasks, 1);
    guide(&control, "release", &held, replacement(Vec::new()))?;
    assert_eq!(sample()?.eligible_tasks, 1);
    assert!(runtime.process_expiry()?);
    assert!(!runtime.process_expiry()?);
    assert_eq!(
        store
            .workflow(id)?
            .ok_or("workflow")?
            .activity
            .expired_tasks,
        1
    );
    Ok(())
}

#[test]
fn removing_the_check_releases_a_stopped_verifier() -> TestResult {
    use milkdrift_blueprint::{TaskInputBinding, TaskOutputDeclaration};
    let dir = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let (runtime, _, control, store) = runtime_and_store(
        dir.path(),
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        clock.clone(),
        1,
    )?;
    let mut create = optional()?;
    let producer = create.tasks.first_mut().ok_or("producer")?;
    producer.definition.outputs.insert(
        "report".into(),
        TaskOutputDeclaration {
            required: true,
            media_type: Some("text/plain".into()),
            max_bytes: 32,
        },
    );
    let mut verifier = producer.clone();
    verifier.alias = TaskId::new("verify")?;
    verifier
        .definition
        .dependencies
        .insert(producer.alias.clone());
    verifier.definition.inputs.insert(
        "sample".into(),
        TaskInputBinding::TaskOutput {
            task: producer.alias.clone(),
            output: "report".into(),
            optional: false,
        },
    );
    create.tasks.push(verifier);
    let created = control.create(&context()?, "initial", create)?;
    let id = &created.workflow;
    let task = allocated(&created, "verify")?;
    let check = ProtectedCheck {
        name: "verified".into(),
        verifier: task.clone(),
        output: "report".into(),
        positive: "pass".into(),
        owner_approval: true,
    };
    let carry = vec![allocated(&created, "inspect")?, task.clone()];
    let direction = guide(&control, "enroll", &created, enrollment(carry, vec![check]))?;
    let stopped = stop(&control, id, direction.generation, task.clone())?;
    clock.advance(AFTER_RETENTION)?;
    assert!(runtime.process_expiry()?);
    assert!(!runtime.process_expiry()?);
    assert!(!runtime.collect_workflow_task(id, stopped.generation, &task)?);
    guide(
        &control,
        "amend",
        &stopped,
        WorkflowDecision::Amend {
            checks: Vec::new(),
            reason: "This verdict is no longer required".into(),
        },
    )?;
    assert!(runtime.process_expiry()?);
    assert!(!runtime.process_expiry()?);
    assert_eq!(
        store
            .workflow(id)?
            .ok_or("workflow")?
            .activity
            .expired_tasks,
        1
    );
    Ok(())
}

#[test]
fn full_live_window_refuses_then_a_stop_makes_room_without_a_redirect() -> TestResult {
    use milkdrift_control::ControlError;
    use milkdrift_persistence::PersistenceError;
    use milkdrift_runtime::RuntimeError;
    let dir = tempfile::tempdir()?;
    let (runtime, _, control, store) = runtime_and_store(
        dir.path(),
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        Arc::new(ManualClock::new(1_000)),
        1,
    )?;
    let mut create = optional()?;
    create.limits.tasks = 4096;
    let definition = create.tasks.first().ok_or("task")?.definition.clone();
    let actor = context()?;
    let created = control.create(&actor, "initial", create)?;
    let id = &created.workflow;
    let task = allocated(&created, "inspect")?;
    let approved = enroll(&control, &created)?;
    let mut generation = approved.generation;
    let additions = (0..32)
        .map(|i| {
            Ok(TaskChange::Add {
                alias: TaskId::new(format!("alias{i}"))?,
                definition: definition.clone(),
            })
        })
        .collect::<TestResult<Vec<_>>>()?;
    let submit = |generation, width| {
        control.edit(
            &actor,
            &format!("fill-{generation}"),
            id,
            TaskBatch {
                expected_generation: generation,
                changes: additions.iter().take(width).cloned().collect(),
            },
        )
    };
    let mut live = 1u32;
    // The byte reservation for an unfinished task binds before 4,096.
    for width in [32, 1] {
        loop {
            match submit(generation, width) {
                Ok(receipt) => {
                    generation = receipt.generation;
                    live += u32::try_from(width)?;
                }
                Err(ControlError::Runtime(RuntimeError::Persistence(
                    PersistenceError::Bounds {
                        location: "workflow.storage.history_bytes",
                        reason,
                    },
                ))) => {
                    assert!(reason.contains("reservations"), "{reason}");
                    break;
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
    assert!(live > 32);
    assert_eq!(
        store.workflow(id)?.ok_or("workflow")?.generation,
        generation
    );
    let stopped = stop(&control, id, generation, task.clone())?;
    submit(stopped.generation, 1)?;
    let window = runtime
        .task_window(id, TaskSelection::One(&task))?
        .ok_or("workflow")?;
    assert_eq!(window.capacity.live_tasks, live);
    assert_eq!(window.admitted_tasks, u64::from(live) + 1);
    assert_eq!(
        window.steering.ok_or("direction")?.version,
        approved.generation
    );
    Ok(())
}

#[test]
fn only_the_selected_definition_proves_permission_to_use_a_settled_result() -> TestResult {
    use super::super::read_faults::fixture;
    use milkdrift_blueprint::{DependencyPredicate, TaskInputBinding};
    let root = tempfile::tempdir()?;
    let ((runtime, _, control, store), faults) = fixture(
        root.path(),
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        Arc::new(ManualClock::new(1_000)),
        1,
    )?;
    let actor = context()?;
    let mut create = optional()?;
    let mut sibling = create.tasks.first().ok_or("task")?.clone();
    sibling.alias = TaskId::new("other")?;
    let definition = sibling.definition.clone();
    create.tasks.push(sibling);
    let created = control.create(&actor, "initial", create)?;
    let id = &created.workflow;
    let original = allocated(&created, "inspect")?;
    let other = allocated(&created, "other")?;
    let enrolled = enroll(&control, &created)?;
    let execute = || -> TestResult {
        runtime.execute(runtime.tick_due(1)?.pop().ok_or("missing producer")?)?;
        Ok(())
    };
    execute()?;
    let submit = |key, source: &TaskId| -> TestResult<WorkflowCommandReceipt> {
        let mut linked = definition.clone();
        linked.dependencies.insert(source.clone());
        linked
            .dependency_predicates
            .insert(source.clone(), DependencyPredicate::Settled);
        linked.inputs.insert(
            "evidence".into(),
            TaskInputBinding::SettledOutcome {
                task: source.clone(),
            },
        );
        Ok(control.edit(
            &actor,
            key,
            id,
            TaskBatch {
                expected_generation: store.workflow(id)?.ok_or("workflow")?.generation,
                changes: vec![TaskChange::Add {
                    alias: TaskId::new("measure")?,
                    definition: linked,
                }],
            },
        )?)
    };
    faults.take_reads()?;
    let added = submit("use-initial", &original)?;
    assert!(!faults.take_reads()?.contains_key(&other));
    execute()?;
    let producer = allocated(&added, "measure")?;
    let window = runtime
        .task_window(id, TaskSelection::One(&producer))?
        .ok_or("workflow")?;
    let settled = window.tasks.get(&producer).ok_or("result")?;
    assert!(settled.effective_result().is_some());

    let mut missing = serde_json::to_value(settled)?;
    let proof = missing
        .as_object_mut()
        .ok_or("row")?
        .remove("directions")
        .ok_or("proof")?;
    assert_eq!(
        proof.get("1").and_then(serde_json::Value::as_u64),
        Some(enrolled.generation)
    );
    faults.replace_on_read(id, &serde_json::from_value(missing)?)?;
    assert!(submit("use-added", &producer).is_err());
    faults.clear()?;
    faults.take_reads()?;
    let final_task = submit("use-added", &producer)?;
    let reads = faults.take_reads()?;
    assert!(reads.contains_key(&producer));
    assert!(!reads.contains_key(&other));
    assert!(!reads.contains_key(&original));
    let redirect = guide(&control, "redirect", &final_task, replacement(Vec::new()))?;
    assert!(submit("late", &producer).is_err());
    assert!(runtime.tick_due(1)?.is_empty());
    let held = allocated(&final_task, "measure")?;
    let revise = TaskBatch {
        expected_generation: redirect.generation,
        changes: vec![TaskChange::Revise {
            task: held.clone(),
            expected_version: 1,
            definition,
        }],
    };
    let revised = control.edit(&actor, "revise", id, revise.clone())?;
    assert_eq!(control.edit(&actor, "revise", id, revise.clone())?, revised);
    assert!(control.edit(&actor, "stale", id, revise).is_err());
    let dispatch = runtime.tick_due(1)?.pop().ok_or("revised task")?;
    assert_eq!(dispatch.node().as_str(), held.as_str());
    runtime.execute(dispatch)?;
    let row = runtime.workflow(id)?.ok_or("workflow")?;
    let approved = row.steering.as_ref().ok_or("direction")?;
    assert!(approved.permits(row.tasks.get(&held).ok_or("revised task")?));
    assert!(!approved.permits(row.tasks.get(&producer).ok_or("old task")?));
    Ok(())
}

#[test]
fn an_inherited_permission_requires_the_exact_old_version_and_direction() -> TestResult {
    use milkdrift_runtime::{Steering, TaskRecord};
    use serde_json::json;
    let dir = tempfile::tempdir()?;
    let (runtime, _, control, _) = runtime_and_store(
        dir.path(),
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        Arc::new(ManualClock::new(1_000)),
        1,
    )?;
    let created = control.create(&context()?, "initial", optional()?)?;
    let enrolled = enroll(&control, &created)?;
    let row = runtime
        .workflow(&created.workflow)?
        .ok_or("missing workflow")?;
    let original = row.tasks.values().next().ok_or("missing initial task")?;
    let mut steering = serde_json::to_value(row.steering.ok_or("direction")?)?;
    let fields = steering.as_object_mut().ok_or("direction fields")?;
    fields.remove("survivors");
    fields.insert(
        "inherited".into(),
        json!(blake3::hash(&serde_json::to_vec(&[&original.id])?).to_string()),
    );
    let direction: Steering = serde_json::from_value(steering)?;
    assert!(!direction.permits(original));
    let mut task = serde_json::to_value(original)?;
    let proof = json!([original.version, enrolled.generation]);
    task.as_object_mut()
        .ok_or("task")?
        .insert("inherited_direction".into(), proof.clone());
    let bound: TaskRecord = serde_json::from_value(task)?;
    assert!(direction.permits(&bound));

    let mut definition = original.definition.clone();
    definition
        .instructions
        .push_str(" Check the revised manifest.");
    control.edit(
        &context()?,
        "revise",
        &created.workflow,
        TaskBatch {
            expected_generation: enrolled.generation,
            changes: vec![TaskChange::Revise {
                task: original.id.clone(),
                expected_version: original.version,
                definition,
            }],
        },
    )?;
    let revised = runtime.workflow(&created.workflow)?.ok_or("workflow")?;
    let mut updated = serde_json::to_value(revised.tasks.get(&original.id).ok_or("revised")?)?;
    let fields = updated.as_object_mut().ok_or("task")?;
    fields.insert("inherited_direction".into(), proof);
    assert!(direction.permits(&serde_json::from_value(updated.clone())?));
    updated.as_object_mut().ok_or("task")?.remove("directions");
    assert!(!direction.permits(&serde_json::from_value(updated)?));
    Ok(())
}
