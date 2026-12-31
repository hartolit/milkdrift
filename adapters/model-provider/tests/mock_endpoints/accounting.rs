use super::*;

fn bounded_profile(address: &str, billing: Value) -> TestResult<EndpointProfile> {
    let mut value = serde_json::to_value(profile(
        address,
        "accounted",
        ProviderProtocol::OpenAiCompatible {
            path: "v1/chat/completions".to_owned(),
        },
        AuthMode::NoAuth,
        BTreeSet::from([ModelFeature::SystemRole, ModelFeature::Streaming]),
    )?)?;
    value
        .as_object_mut()
        .ok_or("fixture object absent")?
        .insert("billing".to_owned(), billing);
    value
        .as_object_mut()
        .ok_or("fixture object absent")?
        .insert(
            "token_limits".to_owned(),
            json!({"type":"byte_bpe","template_tokens_per_message":64,
        "template_tokens_per_request":64,"maximum_input_tokens":32768,"maximum_output_tokens":64,
        "output_control":"max_completion_tokens","source":"bounded mock endpoint contract v1"}),
        );
    Ok(serde_json::from_value(value)?)
}

#[test]
fn adaptive_budget_counts_the_sent_bytes_and_refuses_a_missing_single_byte_locally() -> TestResult {
    let data = Arc::new(MockData::default());
    let text = "A quoted observation \"✓\"\n".repeat(80);
    let mut inputs = Vec::new();
    for name in ["first", "second"] {
        let reference = data.install(
            &format!("proof-{name}"),
            "text/plain",
            text.as_bytes().to_vec(),
        )?;
        inputs.push(InputReference::new(
            name,
            InvocationValueReference::Artifact { reference },
        )?);
    }
    let run = |address: &str, tokens: usize, body: usize, inputs: Vec<InputReference>| {
        let profile =
            bounded_profile(address, json!({"type":"unbilled","source":"local fixture"}))?;
        let mut config = serde_json::to_value(profile)?;
        *config
            .pointer_mut("/token_limits/maximum_input_tokens")
            .ok_or("missing input limit")? = json!(tokens);
        *config
            .pointer_mut("/limits/max_request_bytes")
            .ok_or("missing body limit")? = json!(body);
        execute_bound(
            serde_json::from_value(config)?,
            super::uncertainty::ordinary_task(false)?,
            data.clone(),
            Arc::new(InMemorySecretResolver::new()),
            inputs,
        )
    };
    let send = |tokens: usize, body: usize| -> TestResult<String> {
        let (address, server) = serve(
            super::effect_stages::complete_response(),
            "application/json",
        )?;
        run(&address, tokens, body, inputs.clone())?;
        let http = server.join().map_err(|_| "fixture panicked")??;
        let sent = http.split_once("\r\n\r\n").ok_or("missing HTTP body")?.1;
        let published = data.published.lock().map_err(|_| "outputs lock")?;
        let bytes = &published
            .iter()
            .rev()
            .find(|row| row.0 == "model_response")
            .ok_or("missing response")?
            .2;
        let document: Value = serde_json::from_slice(bytes)?;
        let facts = document
            .pointer("/response/provider_metadata/org.milkdrift~1model-accounting")
            .ok_or("missing accounting")?;
        assert_eq!(
            facts
                .get("request_digest")
                .and_then(Value::as_str)
                .ok_or("missing digest")?,
            format!("b3_{}", blake3::hash(sent.as_bytes()))
        );
        let envelope: milkdrift_capability::InvocationAdmissionEnvelope = serde_json::from_value(
            facts
                .get("reservation_envelope")
                .ok_or("missing envelope")?
                .clone(),
        )?;
        // One system message, one joined user turn and the fixed overhead.
        assert_eq!(
            envelope.input_units().bounded(),
            Some(&(sent.len() as u64 + 192))
        );
        Ok(sent.to_owned())
    };
    let full = send(32_768, 32_768)?;
    assert_eq!(full.matches("A quoted observation").count(), 160);
    let compact = send(full.len() + 191, 32_768)?;
    assert_eq!(compact.matches("A quoted observation").count(), 80);
    for marker in [
        "Identical content in input first.",
        "proof-first",
        "proof-second",
        "bounded hostile endpoint",
    ] {
        assert!(compact.contains(marker));
    }
    assert_eq!(compact, send(32_768, compact.len())?);
    assert_eq!(compact, send(compact.len() + 192, 32_768)?);
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let address = listener.local_addr()?.to_string();
    for (tokens, body) in [(compact.len() + 191, 32_768), (32_768, compact.len() - 1)] {
        let refusal = run(&address, tokens, body, inputs.clone())
            .err()
            .ok_or("oversize evidence was sent")?;
        assert!(refusal.to_string().contains("Narrow the selected inputs"));
    }
    // Both named inputs must still be materialized before considering a link.
    data.artifacts
        .lock()
        .map_err(|_| "artifact lock")?
        .remove("proof-second");
    let missing = run(&address, compact.len() + 192, 32_768, inputs.clone())
        .err()
        .ok_or("missing artifact was linked")?;
    assert!(missing.to_string().contains("artifact missing"));
    assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
    Ok(())
}

