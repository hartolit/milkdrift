//! A controlled Rust HTTP provider observes actual supplied text and captured file bytes.
use super::support::*;
use milkdrift_capability::{
    ArtifactReference, BoundedJson, InputReference, InvocationRequest, InvocationValueReference,
    TerminalStatus,
};
use milkdrift_control_protocol::{HostRole, InputUploadRequest};
use milkdrift_peer_protocol::{
    DirectInvocationDraft, InvocationAcceptance, InvocationLookup, PeerRequestId,
};
use serde_json::{Value, json};

pub(super) struct ModelFixture {
    pub(super) address: SocketAddr,
    pub(super) requests: Arc<std::sync::Mutex<Vec<Value>>>,
    task: JoinHandle<std::io::Result<()>>,
}
impl ModelFixture {
    async fn start() -> TestResult<Self> {
        Self::serve(|body| {
            let text = body.to_string();
            if text.contains("Unsupported response fixture") {
                return json!({"message":{"content":"unusable","reasoning_content":42},"finish_reason":"stop"});
            }
            let project = if text.contains("Harbor Host 1.4") { "Harbor" } else { "Lantern" };
            let report = json!({
                "project":project,
                "summary":format!("{project} release notes from the supplied brief and captured project file"),
                "captured_file":text.contains("captured Cargo evidence"),
                "request_bytes":text.len()
            });
            answer(&report.to_string())
        }).await
    }

