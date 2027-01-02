//! Exercise durable admission below proposal expansion, including retries
//! and direct controls that load only part of the task graph.
use super::{
    Fixture, GOAL, NativePathClaim, NativePathClaimStore, PROJECT_CHECK, ProjectRecord, TaskBatch,
    TaskChange, TaskDefinition, TaskExecution, TaskId, TaskInputBinding, TaskInputValue,
    TaskOutputDeclaration, TaskState, TestResult, WorkflowState, actor, checked_fixture, create,
    json, next, planner, quoted_fixture, step,
};
use crate::WorkflowId;
use milkdrift_runtime::{TaskSelection, WorkflowRecord};
use std::sync::atomic::Ordering;

fn read(fixture: &Fixture, id: &WorkflowId) -> TestResult<WorkflowRecord> {
    fixture
        .runtime
        .workflow(id)?
        .ok_or_else(|| "missing checked goal".into())
}

fn needs_restart(fixture: &Fixture, id: &WorkflowId) -> TestResult<bool> {
    let window = fixture
        .runtime
        .task_window(id, TaskSelection::One(&TaskId::new("absent")?))?
        .ok_or("missing workflow window")?;
    assert!(window.require_project_check && window.tasks.is_empty());
    Ok(window.checked_goal_needs_restart)
}

fn start(fixture: &Fixture, project: &ProjectRecord) -> TestResult<WorkflowId> {
    Ok(fixture
        .control
        .create(&actor()?, "goal", create(project, &planner()?)?)?
        .workflow)
}

fn add(record: &WorkflowRecord, definition: TaskDefinition) -> TestResult<TaskBatch> {
    Ok(TaskBatch {
        expected_generation: record.generation,
        changes: vec![TaskChange::Add {
            alias: TaskId::new("repair")?,
            definition,
        }],
    })
}

#[test]
fn withdrawing_a_proposal_or_resuming_a_question_never_counts_as_a_check() -> TestResult {
    for rejected in [false, true] {
        let database = tempfile::tempdir()?;
        let folder = tempfile::tempdir()?;
        let (fixture, project) = checked_fixture(database.path(), folder.path())?;
        let id = start(&fixture, &project)?;
        assert!(!needs_restart(&fixture, &id)?);
        let dispatch = next(&fixture)?;
        let source = TaskId::new(dispatch.node().as_str())?;
        fixture.respond(
            dispatch,
            "Question",
            Some(json!({"question":"Which totals?"})),
        )?;
        assert!(!needs_restart(&fixture, &id)?);
        let change = if rejected {
            fixture
                .runtime
                .reject_model_batch(&id, &source, "Need a new decision", false)?;
            assert!(
                read(&fixture, &id)?
                    .wait_question
                    .as_deref()
                    .is_some_and(|s| s.contains("Need a new decision"))
            );
            TaskChange::DismissAdmission {
                task: source.clone(),
            }
        } else {
            fixture.process()?;
            let generation = read(&fixture, &id)?
                .pause
                .ok_or("missing question")?
                .generation;
            TaskChange::Resume {
                pause_generation: generation,
            }
        };
        assert!(needs_restart(&fixture, &id)?);
        let batch = TaskBatch {
            expected_generation: read(&fixture, &id)?.generation,
            changes: vec![change],
        };
        let receipt = fixture
            .control
            .edit(&actor()?, "release", &id, batch.clone())?;
        drop(fixture);
        let fixture = quoted_fixture(database.path(), folder.path(), 90_000, "restored")?;
        fixture.runtime.recover()?;
        assert_eq!(
            fixture.control.edit(&actor()?, "release", &id, batch)?,
            receipt
        );
        let record = read(&fixture, &id)?;
        assert!(
            record.pause.is_none()
                && record
                    .wait_question
                    .as_deref()
                    .is_some_and(|s| s.contains("Start a new checked goal"))
        );
        assert!(needs_restart(&fixture, &id)?);
        assert_eq!(record.state, WorkflowState::Waiting);
        let controls = TaskBatch {
            expected_generation: record.generation,
            changes: vec![TaskChange::Continue, TaskChange::Finish],
        };
        fixture.control.edit(&actor()?, "finish", &id, controls)?;
        let record = read(&fixture, &id)?;
        assert_eq!(record.state, WorkflowState::Waiting);
        assert!(record.wait_question.is_some() && needs_restart(&fixture, &id)?);
        let mut unchecked = planner()?;
        unchecked.actions = None;
        assert!(
            fixture
                .control
                .edit(&actor()?, "bypass", &id, add(&record, unchecked)?)
                .is_err()
        );
        assert_eq!(read(&fixture, &id)?, record);
    }
    Ok(())
}

