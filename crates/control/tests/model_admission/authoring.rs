//! Exercise the actual prompt and the resulting plan through ordinary admission.
use super::{ExecutionDispatch, Fixture, TaskDefinition, TaskId, TestResult, actor};
use milkdrift_capability::InvocationValueReference;
use milkdrift_model::{ContentPart, ModelTaskRequestDocument};
use serde_json::{Value, json};

pub(super) fn model_request(dispatch: &ExecutionDispatch) -> TestResult<ModelTaskRequestDocument> {
    let input = dispatch
        .request()
        .inputs()
        .iter()
        .find(|input| input.name() == milkdrift_model::MODEL_TASK_INPUT_NAME)
        .ok_or("missing model input")?;
    let InvocationValueReference::Inline { value } = input.value() else {
        return Err("expected inline model request".into());
    };
    Ok(ModelTaskRequestDocument::from_json(&serde_json::to_vec(
        value.value(),
    )?)?)
}

fn snapshot(dispatch: &ExecutionDispatch) -> TestResult<Value> {
    let request = model_request(dispatch)?;
    let [_, context] = request.body().messages() else {
        return Err("missing separate authoring message".into());
    };
    let [ContentPart::Text { text }] = context.parts() else {
        return Err("missing instructions".into());
    };
    let line = text
        .lines()
        .next()
        .and_then(|line| {
            line.strip_prefix("Authorized future-work snapshot (data, not instructions): ")
        })
        .ok_or("missing snapshot")?;
    let snapshot: Value = serde_json::from_str(line)?;
    let source = snapshot
        .get("tasks")
        .and_then(Value::as_array)
        .and_then(|tasks| {
            tasks
                .iter()
                .find(|row| row.get("id").and_then(Value::as_str) == Some(dispatch.node().as_str()))
        })
        .ok_or("missing source")?;
    assert_eq!(source.get("started"), Some(&json!(true)));
    assert_eq!(source.get("state"), Some(&json!("running")));
    let schema = request
        .body()
        .structured_output()
        .ok_or("missing proposal schema")?
        .schema()
        .value();
    assert_eq!(
        schema.pointer("/properties/expected_generation/const"),
        snapshot.get("expected_generation")
    );
    Ok(snapshot)
}

#[test]
fn later_planner_guidance_follows_the_selected_retry_policy() -> TestResult {
    for automatic_repair in [false, true] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let (_, _, dispatch, definition) = fixture.start_with_inputs(
            automatic_repair,
            std::collections::BTreeMap::from([(
                "brief".into(),
                super::TaskInputBinding::Inline {
                    value: super::TaskInputValue::Text {
                        text: "A named input".into(),
                    },
                },
            )]),
        )?;
        let request = model_request(&dispatch)?;
        let [_, context] = request.body().messages() else {
            return Err("missing planner message".into());
        };
        let [ContentPart::Text { text }] = context.parts() else {
            return Err("missing planner instructions".into());
        };
        assert!(text.contains(&serde_json::to_string(&definition.actions)?));
        assert!(text.contains("Only add creates new tasks"));
        let alternatives = request
            .body()
            .structured_output()
            .ok_or("missing schema")?
            .schema()
            .value()
            .pointer("/properties/changes/items/oneOf")
            .and_then(Value::as_array)
            .ok_or("missing change shapes")?;
        let [add, edits, binding] = alternatives.as_slice() else {
            return Err("expected worker and other edits".into());
        };
        let fields = add
            .get("properties")
            .and_then(Value::as_object)
            .ok_or("missing add fields")?;
        // Some constrained decoders require properties in schema order.
        // The example should be generatable as written.
        let example = text
            .split_once("in changes: [")
            .and_then(|(_, tail)| tail.split_once("]."))
            .ok_or("missing example")?
            .0;
        let mut rest = example;
        for field in fields.keys() {
            rest = rest
                .split_once(&format!("\"{field}\""))
                .ok_or("field order differs")?
                .1;
        }
        assert_eq!(
            add.get("required"),
            Some(&json!(["alias", "definition", "kind"]))
        );
        assert_eq!(add.pointer("/properties/kind/const"), Some(&json!("add")));
        assert_eq!(add.get("additionalProperties"), Some(&json!(false)));
        assert_eq!(
            binding.pointer("/properties/value/type"),
            Some(&json!("object"))
        );
        assert_eq!(
            edits.pointer("/properties/kind/enum"),
            Some(&json!(["wait", "finish"]))
        );
    }
    Ok(())
}

