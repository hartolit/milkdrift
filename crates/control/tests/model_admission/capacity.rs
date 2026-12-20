//! Use a real store with no remaining headroom beyond its outstanding promises.
use super::{
    Arc, CapabilityRequirement, FaultPoint, Fixture, ModelAdmissionStatus, OperationId, Ordering,
    Path, PersistenceError, RedbStoreConfig, SystemBoundaryClock, TaskBatch, TaskChange, TaskId,
    TestResult, WorkflowId, WorkflowStore, actor,
};
use milkdrift_control::ControlError;
use milkdrift_persistence::{WorkflowReader, WorkflowStorageLimits, WorkflowStorageUsage};
use milkdrift_runtime::{EffectAction, RuntimeError, TaskState};

fn exact(usage: WorkflowStorageUsage) -> TestResult<WorkflowStorageLimits> {
    Ok(WorkflowStorageLimits {
        history_bytes: usage.history_bytes
            + usage.reserved_bytes
            + usage.artifact_reserved_bytes
            + usage.pending_artifact_bytes
            + usage.artifact_content_bytes,
        receipt_bytes: usage.receipt_bytes + 8192 * usage.reserved_receipts,
        receipt_entries: u32::try_from(usage.receipt_entries + usage.reserved_receipts)?,
    })
}

fn reopen_full(path: &Path, fixture: Fixture) -> TestResult<Fixture> {
    let usage = fixture.store.workflow_storage_usage()?;
    drop(fixture);
    let reopened = Fixture::with_time(
        path,
        Arc::new(SystemBoundaryClock),
        RedbStoreConfig::new(path).with_workflow_limits(exact(usage)?),
    )?;
    assert_eq!(reopened.store.workflow_storage_usage()?, usage);
    Ok(reopened)
}

fn batch(expected_generation: u64, change: TaskChange) -> TaskBatch {
    TaskBatch {
        expected_generation,
        changes: vec![change],
    }
}

fn dismiss(path: &Path, fixture: Fixture, workflow: &WorkflowId, source: TaskId) -> TestResult {
    let full = reopen_full(path, fixture)?;
    let held = full.runtime.workflow(workflow)?.ok_or("missing workflow")?;
    let proposal = held.admissions.get(&source).ok_or("missing rejection")?;
    assert_eq!(proposal.status, ModelAdmissionStatus::Rejected);
    assert!(!proposal.repair_allowed);
    assert_eq!(held.rejected_responses, 1);
    assert_eq!(held.admitted_model_batches, 0);
    assert_eq!(held.tasks.len(), 1);
    assert!(full.runtime.next_model_response(workflow, None)?.is_none());
    let usage = full.store.workflow_storage_usage()?;
    full.process()?;
    assert_eq!(full.store.workflow_storage_usage()?, usage);
    assert_eq!(full.runtime.workflow(workflow)?.as_ref(), Some(&held));

    let edit = batch(
        held.generation,
        TaskChange::DismissAdmission {
            task: source.clone(),
        },
    );
    let actor = actor()?;
    let key = "review-decision";
    assert!(matches!(
        full.control.edit(
            &actor,
            key,
            workflow,
            batch(held.generation, TaskChange::Finish)
        ),
        Err(ControlError::Runtime(RuntimeError::Persistence(
            PersistenceError::Bounds { .. }
        )))
    ));
    let mut mixed = edit.clone();
    mixed.changes.push(TaskChange::Finish);
    assert!(matches!(
        full.control.edit(&actor, key, workflow, mixed),
        Err(ControlError::Runtime(RuntimeError::Persistence(
            PersistenceError::Bounds { .. }
        )))
    ));
    assert_eq!(full.store.workflow_storage_usage()?, usage);
    assert!(
        full.store
            .workflow_receipt(actor.actor().as_str(), key)?
            .is_none()
    );

    *full.faults.0.lock().map_err(|_| "fault lock")? =
        Some((FaultPoint::AfterCommandCommit, false));
    assert!(
        full.control
            .edit(&actor, key, workflow, edit.clone())
            .is_err()
    );
    let receipt = full
        .store
        .workflow_receipt(actor.actor().as_str(), key)?
        .ok_or("lost dismissal")?;
    assert_eq!(
        receipt.acceptance.reserved_action,
        Some(format!("dismiss:{workflow}:{source}"))
    );
    let after = full.store.workflow_storage_usage()?;
    assert_eq!(after.receipt_entries, usage.receipt_entries + 1);
    assert_eq!(after.reserved_receipts + 1, usage.reserved_receipts);
    let reopened = reopen_full(path, full)?;
    assert_eq!(reopened.control.edit(&actor, key, workflow, edit)?, receipt);
    assert!(matches!(
        reopened.control.edit(
            &actor,
            key,
            workflow,
            batch(held.generation, TaskChange::Finish)
        ),
        Err(ControlError::Runtime(RuntimeError::Persistence(
            PersistenceError::WorkflowIdempotencyConflict { .. }
        )))
    ));
    assert_eq!(reopened.store.workflow_storage_usage()?, after);
    let reviewed = reopened
        .runtime
        .workflow(workflow)?
        .ok_or("missing review")?;
    let closed = reviewed.admissions.get(&source).ok_or("lost proposal")?;
    assert_eq!(closed.status, ModelAdmissionStatus::Dismissed);
    assert_eq!(closed.response, proposal.response);
    assert_eq!(closed.reason, proposal.reason);
    assert_eq!(reviewed.generation, receipt.generation);
    assert!(reviewed.wait_question.is_none());
    reopened.verify_import(workflow)
}

