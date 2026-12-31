//! Recover active work before allowing a request or worker to start new execution.
//!
//! Configuration becomes concrete storage, authority, runtime, adapters, and workers here.
//! Normal readiness follows recovery and registration; explicit recovery composition returns
//! only authenticated controls with execution permanently closed. An error returns to the
//! launcher with admission closed. Controller lifecycle installation remains separately gated.
use super::{
    DaemonHost, HostError, LEGACY_SIDECAR_FILE, Owner, OwnerSender, PeerRuntime, WorkflowServices,
    build_peer_runtime, capabilities, clock::DaemonClockSource, clock::DurableClock,
    clock::StoreClockAdapter, clock::SystemDaemonClock, health::Lifecycle, health::SharedHealth,
    queue::OwnerQueue,
};
use crate::{
    auth::AuthRegistry, config::AdapterConfig, config::DaemonPlan, config::DaemonPlanParts,
    config::PeerHostConfig, config::RuntimeHostConfig, config::ShutdownConfig, config::StoragePlan,
};
use milkdrift_authority::{ActorRef, GrantSetEvaluator, PolicyId};
use milkdrift_capability_host::{
    CapabilityHost, CapabilitySelectionPolicy, EffectWorkerConfig, EffectWorkerHost, HostConfig,
    StoreInvocationDataAccess,
};
use milkdrift_persistence::{ArtifactReadAuthority, EvidenceId, PageSize, TimestampMillis};
use milkdrift_redb_store::{RedbStore, RedbStoreConfig};
use milkdrift_runtime::SequentialIdGenerator;
use std::{
    collections::BTreeMap, collections::BTreeSet, fs, sync::Arc, sync::Mutex, sync::Weak,
    sync::atomic::AtomicBool, sync::mpsc::sync_channel, thread, time::Duration,
};
use tracing::{info, warn};

impl DaemonHost {
    /// Starts the dedicated owner, completes recovery/adapters/workers, then returns ready.
    ///
    /// # Errors
    /// Returns credential, storage, integrity, recovery, adapter or worker startup failures.
    /// Failed rollback is included in the error; it does not establish external quiescence.
    pub fn start(config: DaemonPlan) -> Result<Self, HostError> {
        Self::start_with_clock(config, Arc::new(SystemDaemonClock))
    }

    /// Opens authenticated recovery controls without automatic recovery or effect workers.
    ///
    /// This mode cannot become execution-ready. After prospective reconciliation, shut down
    /// this host and start normally to validate all active state before dispatch resumes.
    ///
    /// # Errors
    /// Rejects execution-only configuration and returns credential, store, identity or owner
    /// startup failures. Recovery mode cannot bypass unsupported durable schemas.
    pub fn start_recovery(config: DaemonPlan) -> Result<Self, HostError> {
        Self::start_mode(config, Arc::new(SystemDaemonClock), true)
    }

    pub(super) fn start_with_clock(
        config: DaemonPlan,
        clock: Arc<dyn DaemonClockSource>,
    ) -> Result<Self, HostError> {
        Self::start_mode(config, clock, false)
    }

