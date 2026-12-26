//! A restarted origin has neither an adapter registration nor a remote execution ID.
use super::support::*;
use milkdrift_peer_http::{PeerHttpClient, PeerRegistry, peer_router};
use milkdrift_runtime::{PeerBinding, PeerObservationProof};

pub(super) fn saved_binding(request: &ServingInvocationRequest) -> TestResult<PeerBinding> {
    let delegation = request
        .authorization
        .delegation()
        .ok_or("missing delegation")?;
    Ok(PeerBinding {
        peer: delegation.target_peer.as_str().to_owned(),
        caller: delegation.issuer_peer.as_str().to_owned(),
        request: request.request_id.as_str().to_owned(),
        request_digest: request.request_digest.clone(),
        invocation: request.request.invocation().as_str().to_owned(),
        deadline_unix_ms: request.deadline_unix_ms,
        catalog_generation: request.catalog_generation,
        registration_generation: 93,
    })
}

pub(super) fn with_origin(
    router: axum::Router,
    binding: &PeerBinding,
    clock: Arc<dyn PeerClock>,
    permit_content: bool,
    check: impl FnOnce(&PeerRegistry, &RedbStore) -> TestResult,
) -> TestResult {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let listener = runtime.block_on(tokio::net::TcpListener::bind((
        std::net::Ipv4Addr::LOCALHOST,
        0,
    )))?;
    let mut scope = relationship(PeerId::new(&binding.peer)?, 1)?;
    if !permit_content {
        scope.artifact_sensitivities.clear();
    }
    let client = PeerHttpClient::new(PeerClientConfig {
        endpoint: Url::parse(&format!("http://{}/", listener.local_addr()?))?,
        local_peer: PeerId::new(&binding.caller)?,
        expected_remote_peer: scope.remote_peer.clone(),
        session: SessionId::new("restarted-origin")?,
        versions: ProtocolVersionRange::default(),
        bearer_credential: scope.bearer_credential.clone(),
        insecure_loopback: InsecureLoopbackMode::AllowInsecureLoopbackDevelopment,
        request_timeout: Duration::from_secs(4),
        observation_poll_interval: Duration::from_millis(10),
    })?;
    let host = CapabilityHost::new(
        HostConfig {
            max_registrations: 1,
            max_generations_per_capability: 1,
            max_concurrent_per_generation: 1,
            observation_stale_after_ms: 1000,
        },
        CapabilitySelectionPolicy::priorities(BTreeMap::new()),
    )?;
    let root = tempfile::tempdir()?;
    let core = Arc::new(RedbStore::open(root.path())?);
    let artifacts = Arc::new(CorePeerArtifactStore::new(
        core.clone(),
        1024,
        2048,
        clock.clone(),
    )?);
    let registry = PeerRegistry::new(host, client, scope, clock, artifacts)?;
    let submissions = Arc::new(AtomicUsize::new(0));
    let seen = submissions.clone();
    let app = router.layer(axum::middleware::from_fn(
        move |request: axum::extract::Request, next: axum::middleware::Next| {
            if request.uri().path() == "/peer/v1/invocations" {
                seen.fetch_add(1, Ordering::SeqCst);
            }
            next.run(request)
        },
    ));
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = runtime.spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async { stopped.await.unwrap_or(()) })
            .await
    });
    let result = check(&registry, &core);
    assert_eq!(registry.registration_count(), 0);
    drop(registry);
    stop.send(()).map_err(|()| "peer fixture exited early")?;
    runtime.block_on(async { tokio::time::timeout(Duration::from_secs(5), server).await })???;
    assert_eq!(submissions.load(Ordering::SeqCst), 0);
    result
}