#[test]
fn omitted_queued_planner_retains_two_slots_until_stopped() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let (id, source, dispatch, definition) = fixture.start(false)?;
    fixture.respond(dispatch, "review", None)?;
    let pending = fixture.store.workflow(&id)?.ok_or("missing planner")?;
    let actor = actor()?;
    let added = fixture.control.edit(
        &actor,
        "second-planner",
        &id,
        batch(
            pending.generation,
            TaskChange::Add {
                alias: TaskId::new("other")?,
                definition,
            },
        ),
    )?;
    // Neither the queued planner nor the settled source is in this
    // selection. Both still have decisions to make.
    fixture.control.edit(
        &actor,
        "finish",
        &id,
        batch(added.generation, TaskChange::Finish),
    )?;
    let full = reopen_full(root.path(), fixture)?;
    full.verify_import(&id)?;
    let saved = full.store.workflow(&id)?.ok_or("missing queued planner")?;
    assert_eq!(saved.reserved_receipts, 3);
    let queued = full
        .runtime
        .workflow(&id)?
        .ok_or("missing workflow")?
        .tasks
        .keys()
        .find(|id| *id != &source)
        .ok_or("missing second planner")?
        .clone();
    full.control.edit(
        &actor,
        "cancel-other",
        &id,
        batch(saved.generation, TaskChange::Stop { task: queued }),
    )?;
    let after = full.store.workflow(&id)?.ok_or("missing workflow")?;
    assert_eq!(after.reserved_receipts, 1);
    assert_eq!(after.reserved_bytes, pending.reserved_bytes);
    full.verify_import(&id)
}

#[test]
fn saturated_store_records_refused_actions_and_refused_feedback_once() -> TestResult {
    for feedback in [false, true] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let (id, source, dispatch, mut definition) = fixture.start(true)?;
        definition.actions = None;
        let structured = if feedback {
            None
        } else {
            Some(serde_json::to_value(batch(
                fixture.generation(&id, &source)?,
                TaskChange::Add {
                    alias: TaskId::new("follow-up")?,
                    definition,
                },
            ))?)
        };
        fixture.respond(dispatch, "review", structured)?;
        let full = reopen_full(root.path(), fixture)?;
        let pending = full.store.workflow(&id)?.ok_or("missing planner")?;
        assert_eq!(pending.reserved_receipts, 1);
        assert!(pending.reserved_bytes > 0);
        full.process()?;
        let full = if feedback {
            let rejected = full
                .runtime
                .next_model_response(&id, None)?
                .ok_or("missing feedback opportunity")?;
            assert!(rejected.admission.repair_allowed);
            let full = reopen_full(root.path(), full)?;
            full.process()?;
            full
        } else {
            full
        };
        let held = full.store.workflow(&id)?.ok_or("missing refusal")?;
        assert_eq!(held.reserved_receipts, 1);
        assert!(held.reserved_bytes < pending.reserved_bytes);
        assert!(held.activity.wait_question.is_some());
        assert!(!held.activity.assess);
        dismiss(root.path(), full, &id, source)?;
    }
    Ok(())
}

