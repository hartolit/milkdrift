mod enforcement;
use enforcement::verify_enforcement;
pub(crate) use enforcement::verify_limits;
mod project;
mod request;
use crate::{
    LinuxManagedPlatform, WorkerNetwork, command, digest, platform_error, recipe::Deployment,
    rejected, units,
};
use milkdrift_authority::{CapabilityExecutionRequirements, NetworkProfileRef};
use milkdrift_capability::managed::{
    MANAGED_BINDING_EXTENSION, ManagedBinding, ManagedName, ResourceRequirement,
};
use milkdrift_capability::{
    AdmissionBound, AdmissionConstraints, AdmissionUnit, BoundedJson, CancellationAcknowledgement,
    CancellationBehavior, CancellationRequest, CapabilityCategory, CapabilityDescriptor,
    CapabilityId, CapabilityObservation, DescriptorBuilder, ErrorClass, ExecutionTrustClass,
    ExtensionKey, IdempotencyBehavior, InvocationAdmissionEnvelope, InvocationEvent,
    InvocationEventKind, InvocationFailure, InvocationTerminal, Locality, OperationContract,
    OperationId, SideEffectClass, StreamingMode, TerminalStatus,
};
use milkdrift_capability_host::{
    AdapterError, AdapterInvocation, AdapterReporter, CapabilityAdapter, InvocationDataAccess,
    MaterializationLimits,
    managed::{ManagedError, worker_input_schema},
};
use milkdrift_capability_host::{PreparedAdapterExecution, TaskAuthoringContract};
use milkdrift_persistence::managed::{
    ApprovedSetup, ManagedResourceStore, QuiescenceEvidence, managed_use_id,
};
use project::PinnedProject;
pub use project::pin::run_project_pin_helper;
use request::{WorkerRequest, parse};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// One verified installed worker generation. Systemd owns persistent services; this adapter owns
/// every temporary task container through output capture, cancellation and verified removal.
pub struct ManagedWorkerAdapter {
    platform: Arc<LinuxManagedPlatform>,
    store: Arc<dyn ManagedResourceStore>,
    setup: ApprovedSetup,
    data: Arc<dyn InvocationDataAccess>,
    active: Arc<Mutex<BTreeSet<String>>>,
    project_pin_helper: Option<std::path::PathBuf>,
    authoring: BTreeMap<OperationId, TaskAuthoringContract>,
}
impl ManagedWorkerAdapter {
    /// Construct only from a verified resource inventory in the daemon composition.
    ///
    /// # Errors
    /// Rejects a setup that does not belong to this manager and exact approved deployment.
    pub fn new(
        platform: Arc<LinuxManagedPlatform>,
        store: Arc<dyn ManagedResourceStore>,
        setup: ApprovedSetup,
        data: Arc<dyn InvocationDataAccess>,
    ) -> Result<Self, ManagedError> {
        let d = platform.check_owner(&setup)?;
        Ok(Self {
            platform,
            store,
            setup,
            data,
            active: Arc::new(Mutex::new(BTreeSet::new())),
            project_pin_helper: None,
            authoring: request::authoring(&d)?,
        })
    }

    /// Configure the trusted daemon executable that performs the private rootless
    /// start. Without this role the adapter refuses all project attachments.
    #[must_use]
    pub fn with_project_pin_helper(mut self, executable: std::path::PathBuf) -> Self {
        self.project_pin_helper = Some(executable);
        self
    }

    fn project_root(
        &self,
        invocation: &AdapterInvocation<'_>,
        d: &Deployment,
    ) -> Result<Option<milkdrift_persistence::NativePathRoot>, AdapterError> {
        let worker = worker_descriptor(&self.setup, d).map_err(adapter_failure)?;
        invocation
            .resolution()
            .validate_against(&worker)
            .map_err(adapter_failure)?;
        invocation
            .resolution()
            .validate_request(invocation.request())
            .map_err(adapter_failure)?;
        let Some(context) = invocation.context() else {
            return Ok(None);
        };
        context.podman_project(&worker, invocation.request().operation())
    }
    fn capture(
        &self,
        invocation: &AdapterInvocation<'_>,
        d: &Deployment,
    ) -> Result<(WorkerRequest, Option<PinnedProject>), AdapterError> {
        let root = self.project_root(invocation, d)?;
        let request = parse(invocation.request().inputs(), &d.recipe, root.is_some())?;
        let project = root
            .map(|root| {
                PinnedProject::capture(
                    root,
                    d,
                    self.project_pin_helper.as_deref(),
                    request.temporary,
                )
            })
            .transpose()
            .map_err(adapter_failure)?;
        Ok((request, project))
    }
}

