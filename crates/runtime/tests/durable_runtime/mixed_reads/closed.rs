//! A guarded edit can restore the selected root's earlier spending without
//! reading all its siblings or the unrelated roots in the same workflow.
use super::{
    AtomicBool, ControlError, ManualClock, Ordering, PersistenceError, RevocableAuthority,
    RuntimeError, TaskBatch, TaskChange, TaskId, TestResult, WorkflowReader, WorkflowRecord,
    WorkflowState, WorkflowStore, add, allocated, check_failure_limit, context, correction,
    fixture, initial, named, open, report, verify,
};
use std::{collections::BTreeMap, sync::Arc};

#[test]
fn physical_37_rebuilds_explicit_zero_and_checks_the_old_load_and_failure_count() -> TestResult {
    let root = tempfile::tempdir()?;
    let authority = Arc::new(RevocableAuthority(AtomicBool::new(false)));
    let ((runtime, _, control, store), faults) = fixture(
        root.path(),
        authority.clone(),
        Arc::new(ManualClock::new(1_000)),
        4,
    )?;
    let actor = context()?;
    let (mut create, mut waiting) = initial()?;
    let first = create.tasks.first_mut().ok_or("missing first task")?;
    first.definition.inputs.clear();
    first.definition.required = false;
    waiting.required = false;
    create.tasks.push(named("withdraw", waiting)?);
    let accepted = control.create(&actor, "initial", create)?;
    let id = &accepted.workflow;
    let original = allocated(&accepted, "inspect")?;
    let stopped = allocated(&accepted, "withdraw")?;
    let stop = control.edit(
        &actor,
        "stop",
        id,
        TaskBatch {
            expected_generation: accepted.generation,
            changes: vec![TaskChange::Stop {
                task: stopped.clone(),
            }],
        },
    )?;
    authority.0.store(true, Ordering::SeqCst);
    assert!(runtime.tick_due(1)?.is_empty());
    let current = super::super::before_steering(store.workflow(id)?.ok_or("missing workflow")?)?;
    let load = current.load.ok_or("missing load")?;
    assert_eq!(load, Default::default());
    // The source hashed this field order together with its load. Recompute
    // a matching digest even for incorrect totals to exercise the separate
    // comparison with the actual tasks.
    let source = |failures: u32, charge| -> TestResult<_> {
        let mut snapshot = current.clone();
        let old = r#"{"live":{},"settled":{"count":2,"non_stopped":true,"lineages":{"ORIGIN":{"failures":FAILED,"unmet":0}}},"pending":[]}"#
            .replace("ORIGIN", original.as_str())
            .replace("FAILED", &failures.to_string());
        let digest = blake3::hash(
            format!(
                r#"["{id}",{},{old},{}]"#,
                stop.generation,
                serde_json::to_string(&charge)?
            )
            .as_bytes(),
        )
        .to_string();
        let prior = serde_json::from_str::<serde_json::Value>(&old)?;
        snapshot.work_index = Some(serde_json::json!([prior, digest]));
        snapshot.load = Some(charge);
        Ok(snapshot)
    };
    let earlier = source(1, load)?;
    let result = WorkflowRecord::upgrade_work_index(store.as_ref(), earlier.clone(), 37)?;
    assert_eq!(result.previous, earlier.work_index);
    assert_eq!(result.work_index, current.work_index);
    assert_eq!(result.load, load);
    assert_eq!(
        result.closed_lineages,
        BTreeMap::from([(original.clone(), 1), (stopped, 0)])
    );
    let projected = WorkflowRecord::upgrade_work_index(faults.as_ref(), current.clone(), 38)?;
    assert_eq!(projected.closed_lineages, result.closed_lineages);
    assert_eq!(projected.previous, current.work_index);
    assert_eq!(projected.reserved_bytes, current.reserved_bytes);
    faults.hide_lineage(&original)?;
    assert!(WorkflowRecord::upgrade_work_index(faults.as_ref(), current.clone(), 38).is_err());
    let mut excess = load;
    excess.rows = 1;
    assert!(WorkflowRecord::upgrade_work_index(store.as_ref(), source(1, excess)?, 37).is_err());
    assert!(WorkflowRecord::upgrade_work_index(store.as_ref(), source(2, load)?, 37).is_err());
    assert!(WorkflowRecord::upgrade_work_index(store.as_ref(), earlier, 36).is_err());
    assert!(WorkflowRecord::upgrade_work_index(store.as_ref(), current, 37).is_err());
    Ok(())
}