#[test]
fn review_allows_maximally_escaped_reasons_with_no_free_history() -> TestResult {
    for feedback in [false, true] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let (id, source, dispatch, _) = fixture.start(true)?;
        fixture.respond(dispatch, "missing actions", None)?;
        let full = reopen_full(root.path(), fixture)?;
        let diagnostic = "\0".repeat(2048);
        let full = if feedback {
            full.runtime
                .reject_model_batch(&id, &source, "bad format", true)?;
            let full = reopen_full(root.path(), full)?;
            full.runtime
                .refuse_model_repair(&id, &source, &diagnostic)?;
            full
        } else {
            full.runtime
                .reject_model_batch(&id, &source, &diagnostic, false)?;
            full
        };
        let held = full.runtime.workflow(&id)?.ok_or("missing review")?;
        let decision = held.admissions.get(&source).ok_or("missing refusal")?;
        assert_eq!(decision.reason.as_deref(), Some(diagnostic.as_str()));
        dismiss(root.path(), full, &id, source)?;
    }
    Ok(())
}

#[test]
fn failed_planner_retains_only_review_after_refusal() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let actor = actor()?;
    // The provider publishes model_response and reports success, but the
    // task still fails because another required output was never delivered.
    let request = serde_json::from_value(serde_json::json!({
        "title":"Incomplete planner",
        "tasks":[{"alias":"planner","definition":{
            "title":"Plan",
            "instructions":"Produce the proposal and its evidence",
            "capability":CapabilityRequirement::new(OperationId::new("model.generate")?),
            "actions":{"automatic_repair":true},
            "outputs":{"evidence":{"max_bytes":1024}}
        }}]
    }))?;
    let id = fixture
        .control
        .create(&actor, "incomplete", request)?
        .workflow;
    let dispatch = fixture.runtime.tick(1)?.pop().ok_or("missing planner")?;
    let source = TaskId::new(dispatch.node().as_str())?;
    let proposed = batch(fixture.generation(&id, &source)?, TaskChange::Finish);
    fixture.respond(dispatch, "complete", Some(serde_json::to_value(&proposed)?))?;
    let pending = fixture
        .runtime
        .next_model_response(&id, None)?
        .ok_or("missing decision")?;
    assert_eq!(pending.task.state, TaskState::Failed);
    assert!(matches!(
        fixture
            .runtime
            .admit_model_batch(actor.actor().as_str(), &id, &source, proposed, false),
        Err(RuntimeError::InvalidTransition(_))
    ));
    let full = reopen_full(root.path(), fixture)?;
    full.runtime
        .reject_model_batch(&id, &source, "failed source", true)?;
    dismiss(root.path(), full, &id, source)
}

#[test]
fn unanswered_stop_and_unsettled_proposal_keep_independent_slots() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let (id, source, dispatch, _) = fixture.start(true)?;
    let started = fixture.store.workflow(&id)?.ok_or("missing planner")?;
    assert_eq!(started.reserved_receipts, 2);
    fixture.executor.uncertain.store(true, Ordering::SeqCst);
    fixture.respond(dispatch, "lost terminal report", None)?;
    let full = reopen_full(root.path(), fixture)?;
    let uncertain = full.store.workflow(&id)?.ok_or("missing proposal")?;
    assert_eq!(uncertain.reserved_receipts, 2);
    assert!(!uncertain.activity.assess);
    assert!(
        full.runtime
            .reject_model_batch(&id, &source, "too early", false)
            .is_err()
    );
    let stop = batch(
        uncertain.generation,
        TaskChange::Stop {
            task: source.clone(),
        },
    );
    let actor = actor()?;
    let accepted = full.control.edit(&actor, "abort-plan", &id, stop.clone())?;
    assert_eq!(
        accepted.acceptance.reserved_action,
        Some(format!("stop:{id}:{source}"))
    );
    let full = reopen_full(root.path(), full)?;
    assert_eq!(
        full.control.edit(&actor, "abort-plan", &id, stop)?,
        accepted
    );
    let Some(EffectAction::Cancel(request)) = full.runtime.cancellation_actions(1)?.pop() else {
        return Err("missing cancellation".into());
    };
    full.runtime.execute_cancellation(&request)?;
    let snapshot = full.store.workflow(&id)?.ok_or("missing workflow")?;
    assert_eq!(snapshot.reserved_receipts, 1);
    let record = full.runtime.workflow(&id)?.ok_or("missing workflow")?;
    let task = record.tasks.get(&source).ok_or("missing planner")?;
    assert_eq!(task.state, TaskState::Uncertain);
    assert!(task.stop_requested && task.cancellation_sent);
    let held = record.admissions.get(&source).ok_or("missing proposal")?;
    assert_eq!(held.status, ModelAdmissionStatus::Pending);
    assert!(held.response.is_some());
    full.verify_import(&id)
}