pub(crate) fn descriptor(setup: &ApprovedSetup) -> Result<CapabilityDescriptor, ManagedError> {
    worker_descriptor(setup, &units::deployment(setup)?)
}

fn worker_descriptor(
    setup: &ApprovedSetup,
    d: &Deployment,
) -> Result<CapabilityDescriptor, ManagedError> {
    let binding = ManagedBinding {
        installation: d.installation.clone(),
        generation: d.generation,
        recipe_digest: setup.recipe.digest.clone(),
        resources: vec![ResourceRequirement {
            resource: ManagedName::new("working").map_err(rejected)?,
            mutation: true,
        }],
    };
    let contract = OperationContract::new(
        worker_input_schema(d.recipe.temporary_builds).map_err(rejected)?,
        worker_input_schema(false).map_err(rejected)?,
        BTreeSet::from([StreamingMode::None]),
        CancellationBehavior::BestEffort,
        IdempotencyBehavior::Unsupported,
        SideEffectClass::NonIdempotentWrite,
        BTreeMap::new(),
    )
    .map_err(rejected)?;
    DescriptorBuilder::new(
        CapabilityId::new(format!("managed.{}.worker", d.installation)).map_err(rejected)?,
        d.generation,
        CapabilityCategory::Process,
        AdmissionConstraints::new(1, 0).map_err(rejected)?,
        Locality::Local,
    )
    .execution_trust(ExecutionTrustClass::SandboxedProcess)
    .operations(BTreeMap::from([(
        OperationId::new("workspace.execute").map_err(rejected)?,
        contract,
    )]))
    .extensions(BTreeMap::from([(
        ExtensionKey::new(MANAGED_BINDING_EXTENSION).map_err(rejected)?,
        BoundedJson::new(serde_json::to_value(binding).map_err(rejected)?).map_err(rejected)?,
    )]))
    .build()
    .map_err(rejected)
}

fn adapter_failure(e: impl std::fmt::Display) -> AdapterError {
    AdapterError::rejected(e.to_string())
}

fn result_document(
    stdout: &str,
    stderr: &str,
    success: bool,
    exit_code: Option<i32>,
    temporary: bool,
) -> serde_json::Value {
    let tooling = if temporary {
        "Temporary build. No files copied back to /project."
    } else {
        "workspace experiments require explicit image promotion"
    };
    serde_json::json!({
        "stdout":stdout, "stderr":stderr, "success":success, "exit_code":exit_code,
        "mutable_tooling":tooling
    })
}

pub(crate) fn output_artifact_limit(raw: u64) -> Result<u64, ManagedError> {
    // Each input byte needs at most six JSON bytes, including invalid UTF-8 replacement. False
    // and the smallest signed exit code give the longest fixed fields in this result document.
    let overhead = serde_json::to_vec(&result_document("", "", false, Some(i32::MIN), false))
        .map_err(rejected)?
        .len() as u64;
    raw.checked_mul(6)
        .and_then(|n| n.checked_add(overhead))
        .filter(|n| *n <= isize::MAX as u64)
        .ok_or_else(|| rejected("output_bytes cannot fit its encoded result allocation"))
}

fn execution_duration_ms(task_timeout_ms: u64, attached: bool) -> Option<u64> {
    // run_task performs three inspections (two helpers each), creation and image
    // verification. cleanup_task adds three inspections and removal. Every branch
    // runs at most these fifteen helpers. Attached execution adds one engine
    // inspection. The pin helper replaces start under the same deadline.
    let helper_timeout = u64::try_from(command::HELPER_TIMEOUT.as_millis()).ok()?;
    command::attempt_duration_ms(helper_timeout)?
        .checked_mul(if attached { 16 } else { 15 })?
        .checked_add(command::attempt_duration_ms(task_timeout_ms)?)
}

fn worker_envelope(
    d: &Deployment,
    attached: bool,
    stdout_artifact: bool,
) -> Result<InvocationAdmissionEnvelope, AdapterError> {
    let duration = execution_duration_ms(d.recipe.task_timeout_ms, attached)
        .ok_or_else(|| AdapterError::rejected("worker attempt duration bound overflow"))?;
    Ok(InvocationAdmissionEnvelope::new(
        AdmissionUnit::Unknown,
        AdmissionBound::NotApplicable,
        AdmissionBound::NotApplicable,
        AdmissionBound::Bounded(
            output_artifact_limit(d.recipe.output_bytes)
                .map_err(adapter_failure)?
                .checked_add(if stdout_artifact {
                    d.recipe.output_bytes
                } else {
                    0
                })
                .ok_or_else(|| AdapterError::rejected("combined worker artifact bound overflow"))?,
        ),
        AdmissionBound::NotApplicable,
    )
    .with_execution_duration_ms(AdmissionBound::Bounded(duration)))
}