    fn start_mode(
        config: DaemonPlan,
        clock: Arc<dyn DaemonClockSource>,
        recovery_controls: bool,
    ) -> Result<Self, HostError> {
        let DaemonPlanParts {
            role,
            host_id,
            name,
            serving,
            storage,
            authentication,
            runtime,
            adapters,
            mut peers,
            shutdown,
        } = config.into_parts();
        let browser_origins = Arc::new(serving.browser_origins.clone());
        if recovery_controls {
            if role == milkdrift_control_protocol::HostRole::ExecutionOnly {
                return Err(HostError::Configuration(
                    "recovery controls require the workflow_enabled role".to_owned(),
                ));
            }
            peers = PeerHostConfig::Disabled;
        }
        let auth = AuthRegistry::from_plan(&authentication)
            .map_err(|error| HostError::Configuration(error.to_string()))?;
        let queue_capacity = runtime.request_queue;
        let shutdown_deadline = Duration::from_millis(shutdown.deadline_ms);
        let queue_size = usize::try_from(queue_capacity)
            .map_err(|_| HostError::Configuration("request queue exceeds platform".to_owned()))?;
        let (sender, receiver) = OwnerSender::channel(queue_size);
        let (startup_sender, startup_receiver) = sync_channel(1);
        let health = Arc::new(SharedHealth::new(
            queue_capacity,
            if recovery_controls {
                None
            } else {
                Some(&serving)
            },
            role,
        ));
        let thread_health = health.clone();
        let thread_auth = auth.clone();
        let owner_sender = Arc::downgrade(&sender);
        let owner_clock = clock.clone();
        let maintenance = Duration::from_millis(runtime.maintenance_interval_ms);
        let owner_plan = OwnerPlan {
            role,
            host_id,
            name,
            serving,
            recovery_controls,
            storage,
            runtime,
            adapters,
            peers,
            shutdown,
        };
        let join = thread::Builder::new()
            .name("milkdrift-runtime-owner".to_owned())
            .spawn(move || {
                info!(phase = "startup", "runtime owner starting");
                let (mut owner, startup) = match Owner::open(
                    owner_plan,
                    thread_auth,
                    thread_health.clone(),
                    owner_sender,
                    owner_clock,
                ) {
                    Ok(opened) => opened,
                    Err(failure) => {
                        warn!(
                            phase = "startup",
                            outcome = "failed",
                            code = "initialization",
                            "runtime owner failed before readiness"
                        );
                        thread_health.failure("daemon startup initialization failed");
                        thread_health.set_lifecycle(Lifecycle::Failed);
                        if startup_sender.send(Err(failure)).is_err() {
                            warn!(
                                phase = "startup",
                                "startup caller left before receiving initialization failure"
                            );
                        }
                        return;
                    }
                };
                thread_health.set_lifecycle(if recovery_controls {
                    Lifecycle::Recovery
                } else {
                    Lifecycle::Ready
                });
                if let Err(undelivered) = startup_sender.send(Ok(startup)) {
                    warn!(
                        phase = "startup",
                        "startup caller left before readiness; closing the unused host"
                    );
                    owner.shutdown_without_caller(&thread_health);
                    // Keep service owners alive until their shutdown attempt has finished.
                    drop(undelivered);
                    return;
                }
                info!(
                    recovery_controls,
                    "runtime owner accepting control requests"
                );
                owner.run(receiver, maintenance, &thread_health);
            })
            .map_err(|error| HostError::Startup(error.to_string()))?;
        match startup_receiver.recv() {
            Ok(Ok(StartedServices {
                peer: peer_runtime,
                managed,
            })) => Ok(Self {
                browser_origins,
                managed: managed.as_ref().map(Arc::downgrade),
                sender,
                health,
                auth,
                mutating_admission: Arc::new(AtomicBool::new(true)),
                join: Arc::new(Mutex::new(Some(join))),
                shutdown_deadline,
                peer_service: peer_runtime.service,
                peer_registries: Arc::new(peer_runtime.registries),
                revoked_peers: Arc::new(Mutex::new(BTreeSet::new())),
                clock: peer_runtime.clock,
            }),
            Ok(Err(error)) => {
                if join.join().is_err() {
                    return Err(HostError::Startup(format!(
                        "{error}; runtime owner panicked during startup failure"
                    )));
                }
                Err(HostError::Startup(error))
            }
            Err(_) => {
                join.join().map_err(|_| {
                    HostError::Startup("runtime owner panicked before startup result".to_owned())
                })?;
                Err(HostError::Startup(
                    "runtime owner ended before startup result".to_owned(),
                ))
            }
        }
    }
}

pub(super) struct StartedServices {
    peer: PeerRuntime,
    managed: Option<Arc<super::managed::ManagedHost>>,
}

pub(super) struct OwnerPlan {
    role: milkdrift_control_protocol::HostRole,
    host_id: String,
    name: milkdrift_persistence::DaemonDisplayName,
    serving: crate::config::ServingHostConfig,
    recovery_controls: bool,
    storage: StoragePlan,
    runtime: RuntimeHostConfig,
    adapters: AdapterConfig,
    peers: PeerHostConfig,
    shutdown: ShutdownConfig,
}

/// Startup has no dispatched work. Keep each created owner alive until its idle workers
/// are joined on failure; successful composition transfers all three owners together.
struct StartupCleanup {
    host: Option<CapabilityHost>,
    service: Option<Arc<milkdrift_capability_host::PeerService>>,
    effects: Option<EffectWorkerHost>,
    deadline: Duration,
}

impl Drop for StartupCleanup {
    fn drop(&mut self) {
        if let Err(error) = self.finish() {
            warn!(phase = "startup", "{error}");
        }
    }
}