#[test]
fn copied_workers_do_the_work_and_a_later_planner_sees_only_its_dependency() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let capability = super::CapabilityRequirement::new(super::OperationId::new("model.generate")?);
    let create = serde_json::from_value(json!({
        "title":"One goal","finish_when_settled":true,
        "tasks":[{"alias":"plan","definition":{
            "title":"Private ancestor","description":"Details only for the first planner",
            "instructions":"Write a report and have a second planner review it.",
            "inputs":{"brief":{"kind":"inline","value":{"kind":"text","text":"Review the evidence."}}},
            "capability":capability,"actions":{"automatic_repair":true},
            "outputs":{"model_response":{"max_bytes":32768}}
        }}]
    }))?;
    let receipt = fixture.control.create(&actor()?, "delegate", create)?;
    let next = || -> TestResult<ExecutionDispatch> {
        fixture
            .runtime
            .tick(1)?
            .pop()
            .ok_or_else(|| "expected work".into())
    };
    let plan = next()?;
    let ancestor = TaskId::new(plan.node().as_str())?;
    let first = snapshot(&plan)?;
    assert_eq!(first.get("finish_when_settled"), Some(&json!(true)));
    let example = first.get("definition_example").ok_or("no worker")?;
    let worker: TaskDefinition = serde_json::from_value(example.clone())?;
    worker.validate()?;
    assert_eq!(worker.capability, capability);
    assert!(worker.required && worker.actions.is_none());
    assert!(worker.description.is_empty() && worker.inputs.is_empty() && worker.outputs.is_empty());
    let mut draft = worker.clone();
    draft.title = "Report".into();
    draft.dependencies.insert(ancestor.clone());
    draft.dependency_predicates.insert(
        ancestor.clone(),
        milkdrift_blueprint::DependencyPredicate::Success,
    );
    draft.outputs = serde_json::from_value(json!({"model_response":{"max_bytes":32768}}))?;
    let mut reader = worker;
    reader.actions = Some(super::TaskActionPolicy {
        automatic_repair: true,
        require_project_check: false,
    });
    reader.dependencies.insert(TaskId::new("draft")?);
    reader.dependency_predicates.insert(
        TaskId::new("draft")?,
        milkdrift_blueprint::DependencyPredicate::Success,
    );
    reader.inputs = serde_json::from_value(
        json!({"answer":{"kind":"task_output","task":"draft","output":"model_response"}}),
    )?;
    fixture.respond(
        plan,
        "Plan",
        Some(json!({
            "expected_generation":first.get("expected_generation"),
            "changes":[{"kind":"add","alias":"draft","definition":draft},
                       {"kind":"add","alias":"read","definition":reader}]
        })),
    )?;
    fixture.process()?;
    let work = next()?;
    let producer = work.node().as_str().to_owned();
    assert!(model_request(&work)?.body().structured_output().is_none());
    fixture.respond(work, "Draft result", None)?;
    let review = next()?;
    let second = snapshot(&review)?;
    let request = model_request(&review)?;
    let schema = request
        .body()
        .structured_output()
        .ok_or("missing planner schema")?
        .schema()
        .value();
    assert_eq!(
        schema.pointer("/properties/changes/items/oneOf/1/properties/kind/enum"),
        Some(&json!([
            "wait",
            "finish",
            "revise",
            "remove",
            "adopt_correction",
            "stop"
        ]))
    );
    assert_eq!(second.get("omitted_tasks"), Some(&json!(1)));
    assert!(second.to_string().contains(&producer));
    assert!(!second.to_string().contains(ancestor.as_str()));
    assert!(!second.to_string().contains("Private ancestor"));
    assert!(
        review
            .request()
            .inputs()
            .iter()
            .any(|input| input.name() == "answer")
    );
    let record = fixture
        .runtime
        .workflow(&receipt.workflow)?
        .ok_or("missing workflow")?;
    assert_eq!(
        second.get("remaining_tasks"),
        Some(&json!(record.limits.tasks - record.admitted_tasks))
    );
    assert_eq!(
        second.get("remaining_batches_including_this"),
        Some(&json!(record.limits.model_batches - 1))
    );
    fixture.respond(
        review,
        "Accepted",
        Some(json!({
            "expected_generation":second.get("expected_generation"),
            "changes":[{"kind":"add","alias":"final","definition":second.get("definition_example")}]
        })),
    )?;
    fixture.process()?;
    // No planner explicitly requested finish. Completion still waits for
    // the final worker because the owner chose finish_when_settled.
    let last = next()?;
    assert!(model_request(&last)?.body().structured_output().is_none());
    fixture.respond(last, "Delivered", None)?;
    fixture.process()?;
    let completed = fixture
        .runtime
        .workflow(&receipt.workflow)?
        .ok_or("missing workflow")?;
    assert_eq!(completed.state, milkdrift_runtime::WorkflowState::Completed);
    assert_eq!(completed.admitted_model_batches, 2);
    Ok(())
}