#[test]
fn repeated_preparation_failures_leave_only_totals_in_the_active_index() -> TestResult {
    let root = tempfile::tempdir()?;
    let authority = Arc::new(RevocableAuthority(AtomicBool::new(false)));
    let ((runtime, executor, control, store), faults) = fixture(
        root.path(),
        authority.clone(),
        Arc::new(ManualClock::new(1_000)),
        4,
    )?;
    let actor = context()?;
    let (mut create, mut optional) = initial()?;
    optional.required = false;
    optional.inputs.clear();
    create.limits.corrective_failures = 1;
    let receipt = control.create(&actor, "initial", create)?;
    let id = &receipt.workflow;
    let mut generation = receipt.generation;
    let mut earlier = Vec::new();
    for batch in 0..4 {
        let changes = (0..16)
            .map(|n| Ok(add(TaskId::new(format!("item-{n}"))?, optional.clone())))
            .collect::<TestResult<_>>()?;
        let added = control.edit(
            &actor,
            &format!("more-{batch}"),
            id,
            TaskBatch {
                expected_generation: generation,
                changes,
            },
        )?;
        earlier.push(allocated(&added, "item-0")?);
        // All four candidates fail in one scheduling selection. Each save
        // must carry forward earlier closes without charging them twice.
        authority.0.store(true, Ordering::SeqCst);
        for _ in 0..4 {
            assert!(runtime.tick_due(4)?.is_empty());
        }
        authority.0.store(false, Ordering::SeqCst);
        let current = store.workflow(id)?.ok_or("missing workflow")?;
        generation = current.generation;
        let total = 16 * (batch + 1);
        assert_eq!(generation, added.generation + 16);
        let index = current.work_index.as_ref().ok_or("missing index")?;
        assert_eq!(
            index.pointer("/0/settled"),
            Some(&serde_json::json!({
                "count": total, "non_stopped": true, "closed_roots": total,
                "closed_failures": total, "lineages": {}
            }))
        );
        assert_eq!(current.activity.state, "blocked");
        assert!(current.activity.wait_question.is_none());
        assert!(faults.take_lineage_reads()?.is_empty());
    }
    assert_eq!(executor.entry_count(), 0);
    for task in earlier {
        assert_eq!(store.workflow_closed_lineage(id, generation, &task)?, 1);
    }
    verify(&store, id)?;
    let record = runtime.workflow(id)?.ok_or("missing workflow")?;
    assert_eq!(record.state, WorkflowState::Blocked);
    assert_eq!(faults.take_lineage_reads()?.len(), 64);
    Ok(())
}

#[test]
fn adopted_origin_reopens_through_its_successful_child_without_a_refund() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, executor, control, store), faults) = open(root.path())?;
    let actor = context()?;
    let (mut create, mut future) = initial()?;
    let first = create.tasks.first_mut().ok_or("missing task")?;
    first.definition.inputs.clear();
    let independent = first.definition.clone();
    let mut declaration = report();
    declaration.required = true;
    first
        .definition
        .outputs
        .insert("report".into(), declaration);
    let mut repair = first.definition.clone();
    repair.corrective_of = Some(first.alias.clone());
    create
        .tasks
        .extend([named("repair", repair)?, named("independent", independent)?]);
    let accepted = control.create(&actor, "initial", create)?;
    let id = &accepted.workflow;
    let original = allocated(&accepted, "inspect")?;
    let correction = allocated(&accepted, "repair")?;
    let other = allocated(&accepted, "independent")?;
    // The first task fails because the executor omitted its required report.
    let starts = runtime.tick(4)?;
    assert_eq!(starts.len(), 2);
    for start in starts {
        runtime.execute(start)?;
    }
    correction::output(&executor, "text/plain", 17)?;
    runtime.execute(runtime.tick(1)?.pop().ok_or("missing correction")?)?;
    let before = runtime.workflow(id)?.ok_or("missing workflow")?;
    let adopted = control.edit(
        &actor,
        "adopt",
        id,
        TaskBatch {
            expected_generation: before.generation,
            changes: vec![TaskChange::AdoptCorrection {
                task: original.clone(),
                correction: correction.clone(),
                redirects: Vec::new(),
            }],
        },
    )?;
    assert_eq!(
        store.workflow_closed_lineage(id, adopted.generation, &original)?,
        1
    );
    assert_eq!(
        store.workflow_closed_lineage(id, adopted.generation, &other)?,
        0
    );
    verify(&store, id)?;
    drop((runtime, control, store, faults));

    let ((runtime, _, control, store), faults) = open(root.path())?;
    runtime.recover()?;
    assert!(runtime.tick_due(1)?.is_empty());
    assert!(faults.take_lineage_reads()?.is_empty());
    let mut limits = before.limits;
    limits.corrective_failures = 1;
    future.corrective_of = Some(correction.clone());
    let batch = TaskBatch {
        expected_generation: adopted.generation,
        changes: vec![
            TaskChange::SetLimits { limits },
            add(TaskId::new("next")?, future),
        ],
    };
    let usage = store.workflow_storage_usage()?;
    faults.hide_lineage(&original)?;
    assert!(matches!(
        control.edit(&actor, "reopen", id, batch.clone()),
        Err(ControlError::Runtime(RuntimeError::Persistence(
            PersistenceError::Corruption(_)
        )))
    ));
    assert_eq!(
        faults.take_lineage_reads()?,
        std::slice::from_ref(&original)
    );
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert!(
        store
            .workflow_receipt(actor.actor().as_str(), "reopen")?
            .is_none()
    );
    let reopened = control.edit(&actor, "reopen", id, batch.clone())?;
    assert_eq!(control.edit(&actor, "reopen", id, batch)?, reopened);
    assert_eq!(
        faults.take_lineage_reads()?,
        std::slice::from_ref(&original)
    );
    assert!(
        store
            .workflow_closed_lineage(id, reopened.generation, &original)
            .is_err()
    );
    assert_eq!(
        store.workflow_closed_lineage(id, reopened.generation, &other)?,
        0
    );
    let held = runtime.workflow(id)?.ok_or("missing workflow")?;
    check_failure_limit(&held, &original, 1)?;
    assert_eq!(held.committed_allowance, before.committed_allowance);
    assert_eq!(held.tasks.get(&correction), before.tasks.get(&correction));
    verify(&store, id)?;
    faults.hide_lineage(&other)?;
    assert!(
        WorkflowRecord::verify_import(
            faults.as_ref(),
            store.workflow(id)?.ok_or("missing workflow")?
        )
        .is_err()
    );
    Ok(())
}
