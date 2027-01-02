use super::*;

#[test]
fn streaming_cancellation_is_cooperative_and_does_not_claim_remote_termination() -> TestResult {
    let CancellableStream {
        address,
        ready,
        release,
        server,
    } = serve_cancellable_stream(format!(
        "data: {}\n\n",
        json!({"choices":[{"delta":{"content":"partial"},"finish_reason":null}]})
    ))?;
    let profile = profile(
        &address,
        "openai-cancel",
        ProviderProtocol::OpenAiCompatible {
            path: "v1/chat/completions".to_owned(),
        },
        AuthMode::NoAuth,
        BTreeSet::from([ModelFeature::Streaming, ModelFeature::SystemRole]),
    )?;
    let task = ModelTaskRequest::new(
        vec![Message::new(
            MessageRole::User,
            vec![ContentPart::Text {
                text: "wait".to_owned(),
            }],
            None,
        )?],
        Vec::new(),
        None,
        None,
        64,
        true,
        BTreeMap::new(),
    )?;
    let capability = CapabilityId::new("model-mock")?;
    let descriptor = descriptor_for_profile(capability.clone(), &profile)?;
    let snapshot = ResolvedCapabilitySnapshot::from_descriptor(
        &descriptor,
        &OperationId::new("model.generate")?,
    )?;
    let data = Arc::new(MockData::default());
    let request = request(&capability, &profile, task, Vec::new())?;
    let context = AdapterExecutionContext::direct(DirectInputSelection::new(&request, 1_048_576)?);
    let invocation = request.invocation().clone();
    let adapter = Arc::new(ModelEndpointAdapter::new(
        capability,
        profile,
        Arc::new(InMemorySecretResolver::new()),
        data,
    )?);
    adapter.start()?;
    let reporter = Arc::new(Reporter::default());
    let worker_adapter = adapter.clone();
    let worker_reporter = reporter.clone();
    let worker = thread::spawn(move || {
        worker_adapter.execute(
            &AdapterInvocation::with_context(&snapshot, &request, &context),
            worker_reporter.as_ref(),
        )
    });
    ready.recv_timeout(Duration::from_secs(2))?;
    let acknowledgement = adapter.cancel(&CancellationRequest::new(invocation, 1, "stop")?)?;
    assert!(acknowledgement.accepted());
    assert!(!acknowledgement.terminal_boundary());
    release.send(())?;
    worker.join().map_err(|_| "adapter worker panicked")??;
    server.join().map_err(|_| "server panicked")??;
    let events = reporter.events()?;
    assert_eq!(
        events
            .last()
            .and_then(|event| event.kind().terminal())
            .map(|terminal| terminal.status()),
        Some(TerminalStatus::Uncertain)
    );
    let terminal = events
        .last()
        .and_then(|event| event.kind().terminal())
        .ok_or("cancellation omitted its uncertain terminal")?;
    assert_eq!(terminal.side_effect(), SideEffectClass::Unknown);
    assert_eq!(
        terminal.failure().map(|failure| failure.code()),
        Some("model_cancellation_unconfirmed")
    );
    Ok(())
}

#[test]
fn malformed_and_truncated_provider_responses_remain_uncertain_without_partial_artifacts()
-> TestResult {
    let cases = [
        ("malformed-json", "application/json", "{".to_owned(), false),
        (
            "truncated-sse",
            "text/event-stream",
            format!(
                "data: {}\n\ndata: {{\"choices\"",
                json!({"choices":[{"delta":{"content":"partial"},"finish_reason":null}]})
            ),
            true,
        ),
    ];
    for (identity, media_type, body, streaming) in cases {
        let (address, server) = serve(body, media_type)?;
        let profile = profile(
            &address,
            identity,
            ProviderProtocol::OpenAiCompatible {
                path: "v1/chat/completions".to_owned(),
            },
            AuthMode::NoAuth,
            BTreeSet::from([ModelFeature::Streaming, ModelFeature::SystemRole]),
        )?;
        let data = Arc::new(MockData::default());
        let events = execute(
            profile,
            ordinary_task(streaming)?,
            data.clone(),
            Arc::new(InMemorySecretResolver::new()),
        )?;
        server.join().map_err(|_| "server panicked")??;
        assert_uncertain_without_outputs(&events, data.as_ref())?;
        if streaming {
            assert!(events.iter().any(|event| event.kind().progress().is_some()));
        }
    }
    Ok(())
}