impl CapabilityAdapter for ManagedWorkerAdapter {
    fn task_authoring(&self) -> BTreeMap<OperationId, TaskAuthoringContract> {
        self.authoring.clone()
    }
    fn accepts_direct_inputs(&self) -> bool {
        true
    }
    fn planning_envelope(&self, attached: bool) -> Option<InvocationAdmissionEnvelope> {
        worker_envelope(&units::deployment(&self.setup).ok()?, attached, true).ok()
    }
    fn admission_envelope(
        &self,
        invocation: &AdapterInvocation<'_>,
    ) -> Result<InvocationAdmissionEnvelope, AdapterError> {
        // A model tool's catalog query reserves the largest command. A real
        // invocation must still provide a valid command during preparation.
        let catalog = invocation.request().inputs().is_empty();
        let d = units::deployment(&self.setup).map_err(adapter_failure)?;
        let attached = self.project_root(invocation, &d)?.is_some();
        let stdout_artifact =
            catalog || parse(invocation.request().inputs(), &d.recipe, attached)?.stdout_artifact;
        worker_envelope(&d, attached, stdout_artifact)
    }
    fn authority_requirements(&self) -> CapabilityExecutionRequirements {
        let mut requirements = CapabilityExecutionRequirements::default();
        if units::deployment(&self.setup)
            .is_ok_and(|d| d.recipe.worker_network == WorkerNetwork::Outbound)
            && let Ok(profile) = NetworkProfileRef::new("managed.outbound")
        {
            requirements.network_profiles.insert(profile);
        }
        requirements
    }
    fn start(&self) -> Result<(), AdapterError> {
        self.platform
            .check_owner(&self.setup)
            .map(|_| ())
            .map_err(adapter_failure)
    }
    fn prepare(
        self: Arc<Self>,
        invocation: &AdapterInvocation<'_>,
    ) -> Result<PreparedAdapterExecution, AdapterError> {
        let d = units::deployment(&self.setup).map_err(adapter_failure)?;
        let (request, project) = self.capture(invocation, &d)?;
        let envelope = worker_envelope(&d, project.is_some(), request.stdout_artifact)?;
        Ok(PreparedAdapterExecution::new(
            envelope,
            move |invocation, reporter| {
                self.execute_prepared(invocation, reporter, request, project)
            },
        ))
    }
    fn execute(
        &self,
        invocation: &AdapterInvocation<'_>,
        reporter: &dyn AdapterReporter,
    ) -> Result<(), AdapterError> {
        let d = units::deployment(&self.setup).map_err(adapter_failure)?;
        let (request, project) = self.capture(invocation, &d)?;
        self.execute_prepared(invocation, reporter, request, project)
    }
    fn cancel(
        &self,
        request: &CancellationRequest,
    ) -> Result<CancellationAcknowledgement, AdapterError> {
        let active = self
            .platform
            .active
            .lock()
            .map_err(|_| AdapterError::unavailable("worker ownership unavailable"))?;
        let found = active.get(&managed_use_id(request.invocation()));
        if let Some(flag) = found {
            flag.store(true, Ordering::Release);
        }
        CancellationAcknowledgement::new(request.invocation().clone(), request.request_sequence(), found.is_some(), false, Some("cancellation requested; container removal and durable stop evidence remain separate".to_owned())).map_err(adapter_failure)
    }
    fn health(&self, now: u64) -> Result<CapabilityObservation, AdapterError> {
        let d = units::deployment(&self.setup).map_err(adapter_failure)?;
        let available = self
            .store
            .managed_installation(&d.installation)
            .map_err(adapter_failure)?
            .is_some_and(|r| r.admission_open && r.generation == d.generation);
        CapabilityObservation::new(
            descriptor(&self.setup)
                .map_err(adapter_failure)?
                .identity()
                .clone(),
            now,
            available,
            0,
            "managed worker generation admission observed",
        )
        .map_err(adapter_failure)
    }
    fn begin_drain(&self) -> Result<(), AdapterError> {
        Ok(())
    }
    fn shutdown(&self) -> Result<(), AdapterError> {
        let active = self
            .platform
            .active
            .lock()
            .map_err(|_| AdapterError::unavailable("worker ownership unavailable"))?;
        let mine = self
            .active
            .lock()
            .map_err(|_| AdapterError::unavailable("worker ownership unavailable"))?;
        for id in mine.iter() {
            if let Some(flag) = active.get(id) {
                flag.store(true, Ordering::Release);
            }
        }
        // Host generation permits retain this adapter until execution cleanup finishes. Persistent
        // services belong to systemd and are deliberately unaffected by host shutdown.
        Ok(())
    }
}

