//! Settled entries remain part of the task evidence through edits and restart.
//! Only the offline reader expects those entries in the workflow envelope.
use super::{
    InvocationAllowance, TestResult, context, correction::output, request, runtime_and_store,
};
use milkdrift_blueprint::{TaskBatch, TaskChange, TaskId, TaskOutputDeclaration};
use milkdrift_persistence::{LegacyWorkflowSnapshot, WorkflowStore};
use milkdrift_runtime::{ManualClock, TaskState, WorkflowRecord, WorkflowState};
use std::sync::Arc;

#[test]
fn adopting_a_correction_preserves_both_entries_without_reopening_either() -> TestResult {
    let root = tempfile::tempdir()?;
    let open = || {
        runtime_and_store(
            root.path(),
            Arc::new(InvocationAllowance(Some(8))),
            Arc::new(ManualClock::new(1_000)),
            1,
        )
    };
    let actor = context()?;
    let (id, accepted, batch, before, usage) = {
        let (runtime, executor, control, store) = open()?;
        let mut create = request()?;
        let original = &mut create.tasks.first_mut().ok_or("missing task")?.definition;
        original.inputs.clear();
        original.outputs.insert(
            "report".into(),
            TaskOutputDeclaration {
                required: true,
                media_type: None,
                max_bytes: 4096,
            },
        );
        let mut correction = original.clone();
        let id = control.create(&actor, "initial", create)?.workflow;
        // The default execution returns success but omits the required output.
        let first = runtime.tick(1)?.pop().ok_or("start absent")?;
        let failed = TaskId::new(first.node().as_str())?;
        runtime.execute(first)?;
        let saved = store.workflow(&id)?.ok_or("missing snapshot")?;
        assert!(saved.entered_invocations.is_empty());
        assert!(saved.open_outputs.is_empty());
        correction.corrective_of = Some(failed.clone());
        control.edit(
            &actor,
            "correct",
            &id,
            TaskBatch {
                expected_generation: saved.generation,
                changes: vec![TaskChange::Add {
                    alias: TaskId::new("repair")?,
                    definition: correction,
                }],
            },
        )?;
        output(&executor, "text/plain", 17)?;
        let second = runtime.tick(1)?.pop().ok_or("correction absent")?;
        let repaired = TaskId::new(second.node().as_str())?;
        runtime.execute(second)?;
        let prior = runtime.workflow(&id)?.ok_or("missing workflow")?;
        let batch = TaskBatch {
            expected_generation: prior.generation,
            changes: vec![
                TaskChange::AdoptCorrection {
                    task: failed.clone(),
                    correction: repaired.clone(),
                    redirects: Vec::new(),
                },
                TaskChange::Finish,
            ],
        };
        let accepted = control.edit(&actor, "adopt", &id, batch.clone())?;
        let record = runtime.workflow(&id)?.ok_or("missing workflow")?;
        let original = record.tasks.get(&failed).ok_or("failed task absent")?;
        assert_eq!(original.state, TaskState::Failed);
        assert_eq!(original.adopted_correction.as_ref(), Some(&repaired));
        assert_eq!(
            original.frozen,
            prior.tasks.get(&failed).ok_or("task absent")?.frozen
        );
        assert_eq!(record.tasks.get(&repaired), prior.tasks.get(&repaired));
        assert_eq!(record.state, WorkflowState::Completed);
        assert_eq!(record.committed_allowance.invocations, Some(2));
        assert_eq!(executor.entry_count(), 2);
        (id, accepted, batch, record, store.workflow_storage_usage()?)
    };
    let (runtime, executor, control, store) = open()?;
    runtime.recover()?;
    assert_eq!(control.edit(&actor, "adopt", &id, batch)?, accepted);
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert_eq!(runtime.workflow(&id)?.as_ref(), Some(&before));
    let saved = store.workflow(&id)?.ok_or("missing snapshot")?;
    assert!(saved.entered_invocations.is_empty());
    assert!(saved.open_outputs.is_empty());
    WorkflowRecord::verify_import(store.as_ref(), saved)?;
    assert!(runtime.tick(1)?.is_empty());
    assert_eq!(executor.entry_count(), 0);
    Ok(())
}

#[test]
fn historical_envelopes_must_prove_even_a_completed_invocation() -> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, _, control, store) = runtime_and_store(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1_000)),
        1,
    )?;
    let mut create = request()?;
    create
        .tasks
        .first_mut()
        .ok_or("missing task")?
        .definition
        .inputs
        .clear();
    let id = control.create(&context()?, "initial", create)?.workflow;
    let dispatch = runtime.tick(1)?.pop().ok_or("missing dispatch")?;
    let invocation = dispatch.request().invocation().clone();
    runtime.execute(dispatch)?;
    let record = runtime.workflow(&id)?.ok_or("missing workflow")?;
    let mut saved = store.workflow(&id)?.ok_or("missing snapshot")?;
    assert!(saved.entered_invocations.is_empty());
    let mut historical = super::before_steering(saved.clone())?;
    assert!(WorkflowRecord::upgrade_work_index(store.as_ref(), historical.clone(), 39).is_err());
    historical.entered_invocations.push(invocation.clone());
    let upgrade = WorkflowRecord::upgrade_work_index(store.as_ref(), historical, 39)?;
    assert_eq!(upgrade.previous, saved.work_index);
    assert_eq!(upgrade.work_index, saved.work_index);
    saved.entered_invocations.push(invocation.clone());
    assert!(WorkflowRecord::from_snapshot(store.as_ref(), saved.clone()).is_err());
    assert!(WorkflowRecord::verify_import(store.as_ref(), saved.clone()).is_err());

    let rows = serde_json::to_value(&*record.tasks)?;
    saved.work_index = None;
    saved.load = None;
    let fields = saved.document.as_object_mut().ok_or("metadata absent")?;
    fields
        .remove("recent_acceptances")
        .ok_or("missing acceptance history")?;
    fields.remove("account").ok_or("missing account")?;
    fields.insert("inputs".into(), serde_json::to_value(&record.inputs)?);
    fields.insert("schema_version".into(), 5.into());
    let tasks: std::collections::BTreeMap<TaskId, serde_json::Value> =
        serde_json::from_value(rows.clone())?;
    let addressed = WorkflowRecord::project_addressed(saved.clone(), tasks.clone())?;
    assert_eq!(
        addressed.snapshot.entered_invocations,
        std::slice::from_ref(&invocation)
    );
    saved.entered_invocations.clear();
    assert!(WorkflowRecord::project_addressed(saved.clone(), tasks).is_err());

    let fields = saved.document.as_object_mut().ok_or("metadata absent")?;
    fields.insert("tasks".into(), rows);
    fields.insert("schema_version".into(), 4.into());
    let mut embedded = LegacyWorkflowSnapshot {
        workflow: id,
        generation: saved.generation,
        title: saved.title,
        description: saved.description,
        owner_actor: saved.owner_actor,
        updated_at: saved.updated_at,
        document: saved.document,
        entered_invocations: Vec::new(),
        managed_executions: saved.managed_executions,
        artifact_capacity: 0,
        reserved_bytes: saved.reserved_bytes,
        reserved_receipts: saved.reserved_receipts,
    };
    assert!(WorkflowRecord::project_legacy(embedded.clone()).is_err());
    embedded.entered_invocations.push(invocation.clone());
    let projected = WorkflowRecord::project_legacy(embedded)?;
    assert_eq!(
        projected.snapshot.document.get("account"),
        Some(&serde_json::to_value(record.account)?)
    );
    assert_eq!(projected.snapshot.entered_invocations, [invocation]);
    Ok(())
}
