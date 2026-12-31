use super::*;

#[test]
fn tight_review_keeps_each_answer_and_command_result_while_sharing_profile_terms() -> TestResult {
    use milkdrift_model::{FinishReason, ModelResponse, ModelResponseDocument, Usage};

    let task = ModelTaskRequest::new(
        vec![Message::new(
            MessageRole::User,
            vec![ContentPart::Text {
                text: "Assess the command evidence.".into(),
            }],
            None,
        )?],
        vec![],
        Some(StructuredOutput::new(
            "milkdrift_assessment",
            BoundedJson::new(json!({"type":"object"}))?,
            false,
        )?),
        None,
        64,
        false,
        BTreeMap::new(),
    )?;
    let data = Arc::new(MockData::default());
    let mut inputs = Vec::new();
    for (index, answer) in ["First answer", "Second answer"].into_iter().enumerate() {
        let response = ModelResponse::new(
            answer.into(),
            None,
            vec![],
            FinishReason::Stop,
            Usage {
                input_units: None,
                output_units: None,
                cached_input_units: None,
                cost_micros: None,
                currency: None,
            },
            BTreeMap::from([(
                milkdrift_capability::ExtensionKey::new("org.milkdrift/model-accounting")?,
                BoundedJson::new(
                    json!({"billing":{"type":"unbilled","source":"The same reviewed unbilled endpoint for both tasks"},
                    "token_limits":{"type":"unknown"},"request_digest":format!("request-{index}")}),
                )?,
            )]),
        )?;
        let name = format!("source_{index}_0");
        let reference = data.install(
            &name,
            "application/vnd.milkdrift.model-response.v1+json",
            ModelResponseDocument::new(response).to_canonical_json()?,
        )?;
        inputs.push(InputReference::new(
            name,
            InvocationValueReference::Artifact { reference },
        )?);
    }
    let command = data.install("result", "application/vnd.milkdrift.command-results.v1+json",
        serde_json::to_vec(&json!({"commands":[{"status":"failure","call":1,"tool":0}],"last_output":{"stderr":{"text":"missing module","omitted_bytes":0}}}))?)?;
    inputs.push(InputReference::new(
        "command_results_1",
        InvocationValueReference::Artifact { reference: command },
    )?);
    let send = |max_request_bytes| -> TestResult<String> {
        let (address, server) = serve(
            json!({"choices":[{"message":{"content":"{}"},"finish_reason":"stop"}]}).to_string(),
            "application/json",
        )?;
        let profile = profile_with_limits(
            &address,
            "review",
            ProviderProtocol::OpenAiCompatible {
                path: "v1/chat/completions".into(),
            },
            AuthMode::NoAuth,
            BTreeSet::from([ModelFeature::SystemRole, ModelFeature::StructuredOutput]),
            EndpointLimits {
                max_request_bytes,
                ..limits()
            },
        )?;
        execute_bound(
            profile,
            task.clone(),
            data.clone(),
            Arc::new(InMemorySecretResolver::new()),
            inputs.clone(),
        )?;
        let http = server.join().map_err(|_| "fixture panicked")??;
        Ok(http
            .split_once("\r\n\r\n")
            .ok_or("missing body")?
            .1
            .to_owned())
    };
    let full = send(limits().max_request_bytes)?;
    let compact = send(u64::try_from(full.len())? - 1)?;
    assert_eq!(full.matches("same reviewed").count(), 2);
    assert_eq!(compact.matches("same reviewed").count(), 1);
    assert!(compact.len() < full.len());
    for marker in [
        "same_field_as_input",
        "First answer",
        "Second answer",
        "request-0",
        "request-1",
        "command_results_1",
        "failure",
        "missing module",
    ] {
        assert!(compact.contains(marker), "lost {marker}");
    }
    Ok(())
}