impl ManagedWorkerAdapter {
    fn execute_prepared(
        &self,
        invocation: &AdapterInvocation<'_>,
        reporter: &dyn AdapterReporter,
        request: WorkerRequest,
        mut project: Option<PinnedProject>,
    ) -> Result<(), AdapterError> {
        let d = self
            .platform
            .check_owner(&self.setup)
            .map_err(adapter_failure)?;
        let root = self.project_root(invocation, &d)?;
        request.check_entry(
            &parse(invocation.request().inputs(), &d.recipe, root.is_some())?,
            project.as_ref(),
            root.as_ref(),
        )?;
        let id = managed_use_id(invocation.request().invocation());
        // Register the creator before recording physical intent. A resolver first cancels and
        // joins this ownership scope; it cannot release an absence check ahead of late creation.
        let cancel = Arc::new(AtomicBool::new(false));
        register_creator(&self.platform.active, &self.active, &id, cancel.clone())?;
        let task = OwnedTask {
            platform: self.platform.clone(),
            id: id.clone(),
            name: format!("mdtask-{id}"),
            active: self.active.clone(),
        };
        let usage = self
            .store
            .managed_use(&id)
            .map_err(adapter_failure)?
            .ok_or_else(|| AdapterError::rejected("worker lacks durable generation hold"))?;
        let binding = milkdrift_persistence::managed::podman_worker(
            &descriptor(&self.setup).map_err(adapter_failure)?,
            invocation.request().operation(),
        )
        .map_err(adapter_failure)?;
        if usage.binding != binding
            || usage.execution.invocation() != invocation.request().invocation()
        {
            return Err(AdapterError::rejected(
                "worker hold differs from the accepted generation or invocation",
            ));
        }
        self.store
            .enter_managed_use(&id, usage.claim, &task.name)
            .map_err(adapter_failure)?;
        if cancel.load(Ordering::Acquire) {
            return Err(AdapterError::external_failure(
                "worker cancelled before platform creation; resource use remains retained",
            ));
        }
        let output_limit = usize::try_from(d.recipe.output_bytes)
            .map_err(|_| AdapterError::rejected("worker output bound exceeds this platform"))?;
        let stopped = run_and_remove_task(
            || {
                if let Some(project) = &mut project {
                    project.stage()?;
                }
                run_task(
                    &self.setup,
                    &task.name,
                    &request.argv,
                    project.as_ref(),
                    Some(&cancel),
                    Duration::from_millis(d.recipe.task_timeout_ms),
                    output_limit,
                )
            },
            || cleanup_task(&self.setup, &task.name),
        )
        .map_err(|error| AdapterError::external_failure(error.to_string()))?;
        self.store
            .quiesce_managed_use(
                &id,
                usage.claim,
                &QuiescenceEvidence::PhysicalStop {
                    physical_identity: task.name.clone(),
                    observation_digest: digest(format!(
                        "{}:{}:absent",
                        self.setup.ownership, task.name
                    )),
                    disrupted: cancel.load(Ordering::Acquire),
                },
            )
            .map_err(adapter_failure)?;
        let context = invocation.context().ok_or_else(|| {
            AdapterError::external_failure("durable publication context is absent")
        })?;
        let mut sequence = 1;
        let (status, failure) = match stopped.output {
            Ok(output) => {
                let bytes = serde_json::to_vec(&result_document(
                    &String::from_utf8_lossy(&output.stdout),
                    &String::from_utf8_lossy(&output.stderr),
                    output.success,
                    output.exit_code,
                    request.temporary,
                ))
                .map_err(adapter_failure)?;
                // JSON escaping can expand raw output; reserve and enforce the encoded maximum.
                let limit =
                    output_artifact_limit(d.recipe.output_bytes).map_err(adapter_failure)?;
                let artifact = self
                    .data
                    .publish_bytes(
                        context,
                        invocation.request(),
                        "worker_result",
                        "application/vnd.milkdrift.worker+json",
                        &bytes,
                        MaterializationLimits {
                            max_files: 1,
                            max_file_bytes: limit,
                            max_total_bytes: limit,
                            max_path_bytes: 256,
                            max_directory_depth: 8,
                            chunk_bytes: 262_144,
                        },
                    )
                    .map_err(adapter_failure)?;
                reporter.invocation(
                    InvocationEvent::new(
                        invocation.request().invocation().clone(),
                        sequence,
                        InvocationEventKind::Output {
                            name: "worker_result".to_owned(),
                            reference: artifact,
                        },
                    )
                    .map_err(adapter_failure)?,
                )?;
                sequence += 1;
                if output.success && request.stdout_artifact {
                    let artifact = self
                        .data
                        .publish_bytes(
                            context,
                            invocation.request(),
                            "stdout",
                            "application/octet-stream",
                            &output.stdout,
                            MaterializationLimits {
                                max_files: 1,
                                max_file_bytes: d.recipe.output_bytes,
                                max_total_bytes: d.recipe.output_bytes,
                                max_path_bytes: 256,
                                max_directory_depth: 8,
                                chunk_bytes: 262_144,
                            },
                        )
                        .map_err(adapter_failure)?;
                    reporter.invocation(
                        InvocationEvent::new(
                            invocation.request().invocation().clone(),
                            sequence,
                            InvocationEventKind::Output {
                                name: "stdout".to_owned(),
                                reference: artifact,
                            },
                        )
                        .map_err(adapter_failure)?,
                    )?;
                    sequence += 1;
                }
                if output.success {
                    (TerminalStatus::Success, None)
                } else {
                    (
                        TerminalStatus::Failure,
                        Some(
                            InvocationFailure::new(
                                ErrorClass::Provider,
                                false,
                                "worker_exit",
                                request.exit_message(project.is_some(), output.exit_code),
                                None,
                            )
                            .map_err(adapter_failure)?,
                        ),
                    )
                }
            }
            Err(_) if cancel.load(Ordering::Acquire) => (TerminalStatus::Cancelled, None),
            Err(error) => (
                TerminalStatus::Failure,
                Some(
                    InvocationFailure::new(
                        ErrorClass::Provider,
                        false,
                        "worker_stopped",
                        milkdrift_contracts::truncate_utf8(&error.to_string(), 256),
                        None,
                    )
                    .map_err(adapter_failure)?,
                ),
            ),
        };
        reporter.invocation(
            InvocationEvent::new(
                invocation.request().invocation().clone(),
                sequence,
                InvocationEventKind::Terminal {
                    terminal: InvocationTerminal::new(
                        status,
                        Vec::new(),
                        failure,
                        None,
                        SideEffectClass::NonIdempotentWrite,
                    )
                    .map_err(adapter_failure)?,
                },
            )
            .map_err(adapter_failure)?,
        )
    }
}

