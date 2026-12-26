//! Provider-neutral model contract fixtures and hostile-input tests.

use std::collections::BTreeMap;

use milkdrift_capability::{BoundedJson, ExtensionKey};
use milkdrift_model::{
    ContentPart, Message, MessageRole, ModelResponse, ModelResponseDocument, ModelTaskRequest,
    ModelTaskRequestDocument, ToolCall, ToolDefinition, Usage,
};
use serde_json::json;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn request() -> TestResult<ModelTaskRequest> {
    Ok(ModelTaskRequest::new(
        vec![
            Message::new(
                MessageRole::System,
                vec![ContentPart::Text {
                    text: "answer using evidence".to_owned(),
                }],
                None,
            )?,
            Message::new(
                MessageRole::User,
                vec![ContentPart::Text {
                    text: "summarize".to_owned(),
                }],
                None,
            )?,
        ],
        vec![ToolDefinition::new(
            "lookup",
            "look up one exact item",
            BoundedJson::new(
                json!({"type":"object","properties":{"id":{"type":"string"}},"required":["id"]}),
            )?,
        )?],
        None,
        None,
        512,
        true,
        BTreeMap::new(),
    )?)
}

#[test]
fn model_task_document_is_canonical_and_rejects_hostile_shape() -> TestResult {
    let document = ModelTaskRequestDocument::new(request()?);
    let bytes = document.to_canonical_json()?;
    assert_eq!(
        bytes,
        include_bytes!("fixtures/model-task-request-v1.json").trim_ascii_end()
    );
    assert_eq!(ModelTaskRequestDocument::from_json(&bytes)?, document);
    assert!(
        ModelTaskRequestDocument::from_json(br#"{"schema_version":1,"schema_version":1}"#).is_err()
    );
    assert!(ModelTaskRequestDocument::from_json(br#"{"schema_version":2,"request":{}}"#).is_err());
    let deep = format!(
        "{{\"schema_version\":1,\"request\":{}}}",
        "[".repeat(60) + &"]".repeat(60)
    );
    assert!(ModelTaskRequestDocument::from_json(deep.as_bytes()).is_err());
    Ok(())
}

#[test]
fn fresh_marker_is_required_and_cannot_carry_prior_state() -> TestResult {
    let mut value = serde_json::to_value(ModelTaskRequestDocument::new(request()?))?;
    let field = value
        .get_mut("request")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or("missing request")?
        .remove("session");
    assert_eq!(field, Some(json!({"type":"fresh"})));
    assert!(ModelTaskRequestDocument::from_json(&serde_json::to_vec(&value)?).is_err());
    for session in [
        json!(null),
        json!({"type":"fresh","session_id":"previous"}),
        json!({"type":"fresh","manifest":{}}),
        json!({"type":"provider_managed","session_id":"previous"}),
    ] {
        value
            .get_mut("request")
            .and_then(serde_json::Value::as_object_mut)
            .ok_or("missing request")?
            .insert("session".into(), session);
        assert!(ModelTaskRequestDocument::from_json(&serde_json::to_vec(&value)?).is_err());
    }
    Ok(())
}

#[test]
fn only_tool_results_require_a_call_id() {
    assert!(
        Message::new(
            MessageRole::ToolResult,
            vec![ContentPart::Text {
                text: "result".to_owned()
            }],
            None,
        )
        .is_err()
    );
    assert!(
        Message::new(
            MessageRole::User,
            vec![ContentPart::Text {
                text: "result".to_owned()
            }],
            Some("call-1".to_owned()),
        )
        .is_err()
    );
}

#[test]
fn response_preserves_structured_tool_and_provider_data() -> TestResult {
    let call = ToolCall::new("call-1", "lookup", BoundedJson::new(json!({"id":"x"}))?)?;
    let response = ModelResponse::new(
        "{\"answer\":42}".to_owned(),
        Some(BoundedJson::new(json!({"answer":42}))?),
        vec![call],
        milkdrift_model::FinishReason::ToolCalls,
        Usage {
            input_units: Some(10),
            output_units: Some(5),
            cached_input_units: Some(2),
            cost_micros: None,
            currency: None,
        },
        BTreeMap::from([(
            ExtensionKey::new("org.example.provider/response")?,
            BoundedJson::new(json!({"request_id":"safe"}))?,
        )]),
    )?;
    let document = ModelResponseDocument::new(response);
    assert_eq!(
        ModelResponseDocument::from_json(&document.to_canonical_json()?)?,
        document
    );
    Ok(())
}
