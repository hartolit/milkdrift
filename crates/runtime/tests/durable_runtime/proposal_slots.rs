//! Closing a proposal makes room for future work while keeping the original
//! task, the rejection and any accepted feedback charged to their accounts.
use super::super::task_reads::capacity;
use super::{
    ControlError, ModelAdmissionStatus, RuntimeError, TaskActionPolicy, TaskBatch, TaskChange,
    TaskId, TestResult, WorkflowReader, WorkflowRecord, WorkflowStore, batch, context,
    model_fixture, submission,
};
use std::collections::BTreeMap;

#[test]
fn feedback_and_manual_replacement_close_their_own_sources_without_refunds() -> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, control, store, faults) = model_fixture(root.path())?;
    let actor = context()?;
    let mut create = submission(1)?;
    create.limits.tasks = 11;
    create.limits.model_batches = 1;
    let planner = create.tasks.last_mut().ok_or("missing planner")?;
    let replacement = TaskChange::Add {
        alias: TaskId::new("replacement")?,
        definition: planner.definition.clone(),
    };
    planner.definition.actions = Some(TaskActionPolicy {
        automatic_repair: true,
        require_project_check: false,
    });
    let id = control.create(&actor, "initial", create)?.workflow;
    let planned = store.workflow_storage_usage()?.active;
    // Eight tasks still need their input and their required outcome.
    // The ninth needs a required outcome and room for one proposal.
    assert_eq!(
        (planned.rows, planned.checks, planned.reservations),
        (10, 18, 9)
    );
    runtime.execute(runtime.tick(1)?.pop().ok_or("missing planner start")?)?;
    let review = store.workflow_storage_usage()?.active;
    assert_eq!(
        (review.rows, review.checks, review.reservations),
        (10, 17, 8)
    );
    assert!(review.bytes < planned.bytes);

    // The controlled model finishes without a structured response. The
    // first pass rejects it and the second admits one ordinary feedback task.
    control.process_model_admissions(store.as_ref())?;
    let rejected = runtime
        .next_model_response(&id, None)?
        .ok_or("missing rejection")?;
    let source = rejected.task.id;
    assert_eq!(rejected.admission.status, ModelAdmissionStatus::Rejected);
    assert!(rejected.admission.repair_allowed);
    assert_eq!(store.workflow_storage_usage()?.active, review);
    faults.take_reads()?;
    control.process_model_admissions(store.as_ref())?;
    assert!(faults.take_reads()?.keys().eq([&source]));
    assert!(faults.take_decision_reads()?.is_empty());
    let repaired = runtime.workflow(&id)?.ok_or("missing workflow")?;
    assert_eq!(
        (repaired.admitted_tasks, repaired.admitted_model_batches),
        (10, 1)
    );
    let origin = repaired.admissions.get(&source).ok_or("missing origin")?;
    assert_eq!(origin.status, ModelAdmissionStatus::Repaired);
    let feedback = origin
        .aliases
        .get(&TaskId::new("feedback")?)
        .ok_or("missing feedback")?;
    let dispatch = runtime.tick(1)?.pop().ok_or("missing feedback start")?;
    assert_eq!(dispatch.node().as_str(), feedback.as_str());
    runtime.execute(dispatch)?;
    runtime.reject_model_batch(&id, feedback, "needs review", false)?;
    let held = store.workflow_header(&id)?.ok_or("missing workflow")?;
    assert_eq!(held.activity.model_admission_wait.as_ref(), Some(feedback));
    let window = capacity(&runtime, &id)?;
    assert_eq!((window.live_tasks, window.open_proposals), (8, 1));
    assert_eq!(window.missing_input, 8);
    control.edit(
        &actor,
        "continue",
        &id,
        batch(held.generation, TaskChange::Continue),
    )?;
    let resumed = runtime.workflow(&id)?.ok_or("missing workflow")?;
    assert!(resumed.wait_question.is_none() && resumed.model_admission_wait.is_none());
    assert_eq!(
        resumed
            .admissions
            .get(feedback)
            .ok_or("lost rejection")?
            .status,
        ModelAdmissionStatus::Rejected
    );
    assert!(runtime.next_model_response(&id, None)?.is_none());

    let edit = TaskBatch {
        expected_generation: resumed.generation,
        changes: vec![
            replacement.clone(),
            TaskChange::DismissAdmission {
                task: feedback.clone(),
            },
        ],
    };
    faults.take_reads()?;
    faults.take_decision_reads()?;
    let receipt = control.edit(&actor, "replace", &id, edit.clone())?;
    assert_eq!(
        faults.take_reads()?,
        BTreeMap::from([(feedback.clone(), 1)])
    );
    assert!(faults.take_decision_reads()?.is_empty());
    let saved = store.workflow(&id)?.ok_or("missing workflow")?;
    let replaced = store.workflow_storage_usage()?.active;
    assert_eq!(
        (replaced.rows, replaced.checks, replaced.reservations),
        (10, 17, 9)
    );
    assert_eq!(
        saved.document.get("admissions"),
        Some(&serde_json::json!({}))
    );
    drop((runtime, control, store, faults));

    let (runtime, control, store, _) = model_fixture(root.path())?;
    runtime.recover()?;
    assert_eq!(control.edit(&actor, "replace", &id, edit)?, receipt);
    assert_eq!(store.workflow_storage_usage()?.active, replaced);
    let after = runtime.workflow(&id)?.ok_or("missing workflow")?;
    assert_eq!(capacity(&runtime, &id)?.open_proposals, 0);
    assert_eq!(after.admitted_tasks, 11);
    assert_eq!(after.admitted_model_batches, 1);
    assert_eq!(after.rejected_responses, 2);
    assert_eq!(after.committed_allowance, resumed.committed_allowance);
    assert_eq!(after.admissions.get(&source), Some(origin));
    assert_eq!(
        after
            .admissions
            .get(feedback)
            .ok_or("missing decision")?
            .status,
        ModelAdmissionStatus::Dismissed
    );
    assert!(matches!(
        control.edit(&actor, "extra", &id, batch(after.generation, replacement)),
        Err(ControlError::Runtime(RuntimeError::InvalidCommand(reason)))
            if reason.contains("cumulative workflow task capacity")
    ));
    assert!(
        store
            .workflow_receipt(actor.actor().as_str(), "extra")?
            .is_none()
    );
    assert_eq!(store.workflow(&id)?.as_ref(), Some(&saved));
    WorkflowRecord::verify_import(store.as_ref(), saved)?;
    Ok(())
}
