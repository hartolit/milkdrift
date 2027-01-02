use super::*;

#[test]
fn a_full_inline_document_loses_only_host_added_guidance() -> Result<(), Box<dyn std::error::Error>>
{
    use super::super::{ContentPart, MessageRole, ModelTaskRequest, model_document};
    use serde_json::json;

    let task = |size: usize, advised: bool| -> Result<_, AdapterError> {
        let goal = Message::new(
            MessageRole::User,
            vec![ContentPart::Text {
                text: "g".repeat(32_000),
            }],
            None,
        )
        .map_err(adapter_error)?;
        let prior = tool_result(
            "same",
            json!({"remaining_calls":8,"check_reminder":"prior"}).to_string(),
        )?;
        let raw = json!({"status":"success","outputs":{"text":"x".repeat(size)},"failure":null})
            .to_string();
        let latest = if advised {
            result("same", &raw, 1, true)?
        } else {
            tool_result("same", raw)?
        };
        ModelTaskRequest::new(
            vec![
                goal,
                prior,
                tool_result("other", json!({"data":"o".repeat(1000)}).to_string())?,
                latest,
            ],
            vec![],
            None,
            None,
            1024,
            false,
            Default::default(),
        )
        .map_err(adapter_error)
    };
    let overhead = serde_json::to_vec(&model_document(task(0, false)?, 0)?)?.len();
    let size = 65_536 - overhead;
    let plain = model_document(task(size, false)?, 0)?;
    assert!(model_document(task(size, true)?, 0).is_err());
    assert_eq!(model_document(task(size, true)?, 2)?, plain);
    assert!(model_document(task(size + 1, true)?, 2).is_err());
    Ok(())
}

#[test]
fn a_full_result_takes_precedence_over_the_countdown_and_reminder()
-> Result<(), Box<dyn std::error::Error>> {
    use milkdrift_capability::ArtifactReference;
    use milkdrift_model::ContentPart;
    use serde_json::json;

    let feedback = |size: usize| -> Result<String, Box<dyn std::error::Error>> {
        let text = "x".repeat(size);
        let reference = ArtifactReference::new(
            "stdout",
            blake3::hash(text.as_bytes()).to_hex().to_string(),
            Some("text/plain".to_owned()),
            Some(u64::try_from(size)?),
        )?;
        Ok(json!({
            "status":"success", "failure":null,
            "outputs":{"stdout":{"text":text,"reference":reference}}
        })
        .to_string())
    };
    let limit = usize::try_from(FEEDBACK_BYTES)?;
    let overhead = feedback(limit)?.len() - limit;
    for spare in [0, r#","remaining_calls":1"#.len()] {
        let raw = feedback(limit - overhead - spare)?;
        assert_eq!(raw.len() + spare, limit);
        let message = result("run", &raw, 1, true)?;
        BoundedJson::new(serde_json::to_value(&message)?)?;
        let [ContentPart::Text { text }] = message.parts() else {
            return Err("missing process feedback".into());
        };
        assert_eq!(text.len(), limit);
        if spare == 0 {
            assert_eq!(text, &raw);
        } else {
            let mut fields: serde_json::Map<String, serde_json::Value> =
                serde_json::from_str(text)?;
            assert_eq!(fields.remove("remaining_calls"), Some(json!(1)));
            assert_eq!(serde_json::to_string(&fields)?, raw);
        }
    }
    Ok(())
}

#[test]
fn check_guidance_preserves_failures_in_the_current_turn_and_history()
-> Result<(), Box<dyn std::error::Error>> {
    use milkdrift_capability::{ArtifactReference, ErrorClass, InvocationFailure};
    use milkdrift_model::ContentPart;
    use serde_json::json;

    let diagnostic = "missing \"name\"\n";
    let reference = ArtifactReference::new(
        "diagnostic",
        blake3::hash(diagnostic.as_bytes()).to_hex().to_string(),
        Some("text/plain".to_owned()),
        Some(u64::try_from(diagnostic.len())?),
    )?;
    let observed = json!({
        "status": "failure",
        "failure": InvocationFailure::new(ErrorClass::InvalidRequest, false, "compile", "build failed", None)?,
        "outputs": {"stderr":{"text":diagnostic, "reference":reference}}
    });
    let current = result("compile", &observed.to_string(), 1, true)?;
    let mut history = current.clone();
    remove_reminder(&mut history)?;
    for (message, latest) in [(current, true), (history, false)] {
        assert_eq!(message.tool_call_id(), Some("compile"));
        let [ContentPart::Text { text }] = message.parts() else {
            return Err("missing process feedback".into());
        };
        let mut fields: serde_json::Map<String, serde_json::Value> = serde_json::from_str(text)?;
        assert_eq!(fields.remove("remaining_calls"), Some(json!(1)));
        assert_eq!(fields.remove("check_reminder").is_some(), latest);
        assert_eq!(serde_json::Value::Object(fields), observed);
    }
    assert!(result("compile", "{", 1, true).is_err());
    Ok(())
}

#[test]
fn worker_tool_describes_the_closed_command_without_a_working_directory() {
    let inputs = worker_inputs(false);
    assert_eq!(
        inputs.get("additionalProperties"),
        Some(&serde_json::json!(false))
    );
    let command = inputs.pointer("/properties/command");
    assert_eq!(
        command.and_then(|c| c.get("additionalProperties")),
        Some(&serde_json::json!(false))
    );
    assert_eq!(
        command.and_then(|c| c.get("required")),
        Some(&serde_json::json!(["argv"]))
    );
    assert_eq!(
        command
            .and_then(|c| c.get("properties"))
            .and_then(serde_json::Value::as_object)
            .map(|fields| fields.keys().map(String::as_str).collect::<Vec<_>>()),
        Some(vec!["argv", "stdout_artifact"])
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(WORKER_EXAMPLE).ok(),
        Some(serde_json::json!({"inputs":{"command":{"argv":["/usr/bin/cat","file"]}}}))
    );
}

#[test]
fn temporary_commands_require_the_approved_worker_input_contract()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::managed::{temporary_builds, worker_input_schema};
    use milkdrift_capability::{SchemaContract, SchemaId};
    use serde_json::json;

    let other = SchemaContract::new(
        SchemaId::new("other.worker")?,
        3,
        BoundedJson::new(json!({"type":"object"}))?,
    )?;
    for (contract, expected) in [
        (worker_input_schema(false)?, false),
        (worker_input_schema(true)?, true),
        (other, false),
    ] {
        let inputs = worker_inputs(temporary_builds(&contract));
        assert_eq!(
            inputs.pointer("/properties/command/properties/temporary/type"),
            expected.then_some(&json!("boolean")),
        );
        assert_eq!(
            inputs.pointer("/properties/command/required"),
            Some(&json!(["argv"]))
        );
        assert_eq!(
            inputs.pointer("/properties/command/additionalProperties"),
            Some(&json!(false))
        );
    }
    Ok(())
}