impl StartupCleanup {
    fn finish(&mut self) -> Result<(), String> {
        let started = std::time::Instant::now();
        let mut failures = Vec::new();
        if let Some(service) = self.service.take() {
            let report = service.shutdown_workers(self.deadline);
            if !report.clean {
                failures.push(format!(
                    "serving shutdown retained {} workers or unresolved work",
                    report.retained_workers
                ));
            }
        }
        if let Some(effects) = self.effects.take() {
            match effects.shutdown(
                milkdrift_capability_host::EffectShutdownMode::Retain,
                self.deadline.saturating_sub(started.elapsed()),
            ) {
                Ok(report) if report.clean && report.unresolved_invocations.is_empty() => {}
                Ok(_) => failures.push("effect worker shutdown remains unconfirmed".to_owned()),
                Err(error) => failures.push(format!(
                    "effect worker shutdown failed: {}",
                    super::read_model::bounded(&error.to_string())
                )),
            }
        }
        if let Some(host) = self.host.take() {
            match host
                .shutdown_with_deadline(false, self.deadline.saturating_sub(started.elapsed()))
            {
                Ok(Some(report)) if report.unresolved_invocations.is_empty() => {}
                Ok(_) => failures.push("adapter shutdown remains unconfirmed".to_owned()),
                Err(error) => failures.push(format!(
                    "adapter shutdown failed: {}",
                    super::read_model::bounded(&error.to_string())
                )),
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "startup cleanup unconfirmed: {}",
                failures.join("; ")
            ))
        }
    }
}

