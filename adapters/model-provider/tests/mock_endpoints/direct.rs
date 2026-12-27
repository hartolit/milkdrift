use super::*;
use milkdrift_capability_host::DirectInputSelection;

#[test]
fn fresh_direct_model_uses_explicit_selection_without_workflow_manifest() -> TestResult {
    let response = json!({
        "id": "direct-response", "model": "mock-model",
        "choices": [{"message": {"content": "direct result"}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 1, "completion_tokens": 2}
    })
    .to_string();
    let (address, server) = serve(response, "application/json")?;
    let profile = profile(
        &address,
        "direct-model",
        ProviderProtocol::OpenAiCompatible {
            path: "v1/chat/completions".to_owned(),
        },
        AuthMode::NoAuth,
        BTreeSet::from([ModelFeature::SystemRole]),
    )?;
    let capability = CapabilityId::new("model-direct")?;
    let descriptor = descriptor_for_profile(capability.clone(), &profile)?;
    let snapshot = ResolvedCapabilitySnapshot::from_descriptor(
        &descriptor,
        &OperationId::new("model.generate")?,
    )?;
    let task = ModelTaskRequest::new(
        vec![Message::new(
            MessageRole::User,
            vec![ContentPart::Text {
                text: "explicit direct prompt".to_owned(),
            }],
            None,
        )?],
        Vec::new(),
        None,
        None,
        8,
        false,
        BTreeMap::new(),
    )?;
    let input = InputReference::new(
        MODEL_TASK_INPUT_NAME,
        InvocationValueReference::Inline {
            value: BoundedJson::new(serde_json::to_value(ModelTaskRequestDocument::new(task))?)?,
        },
    )?;
    let request = InvocationRequest::new(
        InvocationId::new("direct-invocation")?,
        capability.clone(),
        OperationId::new("model.generate")?,
        Some(profile.identity().clone()),
        None,
        vec![input],
        BTreeMap::new(),
    )?;
    let context = AdapterExecutionContext::direct(DirectInputSelection::new(&request, 16_384)?);
    let data = Arc::new(MockData::default());
    let adapter = ModelEndpointAdapter::new(
        capability,
        profile,
        Arc::new(InMemorySecretResolver::default()),
        data.clone(),
    )?;
    adapter.start()?;
    let reporter = Reporter::default();
    let invocation = AdapterInvocation::with_context(&snapshot, &request, &context);
    let _envelope = adapter.admission_envelope(&invocation)?;
    assert!(
        data.artifacts
            .lock()
            .map_err(|_| "artifact lock")?
            .is_empty()
    );
    adapter.execute(&invocation, &reporter)?;
    let wire = server.join().map_err(|_| "server panic")??;
    let body: Value = serde_json::from_str(
        wire.split("\r\n\r\n")
            .nth(1)
            .ok_or("request body missing")?,
    )?;
    let selection = body
        .pointer("/messages/0/content/0/text")
        .and_then(Value::as_str)
        .ok_or("selection header missing")?;
    assert!(selection.contains("explicit_inputs_only"));
    assert!(selection.contains("\"origin\":\"direct\""));
    assert!(!selection.contains("\"run\""));
    assert_eq!(
        body.get("messages").and_then(Value::as_array).map(Vec::len),
        Some(2)
    );
    assert!(body.get("session").is_none());
    assert_eq!(
        body.pointer("/messages/1/content")
            .ok_or("direct prompt absent")?,
        "explicit direct prompt"
    );
    assert!(
        data.published
            .lock()
            .map_err(|_| "publication lock")?
            .iter()
            .any(|(_, _, bytes)| String::from_utf8_lossy(bytes).contains("direct result"))
    );
    assert!(!reporter.events()?.is_empty());
    Ok(())
}

#[test]
fn old_sessions_and_invalid_documents_refuse_inline_and_artifact_before_http() -> TestResult {
    let task = ModelTaskRequestDocument::new(super::uncertainty::ordinary_task(false)?);
    let mut invalid = vec![json!({"schema_version":999})];
    for session in [
        json!({"type":"provider_managed","session_id":"opaque-session"}),
        json!({
            "type":"explicit_continuation",
            "manifest":{"identity":"manifest","digest":"0".repeat(64),"size_bytes":1,
                "media_type":"application/vnd.milkdrift.context-manifest.v2+json"},
            "response":{"identity":"response","digest":"1".repeat(64),"size_bytes":1,
                "media_type":"application/vnd.milkdrift.model-response.v1+json"}
        }),
    ] {
        let mut document = serde_json::to_value(&task)?;
        *document
            .pointer_mut("/request/session")
            .ok_or("session absent")? = session;
        invalid.push(document);
    }
    for document in invalid {
        for artifact in [false, true] {
            refuse_before_http(&document, artifact, "fresh request")?;
        }
    }
    Ok(())
}

#[test]
fn generic_message_parts_refuse_inline_and_artifact_before_http() -> TestResult {
    let task = ModelTaskRequestDocument::new(super::uncertainty::ordinary_task(false)?);
    let mut document = serde_json::to_value(task)?;
    for kind in ["file", "artifact"] {
        *document
            .pointer_mut("/request/messages/0/parts/0")
            .ok_or("part absent")? = json!({
            "type":kind,
            "reference":{"identity":"report","digest":"b".repeat(64),
                         "media_type":"text/plain","size_bytes":128}
        });
        for artifact in [false, true] {
            refuse_before_http(&document, artifact, "named inputs")?;
        }
    }
    Ok(())
}

#[test]
fn unadvertised_streaming_refuses_before_http() -> TestResult {
    let task = ModelTaskRequestDocument::new(super::uncertainty::ordinary_task(true)?);
    refuse_before_http(&serde_json::to_value(task)?, false, "streaming")
}

fn refuse_before_http(document: &Value, artifact: bool, expected: &str) -> TestResult {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let profile = profile(
        &listener.local_addr()?.to_string(),
        "direct-refusal",
        ProviderProtocol::OpenAiCompatible {
            path: "v1/chat/completions".into(),
        },
        AuthMode::NoAuth,
        BTreeSet::from([ModelFeature::SystemRole]),
    )?;
    let capability = CapabilityId::new("model-direct")?;
    let descriptor = descriptor_for_profile(capability.clone(), &profile)?;
    let snapshot = ResolvedCapabilitySnapshot::from_descriptor(
        &descriptor,
        &OperationId::new("model.generate")?,
    )?;
    let data = Arc::new(MockData::default());
    let value = if artifact {
        InvocationValueReference::Artifact {
            reference: data.install(
                "input-task",
                "application/json",
                serde_json::to_vec(document)?,
            )?,
        }
    } else {
        InvocationValueReference::Inline {
            value: BoundedJson::new(document.clone())?,
        }
    };
    let request = InvocationRequest::new(
        InvocationId::new("refused-model-invocation")?,
        capability.clone(),
        OperationId::new("model.generate")?,
        Some(profile.identity().clone()),
        None,
        vec![InputReference::new(MODEL_TASK_INPUT_NAME, value)?],
        BTreeMap::new(),
    )?;
    let context = AdapterExecutionContext::direct(DirectInputSelection::new(&request, 16_384)?);
    let adapter = Arc::new(ModelEndpointAdapter::new(
        capability,
        profile,
        Arc::new(InMemorySecretResolver::new()),
        data.clone(),
    )?);
    adapter.start()?;
    let invocation = AdapterInvocation::with_context(&snapshot, &request, &context);
    let error = adapter
        .clone()
        .prepare(&invocation)
        .err()
        .ok_or("invalid task prepared")?;
    assert!(error.to_string().contains(expected), "{error}");
    let reporter = Reporter::default();
    assert!(adapter.execute(&invocation, &reporter).is_err());
    assert!(reporter.events()?.is_empty());
    assert!(
        data.published
            .lock()
            .map_err(|_| "publication lock")?
            .is_empty()
    );
    listener.set_nonblocking(true)?;
    assert!(matches!(listener.accept(),Err(error)if error.kind()==std::io::ErrorKind::WouldBlock));
    Ok(())
}