#[test]
fn duplicate_command_settings_never_publish_executable_tool_calls() -> TestResult {
    // Keep the duplicate in raw JSON, split across stream events and spelled
    // differently on the wire. Both keys decode to the same setting.
    for (tail, valid) in [("}}}", true), (r#","tempor\u0061ry":false}}}"#, false)] {
        for (protocol, streaming, body) in command_replies(tail) {
            if streaming && valid {
                let repeated_index = body.replacen(r#""index":0"#, r#""index":1,"index":0"#, 1);
                check_command_reply(protocol.clone(), streaming, repeated_index, false)?;
            }
            check_command_reply(protocol, streaming, body, valid)?;
        }
    }
    Ok(())
}

fn command_replies(tail: &str) -> [(ProviderProtocol, bool, String); 4] {
    let head = r#"{"inputs":{"command":{"argv":["/usr/bin/true"],"temporary":true"#;
    let arguments = format!("{head}{tail}");
    let openai = ProviderProtocol::OpenAiCompatible {
        path: "v1/chat/completions".to_owned(),
    };
    let anthropic = ProviderProtocol::Anthropic {
        version: "2023-06-01".to_owned(),
        path: "v1/messages".to_owned(),
    };
    let openai_reply = json!({"choices":[{"finish_reason":"tool_calls","message":{"tool_calls":[{
        "id":"call","type":"function","function":{"name":"process_0","arguments":arguments}
    }]}}]})
    .to_string();
    let anthropic_reply = r#"{"content":[{"type":"tool_use","id":"call","name":"process_0","input":ARGS}],"stop_reason":"tool_use"}"#
        .replace("ARGS", &arguments);
    let openai_stream = [
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call","type":"function",
            "function":{"name":"process_0","arguments":head}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":tail}}]},
            "finish_reason":"tool_calls"}]}),
    ];
    let anthropic_stream = [
        json!({"type":"message_start","message":{}}),
        json!({"type":"content_block_start","index":0,
            "content_block":{"type":"tool_use","id":"call","name":"process_0","input":{}}}),
        json!({"type":"content_block_delta","index":0,
            "delta":{"type":"input_json_delta","partial_json":head}}),
        json!({"type":"content_block_delta","index":0,
            "delta":{"type":"input_json_delta","partial_json":tail}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"}}),
        json!({"type":"message_stop"}),
    ];
    let stream = |events: &[Value]| {
        events
            .iter()
            .map(|event| format!("data: {event}\n\n"))
            .collect::<String>()
    };
    [
        (openai.clone(), false, openai_reply),
        (anthropic.clone(), false, anthropic_reply),
        (openai, true, stream(&openai_stream) + "data: [DONE]\n\n"),
        (anthropic, true, stream(&anthropic_stream)),
    ]
}

fn check_command_reply(
    protocol: ProviderProtocol,
    streaming: bool,
    body: String,
    valid: bool,
) -> TestResult {
    let media_type = if streaming {
        "text/event-stream"
    } else {
        "application/json"
    };
    let (address, server) = serve(body, media_type)?;
    let profile = profile(
        &address,
        "command-tools",
        protocol,
        AuthMode::NoAuth,
        BTreeSet::from([
            ModelFeature::Streaming,
            ModelFeature::SystemRole,
            ModelFeature::Tools,
        ]),
    )?;
    let task = ModelTaskRequest::new(
        ordinary_task(streaming)?.messages().to_vec(),
        vec![ToolDefinition::new(
            "process_0",
            "project command",
            BoundedJson::new(json!({"type":"object"}))?,
        )?],
        None,
        None,
        64,
        streaming,
        BTreeMap::new(),
    )?;
    let data = Arc::new(MockData::default());
    let events = execute(
        profile,
        task,
        data.clone(),
        Arc::new(InMemorySecretResolver::new()),
    )?;
    server.join().map_err(|_| "server panicked")??;
    if valid {
        assert!(events.iter().any(|event| {
            event
                .kind()
                .output()
                .is_some_and(|(name, _)| name == "tool_calls")
        }));
    } else {
        assert_uncertain_without_outputs(&events, data.as_ref())?;
    }
    Ok(())
}

#[test]
fn response_bounds_and_idle_timeout_remain_uncertain() -> TestResult {
    let (address, oversized_server) = serve("x".repeat(2_048), "application/json")?;
    let mut bounded_limits = limits();
    bounded_limits.max_response_bytes = 1_024;
    let bounded_profile = profile_with_limits(
        &address,
        "oversized-response",
        ProviderProtocol::OpenAiCompatible {
            path: "v1/chat/completions".to_owned(),
        },
        AuthMode::NoAuth,
        BTreeSet::from([ModelFeature::SystemRole]),
        bounded_limits,
    )?;
    let bounded_data = Arc::new(MockData::default());
    let bounded_events = execute(
        bounded_profile,
        ordinary_task(false)?,
        bounded_data.clone(),
        Arc::new(InMemorySecretResolver::new()),
    )?;
    oversized_server.join().map_err(|_| "server panicked")??;
    assert_uncertain_without_outputs(&bounded_events, bounded_data.as_ref())?;

    let (address, stalled_server) = serve_stalled_body()?;
    let mut timeout_limits = limits();
    timeout_limits.connect_timeout_ms = 50;
    timeout_limits.request_timeout_ms = 100;
    timeout_limits.idle_timeout_ms = 50;
    let stalled_profile = profile_with_limits(
        &address,
        "stalled-response",
        ProviderProtocol::OpenAiCompatible {
            path: "v1/chat/completions".to_owned(),
        },
        AuthMode::NoAuth,
        BTreeSet::from([ModelFeature::SystemRole]),
        timeout_limits,
    )?;
    let stalled_data = Arc::new(MockData::default());
    let stalled_events = execute(
        stalled_profile,
        ordinary_task(false)?,
        stalled_data.clone(),
        Arc::new(InMemorySecretResolver::new()),
    )?;
    stalled_server.join().map_err(|_| "server panicked")??;
    assert_uncertain_without_outputs(&stalled_events, stalled_data.as_ref())?;
    Ok(())
}

#[test]
fn connection_close_after_request_entry_is_a_bounded_external_failure() -> TestResult {
    let (address, server) = serve_drop_after_request()?;
    let profile = profile(
        &address,
        "post-entry-close",
        ProviderProtocol::OpenAiCompatible {
            path: "v1/chat/completions".to_owned(),
        },
        AuthMode::NoAuth,
        BTreeSet::from([ModelFeature::SystemRole]),
    )?;
    let error = execute(
        profile,
        ordinary_task(false)?,
        Arc::new(MockData::default()),
        Arc::new(InMemorySecretResolver::new()),
    )
    .err()
    .ok_or("closed provider connection unexpectedly completed")?;
    server.join().map_err(|_| "server panicked")??;
    let message = error.to_string();
    assert!(message.contains("transport failed after request entry"));
    assert!(!message.contains("HTTP/1.1"));
    Ok(())
}

pub(super) fn ordinary_task(streaming: bool) -> TestResult<ModelTaskRequest> {
    Ok(ModelTaskRequest::new(
        vec![Message::new(
            MessageRole::User,
            vec![ContentPart::Text {
                text: "bounded hostile endpoint".to_owned(),
            }],
            None,
        )?],
        Vec::new(),
        None,
        None,
        64,
        streaming,
        BTreeMap::new(),
    )?)
}

fn assert_uncertain_without_outputs(events: &[InvocationEvent], data: &MockData) -> TestResult {
    let terminal = events
        .last()
        .and_then(|event| event.kind().terminal())
        .ok_or("hostile response omitted terminal evidence")?;
    assert_eq!(terminal.status(), TerminalStatus::Uncertain);
    assert_eq!(terminal.side_effect(), SideEffectClass::Unknown);
    assert!(events.iter().all(|event| event.kind().output().is_none()));
    assert!(
        data.published
            .lock()
            .map_err(|_| "published lock")?
            .is_empty()
    );
    Ok(())
}