impl Owner {
    pub(super) fn open(
        plan: OwnerPlan,
        auth: AuthRegistry,
        health: Arc<SharedHealth>,
        sender: Weak<OwnerSender>,
        clock_source: Arc<dyn DaemonClockSource>,
    ) -> Result<(Self, StartedServices), String> {
        let OwnerPlan {
            role,
            host_id,
            name,
            serving,
            recovery_controls,
            storage,
            runtime: runtime_plan,
            adapters,
            peers,
            shutdown,
        } = plan;
        let mut project_protected_paths = storage.project_protected_paths.clone();
        project_protected_paths.push(
            std::env::current_exe()
                .and_then(|path| path.canonicalize())
                .map_err(|_| "daemon executable identity unavailable".to_owned())?,
        );
        let host_identity = milkdrift_capability::PeerId::new(host_id.clone())
            .map_err(|error| error.to_string())?;
        let input_budget = milkdrift_workspace::WorkspaceBudget::new(
            serving.clients.maximum_uploaded_artifacts,
            milkdrift_control_protocol::MAX_INPUT_UPLOAD_BYTES as u64,
            serving.clients.maximum_uploaded_bytes,
        )
        .map_err(|error| error.to_string())?;
        fs::create_dir_all(&storage.data_root)
            .map_err(|error| format!("data root creation failed: {:?}", error.kind()))?;
        project_protected_paths.push(
            storage
                .data_root
                .canonicalize()
                .map_err(|_| "daemon storage identity unavailable".to_owned())?,
        );
        if storage.data_root.join(LEGACY_SIDECAR_FILE).exists() {
            return Err(
                "legacy control-state-v1.json is unsupported; this release refuses sidecar state instead of silently importing or ignoring idempotency truth"
                    .to_owned(),
            );
        }
        for prototype in ["peer-executions-v1", "peer-artifacts-v1"] {
            if storage.data_root.join(prototype).exists() {
                return Err(format!(
                    "prototype {prototype} storage is unsupported; this release refuses parallel peer authorities instead of partially importing them"
                ));
            }
        }
        let store = Arc::new(
            RedbStore::open_with_config(
                RedbStoreConfig::new(&storage.data_root)
                    .with_security_audit_limit(storage.security_audit_record_bound)
                    .with_active_limits(runtime_plan.active_limits)
                    .with_clock(Arc::new(StoreClockAdapter(clock_source.clone()))),
            )
            .map_err(|error| error.to_string())?,
        );
        if role == milkdrift_control_protocol::HostRole::ExecutionOnly {
            refuse_workflow_obligations(store.as_ref())?;
        }
        milkdrift_persistence::PeerExecutionStore::bind_serving_host(
            store.as_ref(),
            &host_identity,
        )
        .map_err(|error| error.to_string())?;
        let wake = OwnerSender::workflow_wake(sender.clone());
        let owner_queue = OwnerQueue::new(sender, health.clone(), thread::current().id());
        milkdrift_persistence::DaemonMetadataStore::initialize_daemon_metadata(
            store.as_ref(),
            &host_identity,
            &name,
        )
        .map_err(|error| error.to_string())?;
        let clock = DurableClock::new(owner_queue.clone(), Arc::downgrade(&store), health.clone());
        let authority = Arc::new(
            GrantSetEvaluator::new(
                PolicyId::new("daemon.authority.v1").map_err(|error| error.to_string())?,
                1,
                auth.grants(),
                auth.revocations(),
            )
            .map_err(|error| error.to_string())?,
        );
        let capability_host = CapabilityHost::new(
            HostConfig {
                max_registrations: 1_024,
                max_generations_per_capability: 16,
                max_concurrent_per_generation: runtime_plan.global_concurrency,
                observation_stale_after_ms:
                    super::capabilities::CAPABILITY_OBSERVATION_STALE_AFTER_MS,
            },
            CapabilitySelectionPolicy::priorities(BTreeMap::new()),
        )
        .map_err(|error| error.to_string())?;
        let adapter_storage = Arc::new(super::storage_ports::AdapterStorage::new(&store));
        let mut startup_cleanup = StartupCleanup {
            host: Some(capability_host.clone()),
            service: None,
            effects: None,
            deadline: Duration::from_millis(shutdown.deadline_ms),
        };
        let outcome = (|| {
            let startup_now = clock
                .now()
                .map(TimestampMillis::get)
                .map_err(|_| "daemon clock unavailable during startup".to_owned())?;
            if !recovery_controls {
                recover_input_uploads(store.as_ref(), startup_now)?;
            }
            let workflow = if role == milkdrift_control_protocol::HostRole::WorkflowEnabled {
                let mut identity_entropy = [0u8; 16];
                getrandom::fill(&mut identity_entropy)
                    .map_err(|_| "task identity entropy unavailable".to_owned())?;
                let identity_prefix =
                    format!("task-{}", &blake3::hash(&identity_entropy).to_hex()[..32]);
                let tasks = Arc::new(
                    milkdrift_runtime::TaskRuntime::new(
                        store.clone(),
                        Arc::new(capability_host.clone()),
                        authority.clone(),
                        clock.runtime_adapter(),
                        Arc::new(
                            SequentialIdGenerator::new(&identity_prefix, startup_now)
                                .map_err(|error| error.to_string())?,
                        ),
                    )
                    .with_planning_project(milkdrift_control::TaskControlService::planning_project(
                        store.clone(),
                    ))
                    .with_wake(wake.clone())
                    .with_maximum_active_tasks(runtime_plan.global_concurrency)
                    .map_err(|error| error.to_string())?,
                );
                let mut retention_key = [0; 32];
                getrandom::fill(&mut retention_key)
                    .map_err(|_| "retention preview key unavailable".to_owned())?;
                Some(WorkflowServices {
                    observation_slot: Arc::new(tokio::sync::Semaphore::new(1)),
                    retention_key,
                    issued_grants: auth.issued_grants(),
                    methods: super::methods::AutomaticUses::new(
                        auth.method_sessions(),
                        wake.clone(),
                    ),
                    claim_page: runtime_plan.maximum_effect_claim.min(200),
                    task_control: milkdrift_control::TaskControlService::new(
                        tasks.clone(),
                        authority.clone(),
                        clock.runtime_adapter(),
                        store.clone(),
                    )
                    .with_projects(store.clone())
                    .with_methods(store.clone()),
                    tasks,
                })
            } else {
                None
            };
            if recovery_controls {
                startup_cleanup.host.take();
                return Ok((
                    Self {
                        project_protected_paths,
                        host_id: host_identity,
                        input_budget,
                        recovery_controls,
                        request_panicked: false,
                        shutdown,
                        store,
                        workflow,
                        capability_host,
                        authority,
                        effect_workers: None,
                        peer_service: None,
                        _peer_artifacts: None,
                        _managed: None,
                        peer_registries: BTreeMap::new(),
                        clock: clock.clone(),
                    },
                    StartedServices {
                        peer: PeerRuntime {
                            service: None,
                            artifacts: None,
                            registries: BTreeMap::new(),
                            clock,
                        },
                        managed: None,
                    },
                ));
            }
            let data = Arc::new(
                StoreInvocationDataAccess::new(
                    adapter_storage.clone(),
                    storage
                        .data_root
                        .join(milkdrift_redb_store::offline::EXECUTION_DIRECTORY),
                    ArtifactReadAuthority::Authorized {
                        actor: ActorRef::new("service:daemon-runtime")
                            .map_err(|error| error.to_string())?,
                        evidence: EvidenceId::new("daemon-materialization")
                            .map_err(|error| error.to_string())?,
                    },
                )
                .map_err(|error| error.to_string())?
                .with_task_authority(authority.clone(), clock.runtime_adapter()),
            );
            let managed = adapters
                .managed_linux
                .clone()
                .map(|config| {
                    super::managed::ManagedHost::open(
                        config,
                        capability_host.clone(),
                        store.clone(),
                        data.clone(),
                        authority.clone(),
                        auth.resolver(),
                        clock.clone(),
                    )
                })
                .transpose()?;
            project_protected_paths.extend(capabilities::register_configured(
                &adapters,
                &capability_host,
                data,
                auth.resolver(),
                startup_now,
                authority.clone(),
                clock.clone(),
            )?);
            capability_host
                .install_native_path_store(adapter_storage, project_protected_paths.clone())
                .map_err(|error| error.to_string())?;
            let peer_runtime = build_peer_runtime(
                &host_id,
                &serving,
                &auth,
                &peers,
                runtime_plan.lease_duration_ms,
                &capability_host,
                store.clone(),
                auth.resolver(),
                owner_queue,
                clock.clone(),
            )?;
            startup_cleanup.service = peer_runtime.service.clone();
            if let Some(service) = &peer_runtime.service {
                health.peer_status(
                    service
                        .execution_status()
                        .map_err(|error| error.to_string())?,
                );
            }
            if let Some(workflow) = &workflow {
                let workers = EffectWorkerHost::start_tasks(
                    workflow.tasks.clone(),
                    capability_host.clone(),
                    EffectWorkerConfig {
                        execution_threads: runtime_plan.effect_threads,
                        execution_queue: runtime_plan.effect_queue,
                        cancellation_queue: runtime_plan.cancellation_queue,
                        maximum_claim_page: runtime_plan.maximum_effect_claim,
                    },
                )
                .map_err(|error| error.to_string())?;
                startup_cleanup
                    .effects
                    .insert(workers)
                    .set_wake(wake)
                    .map_err(|error| error.to_string())?;
            }
            // This is the last fallible startup operation. Until it succeeds, serving workers
            // cannot claim and workflow workers have never been polled by the owner loop.
            if let Some(service) = &peer_runtime.service {
                service.recover(1_024).map_err(|error| error.to_string())?;
            }
            let effect_workers = startup_cleanup.effects.take();
            startup_cleanup.service.take();
            startup_cleanup.host.take();
            health.set_active_effects(0);
            Ok((
                Self {
                    project_protected_paths,
                    host_id: host_identity,
                    input_budget,
                    recovery_controls,
                    request_panicked: false,
                    shutdown,
                    store,
                    workflow,
                    capability_host,
                    authority,
                    effect_workers,
                    peer_service: peer_runtime.service.as_ref().map(Arc::downgrade),
                    _peer_artifacts: peer_runtime.artifacts.clone(),
                    _managed: managed.clone(),
                    peer_registries: peer_runtime.registries.clone(),
                    clock,
                },
                StartedServices {
                    peer: peer_runtime,
                    managed,
                },
            ))
        })();
        match (outcome, startup_cleanup.finish()) {
            (Ok(opened), Ok(())) => Ok(opened),
            (Err(original), Ok(())) => Err(original),
            (Err(original), Err(cleanup)) => Err(format!("{original}; {cleanup}")),
            (Ok(_), Err(cleanup)) => Err(cleanup),
        }
    }
}

