//! A direction belongs to the reviewing actor. A planner that entered
//! before that review can still deliver evidence without gaining permission
//! to change the new direction.
use super::{
    ExecutionDispatch, ExecutorError, Fixture, ModelAdmissionStatus, TaskBatch, TaskChange,
    TaskControlService, TaskId, TaskInputValue, TestResult, WorkflowId, WorkflowStore, actor,
};
use milkdrift_blueprint::{WorkflowDecision, WorkflowOperation};
use milkdrift_runtime::{RuntimeError, TaskRuntime, TaskState};

pub(super) fn enrollment(dispatch: &ExecutionDispatch) -> WorkflowDecision {
    let selected = dispatch.resolution();
    WorkflowDecision::Enroll {
        objective: "Review the measurement plan directly".into(),
        reason: "Keep the old planner's observations for individual review".into(),
        operations: vec![WorkflowOperation {
            capability: selected.capability().as_str().into(),
            operation: selected.operation().as_str().into(),
            generation: selected.descriptor_revision(),
            allow_tools: false,
            allow_writes: false,
        }],
        checks: vec![],
        carry: vec![],
    }
}

fn reviewed(
    control: &TaskControlService,
    workflow: &WorkflowId,
    generation: u64,
    decision: WorkflowDecision,
) -> TestResult<TaskBatch> {
    let preview = control.preview_direction(&actor()?, workflow, generation, &decision)?;
    Ok(TaskBatch {
        expected_generation: generation,
        changes: vec![TaskChange::Guide {
            decision,
            preview: preview.proof,
        }],
    })
}

fn pause_and_enroll(
    runtime: &TaskRuntime,
    control: &TaskControlService,
    workflow: &WorkflowId,
    decision: WorkflowDecision,
) -> TestResult {
    let generation = runtime
        .workflow(workflow)?
        .ok_or("missing workflow")?
        .generation;
    let paused = control.edit(
        &actor()?,
        "hold",
        workflow,
        TaskBatch {
            expected_generation: generation,
            changes: vec![TaskChange::Wait {
                question: "Review each planning response".into(),
            }],
        },
    )?;
    let command = reviewed(control, workflow, paused.generation, decision)?;
    control.edit(&actor()?, "enroll", workflow, command)?;
    Ok(())
}

fn proposal(expected_generation: u64) -> TaskBatch {
    TaskBatch {
        expected_generation,
        changes: vec![TaskChange::BindInput {
            name: "next-plan".into(),
            value: TaskInputValue::Text {
                text: "start more work".into(),
            },
        }],
    }
}