struct OwnedTask {
    platform: Arc<LinuxManagedPlatform>,
    id: String,
    name: String,
    active: Arc<Mutex<BTreeSet<String>>>,
}
impl Drop for OwnedTask {
    fn drop(&mut self) {
        // This guard proves only that the creator has returned. Durable use remains held
        // until explicit cleanup or the recovery fence proves physical absence. Recover
        // poisoned locks solely to remove this creator, so recovery cannot wait forever.
        let mut active = self
            .platform
            .active
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut mine = self.active.lock().unwrap_or_else(|e| e.into_inner());
        active.remove(&self.id);
        mine.remove(&self.id);
        self.platform.quiescent.notify_all();
    }
}

fn register_creator(
    platform: &Mutex<BTreeMap<String, Arc<AtomicBool>>>,
    adapter: &Mutex<BTreeSet<String>>,
    id: &str,
    cancel: Arc<AtomicBool>,
) -> Result<(), AdapterError> {
    let mut active = platform
        .lock()
        .map_err(|_| AdapterError::unavailable("worker ownership unavailable"))?;
    let mut mine = adapter
        .lock()
        .map_err(|_| AdapterError::unavailable("worker ownership unavailable"))?;
    if active.len() >= milkdrift_capability::managed::MAX_MANAGED_USES
        || active.contains_key(id)
        || mine.contains(id)
    {
        return Err(AdapterError::rejected("duplicate or excess active worker"));
    }
    // Acquire both fallible locks before publishing either view of creator ownership.
    active.insert(id.to_owned(), cancel);
    mine.insert(id.to_owned());
    Ok(())
}

struct StoppedTask {
    output: Result<command::CommandOutput, ManagedError>,
}

fn run_and_remove_task(
    run: impl FnOnce() -> Result<command::CommandOutput, ManagedError>,
    remove: impl FnOnce() -> Result<(), ManagedError>,
) -> Result<StoppedTask, ManagedError> {
    let output = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run))
        .unwrap_or_else(|_| Err(platform_error("worker observation panicked")));
    if let Err(error) = remove() {
        let original = output
            .as_ref()
            .err()
            .map_or_else(|| "worker completed".to_owned(), ToString::to_string);
        return Err(platform_error(format!(
            "worker cleanup unconfirmed: {}; original: {}",
            milkdrift_contracts::truncate_utf8(&error.to_string(), 220),
            milkdrift_contracts::truncate_utf8(&original, 220),
        )));
    }
    Ok(StoppedTask { output })
}