fn recover_input_uploads(store: &RedbStore, now: u64) -> Result<(), String> {
    let observed_at = TimestampMillis::new(now);
    let mut cursor = None;
    for _ in 0..1_024 {
        let result = store
            .recover_interrupted_client_inputs(milkdrift_persistence::OrphanCleanupRequest {
                observed_at,
                created_before: observed_at,
                limit: PageSize::new(128).map_err(|error| error.to_string())?,
                cursor,
            })
            .map_err(|error| error.to_string())?;
        cursor = result.next_cursor;
        if cursor.is_none() {
            return Ok(());
        }
    }
    Err("input upload recovery exceeded its bounded startup scan; admission remains closed; restart to continue cleanup".to_owned())
}

#[cfg(test)]
mod tests;

fn refuse_workflow_obligations(store: &RedbStore) -> Result<(), String> {
    use milkdrift_persistence::WorkflowStore;
    let mut after = None;
    // Refuse active obligations before execution-only services are constructed.
    for _ in 0..1024 {
        let page = store
            .workflows(after.as_deref(), 200)
            .map_err(|error| error.to_string())?;
        for snapshot in page.items {
            let record = milkdrift_runtime::WorkflowRecord::from_snapshot(store, snapshot)
                .map_err(|error| error.to_string())?;
            if record.state != milkdrift_runtime::WorkflowState::Completed {
                return Err("execution_only role refused: this store retains active or unresolved workflow obligations; start workflow_enabled to settle them".to_owned());
            }
        }
        after = page.next;
        if after.is_none() {
            return Ok(());
        }
    }
    Err("execution_only role refused: bounded workflow obligation inspection exhausted".to_owned())
}