#[test]
fn enrollment_holds_pending_and_late_planner_replies_for_separate_reviews_after_restart()
-> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let (workflow, early, dispatch, definition) = fixture.start(true)?;
    let decision = enrollment(&dispatch);
    let first = proposal(fixture.generation(&workflow, &early)?);
    fixture.respond(
        dispatch,
        "plan before enrollment",
        Some(serde_json::to_value(first)?),
    )?;
    let selected = fixture
        .runtime
        .next_model_response(&workflow, None)?
        .ok_or("pending proposal missing")?;
    assert_eq!(selected.task.id, early);
    assert_eq!(selected.admission.status, ModelAdmissionStatus::Pending);
    assert!(selected.admission.response.is_some());
    fixture.control.edit(
        &actor()?,
        "second-planner",
        &workflow,
        TaskBatch {
            expected_generation: selected.generation,
            changes: vec![TaskChange::Add {
                alias: TaskId::new("other")?,
                definition,
            }],
        },
    )?;
    let second = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("second planner did not start")?;
    let late = TaskId::new(second.node().as_str())?;
    assert_ne!(early, late);
    let batch = proposal(fixture.generation(&workflow, &late)?);
    // The second invocation has crossed entry, but has yet to publish its output.
    let during_entry = {
        let runtime = fixture.runtime.clone();
        let control = fixture.control.clone();
        let id = workflow.clone();
        move || {
            pause_and_enroll(&runtime, &control, &id, decision)
                .map_err(|error| ExecutorError::BoundaryAfterEntry(error.to_string()))
        }
    };
    *fixture
        .executor
        .after_entry
        .lock()
        .map_err(|_| "fixture lock poisoned")? = Some(Box::new(during_entry));
    fixture.respond(
        second,
        "plan delivered after enrollment",
        Some(serde_json::to_value(batch)?),
    )?;
    let held = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("missing enrolled workflow")?;
    let pause = held.pause.as_ref().ok_or("pause lost at enrollment")?;
    assert_eq!(pause.question, "Review each planning response");
    let steering = held.steering.as_ref().ok_or("enrollment missing")?;
    assert!(pause.generation < steering.version && steering.version < held.generation);
    assert_eq!(held.admissions.get(&early), Some(&selected.admission));
    assert_eq!(held.tasks.len(), 2);
    assert_eq!(held.admitted_model_batches, 0);
    assert_eq!(held.rejected_responses, 0);
    for source in [&early, &late] {
        let task = held.tasks.get(source).ok_or("missing planner")?;
        let pending = held.admissions.get(source).ok_or("missing reply")?;
        assert_eq!(task.state, TaskState::Completed);
        assert!(task.requires_review(pending));
        assert_eq!(pending.status, ModelAdmissionStatus::Pending);
        assert!(pending.response.is_some() && pending.receipt_key.is_none());
        assert!(!steering.permits(task));
    }
    drop(fixture);

    let fixture = Fixture::open(root.path())?;
    fixture.runtime.recover()?;
    fixture.process()?;
    assert!(
        fixture
            .runtime
            .next_model_response(&workflow, None)?
            .is_none()
    );
    assert!(
        !fixture
            .store
            .workflow_header(&workflow)?
            .ok_or("missing header")?
            .activity
            .assess
    );
    assert_eq!(fixture.runtime.workflow(&workflow)?.as_ref(), Some(&held));
    // A worker might already have selected the first proposal when the
    // owner enrolled. A fresh generation cannot revive its authority.
    for source in [&early, &late] {
        let result = fixture.runtime.admit_model_batch(
            &held.owner_actor,
            &workflow,
            source,
            proposal(held.generation),
            false,
        );
        assert!(
            matches!(&result,
                Err(RuntimeError::InvalidCommand(message)) if message.contains("individual proposal review")
            ),
            "{result:?}"
        );
    }
    // Even an authentic, current preview is no substitute for the owner's
    // direct submission. Reject it before consulting the old proposal basis.
    let redirect = reviewed(
        &fixture.control,
        &workflow,
        held.generation,
        WorkflowDecision::Redirect {
            objective: "Investigate the client read path".into(),
            reason: "Test a different explanation".into(),
            dissent: None,
            carry: vec![],
        },
    )?;
    let result =
        fixture
            .runtime
            .admit_model_batch(&held.owner_actor, &workflow, &late, redirect, false);
    assert!(
        matches!(&result,
            Err(RuntimeError::InvalidCommand(message)) if message.contains("separate direct command")
        ),
        "{result:?}"
    );
    assert_eq!(fixture.runtime.workflow(&workflow)?.as_ref(), Some(&held));
    let dismissed = fixture.control.edit(
        &actor()?,
        "dismiss-first",
        &workflow,
        TaskBatch {
            expected_generation: held.generation,
            changes: vec![TaskChange::DismissAdmission {
                task: early.clone(),
            }],
        },
    )?;
    let first_review = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("missing first review")?;
    assert_eq!(first_review.pause, held.pause);
    let closed = first_review
        .admissions
        .get(&early)
        .ok_or("missing first decision")?;
    assert_eq!(closed.status, ModelAdmissionStatus::Dismissed);
    assert_eq!(closed.response, selected.admission.response);
    assert_eq!(
        first_review.admissions.get(&late),
        held.admissions.get(&late)
    );
    fixture.control.edit(
        &actor()?,
        "resume",
        &workflow,
        TaskBatch {
            expected_generation: dismissed.generation,
            changes: vec![TaskChange::Resume {
                pause_generation: pause.generation,
            }],
        },
    )?;
    fixture.process()?;
    let resumed = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("missing resumed workflow")?;
    assert!(resumed.pause.is_none());
    assert!(!resumed.inputs.contains_key("next-plan"));
    assert_eq!(resumed.admissions.get(&late), held.admissions.get(&late));
    fixture.control.edit(
        &actor()?,
        "dismiss-late",
        &workflow,
        TaskBatch {
            expected_generation: resumed.generation,
            changes: vec![TaskChange::DismissAdmission { task: late.clone() }],
        },
    )?;
    let reviewed = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("missing final review")?;
    assert_eq!(reviewed.admitted_model_batches, 0);
    assert_eq!(
        reviewed
            .admissions
            .get(&late)
            .ok_or("missing second decision")?
            .status,
        ModelAdmissionStatus::Dismissed
    );
    Ok(())
}