#[test]
fn pending_feedback_and_owner_pauses_do_not_end_checked_planning() -> TestResult {
    let database = tempfile::tempdir()?;
    let folder = tempfile::tempdir()?;
    let (fixture, project) = checked_fixture(database.path(), folder.path())?;
    let id = start(&fixture, &project)?;
    let work = next(&fixture)?;
    let source = TaskId::new(work.node().as_str())?;
    fixture.respond(
        work,
        "Plan",
        Some(json!({"steps":[step("bad","answer",&[])]})),
    )?;
    fixture
        .runtime
        .reject_model_batch(&id, &source, "Missing worker", true)?;
    assert!(!needs_restart(&fixture, &id)?);
    fixture.process()?;
    assert!(!needs_restart(&fixture, &id)?);
    let record = read(&fixture, &id)?;
    assert_eq!(record.tasks.len(), 2);
    let feedback = record
        .tasks
        .keys()
        .find(|task| task != &&source)
        .ok_or("missing feedback task")?;
    let wait = TaskBatch {
        expected_generation: record.generation,
        changes: vec![TaskChange::Wait {
            question: "Pause work?".into(),
        }],
    };
    fixture.control.edit(&actor()?, "pause", &id, wait)?;
    assert!(!needs_restart(&fixture, &id)?);
    let stop = TaskBatch {
        expected_generation: read(&fixture, &id)?.generation,
        changes: vec![TaskChange::Stop {
            task: feedback.clone(),
        }],
    };
    fixture
        .control
        .edit(&actor()?, "stop-feedback", &id, stop)?;
    assert!(needs_restart(&fixture, &id)?);
    assert_ne!(read(&fixture, &id)?.state, WorkflowState::Completed);
    Ok(())
}

fn writer(fixture: &Fixture, project: &ProjectRecord) -> TestResult<TaskDefinition> {
    let mut definition = planner()?;
    definition.actions = None;
    definition.execution = TaskExecution::Project {
        expected_generation: project.generation,
    };
    definition.inputs.insert(
        "owner_goal".into(),
        TaskInputBinding::Inline {
            value: TaskInputValue::Text { text: GOAL.into() },
        },
    );
    definition.outputs.insert(
        "final_text".into(),
        TaskOutputDeclaration {
            required: true,
            media_type: Some("text/plain".into()),
            max_bytes: 65_536,
        },
    );
    definition
        .outputs
        .insert(PROJECT_CHECK.into(), TaskOutputDeclaration::project_check());
    Ok(fixture
        .control
        .preview_project(&actor()?, &project.id, definition)?)
}

#[test]
fn resolved_admission_requires_a_named_checked_plan_and_unchanged_project() -> TestResult {
    let database = tempfile::tempdir()?;
    let folder = tempfile::tempdir()?;
    let (fixture, project) = checked_fixture(database.path(), folder.path())?;
    let id = start(&fixture, &project)?;
    let dispatch = next(&fixture)?;
    let source = TaskId::new(dispatch.node().as_str())?;
    let proposal = json!({"steps":[step("repair","project",&[])]});
    fixture.respond(dispatch, "Ready", Some(proposal.clone()))?;
    let record = read(&fixture, &id)?;
    let worker = writer(&fixture, &project)?;
    let actor = actor()?;
    let caller = actor.actor().as_str();
    let batch = |worker| -> TestResult<TaskBatch> {
        let mut batch = add(&record, worker)?;
        batch.expected_generation = fixture.generation(&id, &source)?;
        Ok(batch)
    };
    assert!(
        fixture
            .runtime
            .admit_model_batch(caller, &id, &source, batch(worker.clone())?, false)
            .is_err()
    );
    for bypass in [
        "missing",
        "optional",
        "more_tools",
        "new_goal",
        "actions",
        "generation",
    ] {
        let mut different = worker.clone();
        match bypass {
            "missing" => {
                different.outputs.remove(PROJECT_CHECK);
            }
            "optional" => different.required = false,
            "more_tools" => different
                .tools
                .push(milkdrift_blueprint::TaskTool::WriteFile),
            "new_goal" => different.inputs.clear(),
            "actions" => different.actions = planner()?.actions,
            _ => {
                let TaskExecution::Bound { binding } = &mut different.execution else {
                    return Err("unbound project".into());
                };
                binding.generation += 1;
            }
        }
        assert!(
            fixture
                .runtime
                .admit_resolved_model_batch(
                    caller,
                    &id,
                    &source,
                    batch(different)?,
                    false,
                    proposal.clone()
                )
                .is_err(),
            "{bypass}"
        );
    }
    assert_eq!(read(&fixture, &id)?, record);
    fixture.process()?;
    let accepted = read(&fixture, &id)?;
    assert_eq!(accepted.tasks.len(), 2);
    assert!(!needs_restart(&fixture, &id)?);
    let model_batch = batch(worker)?;
    fixture.runtime.admit_resolved_model_batch(
        caller,
        &id,
        &source,
        model_batch.clone(),
        false,
        proposal,
    )?;
    let conflict = json!({"steps":[step("different","project",&[])]});
    assert!(
        fixture
            .runtime
            .admit_resolved_model_batch(caller, &id, &source, model_batch, false, conflict)
            .is_err()
    );
    assert_eq!(read(&fixture, &id)?, accepted);
    Ok(())
}