#[test]
fn injected_selection_system_role_is_negotiated_before_network_entry() -> TestResult {
    let profile = profile(
        "127.0.0.1:9",
        "missing-system-role",
        ProviderProtocol::OpenAiCompatible {
            path: "v1/chat/completions".to_owned(),
        },
        AuthMode::NoAuth,
        BTreeSet::new(),
    )?;
    let task = ModelTaskRequest::new(
        vec![Message::new(
            MessageRole::User,
            vec![ContentPart::Text {
                text: "must not reach the network".to_owned(),
            }],
            None,
        )?],
        Vec::new(),
        None,
        None,
        32,
        false,
        BTreeMap::new(),
    )?;
    let error = match execute(
        profile,
        task,
        Arc::new(MockData::default()),
        Arc::new(InMemorySecretResolver::new()),
    ) {
        Err(error) => error,
        Ok(_) => return Err("adapter-injected system context was not negotiated".into()),
    };
    assert!(error.to_string().contains("system role"));
    Ok(())
}

#[test]
fn explicit_artifact_bytes_are_sent_with_identity_and_provider_result_is_published() -> TestResult {
    let response = json!({"choices":[{"message":{"content":"grounded report"},"finish_reason":"stop"}],"usage":{"prompt_tokens":4,"completion_tokens":2}}).to_string();
    let (address, server) = serve(response, "application/json")?;
    let profile = profile(
        &address,
        "explicit-evidence",
        ProviderProtocol::OpenAiCompatible {
            path: "v1/chat/completions".into(),
        },
        AuthMode::NoAuth,
        BTreeSet::from([ModelFeature::SystemRole]),
    )?;
    let data = Arc::new(MockData::default());
    let evidence = data.install(
        "immutable-evidence",
        "text/plain",
        b"package = meaningful-project; dependency = serde".to_vec(),
    )?;
    let events = execute_bound(
        profile,
        super::uncertainty::ordinary_task(false)?,
        data.clone(),
        Arc::new(InMemorySecretResolver::new()),
        vec![
            InputReference::new(
                "project",
                InvocationValueReference::Artifact {
                    reference: evidence.clone(),
                },
            )?,
            InputReference::new(
                "notes",
                InvocationValueReference::Inline {
                    value: BoundedJson::new(json!({"brief":"A unique inline instruction"}))?,
                },
            )?,
        ],
    )?;
    let wire = server.join().map_err(|_| "server panicked")??;
    assert_eq!(wire.matches("meaningful-project").count(), 1);
    assert_eq!(wire.matches("A unique inline instruction").count(), 1);
    assert_eq!(wire.matches(evidence.identity()).count(), 1);
    let body: Value = serde_json::from_str(wire.split_once("\r\n\r\n").ok_or("no HTTP body")?.1)?;
    let selection = body
        .pointer("/messages/0/content/0/text")
        .and_then(Value::as_str)
        .ok_or("missing selection")?;
    assert!(selection.contains(evidence.identity()) && selection.contains(evidence.digest()));
    let parts = body
        .pointer("/messages/1/content")
        .and_then(Value::as_array)
        .ok_or("missing evidence")?;
    for (name, marker) in [
        ("project", "meaningful-project"),
        ("notes", "A unique inline instruction"),
    ] {
        let part = parts
            .iter()
            .filter_map(|part| part.get("text")?.as_str())
            .find(|s| s.contains(marker))
            .ok_or("missing named content")?;
        let header = part
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("BEGIN MILKDRIFT EVIDENCE "))
            .ok_or("missing evidence label")?;
        let label: Value = serde_json::from_str(header)?;
        assert_eq!(label.get("input"), Some(&json!(name)));
        assert!(label.get("content_digest").is_some());
        assert!(label.get("source").is_none());
    }
    assert_eq!(
        events
            .last()
            .and_then(|event| event.kind().terminal())
            .map(|terminal| terminal.status()),
        Some(TerminalStatus::Success)
    );
    assert!(
        data.published
            .lock()
            .map_err(|_| "publication lock")?
            .iter()
            .any(|(_, _, bytes)| String::from_utf8_lossy(bytes).contains("grounded report"))
    );
    Ok(())
}