fn task_arguments(
    setup: &ApprovedSetup,
    name: &str,
    argv: &[String],
    project: Option<&PinnedProject>,
) -> Result<Vec<String>, ManagedError> {
    let (executable, arguments) = argv
        .split_first()
        .ok_or_else(|| rejected("empty command"))?;
    let d = units::deployment(setup)?;
    let mut args = vec![
        "create".to_owned(),
        "--name".to_owned(),
        name.to_owned(),
        "--pull=never".to_owned(),
        "--label".to_owned(),
        format!("org.milkdrift.owner={}", setup.ownership),
        "--label".to_owned(),
        format!("org.milkdrift.platform={}", setup.platform_owner),
        "--label".to_owned(),
        format!("org.milkdrift.recipe={}", setup.recipe.digest),
        "--read-only".to_owned(),
        "--read-only-tmpfs=false".to_owned(),
        "--cap-drop=all".to_owned(),
        "--security-opt=no-new-privileges".to_owned(),
        format!("--memory={}", d.recipe.worker_limits.memory_bytes),
        format!("--memory-swap={}", d.recipe.worker_limits.memory_bytes),
        format!("--cpus={}", d.recipe.worker_limits.cpus()),
        format!("--pids-limit={}", d.recipe.worker_limits.pids),
        "--network".to_owned(),
        match d.recipe.worker_network {
            WorkerNetwork::None => "none",
            WorkerNetwork::Outbound => "pasta:--no-map-gw",
        }
        .to_owned(),
        format!("--tmpfs={}", d.recipe.worker_limits.temporary_mount()),
    ];
    if let Some(project) = project {
        args.extend(project.arguments(d.recipe.task_timeout_ms)?);
    } else {
        let volume = setup
            .resources
            .iter()
            .find(|r| r.name.as_str() == "working")
            .ok_or_else(|| rejected("working volume missing"))?;

        args.extend([
            format!("--userns=auto:size={}", crate::recipe::PRIVATE_USER_IDS),
            "--volume".to_owned(),
            format!("{}:/workspace:rw,U", volume.identity),
            "--workdir=/workspace".to_owned(),
            "--env=HOME=/workspace/home".to_owned(),
        ]);
    }
    args.extend([
        "--entrypoint".to_owned(),
        executable.clone(),
        d.recipe.worker_image,
    ]);
    args.extend_from_slice(arguments);
    Ok(args)
}
fn run_task(
    setup: &ApprovedSetup,
    name: &str,
    argv: &[String],
    project: Option<&PinnedProject>,
    cancel: Option<&AtomicBool>,
    timeout: Duration,
    output_limit: usize,
) -> Result<command::CommandOutput, ManagedError> {
    let d = units::deployment(setup)?;
    if let Some(project) = project {
        project.revalidate()?;
    } else {
        let working = format!("{}-working", d.volume_prefix);
        let volume = LinuxManagedPlatform::inspect("volume", &working)?.ok_or_else(|| {
            platform_error("owned working volume is missing; refusing implicit replacement")
        })?;
        LinuxManagedPlatform::verify_labels(&volume, setup, None)?;
    }
    if LinuxManagedPlatform::inspect("container", name)?.is_some() {
        return Err(platform_error(
            "task identity already exists; recovery must inspect it before reuse",
        ));
    }
    let created = LinuxManagedPlatform::podman(&task_arguments(setup, name, argv, project)?)?;
    let value = LinuxManagedPlatform::inspect("container", name)?
        .ok_or_else(|| platform_error("created task identity missing"))?;
    let identity = task_identity(&value, setup, name)?;
    if std::str::from_utf8(&created)
        .map_err(platform_error)?
        .trim()
        != identity
    {
        return Err(platform_error(
            "created worker ID changed before inspection",
        ));
    }
    verify_container(&value, setup, true, project)?;
    if let Some(project) = project {
        project::verify_command(&value, argv)?;
        return project.start(identity, timeout, output_limit, cancel);
    }
    command::run(
        Path::new("/usr/bin/podman"),
        &[
            "start".to_owned(),
            "--attach".to_owned(),
            identity.to_owned(),
        ],
        &[],
        timeout,
        output_limit,
        cancel,
    )
}
pub(crate) fn cleanup_task(setup: &ApprovedSetup, name: &str) -> Result<(), ManagedError> {
    if let Some(value) = LinuxManagedPlatform::inspect("container", name)? {
        let identity = task_identity(&value, setup, name)?;
        LinuxManagedPlatform::podman(&[
            "rm".to_owned(),
            "--force".to_owned(),
            identity.to_owned(),
        ])?;
        if LinuxManagedPlatform::inspect("container", identity)?.is_some() {
            return Err(platform_error("inspected task remains after cleanup"));
        }
    }
    if LinuxManagedPlatform::inspect("container", name)?.is_some() {
        return Err(platform_error(
            "task cleanup did not prove container absence",
        ));
    }
    Ok(())
}