fn run_check(fixture: &Fixture, project: &ProjectRecord, publish: bool) -> TestResult<TaskId> {
    let dispatch = next(fixture)?;
    assert!(dispatch.project_check());
    let worker = TaskId::new(dispatch.node().as_str())?;
    let owner = dispatch.attempt().as_str().to_owned();
    fixture.store.claim_native_paths(&NativePathClaim {
        owner: owner.clone(),
        roots: vec![project.folder.clone()],
    })?;
    fixture.executor.publish_text.store(true, Ordering::SeqCst);
    fixture
        .executor
        .publish_check
        .store(publish, Ordering::SeqCst);
    fixture.respond(dispatch, "Checked", None)?;
    fixture.store.release_native_paths(&owner)?;
    Ok(worker)
}

#[test]
fn a_failed_check_needs_a_matching_successful_correction_and_explicit_adoption() -> TestResult {
    let database = tempfile::tempdir()?;
    let folder = tempfile::tempdir()?;
    let (fixture, project) = checked_fixture(database.path(), folder.path())?;
    let id = start(&fixture, &project)?;
    fixture.respond(
        next(&fixture)?,
        "Plan",
        Some(json!({"steps":[step("edit","project",&[])]})),
    )?;
    fixture.process()?;
    let worker = run_check(&fixture, &project, false)?;
    let failed = read(&fixture, &id)?;
    assert!(!needs_restart(&fixture, &id)?);
    let mut correction = failed
        .tasks
        .get(&worker)
        .ok_or("missing worker")?
        .definition
        .clone();
    correction.required = false;
    correction.corrective_of = Some(worker.clone());
    correction.execution = TaskExecution::Project {
        expected_generation: project.generation,
    };
    correction.tools.clear();
    correction.paths.clear();
    let mut unchecked = correction.clone();
    unchecked.outputs.remove(PROJECT_CHECK);
    assert!(
        fixture
            .control
            .edit(&actor()?, "drop", &id, add(&failed, unchecked)?)
            .is_err()
    );
    fixture
        .control
        .edit(&actor()?, "retry", &id, add(&failed, correction.clone())?)?;
    let queued = read(&fixture, &id)?;
    assert!(
        fixture
            .control
            .edit(
                &actor()?,
                "duplicate",
                &id,
                add(&queued, correction.clone())?
            )
            .is_err()
    );
    let first = run_check(&fixture, &project, false)?;
    let retry = read(&fixture, &id)?;
    assert_eq!(
        retry.tasks.get(&first).ok_or("missing correction")?.state,
        TaskState::Failed
    );
    fixture.control.edit(
        &actor()?,
        "retry-again",
        &id,
        add(&retry, correction.clone())?,
    )?;
    let passed = run_check(&fixture, &project, true)?;
    let pending = read(&fixture, &id)?;
    assert_eq!(pending.state, WorkflowState::Blocked);
    let adoption = TaskChange::AdoptCorrection {
        task: worker,
        correction: passed,
        redirects: vec![],
    };
    let mut racing = add(&pending, correction.clone())?;
    racing.changes.insert(0, adoption.clone());
    assert!(
        fixture
            .control
            .edit(&actor()?, "racing", &id, racing)
            .is_err()
    );
    let batch = TaskBatch {
        expected_generation: pending.generation,
        changes: vec![adoption],
    };
    fixture.control.edit(&actor()?, "adopt", &id, batch)?;
    let settled = read(&fixture, &id)?;
    assert_eq!(settled.state, WorkflowState::Completed);
    assert!(!needs_restart(&fixture, &id)?);
    assert!(
        fixture
            .control
            .edit(&actor()?, "late", &id, add(&settled, correction)?)
            .is_err()
    );
    assert_eq!(read(&fixture, &id)?, settled);
    Ok(())
}