    pub(super) async fn serve(
        respond: impl Fn(&Value) -> Value + Send + Sync + Clone + 'static,
    ) -> TestResult<Self> {
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = requests.clone();
        let app = axum::Router::new().route(
            "/v1/chat/completions",
            axum::routing::post(move |axum::Json(body): axum::Json<Value>| async move {
                let response = json!({
                    "id":"controlled","model":body.get("model"),"choices":[respond(&body)],
                    "usage":{"prompt_tokens":20,"completion_tokens":10,"total_tokens":30}
                });
                captured
                    .lock()
                    .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?
                    .push(body);
                Ok::<_, axum::http::StatusCode>(axum::Json(response))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let task = tokio::spawn(async move { axum::serve(listener, app).await });
        Ok(Self {
            address,
            requests,
            task,
        })
    }
}

pub(super) fn answer(text: &str) -> Value {
    json!({"index":0,"message":{"role":"assistant","content":text},"finish_reason":"stop"})
}

impl Drop for ModelFixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn malformed_model_response_explains_uncertainty_on_the_card_and_in_detail() -> TestResult {
    let directory = TempDir::new()?;
    let model = ModelFixture::start().await?;
    let config = configuration_with_model(&directory, model.address, 2)?;
    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let mut request = create_request("unsupported-model", true);
    let task = request.tasks.first_mut().ok_or("missing model task")?;
    task.definition = task_definition("writing-model", "model.generate");
    task.definition.instructions = "Unsupported response fixture".into();
    let receipt = daemon.client.create_workflow(&request).await?;
    let task = wait_task(
        &daemon.client,
        &receipt.workflow_id,
        receipt.aliases.get("inspect").ok_or("alias absent")?,
        TaskStateDto::Uncertain,
    )
    .await?;
    let page = daemon.client.workflow(&receipt.workflow_id).await?;
    let summary = page.tasks.first().ok_or("missing summary")?;
    assert_eq!(summary.reason, task.reason);
    let reason = task.reason.ok_or("missing failure explanation")?;
    assert!(reason.contains("could not read the model response"));
    assert!(reason.contains("whether the reply reached its token limit"));
    assert!(reason.contains("Earlier tool calls may have changed files"));
    assert!(reason.ends_with("(malformed_response)"));
    assert!(!reason.contains("InvocationFailure"));
    assert!(task.result.ok_or("missing terminal")?.outputs.is_empty());
    daemon
        .client
        .change_workflow(
            &receipt.workflow_id,
            &ChangeWorkflowRequest {
                request_id: task.stop_request_id,
                expected_generation: page.generation,
                changes: vec![TaskChangeDto::Stop {
                    task: task.id.clone(),
                }],
            },
        )
        .await?;
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        loop {
            let current = daemon.client.task(&receipt.workflow_id, &task.id).await?;
            let detail = current.reason.ok_or("missing stop status")?;
            if detail.contains("Earlier failure") {
                assert!(detail.starts_with("stop request outcome is unresolved"));
                assert!(detail.ends_with(&reason));
                let page = daemon.client.workflow(&receipt.workflow_id).await?;
                let summary = page.tasks.first().ok_or("missing summary")?;
                assert_eq!(summary.reason.as_deref(), detail.lines().next());
                return TestResult::Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await??;
    daemon.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn controlled_model_uses_selected_text_and_file_then_only_the_named_answer_after_restart()
-> TestResult {
    let directory = TempDir::new()?;
    let model = ModelFixture::start().await?;
    let config = configuration_with_model(&directory, model.address, 2)?;
    let plan = config.validate(directory.path())?;
    let daemon = start(plan.clone(), CONTROLLER_TOKEN).await?;
    let session = daemon.client.task_session().await?;
    let contract = session
        .authoring
        .iter()
        .find(|contract| contract.capability.id == "writing-model")
        .ok_or("model authoring contract missing")?;
    assert_eq!(contract.category, "model");
    assert!(
        !contract.supports_actions && !contract.supports_tools && !contract.supports_file_tools
    );
    assert!(contract.allows_additional_inputs && contract.inputs.is_empty());
    assert_eq!(contract.default_output.as_deref(), Some("model_response"));
    assert!(
        contract
            .outputs
            .iter()
            .any(|output| output.name == "final_text" && !output.required)
    );
    assert!(
        contract
            .outputs
            .iter()
            .any(|output| output.name == "structured_output" && !output.required)
    );
    let bytes = "captured Cargo evidence\n[package]\nname = \"release-notes\"\n";
    let file = daemon
        .client
        .upload_task_input(&TaskUploadRequest {
            request_id: "model-file".into(),
            name: "Cargo.toml".into(),
            media_type: "text/plain".into(),
            text: bytes.into(),
        })
        .await?;
    let mut request = create_request("controlled-model", true);
    request.finish_when_settled = false;
    let task = request.tasks.first_mut().ok_or("model task missing")?;
    task.definition = task_definition("writing-model", "model.generate");
    task.definition.inputs.insert(
        "file".into(),
        InputBinding::Supplied {
            name: "file".into(),
            optional: false,
        },
    );
    request.inputs.insert(
        "brief".into(),
        InputValue::Text {
            text: "Write release notes for Harbor Host 1.4 using the captured file".into(),
        },
    );
    request.inputs.insert(
        "file".into(),
        InputValue::Uploaded {
            input_id: file.input_id,
        },
    );
    // Even a direct client without the optional generation guard gets a refusal before
    // acceptance, leaving its request ID available for the corrected plain task.
    let mut invalid = request.clone();
    let definition = &mut invalid
        .tasks
        .first_mut()
        .ok_or("model task absent")?
        .definition;
    definition.actions = Some(milkdrift_control_protocol::tasks::TaskActionPolicyDto {
        automatic_repair: false,
        require_project_check: false,
    });
    assert!(
        matches!(daemon.client.create_workflow(&invalid).await, Err(milkdrift_control_client::ClientError::Api(error)) if error.code == milkdrift_control_protocol::ErrorCode::InvalidInput && error.message.contains("cannot propose"))
    );
    let definition = &mut invalid
        .tasks
        .first_mut()
        .ok_or("model task absent")?
        .definition;
    definition.actions = None;
    definition.tools = vec![milkdrift_control_protocol::tasks::TaskToolDto::Process {
        capability: milkdrift_control_protocol::tasks::TaskCapability {
            id: "golden-local-process".into(),
            operation: "process.execute".into(),
        },
    }];
    assert!(
        matches!(daemon.client.create_workflow(&invalid).await, Err(milkdrift_control_client::ClientError::Api(error)) if error.code == milkdrift_control_protocol::ErrorCode::InvalidInput && error.message.contains("cannot use"))
    );
    assert!(
        model
            .requests
            .lock()
            .map_err(|_| "fixture lock")?
            .is_empty()
    );
    let accepted = daemon.client.create_workflow(&request).await?;
    let task = accepted.aliases.get("inspect").ok_or("alias absent")?;
    wait_task(
        &daemon.client,
        &accepted.workflow_id,
        task,
        TaskStateDto::Completed,
    )
    .await?;
    let result = daemon
        .client
        .task_result(&accepted.workflow_id, task)
        .await?;
    assert!(
        result.text.contains("Harbor") && result.text.contains("captured_file"),
        "{result:?}"
    );
    assert_eq!(result.follow_up_output.as_deref(), Some("final_text"));
    assert!(result.text.contains("true"));
    assert!(
        result.text.starts_with("{\"captured_file\":true,"),
        "the final answer must precede canonical provider metadata: {}",
        result.text
    );
    let complete = reqwest::Client::new()
        .get(daemon.endpoint.join(&format!(
            "v1/workflows/{}/tasks/{task}/result/content",
            accepted.workflow_id
        ))?)
        .bearer_auth(CONTROLLER_TOKEN)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    assert!(complete.starts_with("{\"captured_file\":true,"));
    assert!(
        complete.contains("schema_version"),
        "canonical response remains in the complete result"
    );
    assert_eq!(
        result.digest,
        format!("b3_{}", blake3::hash(complete.as_bytes()))
    );
    let captured = model
        .requests
        .lock()
        .map_err(|_| "fixture request lock poisoned")?
        .clone();
    assert_eq!(captured.len(), 1);
    let body = captured.first().ok_or("model request missing")?.to_string();
    assert!(body.contains("Harbor Host 1.4") && body.contains("captured Cargo evidence"));
    assert!(!result.artifacts.is_empty());
    daemon.stop().await?;
    let restarted = start(plan, CONTROLLER_TOKEN).await?;
    let fresh = client(&restarted.endpoint, CONTROLLER_TOKEN)?;
    let discovered = fresh.workflows("Harbor", None, 10).await?;
    assert!(
        discovered
            .items
            .iter()
            .any(|workflow| workflow.id == accepted.workflow_id)
    );
    assert_eq!(
        fresh.task_result(&accepted.workflow_id, task).await?,
        result
    );
    assert_eq!(
        model
            .requests
            .lock()
            .map_err(|_| "fixture request lock poisoned")?
            .len(),
        1
    );
    let question = "Which project did the report describe?";
    let receipt = cli_ok(
        &restarted,
        &directory,
        "answer-follow-up",
        &[
            "workflow",
            "follow-up",
            &accepted.workflow_id,
            question,
            "--from",
            task,
        ],
    )?;
    let next = receipt
        .pointer("/aliases/work")
        .and_then(Value::as_str)
        .ok_or("follow-up was not accepted")?;
    let follow = wait_task(&fresh, &accepted.workflow_id, next, TaskStateDto::Completed).await?;
    let answer = result
        .outputs
        .get("final_text")
        .and_then(|output| output.artifact_id.as_deref())
        .ok_or("answer unavailable")?;
    let inputs = follow.frozen.ok_or("follow-up start absent")?.inputs;
    assert_eq!(inputs.len(), 1);
    assert_eq!(
        inputs
            .get("context")
            .and_then(|input| input.artifact_id.as_deref()),
        Some(answer)
    );
    let requests = model
        .requests
        .lock()
        .map_err(|_| "fixture request lock poisoned")?
        .clone();
    assert_eq!(requests.len(), 2);
    let request = requests.last().ok_or("follow-up absent")?;
    let body = request.to_string();
    assert!(body.contains(question) && body.contains("Harbor release notes"));
    assert!(!body.contains("Harbor Host 1.4") && !body.contains("captured Cargo evidence"));
    assert!(
        request
            .get("messages")
            .and_then(Value::as_array)
            .ok_or("messages absent")?
            .iter()
            .all(|message| matches!(
                message.get("role").and_then(Value::as_str),
                Some("user" | "system")
            ))
    );
    restarted.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_model_refuses_old_sessions_and_generic_parts_before_acceptance_and_preserves_exact_replay()
-> TestResult {
    let directory = TempDir::new()?;
    let model = ModelFixture::start().await?;
    let mut config = configuration_with_model(&directory, model.address, 1)?;
    config.role = HostRole::ExecutionOnly;
    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let client = &daemon.client;
    let host = client.execution_discovery().await?.host;
    let mut document: Value = serde_json::from_slice(include_bytes!(
        "../../../../examples/operator/direct-model-task.json"
    ))?;
    *document
        .pointer_mut("/request/streaming")
        .ok_or("streaming absent")? = json!(false);
    let inline = |value| -> TestResult<InputReference> {
        Ok(InputReference::new(
            "milkdrift.model_task",
            InvocationValueReference::Inline {
                value: BoundedJson::new(value)?,
            },
        )?)
    };
    let mut draft = DirectInvocationDraft {
        host,
        request_id: PeerRequestId::new("direct-model")?,
        capability: CapabilityId::new("writing-model")?,
        operation: OperationId::new("model.generate")?,
        inputs: vec![inline(document.clone())?],
        limits: None,
    };
    let fresh = client.prepare_invocation(&draft).await?;
    let upload = async |name: &str, value: &Value| -> TestResult<InputReference> {
        let metadata = client
            .upload_input(&InputUploadRequest::from_content(
                draft.host.to_string(),
                format!("{name}-document"),
                "application/json".into(),
                "restricted".into(),
                &serde_json::to_vec(value)?,
            )?)
            .await?;
        Ok(InputReference::new(
            "milkdrift.model_task",
            InvocationValueReference::Artifact {
                reference: ArtifactReference::new(
                    metadata.artifact_id,
                    metadata.digest,
                    Some(metadata.content_type),
                    Some(metadata.size),
                )?,
            },
        )?)
    };
    let fresh_upload = upload("fresh", &document).await?;
    let mut invalid = Vec::new();
    for kind in ["file", "artifact"] {
        let mut generic = document.clone();
        *generic
            .pointer_mut("/request/messages/0/parts/0")
            .ok_or("missing message part")? = json!({
            "type":kind,
            "reference":{"identity":"notes","digest":"a".repeat(64),
                         "size_bytes":18,"media_type":"text/plain"}
        });
        invalid.push((kind, generic));
    }
    *document
        .pointer_mut("/request/session")
        .ok_or("session absent")? = json!({"type":"provider_managed","session_id":"previous"});
    let managed = inline(document.clone())?;
    *document
        .pointer_mut("/request/session")
        .ok_or("session absent")? = json!({
        "type":"explicit_continuation",
        "manifest":{"identity":"manifest","digest":"0".repeat(64),"size_bytes":1,
            "media_type":"application/vnd.milkdrift.context-manifest.v2+json"},
        "response":{"identity":"response","digest":"1".repeat(64),"size_bytes":1,
            "media_type":"application/vnd.milkdrift.model-response.v1+json"}
    });
    invalid.push(("history", document));
    let mut refused = vec![managed];
    for (name, value) in invalid {
        refused.push(upload(name, &value).await?);
        refused.push(inline(value)?);
    }
    let mut stale = fresh.clone();
    for input in refused {
        draft.inputs = vec![input];
        assert!(matches!(client.prepare_invocation(&draft).await,
            Err(ClientError::Api(error)) if error.code == ErrorCode::InvalidInput
                && error.message.contains("fresh model")));
        // A caller can submit a saved request without first asking this daemon to prepare it.
        stale.request = InvocationRequest::new(
            fresh.request.invocation().clone(),
            draft.capability.clone(),
            draft.operation.clone(),
            fresh.request.provider_profile().cloned(),
            None,
            draft.inputs.clone(),
            BTreeMap::new(),
        )?;
        assert!(matches!(client.invoke(&stale).await?,
            InvocationAcceptance::Rejected { code, retryable: false, known_execution: None, .. }
                if code == "invalid_model_input"));
        assert!(matches!(
            client.invocation_lookup(&draft.request_id).await?,
            InvocationLookup::NotAccepted { .. }
        ));
    }
    assert!(
        model
            .requests
            .lock()
            .map_err(|_| "fixture lock")?
            .is_empty()
    );
    draft.inputs = vec![fresh_upload];
    draft.request_id = PeerRequestId::new("direct-upload")?;
    let uploaded = client.prepare_invocation(&draft).await?;
    for request in [fresh, uploaded] {
        let InvocationAcceptance::Accepted {
            execution,
            replayed: false,
            ..
        } = client.invoke(&request).await?
        else {
            return Err("corrected request did not retain the free key".into());
        };
        assert!(matches!(
            client.invoke(&request).await?,
            InvocationAcceptance::Accepted { replayed: true, execution: same, .. } if same == execution
        ));
        if request.request_id == stale.request_id {
            assert!(matches!(
                client.invoke(&stale).await?,
                InvocationAcceptance::Rejected { code, known_execution: Some(same), .. }
                    if code == "idempotency_conflict" && same == execution
            ));
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let page = client.invocation_observations(&execution, 0, 32).await?;
            if page.closed {
                let terminal = page
                    .observations
                    .iter()
                    .find_map(|item| item.event.kind().terminal())
                    .ok_or("model terminal missing")?;
                assert_eq!(terminal.status(), TerminalStatus::Success, "{page:?}");
                break;
            }
            if tokio::time::Instant::now() > deadline {
                return Err("direct model did not finish".into());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    assert_eq!(model.requests.lock().map_err(|_| "fixture lock")?.len(), 2);
    daemon.stop().await
}
pub(super) fn model_profile(
    directory: &TempDir,
    address: std::net::SocketAddr,
    concurrency: u32,
    profile_id: &str,
    model: &str,
    extra_features: &[milkdrift_model_provider::ModelFeature],
) -> TestResult<std::path::PathBuf> {
    use milkdrift_model_provider::{
        AuthMode, BillingTerms, EndpointLimits, EndpointProfile, ModelFeature, ModelTokenLimits,
        ProviderProtocol, ProxyPolicy, RedirectPolicy, TlsPolicy,
    };
    let mut features = std::collections::BTreeSet::from([ModelFeature::SystemRole]);
    features.extend(extra_features.iter().cloned());
    let profile = EndpointProfile::new(
        milkdrift_capability::ProviderProfileRef::new(profile_id)?,
        1,
        ProviderProtocol::OpenAiCompatible {
            path: "v1/chat/completions".into(),
        },
        format!("http://{address}"),
        model,
        AuthMode::NoAuth,
        EndpointLimits {
            connect_timeout_ms: 1000,
            request_timeout_ms: 5000,
            idle_timeout_ms: 5000,
            max_request_bytes: 262_144,
            max_response_bytes: 262_144,
            max_headers: 64,
            max_header_bytes: 65_536,
            max_stream_line_bytes: 4096,
            max_stream_event_bytes: 65_536,
            max_fragment_bytes: 4096,
        },
        RedirectPolicy::Deny,
        TlsPolicy::WebPkiRoots,
        ProxyPolicy::Disabled,
        features,
        concurrency,
        true,
        std::collections::BTreeSet::from(["127.0.0.1".into()]),
        std::collections::BTreeSet::from(["test".into()]),
        BTreeMap::new(),
        BillingTerms::Unbilled {
            source: "controlled loopback fixture".into(),
        },
        ModelTokenLimits::ByteBpe {
            template_tokens_per_message: 64,
            template_tokens_per_request: 64,
            maximum_input_tokens: 32768,
            maximum_output_tokens: 65536,
            output_control: milkdrift_model_provider::OutputTokenControl::MaxTokens,
            source: "controlled loopback fixture with bounded encoded input".into(),
        },
    )?;
    let path = directory.path().join(format!("{profile_id}.json"));
    fs::write(&path, profile.to_canonical_json()?)?;
    Ok(path)
}

pub(super) fn configuration_with_model(
    directory: &TempDir,
    address: std::net::SocketAddr,
    concurrency: u32,
) -> TestResult<DaemonConfig> {
    configuration_with_features(directory, address, concurrency, &[])
}

pub(super) fn configuration_with_features(
    directory: &TempDir,
    address: std::net::SocketAddr,
    concurrency: u32,
    features: &[milkdrift_model_provider::ModelFeature],
) -> TestResult<DaemonConfig> {
    let path = model_profile(
        directory,
        address,
        concurrency,
        "writing-profile",
        "controlled-writer",
        features,
    )?;
    let mut config = configuration_document_with_process_profiles(directory, 64, vec![])?;
    config
        .actors
        .get_mut(0)
        .ok_or("fixture actor absent")?
        .authority
        .resources
        .network = NetworkScope::new(
        std::collections::BTreeSet::from([milkdrift_authority::NetworkProfileRef::new(
            "writing-profile",
        )?]),
        std::collections::BTreeSet::from([address.to_string()]),
    )?;
    config
        .actors
        .get_mut(1)
        .ok_or("fixture actor absent")?
        .authority = ActorGrantConfig::dangerous_administrator();
    config
        .actors
        .get_mut(1)
        .ok_or("fixture actor absent")?
        .authority
        .resources
        .capability = CapabilityAuthorityScope::deny_all();
    config
        .adapters
        .model_profiles
        .push(milkdrift_daemon::ModelProfileConfig {
            capability_id: "writing-model".into(),
            profile: path,
        });
    Ok(config)
}