fn task_identity<'a>(
    value: &'a serde_json::Value,
    setup: &ApprovedSetup,
    name: &str,
) -> Result<&'a str, ManagedError> {
    LinuxManagedPlatform::verify_labels(value, setup, Some(&setup.recipe.digest))?;
    let identity = value.get("Id").and_then(|v| v.as_str()).unwrap_or("");
    if value.get("Name").and_then(|v| v.as_str()) != Some(name) || !container_id(identity) {
        return Err(platform_error("task container identity differs"));
    }
    // Names can be reused between inspection and an engine command. Address only the inspected
    // container so another creator's replacement cannot be started or removed by this task.
    Ok(identity)
}

fn container_id(identity: &str) -> bool {
    identity.len() == 64
        && identity
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn verify_service_container(
    value: &serde_json::Value,
    setup: &ApprovedSetup,
) -> Result<(), ManagedError> {
    verify_container(value, setup, false, None)
}

fn verify_container(
    value: &serde_json::Value,
    setup: &ApprovedSetup,
    worker: bool,
    project: Option<&PinnedProject>,
) -> Result<(), ManagedError> {
    let d = units::deployment(setup)?;
    let limits = if worker {
        &d.recipe.worker_limits
    } else {
        match &d.recipe.model_service {
            crate::ModelService::Owned { limits, .. } => limits,
            _ => return Err(platform_error("service inspection requires an owned model")),
        }
    };
    let image = if worker {
        &d.recipe.worker_image
    } else {
        match &d.recipe.model_service {
            crate::ModelService::Owned { image, .. } => image,
            _ => return Err(platform_error("service inspection requires an owned model")),
        }
    };
    LinuxManagedPlatform::verify_image(value, image)?;
    let host = if let Some(project) = project {
        project.verify(value, d.recipe.task_timeout_ms)?;
        verify_enforcement(value, limits)?
    } else {
        verify_limits(value, limits)?
    };
    if !worker {
        let crate::ModelService::Owned { port, .. } = d.recipe.model_service else {
            return Err(platform_error("owned service configuration missing"));
        };
        let expected_ports =
            serde_json::json!({"8080/tcp":[{"HostIp":"127.0.0.1","HostPort":port.to_string()}]});
        if host.get("PortBindings") != Some(&expected_ports) {
            return Err(platform_error(
                "service exposure differs from its single approved loopback port",
            ));
        }
    }
    if worker
        && d.recipe.worker_network == WorkerNetwork::None
        && host.get("NetworkMode").and_then(|v| v.as_str()) != Some("none")
    {
        return Err(platform_error(
            "offline worker has an unexpected network attachment",
        ));
    }
    if project.is_none() {
        let mounts = value
            .get("Mounts")
            .and_then(|v| v.as_array())
            .ok_or_else(|| platform_error("actual mounts missing"))?;
        let expected_destination = if worker {
            "/workspace"
        } else {
            "/models/model.gguf"
        };
        if mounts
            .iter()
            .filter(|m| m.get("Destination").and_then(|v| v.as_str()) == Some(expected_destination))
            .count()
            != 1
        {
            return Err(platform_error(
                "exact required resource mount is absent or duplicated",
            ));
        }
        for m in mounts {
            let dest = m.get("Destination").and_then(|v| v.as_str()).unwrap_or("");
            if dest == "/tmp" && m.get("Type").and_then(|v| v.as_str()) == Some("tmpfs") {
                continue;
            }
            if worker {
                if dest != "/workspace"
                    || m.get("Name").and_then(|v| v.as_str())
                        != Some(format!("{}-working", d.volume_prefix).as_str())
                    || m.get("RW").and_then(|v| v.as_bool()) != Some(true)
                {
                    return Err(platform_error("worker has an unexpected host mount"));
                }
            } else if dest != "/models/model.gguf"
                || m.get("RW").and_then(|v| v.as_bool()) != Some(false)
            {
                return Err(platform_error(
                    "service has an unexpected writable or host mount",
                ));
            }
            if !worker
                && let crate::ModelService::Owned { model, .. } = &d.recipe.model_service
                && m.get("Source").and_then(|v| v.as_str()) != model.to_str()
            {
                return Err(platform_error(
                    "service model mount is not the exact approved shared input",
                ));
            }
        }
    }
    let devices = host.get("Devices").and_then(|v| v.as_array());
    let expected_device = match (&d.recipe.model_service, worker) {
        (
            crate::ModelService::Owned {
                backend: crate::InferenceBackend::Vulkan { render_device, .. },
                ..
            },
            false,
        ) => render_device.to_str(),
        _ => None,
    };
    if let Some(expected) = expected_device {
        if !devices.is_some_and(|devices| {
            matches!(devices.as_slice(), [device]
            if device.get("PathOnHost").and_then(|v| v.as_str()) == Some(expected)
                && device.get("PathInContainer").and_then(|v| v.as_str()) == Some(expected))
        }) {
            return Err(platform_error(
                "service does not have exactly its approved render device",
            ));
        }
    } else if devices.is_some_and(|d| !d.is_empty()) {
        return Err(platform_error("container has unapproved devices"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;

pub(crate) fn verify_setup(
    platform: &LinuxManagedPlatform,
    setup: &ApprovedSetup,
    initialize: bool,
) -> Result<(), ManagedError> {
    let d = platform.check_owner(setup)?;
    let name = format!("{}probe{}", d.volume_prefix, d.generation);
    if let Some(value) = LinuxManagedPlatform::inspect("container", &name)? {
        LinuxManagedPlatform::verify_labels(&value, setup, Some(&setup.recipe.digest))?;
        if value.pointer("/State/Running").and_then(|v| v.as_bool()) == Some(true) {
            return Err(platform_error(
                "interrupted verification probe is still running",
            ));
        }
        cleanup_task(setup, &name)?;
    }
    // Platform setup creates only the writable home. Applications initialize their own content
    // through ordinary authorized worker commands; reapply never copies an embedded brief.
    let initialize_script = if initialize {
        "mkdir -p /workspace/home;"
    } else {
        ""
    };
    let network_probe = if d.recipe.worker_network == WorkerNetwork::None {
        "test $(wc -l < /proc/net/route) -eq 1;"
    } else {
        ""
    };
    let enforcement = format!(
        "test $(cat /sys/fs/cgroup/memory.max) -eq {}; test $(cat /sys/fs/cgroup/memory.swap.max) -eq 0; test $(cat /sys/fs/cgroup/pids.max) -eq {}; set -- $(cat /sys/fs/cgroup/cpu.max); test $((100 * $1)) -eq $(({} * $2)); grep -Eq '^CapEff:[[:space:]]+0+$' /proc/self/status; grep -Eq '^NoNewPrivs:[[:space:]]+1$' /proc/self/status; grep -Eq '^Seccomp:[[:space:]]+2$' /proc/self/status; if touch /etc/milkdrift-worker-denial 2>/dev/null; then exit 70; fi; {network_probe}",
        d.recipe.worker_limits.memory_bytes,
        d.recipe.worker_limits.pids,
        d.recipe.worker_limits.cpu_percent
    );
    let runtime = std::env::var("XDG_RUNTIME_DIR").map_err(rejected)?;
    if !crate::recipe::safe_absolute(Path::new(&runtime)) {
        return Err(rejected(
            "systemd runtime directory must be a safe absolute path",
        ));
    }
    let script = format!(
        "set -eux; {initialize_script} {enforcement} test -w /workspace; test ! -e /run/podman/podman.sock; test ! -e {runtime}/podman/podman.sock; test ! -e {}; test ! -e {}; test ! -e {}; test -r /sys/fs/cgroup/memory.max; test -r /sys/fs/cgroup/pids.max; test -r /sys/fs/cgroup/cpu.max; printf 'managed-protection-ok\\n'",
        d.manager_root.display(),
        d.quadlet_directory.display(),
        d.systemd_directory.display()
    );
    let result = run_task(
        setup,
        &name,
        &["/bin/sh".to_owned(), "-c".to_owned(), script],
        None,
        None,
        command::HELPER_TIMEOUT,
        command::HELPER_OUTPUT_BYTES,
    );
    let cleanup = cleanup_task(setup, &name);
    cleanup?;
    let output = result?;
    if !output.success || !String::from_utf8_lossy(&output.stdout).contains("managed-protection-ok")
    {
        let diagnostic = String::from_utf8_lossy(&output.stderr);
        let tail: String = diagnostic
            .chars()
            .rev()
            .take(300)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        return Err(platform_error(format!(
            "worker protection probe failed (exit {:?}); generation remains unpublished: {}",
            output.exit_code, tail
        )));
    }
    Ok(())
}
