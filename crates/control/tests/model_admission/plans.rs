//! A model can describe work by name. Admission still freezes the source,
//! assigns task identities, checks dependencies and requires actual outputs.
use super::{
    Fixture, ModelAdmissionStatus, RedbStoreConfig, SystemBoundaryClock, TaskBatch, TaskChange,
    TaskId, TaskInputBinding, TaskInputValue, TestResult, actor, authoring::model_request,
};
use milkdrift_blueprint::DependencyPredicate;
use milkdrift_capability::{ArtifactReference, InvocationValueReference};
use milkdrift_persistence::WorkflowReader;
use milkdrift_runtime::{TaskState, WorkflowState};
use serde_json::{Value, json};
use std::sync::{Arc, atomic::Ordering};

fn draft() -> Value {
    json!({"after":[],"done_when":"A short report is available.",
        "instructions":"Write the report.","name":"draft","use":"answer"})
}

#[test]
fn rejected_plan_keeps_goal_and_only_latest_response_across_attempts() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let (workflow, _, mut dispatch, original) = fixture.start(true)?;
    for (malformed, hint) in [
        (json!({"steps":[]}), "at least one step"),
        (
            json!({"steps":[{"use":"untrusted mode"}]}),
            "only the access choices",
        ),
    ] {
        let parent = TaskId::new(dispatch.node().as_str())?;
        fixture.respond(dispatch, "Rejected", Some(malformed))?;
        fixture.process()?;
        fixture.process()?;
        dispatch = fixture.runtime.tick(1)?.pop().ok_or("missing retry")?;
        let request = model_request(&dispatch)?;
        assert_eq!(
            request
                .body()
                .structured_output()
                .ok_or("missing plan")?
                .name(),
            "milkdrift_plan"
        );
        let prompt = serde_json::to_string(&request)?;
        assert!(prompt.contains(hint));
        assert!(!prompt.contains("untrusted mode"));
        assert_eq!(prompt.matches(&original.instructions).count(), 1);
        let record = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("missing workflow")?;
        let retry = record
            .tasks
            .get(&TaskId::new(dispatch.node().as_str())?)
            .ok_or("missing retry")?;
        let inputs = &retry.frozen.as_ref().ok_or("missing start")?.inputs;
        assert_eq!(retry.definition.dependencies.len(), 1);
        assert_eq!(
            retry.definition.dependency_predicates.get(&parent),
            Some(&DependencyPredicate::Success)
        );
        assert_eq!(inputs.len(), 2);
        assert_eq!(
            inputs.get("owner_goal"),
            Some(&TaskInputValue::Text {
                text: original.instructions.clone()
            })
        );
        assert_eq!(
            inputs.get("rejected_response"),
            Some(&TaskInputValue::Artifact {
                reference: record
                    .admissions
                    .get(&parent)
                    .and_then(|entry| entry.response.clone())
                    .ok_or("missing response")?
            })
        );
    }
    fixture.respond(dispatch, "Corrected", Some(json!({"steps":[draft()]})))?;
    fixture.process()?;
    let worker = fixture.runtime.tick(1)?.pop().ok_or("missing worker")?;
    let prompt = serde_json::to_string(&model_request(&worker)?)?;
    assert_eq!(prompt.matches(&original.instructions).count(), 1);
    assert!(!prompt.contains("rejected_response"));
    assert!(!prompt.contains("Correct the plan"));
    Ok(())
}

#[test]
fn finite_goal_offers_named_steps_and_cannot_settle_by_saving_a_plan() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let (workflow, planner, dispatch, _) = fixture.start(false)?;
    let request = model_request(&dispatch)?;
    let output = request.body().structured_output().ok_or("missing plan")?;
    assert_eq!(output.name(), "milkdrift_plan");
    let schema = output.schema().value();
    let step = schema
        .pointer("/oneOf/0/properties/steps/items")
        .ok_or("missing step")?;
    assert_eq!(
        step.get("required"),
        Some(&json!([
            "after",
            "done_when",
            "instructions",
            "name",
            "use"
        ]))
    );
    assert_eq!(
        step.pointer("/properties/use/enum"),
        Some(&json!(["answer"]))
    );
    assert!(!serde_json::to_string(&request)?.contains("expected_generation"));
    let proposal = json!({"expected_generation":fixture.generation(&workflow,&planner)?,
        "changes":[{"kind":"bind_input","name":"plan","value":{"kind":"text","text":"I will do it."}}]});
    fixture.respond(dispatch, "Only a plan", Some(proposal))?;
    fixture.process()?;
    let record = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("missing workflow")?;
    assert_eq!(record.state, WorkflowState::Waiting);
    assert!(record.inputs.is_empty());
    assert_eq!(
        record
            .admissions
            .get(&planner)
            .ok_or("missing decision")?
            .status,
        ModelAdmissionStatus::Rejected
    );
    Ok(())
}