#[test]
fn prepared_mapping_and_reported_usage_fit_the_supported_tariff_without_relabelling_provider_cost()
-> TestResult {
    use milkdrift_capability::{AdmissionMonetaryBound, InvocationAdmissionEnvelope};
    let (address,server)=serve(json!({"choices":[{"message":{"content":"complete"},"finish_reason":"stop"}],
        "usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5,"prompt_tokens_details":{"cached_tokens":1}}}).to_string(),"application/json")?;
    let profile = bounded_profile(
        &address,
        json!({"type":"text_tariff","currency":"EUR",
        "input_micros_per_million":1,"cached_input_micros_per_million":1,"output_micros_per_million":2,"source":"fixture tariff v1"}),
    )?;
    let data = Arc::new(MockData::default());
    let events = execute(
        profile,
        super::uncertainty::ordinary_task(false)?,
        data.clone(),
        Arc::new(InMemorySecretResolver::new()),
    )?;
    let request = server.join().map_err(|_| "fixture panicked")??;
    let wire: Value = serde_json::from_str(request.split_once("\r\n\r\n").ok_or("body absent")?.1)?;
    assert_eq!(
        wire.get("max_completion_tokens")
            .ok_or("output ceiling absent")?,
        64
    );
    assert!(wire.get("max_tokens").is_none());
    let terminal = events
        .last()
        .and_then(|event| event.kind().terminal())
        .ok_or("terminal absent")?;
    assert_eq!(terminal.status(), TerminalStatus::Success);
    let usage = terminal.usage().ok_or("usage absent")?;
    assert_eq!(usage.cost_micros(), Some(1));
    assert_eq!(usage.currency(), Some("EUR"));
    let published = data.published.lock().map_err(|_| "outputs lock")?;
    let response: Value = serde_json::from_slice(
        &published
            .iter()
            .find(|v| v.0 == "model_response")
            .ok_or("response absent")?
            .2,
    )?;
    assert!(
        response
            .pointer("/response/usage/cost_micros")
            .ok_or("cost absent")?
            .is_null()
    );
    let facts = response
        .pointer("/response/provider_metadata/org.milkdrift~1model-accounting")
        .ok_or("accounting absent")?;
    assert_eq!(
        facts
            .get("cost_basis")
            .ok_or("accounting cost_basis absent")?,
        "tariff_calculated"
    );
    let envelope: InvocationAdmissionEnvelope = serde_json::from_value(
        facts
            .get("reservation_envelope")
            .ok_or("accounting reservation_envelope absent")?
            .clone(),
    )?;
    // The HTTP client enforces the smaller whole-request deadline, not remote compute time.
    assert_eq!(envelope.execution_duration_ms().bounded(), Some(&2_000));
    assert!(
        matches!(envelope.input_units(), AdmissionBound::Bounded(maximum) if usage.input_units().is_some_and(|actual|actual<=*maximum))
    );
    assert!(
        matches!(envelope.output_units(), AdmissionBound::Bounded(maximum) if usage.output_units().is_some_and(|actual|actual<=*maximum))
    );
    assert_eq!(
        envelope.monetary_cost(),
        &AdmissionBound::Bounded(AdmissionMonetaryBound::new(1, "EUR")?)
    );
    Ok(())
}

#[test]
fn complete_but_missing_or_conflicting_model_usage_stays_visible_and_conservative() -> TestResult {
    for (usage, status) in [
        (json!({"prompt_tokens":2}), TerminalStatus::Success),
        (
            json!({"prompt_tokens":2,"completion_tokens":65}),
            TerminalStatus::Uncertain,
        ),
        (
            json!({"prompt_tokens":2,"completion_tokens":1,"cost_micros":1,"currency":"USD"}),
            TerminalStatus::Uncertain,
        ),
        (
            json!({"prompt_tokens":2,"completion_tokens":1,"total_tokens":8}),
            TerminalStatus::Uncertain,
        ),
        (json!(7), TerminalStatus::Uncertain),
        (
            json!({"prompt_tokens":2,"completion_tokens":1,"prompt_tokens_details":7}),
            TerminalStatus::Uncertain,
        ),
        (
            json!({"prompt_tokens":2,"completion_tokens":1,"completion_tokens_details":{"reasoning_tokens":"1"}}),
            TerminalStatus::Uncertain,
        ),
    ] {
        let (address,server)=serve(json!({"choices":[{"message":{"content":"complete"},"finish_reason":"stop"}],"usage":usage}).to_string(),"application/json")?;
        let profile = bounded_profile(
            &address,
            json!({"type":"unbilled","source":"operator fixture v1"}),
        )?;
        let data = Arc::new(MockData::default());
        let events = execute(
            profile,
            super::uncertainty::ordinary_task(false)?,
            data.clone(),
            Arc::new(InMemorySecretResolver::new()),
        )?;
        server.join().map_err(|_| "fixture panicked")??;
        let terminal = events
            .last()
            .and_then(|event| event.kind().terminal())
            .ok_or("terminal absent")?;
        assert_eq!(terminal.status(), status);
        if status == TerminalStatus::Success {
            assert!(
                terminal
                    .usage()
                    .ok_or("usage absent")?
                    .output_units()
                    .is_none()
            );
        } else if let Some(response) = data
            .published
            .lock()
            .map_err(|_| "outputs lock")?
            .iter()
            .find(|v| v.0 == "model_response")
        {
            let response: Value = serde_json::from_slice(&response.2)?;
            let facts = response
                .pointer("/response/provider_metadata/org.milkdrift~1model-accounting")
                .ok_or("accounting absent")?;
            assert_eq!(
                facts
                    .get("cost_basis")
                    .ok_or("accounting cost_basis absent")?,
                "unresolved"
            );
            assert!(
                facts
                    .get("accounted_cost_micros")
                    .ok_or("accounting accounted_cost_micros absent")?
                    .is_null()
            );
            if response
                .pointer("/response/usage/cost_micros")
                .ok_or("cost absent")?
                .is_u64()
            {
                assert_eq!(
                    response
                        .pointer("/response/usage/cost_micros")
                        .ok_or("cost absent")?,
                    1
                );
                assert!(
                    terminal
                        .usage()
                        .ok_or("usage absent")?
                        .cost_micros()
                        .is_none()
                );
            }
        }
    }
    Ok(())
}

#[test]
fn nullable_usage_details_preserve_raw_evidence_and_settle_in_both_response_modes() -> TestResult {
    let raw_usage = json!({"prompt_tokens":3,"completion_tokens":2,"total_tokens":5,
        "prompt_tokens_details":{"cached_tokens":null,"audio_tokens":null},
        "completion_tokens_details":{"reasoning_tokens":1,"audio_tokens":null,
            "accepted_prediction_tokens":null,"rejected_prediction_tokens":null}});
    for streaming in [false, true] {
        let body = if streaming {
            format!(
                "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                json!({"choices":[{"index":0,"delta":{"content":"complete"},"finish_reason":"stop"}],"usage":null}),
                json!({"choices":[],"usage":raw_usage})
            )
        } else {
            json!({"choices":[{"message":{"content":"complete"},"finish_reason":"stop"}],
                "usage":raw_usage})
            .to_string()
        };
        let (address, server) = serve(
            body,
            if streaming {
                "text/event-stream"
            } else {
                "application/json"
            },
        )?;
        let profile = bounded_profile(
            &address,
            json!({"type":"text_tariff","currency":"EUR",
            "input_micros_per_million":1,"cached_input_micros_per_million":1,
            "output_micros_per_million":2,"source":"fixture tariff v1"}),
        )?;
        let data = Arc::new(MockData::default());
        let events = execute(
            profile,
            super::uncertainty::ordinary_task(streaming)?,
            data.clone(),
            Arc::new(InMemorySecretResolver::new()),
        )?;
        server.join().map_err(|_| "fixture panicked")??;
        let terminal = events
            .last()
            .and_then(|event| event.kind().terminal())
            .ok_or("terminal absent")?;
        assert_eq!(
            terminal.status(),
            TerminalStatus::Success,
            "streaming={streaming}"
        );
        assert_eq!(
            terminal.usage().ok_or("usage absent")?.cost_micros(),
            Some(1)
        );
        let published = data.published.lock().map_err(|_| "outputs lock")?;
        let response: Value = serde_json::from_slice(
            &published
                .iter()
                .find(|v| v.0 == "model_response")
                .ok_or("response absent")?
                .2,
        )?;
        assert_eq!(
            *response
                .pointer("/response/provider_metadata/org.milkdrift.openai~1response/usage")
                .ok_or("raw usage absent")?,
            raw_usage
        );
        assert!(
            response
                .pointer("/response/usage/cached_input_units")
                .ok_or("cache usage absent")?
                .is_null()
        );
        assert!(
            response
                .pointer("/response/usage/cost_micros")
                .ok_or("cost absent")?
                .is_null()
        );
    }
    Ok(())
}

#[test]
fn streamed_partial_usage_cannot_erase_a_prior_charge_or_output_count() -> TestResult {
    for earlier in [
        json!({"cost_micros":1,"currency":"USD"}),
        json!({"completion_tokens":65}),
    ] {
        let body = format!(
            "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"delta":{"content":"complete"},"finish_reason":"stop"}],"usage":earlier}),
            json!({"choices":[],"usage":{"prompt_tokens":2,"completion_tokens":1}})
        );
        let (address, server) = serve(body, "text/event-stream")?;
        let profile = bounded_profile(
            &address,
            json!({"type":"unbilled","source":"operator fixture v1"}),
        )?;
        let data = Arc::new(MockData::default());
        let events = execute(
            profile,
            super::uncertainty::ordinary_task(true)?,
            data.clone(),
            Arc::new(InMemorySecretResolver::new()),
        )?;
        server.join().map_err(|_| "fixture panicked")??;
        let terminal = events
            .last()
            .and_then(|event| event.kind().terminal())
            .ok_or("terminal absent")?;
        assert_eq!(
            terminal.status(),
            TerminalStatus::Uncertain,
            "earlier={earlier}"
        );
        assert!(
            terminal
                .usage()
                .ok_or("usage absent")?
                .input_units()
                .is_none()
        );
        assert!(
            data.published
                .lock()
                .map_err(|_| "outputs lock")?
                .is_empty()
        );
    }
    Ok(())
}
