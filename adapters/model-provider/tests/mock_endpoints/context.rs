use super::*;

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
