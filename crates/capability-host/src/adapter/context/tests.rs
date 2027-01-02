use super::*;
use milkdrift_capability::{
    BoundedJson, CapabilityId, ExtensionKey, InputReference, InvocationId, InvocationRequest,
    InvocationValueReference, OperationId,
};
use milkdrift_model::MODEL_TASK_INPUT_NAME;
use serde_json::json;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn request(task: Option<&str>, evidence: &str, operation: &str) -> TestResult<InvocationRequest> {
    let mut inputs = vec![InputReference::new(
        "report",
        InvocationValueReference::Inline {
            value: BoundedJson::new(json!(evidence))?,
        },
    )?];
    if let Some(task) = task {
        inputs.push(InputReference::new(
            MODEL_TASK_INPUT_NAME,
            InvocationValueReference::Inline {
                value: BoundedJson::new(json!(task))?,
            },
        )?);
    }
    Ok(InvocationRequest::new(
        InvocationId::new("model-turn")?,
        CapabilityId::new("provider")?,
        OperationId::new(operation)?,
        None,
        None,
        inputs,
        [(
            ExtensionKey::new("org.milkdrift/model-tool-loop")?,
            BoundedJson::new(json!(true))?,
        )]
        .into(),
    )?)
}

#[test]
fn prompt_origin_does_not_authorize_inputs_or_follow_an_extension() -> TestResult {
    let first = request(Some("task"), "report", "model.generate")?;
    let selection = DirectInputSelection::new(&first, 1024)?;
    let direct = AdapterExecutionContext::direct(selection.clone());
    let next = request(Some("task and results"), "report", "model.generate")?;
    assert!(direct.model_input_origin().is_none());
    assert!(direct.for_model_turn(&next).is_err());
    let dispatch = AdapterExecutionContext::originated(
        RunId::new("run")?,
        serde_json::from_value(json!(format!("rev_{}", "a".repeat(64))))?,
        NodeId::new("task")?,
        NodeExecutionId::new("execution")?,
        AttemptId::new("attempt")?,
        selection.clone(),
    );
    let turn = dispatch.for_model_turn(&next)?;
    assert_eq!(turn.model_input_origin(), Some(selection.canonical_json()));
    let current = turn.direct_selection().ok_or("missing turn selection")?;
    current.validate_request(&next)?;
    assert!(current.validate_request(&first).is_err());
    assert!(
        turn.for_model_request(&first)?
            .model_input_origin()
            .is_none()
    );
    for changed in [
        request(Some("new task"), "changed", "model.generate")?,
        request(Some("new task"), "report", "process.execute")?,
        request(None, "report", "model.generate")?,
    ] {
        assert!(dispatch.for_model_turn(&changed).is_err());
    }
    Ok(())
}
