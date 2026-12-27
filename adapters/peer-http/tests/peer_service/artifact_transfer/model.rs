//! A peer can hold a receipt before the host can read its task document.
use super::super::support::*;
use milkdrift_capability_host::{InMemorySecretResolver, StoreInvocationDataAccess};
use milkdrift_model_provider::{EndpointProfile, ModelEndpointAdapter, descriptor_for_profile};
use milkdrift_peer_protocol::{ArtifactTransferBinding, InvocationLookup, InvocationOrigin};
use milkdrift_persistence::ArtifactReadAuthority;
use serde_json::{Value, json};

fn model_service(
    root: &Path,
    store: Arc<RedbStore>,
    address: std::net::SocketAddr,
    config: &mut PeerServerConfig,
) -> TestResult<Arc<PeerService>> {
    let mut profile: Value = serde_json::from_slice(include_bytes!(
        "../../../../../examples/local-model/openai-compatible-loopback.example.json"
    ))?;
    let fields = profile.as_object_mut().ok_or("profile absent")?;
    fields.insert("base_url".into(), json!(format!("http://{address}")));
    fields.insert(
        "billing".into(),
        json!({"type":"unbilled","source":"local fixture"}),
    );
    fields.insert(
        "token_limits".into(),
        json!({
            "type":"byte_bpe","template_tokens_per_message":64,"template_tokens_per_request":128,
            "maximum_input_tokens":65536,"maximum_output_tokens":4096,
            "output_control":"max_tokens","source":"local fixture"
        }),
    );
    *profile
        .pointer_mut("/limits/request_timeout_ms")
        .ok_or("timeout absent")? = json!(30000);
    *profile
        .pointer_mut("/limits/max_response_bytes")
        .ok_or("response bound absent")? = json!(65536);
    let profile = EndpointProfile::from_json(&serde_json::to_vec(&profile)?)?;
    let capability = CapabilityId::new("peer-model")?;
    let descriptor = descriptor_for_profile(capability.clone(), &profile)?;
    let requirements = profile.execution_requirements()?;
    let scope = config
        .relationships
        .first_mut()
        .ok_or("missing relationship")?;
    scope.capability_allow = BTreeSet::from([capability.clone()]);
    scope.operation_allow = BTreeSet::from([OperationId::new("model.generate")?]);
    scope.maximum_side_effect = SideEffectClass::Unknown;
    scope.execution_network_profiles = requirements.network_profiles;
    scope.execution_network_destinations = requirements.network_destinations;
    scope.execution_limits.input_units = Some(65536);
    scope.execution_limits.output_units = Some(4096);
    let host = CapabilityHost::new(
        HostConfig {
            max_registrations: 1,
            max_generations_per_capability: 1,
            max_concurrent_per_generation: 1,
            observation_stale_after_ms: 60_000,
        },
        CapabilitySelectionPolicy::priorities(BTreeMap::new()),
    )?;
    let data =
        StoreInvocationDataAccess::new(store.clone(), root, ArtifactReadAuthority::PublicOnly)?;
    host.register(
        descriptor,
        Arc::new(ModelEndpointAdapter::new(
            capability.clone(),
            profile,
            Arc::new(InMemorySecretResolver::new()),
            Arc::new(data),
        )?),
        None,
    )?;
    host.refresh_health(&capability, 1, now())?;
    let clock = system_peer_clock();
    let artifacts = CorePeerArtifactStore::new(store.clone(), 65536, 131072, clock.clone())?;
    let service =
        PeerService::new_with_artifacts(config.clone(), host, store, Arc::new(artifacts), clock)?;
    service.recover(32)?;
    Ok(service)
}