#[test]
fn enrollment_closes_automatic_feedback_without_consuming_the_pause_or_erasing_the_refusal()
-> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let (workflow, source, dispatch, _) = fixture.start(true)?;
    let decision = enrollment(&dispatch);
    fixture.respond(
        dispatch,
        "invalid proposal",
        Some(serde_json::json!({"invalid":true})),
    )?;
    fixture.process()?;
    let before = fixture
        .runtime
        .next_model_response(&workflow, None)?
        .ok_or("feedback missing")?
        .admission;
    assert_eq!(before.status, ModelAdmissionStatus::Rejected);
    assert!(before.repair_allowed);
    pause_and_enroll(&fixture.runtime, &fixture.control, &workflow, decision)?;
    drop(fixture);
    let fixture = Fixture::open(root.path())?;
    fixture.runtime.recover()?;
    fixture.process()?;
    let record = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("missing workflow")?;
    let held = record.admissions.get(&source).ok_or("missing rejection")?;
    assert_eq!(record.tasks.len(), 1);
    assert_eq!(record.rejected_responses, 1);
    assert_eq!(record.admitted_model_batches, 0);
    assert_eq!(held.status, ModelAdmissionStatus::Rejected);
    assert!(!held.repair_allowed);
    assert_eq!(held.reason, before.reason);
    assert_eq!(held.response, before.response);
    assert!(
        record
            .tasks
            .get(&source)
            .ok_or("missing planner")?
            .requires_review(held)
    );
    assert_eq!(
        record.pause.as_ref().map(|pause| pause.question.as_str()),
        Some("Review each planning response")
    );
    Ok(())
}

#[test]
fn model_cannot_turn_an_owner_preview_into_a_guide_even_in_an_ordinary_edit_batch() -> TestResult {
    for mixed in [false, true] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let (workflow, source, dispatch, _) = fixture.start(false)?;
        let generation = fixture.generation(&workflow, &source)?;
        let mut batch = reviewed(
            &fixture.control,
            &workflow,
            generation,
            enrollment(&dispatch),
        )?;
        if mixed {
            let mut edit = proposal(generation);
            edit.changes.extend(batch.changes);
            batch = edit;
        }
        fixture.respond(
            dispatch,
            "use the owner's preview",
            Some(serde_json::to_value(&batch)?),
        )?;
        let pending = fixture
            .runtime
            .next_model_response(&workflow, None)?
            .ok_or("proposal missing")?;
        let result = fixture.runtime.admit_model_batch(
            actor()?.actor().as_str(),
            &workflow,
            &source,
            batch,
            false,
        );
        assert!(
            matches!(&result,
                Err(RuntimeError::InvalidCommand(message)) if message.contains("separate direct command")
            ),
            "{result:?}"
        );
        fixture.process()?;
        fixture.process()?;
        let record = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("missing workflow")?;
        assert!(record.steering.is_none());
        assert!(!record.inputs.contains_key("next-plan"));
        assert_eq!(record.tasks.len(), 1);
        assert_eq!(record.admitted_model_batches, 0);
        assert_eq!(record.rejected_responses, 1);
        let rejected = record.admissions.get(&source).ok_or("missing refusal")?;
        assert_eq!(rejected.response, pending.admission.response);
        assert_eq!(rejected.status, ModelAdmissionStatus::Rejected);
        assert!(
            rejected
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("model proposals cannot direct"))
        );
        assert!(rejected.receipt_key.is_none());
    }
    Ok(())
}