#[test]
fn plan_survives_restart_and_passes_only_direct_answers_before_completion() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let (workflow, planner, dispatch, source) = fixture.start(false)?;
    let plan = json!({"steps":[
        draft(),
        {"after":["draft"],"done_when":"The totals match.","instructions":"Check the totals.",
            "name":"review","use":"answer"},
        {"after":["review"],"done_when":"The verdict is clear.","instructions":"Explain the verdict.",
            "name":"publish","use":"answer"}
    ]});
    fixture.respond(dispatch, "Prepare a report", Some(plan.clone()))?;
    drop(fixture);

    let fixture = Fixture::with_instance(
        root.path(),
        Arc::new(SystemBoundaryClock),
        RedbStoreConfig::new(root.path()),
        "new-owner",
    )?;
    fixture.runtime.recover()?;
    fixture.process()?;
    fixture.process()?;
    let record = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("missing workflow")?;
    assert_eq!(record.admitted_model_batches, 1);
    assert_eq!(record.tasks.len(), 4);
    let decision = record.admissions.get(&planner).ok_or("missing proposal")?;
    assert_eq!(
        decision.status,
        ModelAdmissionStatus::Accepted,
        "{decision:?}"
    );
    let key = decision
        .receipt_key
        .as_deref()
        .ok_or("missing receipt key")?;
    let receipt = fixture
        .store
        .workflow_receipt(actor()?.actor().as_str(), key)?
        .ok_or("missing receipt")?;
    let request: Value = serde_json::from_slice(&receipt.acceptance.canonical_request)?;
    assert_eq!(request.get("batch"), Some(&plan));

    fixture.executor.publish_text.store(true, Ordering::SeqCst);
    let mut previous: Option<(&str, &TaskId, ArtifactReference)> = None;
    for (name, answer) in [
        ("draft", "Private report"),
        ("review", "Everything adds up."),
        ("publish", "Approved."),
    ] {
        let id = decision
            .aliases
            .get(&TaskId::new(name)?)
            .ok_or("missing alias")?;
        let worker = &record.tasks.get(id).ok_or("missing worker")?.definition;
        assert_eq!(worker.capability, source.capability);
        assert!(worker.required && worker.actions.is_none() && worker.tools.is_empty());
        let output = worker
            .outputs
            .get("final_text")
            .ok_or("answer not requested")?;
        assert!(output.required);
        assert_eq!(output.max_bytes, 65_536);
        let mut starts = fixture.runtime.tick(3)?;
        assert_eq!(starts.len(), 1);
        let dispatch = starts.pop().ok_or("worker did not start")?;
        assert_eq!(dispatch.node().as_str(), id.as_str());
        assert!(
            model_request(&dispatch)?
                .body()
                .structured_output()
                .is_none()
        );
        let count = usize::from(previous.is_some());
        assert_eq!(worker.inputs.len(), count + 1);
        assert_eq!(
            worker.inputs.get("owner_goal"),
            Some(&TaskInputBinding::Inline {
                value: TaskInputValue::Text {
                    text: source.instructions.clone()
                }
            })
        );
        assert_eq!(
            serde_json::to_string(&model_request(&dispatch)?)?
                .matches(&source.instructions)
                .count(),
            1
        );
        assert_eq!(worker.dependencies.len(), count);
        if let Some((alias, producer, reference)) = previous {
            assert_eq!(
                worker.dependency_predicates.get(producer),
                Some(&DependencyPredicate::Success)
            );
            assert_eq!(
                worker.inputs.get(alias),
                Some(&TaskInputBinding::TaskOutput {
                    task: producer.clone(),
                    output: "final_text".into(),
                    optional: false
                })
            );
            let input = dispatch
                .request()
                .inputs()
                .iter()
                .find(|input| input.name() == alias)
                .ok_or("answer was not delivered")?;
            assert_eq!(
                input.value(),
                &InvocationValueReference::Artifact { reference }
            );
        }
        fixture.respond(dispatch, answer, None)?;
        let current = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("missing workflow")?;
        let result = current
            .tasks
            .get(id)
            .and_then(|task| task.effective_result())
            .ok_or("missing result")?;
        let reference = result
            .outputs
            .get("final_text")
            .ok_or("missing answer")?
            .clone();
        previous = Some((name, id, reference));
        assert_eq!(current.state == WorkflowState::Completed, name == "publish");
    }
    Ok(())
}