#[test]
fn adopting_an_intermediate_correction_requires_every_waiting_consumer() -> TestResult {
    let database = tempfile::tempdir()?;
    let folder = tempfile::tempdir()?;
    let (fixture, project) = checked_fixture(database.path(), folder.path())?;
    let id = start(&fixture, &project)?;
    let steps = [
        step("draft", "answer", &[]),
        step("check", "project", &["draft"]),
        step("report", "answer", &["draft"]),
    ];
    fixture.respond(next(&fixture)?, "Plan", Some(json!({"steps":steps})))?;
    fixture.process()?;
    let draft = next(&fixture)?;
    let old = TaskId::new(draft.node().as_str())?;
    fixture.respond(draft, "", None)?;
    let failed = read(&fixture, &id)?;
    let draft = failed.tasks.get(&old).ok_or("missing failed draft")?;
    assert_eq!(draft.state, TaskState::Failed);
    let mut correction = super::without_files(draft.definition.clone());
    correction.required = false;
    correction.corrective_of = Some(old.clone());
    fixture
        .control
        .edit(&actor()?, "fix-draft", &id, add(&failed, correction)?)?;
    let replacement = next(&fixture)?;
    let replacement_id = TaskId::new(replacement.node().as_str())?;
    fixture.executor.publish_text.store(true, Ordering::SeqCst);
    fixture.respond(replacement, "Corrected answer", None)?;
    let pending = read(&fixture, &id)?;
    let waiting = pending
        .tasks
        .values()
        .filter(|task| task.definition.dependencies.contains(&old))
        .map(|task| milkdrift_blueprint::TaskBindingRedirect {
            consumer: task.id.clone(),
            expected_version: task.version,
            input: "draft".into(),
        })
        .collect::<Vec<_>>();
    assert_eq!(waiting.len(), 2);
    let adopt = |count| TaskBatch {
        expected_generation: pending.generation,
        changes: vec![TaskChange::AdoptCorrection {
            task: old.clone(),
            correction: replacement_id.clone(),
            redirects: waiting.iter().take(count).cloned().collect(),
        }],
    };
    for (key, count) in [("none", 0), ("partial", 1)] {
        let err = fixture
            .control
            .edit(&actor()?, key, &id, adopt(count))
            .err()
            .ok_or("partial adoption accepted")?;
        assert!(err.to_string().contains("every waiting step"), "{err}");
        assert_eq!(read(&fixture, &id)?, pending);
    }
    fixture.control.edit(&actor()?, "both", &id, adopt(2))?;
    let updated = read(&fixture, &id)?;
    for redirect in &waiting {
        let consumer = updated
            .tasks
            .get(&redirect.consumer)
            .ok_or("missing consumer")?;
        assert!(consumer.definition.dependencies.contains(&replacement_id));
        assert!(!consumer.definition.dependencies.contains(&old));
    }
    assert_ne!(updated.state, WorkflowState::Completed);
    Ok(())
}

#[test]
fn a_stopped_consumer_cannot_retry_against_a_permanently_failed_input() -> TestResult {
    let database = tempfile::tempdir()?;
    let folder = tempfile::tempdir()?;
    let (fixture, project) = checked_fixture(database.path(), folder.path())?;
    let id = start(&fixture, &project)?;
    let steps = [
        step("draft", "answer", &[]),
        step("check", "project", &["draft"]),
    ];
    fixture.respond(next(&fixture)?, "Plan", Some(json!({"steps":steps})))?;
    fixture.process()?;
    fixture.respond(next(&fixture)?, "", None)?;
    let failed = read(&fixture, &id)?;
    let worker = failed
        .tasks
        .values()
        .find(|row| row.definition.outputs.contains_key(PROJECT_CHECK))
        .ok_or("missing project check")?;
    let stop = TaskBatch {
        expected_generation: failed.generation,
        changes: vec![TaskChange::Stop {
            task: worker.id.clone(),
        }],
    };
    fixture.control.edit(&actor()?, "stop-check", &id, stop)?;
    let stopped = read(&fixture, &id)?;
    let mut correction = worker.definition.clone();
    correction.required = false;
    correction.corrective_of = Some(worker.id.clone());
    correction.execution = TaskExecution::Project {
        expected_generation: project.generation,
    };
    correction.tools.clear();
    correction.paths.clear();
    let err = fixture
        .control
        .edit(&actor()?, "retry-check", &id, add(&stopped, correction)?)
        .err()
        .ok_or("admitted permanently blocked retry")?;
    assert!(
        err.to_string().contains("Start a new checked goal"),
        "{err}"
    );
    assert_eq!(read(&fixture, &id)?, stopped);
    Ok(())
}