fn terminal(
    service: &PeerService,
    peer: &PeerId,
    execution: &PeerExecutionId,
) -> TestResult<InvocationTerminal> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let page = service.observations(peer, execution, 0, 32)?;
        if page.closed {
            return page
                .observations
                .iter()
                .find_map(|o| o.event.kind().terminal().cloned())
                .ok_or_else(|| "missing terminal".into());
        }
        if std::time::Instant::now() > deadline {
            return Err("peer request did not settle".into());
        }
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn peer_checks_late_model_documents_before_entry_and_replays_both_receipts() -> TestResult {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let listener = runtime.block_on(tokio::net::TcpListener::bind(("127.0.0.1", 0)))?;
    let root = tempfile::tempdir()?;
    let store = Arc::new(RedbStore::open(root.path())?);
    let peer = PeerId::new("model-origin")?;
    let host = PeerId::new("model-server")?;
    let mut config = server_config(peer.clone(), host.clone(), 1, 4)?;
    let service = model_service(
        &root.path().join("work"),
        store.clone(),
        listener.local_addr()?,
        &mut config,
    )?;
    let scope = config.relationships.first().ok_or("missing relationship")?;
    let catalog = service.catalog(&peer)?;
    let descriptor = &catalog.entries.first().ok_or("missing model")?.descriptor;
    let request = |key: &str, value| -> TestResult<ServingInvocationRequest> {
        let operation = OperationId::new("model.generate")?;
        let id = PeerRequestId::new(key)?;
        let deadline = catalog.expires_at_unix_ms;
        Ok(ServingInvocationRequest::new(
            id.clone(),
            catalog.generation,
            catalog.digest.clone(),
            ResolvedCapabilitySnapshot::from_descriptor(descriptor, &operation)?,
            InvocationRequest::new(
                InvocationId::new(key)?,
                descriptor.identity().clone(),
                operation.clone(),
                descriptor.provider_profile().cloned(),
                None,
                vec![InputReference::new("milkdrift.model_task", value)?],
                BTreeMap::new(),
            )?,
            scope.execution_limits.clone(),
            deadline,
            DelegatedAuthorization {
                reference: scope.delegation.clone(),
                issuer_peer: peer.clone(),
                actor: ActorRef::new(format!("peer:{peer}"))?,
                target_peer: host.clone(),
                capability: descriptor.identity().clone(),
                operation,
                request: id,
                limits: scope.execution_limits.clone(),
                expires_at_unix_ms: deadline,
                nonce: key.to_owned(),
                origin: InvocationOrigin::Direct,
            },
        )?)
    };
    let accept = |request| -> TestResult<PeerExecutionId> {
        let response = service.invoke(&peer, request)?;
        let InvocationAcceptance::Accepted {
            execution,
            replayed: false,
            ..
        } = response
        else {
            return Err(format!("model call not accepted: {response:?}").into());
        };
        Ok(execution)
    };
    let mut valid: Value = serde_json::from_slice(include_bytes!(
        "../../../../../examples/operator/direct-model-task.json"
    ))?;
    *valid
        .pointer_mut("/request/streaming")
        .ok_or("streaming absent")? = json!(false);
    let mut invalid = valid.clone();
    *invalid
        .pointer_mut("/request/messages/0/parts/0")
        .ok_or("message absent")? = json!({
        "type":"file", "reference":{"identity":"notes","digest":"a".repeat(64),
                                    "media_type":"text/plain","size_bytes":10}
    });
    let inline = |document| {
        request(
            "inline",
            InvocationValueReference::Inline {
                value: BoundedJson::new(document)?,
            },
        )
    };
    assert!(matches!(service.invoke(&peer, inline(invalid.clone())?)?,
        InvocationAcceptance::Rejected { code, known_execution: None, .. } if code == "invalid_model_input"));
    assert!(matches!(
        service.lookup(&peer, &PeerRequestId::new("inline")?)?,
        InvocationLookup::NotAccepted { .. }
    ));

    // Keep the sole worker inside a valid call until both queued requests
    // have receipts and their documents have subsequently been uploaded.
    let (observed, calls) = std::sync::mpsc::sync_channel(4);
    let release = Arc::new(tokio::sync::Notify::new());
    let wait = release.clone();
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
            let wait = wait.clone();
            let observed = observed.clone();
            async move {
                observed
                    .try_send(body)
                    .map_err(|_| axum::http::StatusCode::TOO_MANY_REQUESTS)?;
                tokio::time::timeout(Duration::from_secs(8), wait.notified())
                    .await
                    .map_err(|_| axum::http::StatusCode::REQUEST_TIMEOUT)?;
                Ok::<_, axum::http::StatusCode>(axum::Json(json!({
                    "id":"result", "model":"controlled",
                    "choices":[{"message":{"content":"ok"},"finish_reason":"stop"}],
                    "usage":{"prompt_tokens":10,"completion_tokens":1}
                })))
            }
        }),
    );
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = runtime.spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async { stopped.await.unwrap_or(()) })
            .await
    });
    let first = accept(inline(valid.clone())?)?;
    calls.recv_timeout(Duration::from_secs(5))?;
    let stage = |name: &str, document: &Value| -> TestResult<_> {
        let bytes = serde_json::to_vec(document)?;
        let artifact = ArtifactReference::new(
            ArtifactId::new(name)?,
            ContentDigest::for_bytes(&bytes),
            MediaType::new("application/json")?,
            u64::try_from(bytes.len())?,
        );
        let invocation = request(
            name,
            InvocationValueReference::Artifact {
                reference: InvocationArtifactReference::new(
                    name,
                    artifact.digest().to_hex(),
                    Some("application/json".into()),
                    Some(artifact.size_bytes()),
                )?,
            },
        )?;
        let execution = accept(invocation.clone())?;
        assert!(store.metadata(artifact.artifact())?.is_none());
        let offer = ArtifactMetadataOffer {
            transfer: TransferId::new(format!("transfer-{name}"))?,
            direction: ArtifactTransferDirection::Upload,
            artifact,
            sensitivity: ArtifactSensitivity::Public,
            retention: ArtifactRetention::WhileReferenced,
            provenance: ArtifactProvenance::new(
                CausalReference::External {
                    source: CausalId::new("peer-fixture")?,
                },
                Vec::new(),
            )?,
            source_peer: peer.clone(),
            expires_at_unix_ms: invocation.deadline_unix_ms,
            binding: ArtifactTransferBinding::Execution {
                execution: execution.clone(),
            },
        };
        assert!(matches!(
            service.negotiate_artifact(&peer, &offer)?,
            ArtifactTransferDecision::Transfer { next_offset: 0, .. }
        ));
        assert_eq!(
            service.write_artifact_chunk(
                &peer,
                &ArtifactChunk {
                    transfer: offer.transfer,
                    offset: 0,
                    bytes,
                    final_chunk: true,
                }
            )?,
            ArtifactTransferDecision::AlreadyPresent
        );
        assert!(store.metadata(offer.artifact.artifact())?.is_some());
        Ok((invocation, execution))
    };
    let refused = stage("unmapped", &invalid)?;
    let allowed = stage("supported", &valid)?;
    release.notify_one();
    assert_eq!(
        terminal(&service, &peer, &first)?.status(),
        TerminalStatus::Success
    );
    let second = calls.recv_timeout(Duration::from_secs(5))?;
    let selected = second
        .pointer("/messages/0/content/0/text")
        .and_then(Value::as_str)
        .ok_or("selection absent")?;
    assert!(selected.contains(r#""identity":"supported""#));
    release.notify_one();
    let failure = terminal(&service, &peer, &refused.1)?;
    assert_eq!(failure.status(), TerminalStatus::Failure);
    assert_eq!(failure.side_effect(), SideEffectClass::None);
    assert_eq!(
        failure.failure().ok_or("failure absent")?.code(),
        "peer_host_failure_before_entry"
    );
    assert_eq!(
        terminal(&service, &peer, &allowed.1)?.status(),
        TerminalStatus::Success
    );
    for (invocation, accepted) in [refused, allowed] {
        assert!(matches!(service.invoke(&peer, invocation)?,
            InvocationAcceptance::Accepted { execution, replayed:true, .. } if execution == accepted));
    }
    assert!(service.shutdown_workers(Duration::from_secs(3)).clean);
    stop.send(()).map_err(|()| "endpoint exited early")?;
    runtime.block_on(async { tokio::time::timeout(Duration::from_secs(3), server).await })???;
    assert!(calls.try_recv().is_err());
    store.verify_peer_execution_integrity()?;
    Ok(())
}