#[test]
fn restarted_origin_distinguishes_misses_conflicts_and_archived_uncertainty() -> TestResult {
    let root = tempfile::tempdir()?;
    let core = Arc::new(RedbStore::open(root.path())?);
    let caller = PeerId::new("origin-a")?;
    let target = PeerId::new("serving-b")?;
    let calls = Arc::new(AtomicUsize::new(0));
    let (host, descriptor) = host_with_adapter(Arc::new(TerminalAdapter {
        capability: CapabilityId::new("test-capability")?,
        delay: Duration::ZERO,
        active: Arc::new(AtomicUsize::new(0)),
        maximum: Arc::new(AtomicUsize::new(0)),
        calls: calls.clone(),
        requirements: CapabilityExecutionRequirements::default(),
    }))?;
    let service = PeerService::new(
        server_config(caller.clone(), target.clone(), 1, 4)?,
        host,
        core.clone(),
        system_peer_clock(),
    )?;
    let owner = milkdrift_peer_protocol::ServingCaller::peer(&target, &caller);
    let catalog =
        milkdrift_peer_protocol::CatalogSnapshot::new(1, now(), now() + 60_000, Vec::new())?;
    core.set_peer_admission_open(true)?;
    core.publish_peer_catalog(&ServingCatalogState {
        caller: owner.clone(),
        relationship_generation: 1,
        generation: 1,
        digest: catalog.digest.as_str().to_owned(),
        expires_at_unix_ms: catalog.expires_at_unix_ms,
    })?;
    let measured = request(
        &caller,
        &target,
        &descriptor,
        1,
        catalog.digest.clone(),
        "request:measurement",
        "measurement",
    )?;
    let execution = PeerExecutionId::new("measurement-accepted")?;
    let binding = saved_binding(&measured)?;
    with_origin(
        peer_router(service.clone()),
        &binding,
        system_peer_clock(),
        true,
        |registry, _| {
            assert!(matches!(
                registry.lookup_operation(&binding)?,
                PeerObservationProof::Pending
            ));
            admit(&core, &caller, &measured, &execution, 4)?;
            assert!(matches!(
                registry.lookup_operation(&binding)?,
                PeerObservationProof::Pending
            ));
            let mut changed = binding.clone();
            changed.request_digest = format!("b3_{}", "a".repeat(64));
            assert!(
                matches!(registry.lookup_operation(&changed)?, PeerObservationProof::Conflict {observed_digest} if observed_digest.len()==64)
            );
            changed.caller = "foreign-caller".to_owned();
            assert!(registry.lookup_operation(&changed).is_err());
            changed = binding.clone();
            changed.peer = "foreign-target".to_owned();
            assert!(registry.lookup_operation(&changed).is_err());
            let worker = WorkerId::new("uncertain-worker")?;
            let claimed = claim(&core, &worker)?;
            let generation = claimed.phase.claim().ok_or("missing claim")?.generation;
            enter(&core, &target, &caller, &execution, &worker, generation)?;
            let cancellation = valid_cancellation(&execution)?;
            core.request_peer_cancellation(&owner, &cancellation.request, now())?;
            core.acknowledge_peer_cancellation(
                &owner,
                &cancellation.acknowledgement.ok_or("missing ack")?,
                now(),
            )?;
            assert!(matches!(
                registry.lookup_operation(&binding)?,
                PeerObservationProof::Pending
            ));
            core.mark_peer_uncertain(
                &owner,
                &execution,
                &worker,
                generation,
                now(),
                "lost outcome after entry",
            )?;
            assert!(matches!(
                registry.lookup_operation(&binding)?,
                PeerObservationProof::Pending
            ));
            core.archive_peer_executions(&PeerRetentionRequest {
                terminal_before_or_at: TimestampMillis::new(now()),
                archived_at: TimestampMillis::new(now()),
                limit: PageSize::new(1)?,
            })?;
            assert!(matches!(
                core.peer_execution(&owner, &execution)?,
                Some(PeerExecutionSnapshot::Archived(_))
            ));
            assert!(matches!(
                registry.lookup_operation(&binding)?,
                PeerObservationProof::Pending
            ));
            // A well-formed record can still report an invocation other than the
            // one saved by this workflow. The archive must refuse it too.
            let foreign = request(
                &caller,
                &target,
                &descriptor,
                1,
                catalog.digest,
                "request:another-measurement",
                "other-invocation",
            )?;
            let other = PeerExecutionId::new("other-execution")?;
            let mut claimed = saved_binding(&foreign)?;
            claimed.invocation = "another-measurement".to_owned();
            admit(&core, &caller, &foreign, &other, 4)?;
            claim(&core, &worker)?;
            core.append_peer_observation(
                &owner,
                &other,
                &terminal_observation(&foreign, &other, 1, TerminalStatus::Success)?,
            )?;
            assert!(matches!(
                registry.lookup_operation(&claimed)?,
                PeerObservationProof::Conflict { .. }
            ));
            core.archive_peer_executions(&PeerRetentionRequest {
                terminal_before_or_at: TimestampMillis::new(now()),
                archived_at: TimestampMillis::new(now()),
                limit: PageSize::new(1)?,
            })?;
            assert!(matches!(
                core.peer_execution(&owner, &other)?,
                Some(PeerExecutionSnapshot::Archived(_))
            ));
            assert!(matches!(
                registry.lookup_operation(&claimed)?,
                PeerObservationProof::Conflict { .. }
            ));
            service.revoke_peer(&caller)?;
            assert!(registry.lookup_operation(&binding).is_err());
            Ok(())
        },
    )?;
    assert!(service.shutdown_workers(Duration::from_secs(2)).clean);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    Ok(())
}