#[test]
fn missing_answer_blocks_settlement_even_after_a_successful_model_response() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let (workflow, _, dispatch, _) = fixture.start(false)?;
    fixture.respond(dispatch, "Plan", Some(json!({"steps":[draft()]})))?;
    fixture.process()?;
    let start = fixture.runtime.tick(1)?.pop().ok_or("missing worker")?;
    let id = TaskId::new(start.node().as_str())?;
    // This provider published only the response document.
    fixture.respond(start, "All done", None)?;
    let record = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("missing workflow")?;
    let worker = record.tasks.get(&id).ok_or("missing worker")?;
    assert_eq!(worker.state, TaskState::Failed);
    assert!(
        worker
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("final_text"))
    );
    assert_eq!(record.state, WorkflowState::Blocked);
    Ok(())
}

#[test]
fn question_waits_and_an_invalid_plan_admits_no_partial_work() -> TestResult {
    let question = "Which data set should I use?";
    for proposal in [
        json!({"question":question}),
        json!({"steps":[]}),
        json!({"steps":[draft(),draft()]}),
        json!({"steps":[draft()],"question":question}),
        json!({"steps":[draft(),{"after":["unknown"],"name":"publish","use":"answer",
            "instructions":"Publish the report.","done_when":"A report is available."}]}),
        json!({"steps":[draft(),{"after":[],"name":"inspect","use":"project",
            "instructions":"Read the notes.","done_when":"A summary is available."}]}),
        json!({"steps":[draft(),{"after":[],"name":"inspect","use":"same",
            "instructions":"Use the planner's tools.","done_when":"A summary is available."}]}),
    ] {
        let asks = proposal.get("steps").is_none();
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let (workflow, planner, dispatch, _) = fixture.start(false)?;
        fixture.respond(dispatch, "Plan", Some(proposal))?;
        fixture.process()?;
        let record = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("missing workflow")?;
        let admission = record.admissions.get(&planner).ok_or("missing decision")?;
        assert_eq!(record.tasks.len(), 1);
        assert_eq!(record.state, WorkflowState::Waiting);
        assert_eq!(record.admitted_model_batches, u64::from(asks));
        if asks {
            assert_eq!(admission.status, ModelAdmissionStatus::Accepted);
            assert_eq!(
                record.pause.as_ref().map(|pause| pause.question.as_str()),
                Some(question)
            );
        } else {
            assert_eq!(admission.status, ModelAdmissionStatus::Rejected);
        }
    }
    Ok(())
}

#[test]
fn a_plan_cannot_silently_adopt_a_new_workflow_version() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let (workflow, planner, dispatch, _) = fixture.start(false)?;
    fixture.control.edit(
        &actor()?,
        "supply",
        &workflow,
        TaskBatch {
            expected_generation: fixture.generation(&workflow, &planner)?,
            changes: vec![TaskChange::BindInput {
                name: "scope".into(),
                value: TaskInputValue::Text {
                    text: "Updated scope".into(),
                },
            }],
        },
    )?;
    fixture.respond(dispatch, "Plan", Some(json!({"steps":[draft()]})))?;
    fixture.process()?;
    let record = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("missing workflow")?;
    assert_eq!(record.tasks.len(), 1);
    let admission = record.admissions.get(&planner).ok_or("missing proposal")?;
    assert_eq!(admission.status, ModelAdmissionStatus::Rejected);
    assert!(
        admission
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("snapshot conflict")),
        "{admission:?}"
    );
    Ok(())
}
