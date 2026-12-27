use super::Mode;
use milkdrift_authority::{
    AccessMode, ArtifactAuthorityScope, AuthorityBudget, CapabilityAuthorityScope,
    CapabilityAuthorityScopeBuilder, DaemonAuthorityScope, FilesystemScope, NetworkScope,
    ResourceScope, Selection, WorkflowRunScope,
};
use milkdrift_capability::{CapabilityId, OperationId, SideEffectClass};
use milkdrift_daemon::{AuthorityPresetConfig, DaemonConfig, SecretSourceConfig};
use milkdrift_evidence::{
    EvidenceResult,
    application::{ensure, hash_file, reserve_endpoint, write_private},
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) struct Configured {
    pub config: PathBuf,
    pub endpoint: String,
    pub token: String,
    pub visitor: Option<String>,
    pub limited_token: Option<String>,
    pub project: Option<(String, PathBuf)>,
    pub method: Option<String>,
    pub renewer_token: Option<String>,
    pub manager_token: Option<String>,
    pub retention_token: Option<String>,
    pub grant_review: Option<GrantReview>,
}

pub(super) struct GrantReview {
    pub initial_config: PathBuf,
    pub owner_token: String,
}

pub(super) fn fresh_root(path: &Path) -> EvidenceResult<PathBuf> {
    ensure(
        !path.try_exists()?,
        "browser fixture root already exists; choose a new empty root, never reset an existing generation",
    )?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::create_dir(path)?;
    private_directory(path)?;
    Ok(path.canonicalize()?)
}

pub(super) fn configure(
    root: &Path,
    executable: &Path,
    name: &str,
    model: &super::model::Model,
    mode: Mode<'_>,
) -> EvidenceResult<Configured> {
    let canvas_cases = mode.canvas_cases();
    let directory = root.join(format!("daemon-{name}"));
    fs::create_dir(&directory)?;
    private_directory(&directory)?;
    for folder in ["motion", "training", "render"] {
        fs::create_dir_all(directory.join("animation-project").join(folder))?;
    }
    let profile = process_profile(&directory, executable, mode)?;
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()?;
    let template: toml::Value = toml::from_str(&fs::read_to_string(
        repository.join("examples/operator/daemon.toml"),
    )?)?;
    let mut configuration = serde_json::to_value(template)?;
    let endpoint = reserve_endpoint()?;
    set(
        &mut configuration,
        "/schema_version",
        json!(milkdrift_daemon::DAEMON_CONFIG_SCHEMA_VERSION),
    )?;
    set(
        &mut configuration,
        "/data_root",
        json!(directory.join("data")),
    )?;
    set(&mut configuration, "/bind", json!(endpoint.to_string()))?;
    configuration
        .as_object_mut()
        .ok_or("configuration is not an object")?
        .insert(
            "name".into(),
            json!(format!("Studio {}", name.to_uppercase())),
        );
    set(
        &mut configuration,
        "/host_id",
        json!(format!("host:browser-{name}")),
    )?;
    let serving_default = serde_json::to_value(milkdrift_daemon::ServingHostConfig::default())?;
    let mut browser_origins = vec!["http://127.0.0.1:5173", "http://127.0.0.1:4173"];
    if canvas_cases
        || matches!(
            mode,
            Mode::Comparison(_) | Mode::ReturnVisits(_) | Mode::Assessment
        )
    {
        browser_origins.push("http://127.0.0.1:6173");
    }
    configuration
        .as_object_mut()
        .ok_or("config is not an object")?
        .entry("serving")
        .or_insert(serving_default)
        .as_object_mut()
        .ok_or("serving is not an object")?
        .insert("browser_origins".into(), json!(browser_origins));
    set(
        &mut configuration,
        "/actors/0/actor",
        json!(format!("human:browser-{name}")),
    )?;
    set(
        &mut configuration,
        "/actors/0/grant_id",
        json!(format!("grant:browser-{name}")),
    )?;
    set(
        &mut configuration,
        "/actors/0/authority/resources/workflow_run",
        json!({"type":"any"}),
    )?;
    set(
        &mut configuration,
        "/actors/0/authority/resources/daemon/configuration",
        json!(true),
    )?;
    let verifier = match mode {
        Mode::Comparison(path) | Mode::ReturnVisits(path) if name == "a" => Some(path),
        _ => None,
    };
    let assessment = matches!(mode, Mode::Assessment);
    let processes = match mode {
        Mode::Assessment if name == "a" => {
            &[super::comparison::CALIBRATE, super::comparison::CHECK_CLOCK]
        }
        _ => super::comparison::capabilities(verifier.is_some()),
    };
    let mut identities = match mode {
        Mode::Comparison(_) | Mode::ReturnVisits(_) | Mode::Assessment => processes.to_vec(),
        _ => vec!["cargo-report", "controlled-model", "controlled-planner"],
    };
    if assessment {
        identities.push(super::assessment::REVIEWER);
    }
    let visits = matches!(mode, Mode::ReturnVisits(_)) && name == "a";
    if visits {
        identities.push("controlled-model");
    }
    if canvas_cases {
        identities.extend([
            "canvas-source",
            "canvas-compatible",
            "canvas-wrong-media",
            "canvas-oversized",
        ]);
    }
    set(
        &mut configuration,
        "/actors/0/authority/resources/capability/identities",
        json!({"type":"only","values":identities}),
    )?;
    set(
        &mut configuration,
        "/actors/0/authority/resources/capability/maximum_side_effect",
        json!("unknown"),
    )?;
    set(
        &mut configuration,
        "/actors/0/authority/resources/capability/operations",
        json!({"type":"only","values":["process.execute","model.generate"]}),
    )?;
    set(
        &mut configuration,
        "/actors/0/authority/resources/capability/trust_zones",
        json!({"type":"only","values":["local-process","operator-configured-local-model"]}),
    )?;
    let mut profiles = vec!["controlled-planning-profile"];
    if !assessment {
        profiles.push("controlled-model-profile");
    }
    set(
        &mut configuration,
        "/actors/0/authority/resources/network",
        json!({"profiles":profiles,"destinations":[model.server.address().to_string()]}),
    )?;
    set(
        &mut configuration,
        "/actors/0/authority/resources/filesystem",
        serde_json::to_value(fixture_scopes(
            &executable
                .parent()
                .ok_or("fixture binary has no parent")?
                .canonicalize()?,
            &directory.canonicalize()?,
        )?)?,
    )?;
    set(
        &mut configuration,
        "/actors/0/authority/resources/artifacts",
        json!({"type":"allow","identities":{"type":"any"},"sensitivities":["public","internal","restricted"]}),
    )?;
    set(
        &mut configuration,
        "/actors/0/authority/resources/workspace",
        json!({"scopes":[],"allow_any_in_run":true}),
    )?;
    set(
        &mut configuration,
        "/actors/0/authority/dangerous_allow_broad_authority",
        json!(true),
    )?;
    set(
        &mut configuration,
        "/actors/0/authority/budget/duration_ms",
        json!(64_000_000),
    )?;
    set(
        &mut configuration,
        "/actors/0/authority/budget/units",
        json!(64_000_000),
    )?;
    let mut process_profiles = vec![profile.clone()];
    if matches!(
        mode,
        Mode::Comparison(_) | Mode::ReturnVisits(_) | Mode::Assessment
    ) {
        process_profiles.extend(super::comparison::profiles(
            &directory, &profile, verifier, processes,
        )?);
    }
    if canvas_cases {
        process_profiles.extend(canvas_profiles(&directory, &profile)?);
    }
    let planning_profile = model.planning_profile(&directory, name, assessment)?;
    let model_profiles = if assessment {
        json!([{"capability_id":super::assessment::REVIEWER,"profile":planning_profile}])
    } else {
        json!([{"capability_id":"controlled-model","profile":model.profile(&directory)?},
            {"capability_id":"controlled-planner","profile":planning_profile}])
    };
    set(
        &mut configuration,
        "/adapters",
        json!({"process_profiles":process_profiles,"model_profiles":model_profiles}),
    )?;
    let mut validated: DaemonConfig = serde_json::from_value(configuration)?;
    if matches!(mode, Mode::Pressure) {
        // Fifty independent 2 MB publications exceed the example operator's
        // cumulative 64 MiB allowance. Keep this grant local to the two fixtures.
        let actor = validated
            .actors
            .first_mut()
            .ok_or("missing pressure owner")?;
        actor.authority.budget.artifact_bytes = Some(128 * 1024 * 1024);
    }
    if matches!(mode, Mode::Baseline { active: true, .. }) {
        let actor = validated.actors.first_mut().ok_or("missing growth owner")?;
        actor.preset = AuthorityPresetConfig::WorkflowOwner;
        actor.authority.resources.daemon.configuration = false;
    }
    if assessment {
        let actor = validated
            .actors
            .first_mut()
            .ok_or("missing assessment owner")?;
        actor.preset = AuthorityPresetConfig::WorkflowAssessor;
        actor.authority.resources.daemon.configuration = false;
    }
    if matches!(mode, Mode::Comparison(_) | Mode::ReturnVisits(_)) {
        let actor = validated
            .actors
            .first_mut()
            .ok_or("missing comparison owner")?;
        if name == "a" {
            actor.preset = AuthorityPresetConfig::WorkflowOwner;
        }
        actor.authority.resources.network = if visits {
            NetworkScope::new(
                [milkdrift_authority::NetworkProfileRef::new(
                    "controlled-model-profile",
                )?]
                .into(),
                [model.server.address().to_string()].into(),
            )?
        } else {
            NetworkScope::empty()
        };
        actor.authority.resources.daemon.configuration = false;
    }
    validated.secret_sources.clear();
    // The operator's process fixtures have a read/write scope rooted at
    // the daemon directory. Keep every actor's credential outside it.
    let credentials = root.join(format!("credentials-{name}"));
    fs::create_dir(&credentials)?;
    private_directory(&credentials)?;
    let token = credential(&mut validated, &credentials, "operator")?;
    if assessment && name == "a" {
        let mut approver = validated
            .actors
            .first()
            .cloned()
            .ok_or("missing assessment owner")?;
        approver.actor = "human:assessment-approver".into();
        approver.grant_id = "grant:assessment-approver".into();
        approver.credential_ref = "credential:approver".into();
        approver.preset = AuthorityPresetConfig::EvidenceApprover;
        validated.actors.push(approver);
        credential(&mut validated, &credentials, "approver")?;
    }
    // Keep an independently validated configuration for the same daemon
    // without the visitor. A restart changes no other actor or grant.
    let visitor = if visits {
        write_config(&validated, &directory, "revoked.toml")?;
        let mut actor = validated
            .actors
            .first()
            .cloned()
            .ok_or("missing visitor template")?;
        actor.grant_id = "grant:comparison-visitor".into();
        actor.actor = "human:comparison-visitor".into();
        actor.credential_ref = "credential:visitor".into();
        validated.actors.push(actor);
        Some(credential(&mut validated, &credentials, "visitor")?)
    } else {
        None
    };
    let method = if canvas_cases {
        let mut actor = validated
            .actors
            .first()
            .cloned()
            .ok_or("missing method actor")?;
        actor.actor = format!("human:browser-{name}-method");
        actor.grant_id = format!("grant:browser-{name}-method");
        actor.credential_ref = "credential:method".into();
        actor.preset = AuthorityPresetConfig::MethodOwner;
        actor.authority.resources.daemon.configuration = false;
        validated.actors.push(actor);
        Some(credential(&mut validated, &credentials, "method")?)
    } else {
        None
    };
    let project = if canvas_cases && cfg!(target_os = "linux") {
        let folder = root.join(format!("project-{name}"));
        fs::create_dir(&folder)?;
        for child in ["workshop", "spare"] {
            fs::create_dir(folder.join(child))?;
        }
        let folder = folder.canonicalize()?;
        fs::write(
            folder.join("workshop/brief.txt"),
            b"Measured browser refresh",
        )?;
        let mut actor = validated
            .actors
            .first()
            .cloned()
            .ok_or("missing project actor")?;
        actor.actor = format!("human:browser-{name}-project");
        actor.grant_id = format!("grant:browser-{name}-project");
        actor.credential_ref = "credential:project".into();
        actor.preset = AuthorityPresetConfig::ProjectOwner;
        actor.authority.resources.daemon.configuration = false;
        actor.authority.resources.filesystem = vec![FilesystemScope::from_canonical_host_path(
            &folder,
            [AccessMode::Read, AccessMode::Write].into(),
        )?];
        validated.actors.push(actor);
        Some((credential(&mut validated, &credentials, "project")?, folder))
    } else {
        None
    };
    let limited_token = canvas_cases
        .then(|| restricted_actor(&mut validated, &credentials, name))
        .transpose()?;
    let renewer_token = (canvas_cases || matches!(mode, Mode::Baseline { .. }))
        .then(|| renewal_actor(&mut validated, &credentials, name))
        .transpose()?;
    let management =
        canvas_cases || matches!(mode, Mode::Baseline { active: true, .. }) && name == "a";
    let manager_token = management
        .then(|| {
            manager(
                &mut validated,
                &credentials,
                name,
                "storage",
                AuthorityPresetConfig::StorageManager,
            )
        })
        .transpose()?;
    let retention_token = management
        .then(|| {
            manager(
                &mut validated,
                &credentials,
                name,
                "retention",
                AuthorityPresetConfig::RetentionManager,
            )
        })
        .transpose()?;
    // B stays empty for the browser's first-use discovery checks.
    let grant_review = (canvas_cases && name == "a")
        .then(|| grant_owner(&mut validated, &credentials, &directory))
        .transpose()?;
    let config = write_config(&validated, &directory, "daemon.toml")?;
    Ok(Configured {
        visitor,
        config,
        endpoint: format!("http://{endpoint}"),
        token,
        limited_token,
        project,
        method,
        renewer_token,
        manager_token,
        retention_token,
        grant_review,
    })
}

fn write_config(document: &DaemonConfig, directory: &Path, file: &str) -> EvidenceResult<PathBuf> {
    document.clone().validate(directory)?;
    write_private(
        &directory.join(file),
        toml::to_string_pretty(document)?.as_bytes(),
    )
}

fn grant_owner(
    configuration: &mut DaemonConfig,
    credentials: &Path,
    directory: &Path,
) -> EvidenceResult<GrantReview> {
    let mut owner = configuration
        .actors
        .first()
        .cloned()
        .ok_or("fixture actor missing")?;
    owner.actor = "human:grant-review-owner".into();
    owner.grant_id = "grant:grant-review-owner".into();
    owner.credential_ref = "credential:grant-owner".into();
    owner.grant_revision = 1;
    owner.revocation_generation = 0;
    owner.authority.budget.invocations = Some(1);
    owner.authority.resources.daemon.configuration = false;
    owner.authority.resources.network = NetworkScope::empty();
    owner.authority.resources.capability =
        CapabilityAuthorityScopeBuilder::new(SideEffectClass::ReadOnly)
            .only_capabilities([CapabilityId::new("canvas-source")?].into())?
            .only_operations([OperationId::new("process.execute")?].into())?
            .build();
    let owner_token = credential(configuration, credentials, "grant-owner")?;
    configuration.actors.push(owner);
    let initial_config = write_config(configuration, directory, "before-grant.toml")?;

    // Both counters exceed the browser's exact integer range.
    let owner = configuration
        .actors
        .last_mut()
        .ok_or("grant owner missing")?;
    owner.grant_revision = 9_007_199_254_740_993;
    owner.revocation_generation = 9_007_199_254_740_995;
    owner.authority.budget.invocations = Some(2);
    Ok(GrantReview {
        initial_config,
        owner_token,
    })
}

fn credential(
    configuration: &mut DaemonConfig,
    directory: &Path,
    role: &str,
) -> EvidenceResult<String> {
    let mut entropy = [0u8; 32];
    getrandom::fill(&mut entropy).map_err(|_| "operating-system token entropy unavailable")?;
    let token = blake3::hash(&entropy).to_hex().to_string();
    let path = write_private(&directory.join(format!("{role}.token")), token.as_bytes())?;
    configuration.secret_sources.insert(
        format!("credential:{role}"),
        SecretSourceConfig::File { path },
    );
    Ok(token)
}

fn restricted_actor(
    configuration: &mut DaemonConfig,
    directory: &Path,
    name: &str,
) -> EvidenceResult<String> {
    let mut limited = configuration
        .actors
        .first()
        .cloned()
        .ok_or("fixture actor missing")?;
    limited.actor = format!("human:browser-{name}-limited");
    limited.grant_id = format!("grant:browser-{name}-limited");
    limited.credential_ref = "credential:limited".into();
    limited.authority.resources.filesystem.clear();
    limited.authority.resources.artifacts = ArtifactAuthorityScope::new(
        Selection::any(),
        [milkdrift_workspace::ArtifactSensitivity::Public].into(),
    )?;
    limited.authority.resources.daemon.configuration = false;
    configuration.actors.push(limited);
    credential(configuration, directory, "limited")
}

fn renewal_actor(
    configuration: &mut DaemonConfig,
    directory: &Path,
    name: &str,
) -> EvidenceResult<String> {
    let mut renewer = configuration
        .actors
        .first()
        .cloned()
        .ok_or("fixture actor missing")?;
    renewer.actor = format!("human:browser-{name}-renewer");
    renewer.grant_id = format!("grant:browser-{name}-renewer");
    renewer.credential_ref = "credential:renewer".into();
    renewer.preset = AuthorityPresetConfig::WorkflowRenewer;
    renewer.authority.budget = AuthorityBudget::default();
    renewer.authority.resources = ResourceScope {
        // The browser creates the workflow after both daemons have started.
        workflow_run: WorkflowRunScope::Any,
        capability: CapabilityAuthorityScope::deny_all(),
        filesystem: Vec::new(),
        network: NetworkScope::empty(),
        secrets: Default::default(),
        artifacts: ArtifactAuthorityScope::none(),
        peers: Default::default(),
        workspace: Default::default(),
        daemon: DaemonAuthorityScope {
            own_authority: true,
            ..Default::default()
        },
    };
    configuration.actors.push(renewer);
    credential(configuration, directory, "renewer")
}

fn manager(
    configuration: &mut DaemonConfig,
    directory: &Path,
    name: &str,
    role: &str,
    preset: AuthorityPresetConfig,
) -> EvidenceResult<String> {
    let mut manager = configuration
        .actors
        .first()
        .cloned()
        .ok_or("fixture actor missing")?;
    manager.actor = format!("human:browser-{name}-{role}");
    manager.grant_id = format!("grant:browser-{name}-{role}");
    manager.credential_ref = format!("credential:{role}");
    manager.preset = preset;
    manager.authority.budget = AuthorityBudget::default();
    manager.authority.resources = ResourceScope {
        workflow_run: WorkflowRunScope::Workflow {
            workflow: milkdrift_blueprint::WorkflowId::new(format!("{role}-only"))?,
        },
        capability: CapabilityAuthorityScope::deny_all(),
        filesystem: Vec::new(),
        network: NetworkScope::empty(),
        secrets: Default::default(),
        artifacts: ArtifactAuthorityScope::none(),
        peers: Default::default(),
        workspace: Default::default(),
        daemon: DaemonAuthorityScope {
            own_authority: true,
            configuration: true,
            detailed_health: true,
            readiness: true,
            ..Default::default()
        },
    };
    configuration.actors.push(manager);
    credential(configuration, directory, role)
}

fn process_profile(directory: &Path, executable: &Path, mode: Mode<'_>) -> EvidenceResult<PathBuf> {
    let (digest, size) = hash_file(executable)?;
    let mut profile = json!({
        "schema_version":2,
        "profile":{
            "profile_id":"cargo-report-profile","revision":1,"capability":"cargo-report","descriptor_revision":1,
            "provider_profile":null,"operation":"process.execute","side_effect":"read_only","idempotency":"unsupported",
            "cancellation":"best_effort","trust_class":"trusted_host_process","executable":executable,
            "implementation":{"content_digest":digest,"size_bytes":size,"package_revision":"connected-tasks-manifest-report-v1","documentation_reference":"urn:milkdrift:connected-tasks:manifest-report"},
            "arguments":["cargo-report","--file","Cargo.toml","--delay-ms","5000"],"substitutions":{},
            "working_directory":{"type":"isolated_root"},
            "filesystem_roots":[{"path":executable.parent().ok_or("fixture executable has no parent")?,"access":"execute"},{"path":directory,"access":"read_write"}],
            "inputs":[{"input":"file","relative_path":"Cargo.toml"}],
            "environment":{"allowed_non_secret":[],"secrets":{},"max_value_bytes":4096},"stdin":{"type":"disabled"},
            "stdout":{"max_capture_bytes":4096,"stream_progress":false,"max_progress_events":0,"overflow_action":"terminate","artifact_name":null},
            "stderr":{"max_capture_bytes":4096,"stream_progress":false,"max_progress_events":0,"overflow_action":"terminate","artifact_name":null},
            "outputs":[{"name":"report","relative_path":"report.txt","media_type":"text/plain","required":true}],
            "limits":{"max_argv_entries":8,"max_argv_bytes":4096,"max_children_observed":4,"max_files":8,"max_file_bytes":1048576,"max_total_materialized_bytes":2097152,
                "max_path_bytes":4096,"max_directory_depth":16,"artifact_chunk_bytes":65536,"max_output_files":4,"max_total_output_bytes":2097152,
                "wall_timeout_ms":super::report::WALL_MS,"graceful_termination_ms":100,"forced_termination_ms":100,"heartbeat_interval_ms":100},
            "restart":"retain_uncertain","platform":milkdrift_local_process::PlatformSupport::current(),"max_concurrent":2,"extensions":{}
        }
    });
    if matches!(mode, Mode::Baseline { active: true, .. }) && directory.ends_with("daemon-a") {
        ensure(
            super::report::growth_directory(executable)? == directory,
            "growth report barrier is outside its configured daemon directory",
        )?;
        profile
            .pointer_mut("/profile/arguments")
            .and_then(Value::as_array_mut)
            .ok_or("missing process arguments")?
            .push(json!("--growth-barrier"));
    }
    if matches!(mode, Mode::Pressure) {
        let body = profile
            .get_mut("profile")
            .ok_or("missing process profile")?;
        set(body, "/arguments", json!(["pressure-output"]))?;
        set(
            body,
            "/inputs",
            json!([{"input":"file","relative_path":"size.txt"}]),
        )?;
        set(body, "/limits/max_file_bytes", json!(2_097_152))?;
        set(
            body,
            "/implementation/package_revision",
            json!("connected-tasks-pressure-v1"),
        )?;
        set(
            body,
            "/implementation/documentation_reference",
            json!("urn:milkdrift:connected-tasks:pressure"),
        )?;
    }
    let validated =
        milkdrift_local_process::ProcessProfileDocument::from_json(&serde_json::to_vec(&profile)?)?;
    write_private(
        &directory.join("cargo-report-profile.json"),
        &validated.to_canonical_json()?,
    )
}

fn canvas_profiles(directory: &Path, base: &Path) -> EvidenceResult<Vec<PathBuf>> {
    let original: Value = serde_json::from_slice(&fs::read(base)?)?;
    ["source", "compatible", "wrong-media", "oversized"]
        .into_iter()
        .map(|kind| {
            let mut document = original.clone();
            let profile = document
                .get_mut("profile")
                .and_then(Value::as_object_mut)
                .ok_or("process fixture profile missing")?;
            profile.insert("profile_id".into(), json!(format!("canvas-{kind}")));
            profile.insert("capability".into(), json!(format!("canvas-{kind}")));
            profile.insert("arguments".into(), json!(["canvas-report", "--kind", kind]));
            profile.insert("inputs".into(), json!([]));
            let mut outputs = vec![json!({"name":"report","relative_path":"report.txt","media_type":if kind == "wrong-media" { "application/json" } else { "text/plain" },"required":true})];
            if kind != "source" {
                outputs.push(json!({"name":"evidence","relative_path":"evidence.txt","media_type":"text/plain","required":true}));
            }
            profile.insert("outputs".into(), json!(outputs));
            let validated = milkdrift_local_process::ProcessProfileDocument::from_json(
                &serde_json::to_vec(&document)?,
            )?;
            write_private(
                &directory.join(format!("canvas-{kind}-profile.json")),
                &validated.to_canonical_json()?,
            )
        })
        .collect()
}

fn fixture_scopes(binary: &Path, work: &Path) -> EvidenceResult<[FilesystemScope; 2]> {
    Ok([
        FilesystemScope::from_canonical_host_path(binary, [AccessMode::Execute].into())?,
        FilesystemScope::from_canonical_host_path(
            work,
            [AccessMode::Read, AccessMode::Write].into(),
        )?,
    ])
}

fn set(document: &mut Value, pointer: &str, value: Value) -> EvidenceResult {
    *document
        .pointer_mut(pointer)
        .ok_or_else(|| format!("maintained daemon template omits {pointer}"))? = value;
    Ok(())
}

fn private_directory(path: &Path) -> EvidenceResult {
    #[cfg(not(unix))]
    let _ = path;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_active_growth_on_the_first_daemon_configures_the_report_barrier() -> EvidenceResult {
        let growth = Mode::Baseline {
            active: true,
            steered: false,
        };
        for (mode, daemon, held) in [
            (growth, "daemon-a", true),
            (growth, "daemon-b", false),
            (
                Mode::Baseline {
                    active: true,
                    steered: true,
                },
                "daemon-a",
                true,
            ),
            (
                Mode::Baseline {
                    active: false,
                    steered: false,
                },
                "daemon-a",
                false,
            ),
            (Mode::Serve { canvas_cases: true }, "daemon-a", false),
            (Mode::Check(Path::new("cli")), "daemon-a", false),
        ] {
            let root = tempfile::tempdir()?;
            let directory = root.path().canonicalize()?.join(daemon);
            fs::create_dir(&directory)?;
            let tools = root.path().canonicalize()?.join("tools");
            fs::create_dir(&tools)?;
            let helper = tools.join(format!("cargo-report{}", std::env::consts::EXE_SUFFIX));
            write_private(&helper, b"fixture")?;
            let profile: Value =
                serde_json::from_slice(&fs::read(process_profile(&directory, &helper, mode)?)?)?;
            let mut arguments = vec!["cargo-report", "--file", "Cargo.toml", "--delay-ms", "5000"];
            if held {
                arguments.push("--growth-barrier");
            }
            assert_eq!(
                profile.pointer("/profile/arguments"),
                Some(&json!(arguments))
            );
            assert_eq!(
                profile.pointer("/profile/limits/wall_timeout_ms"),
                Some(&json!(30_000))
            );
            if held {
                let wrong_root = tempfile::tempdir()?;
                let wrong = wrong_root.path().join("daemon-a");
                fs::create_dir(&wrong)?;
                assert!(process_profile(&wrong, &helper, mode).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn invalid_scope_never_falls_back_to_a_broader_grant() -> EvidenceResult {
        let root = std::env::temp_dir().canonicalize()?;
        assert!(fixture_scopes(Path::new("relative"), &root).is_err());
        #[cfg(windows)]
        let traversal = Path::new(r"C:\work\..\elsewhere");
        #[cfg(not(windows))]
        let traversal = Path::new("/work/../elsewhere");
        assert!(fixture_scopes(&root, traversal).is_err());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn canonical_drive_scopes_keep_distinct_permissions() -> EvidenceResult {
        let [binary, work] = fixture_scopes(Path::new(r"\\?\C:\tools"), Path::new(r"D:\work"))?;
        assert_eq!(binary.root(), "C:/tools");
        assert_eq!(binary.access(), &[AccessMode::Execute].into());
        assert_eq!(work.root(), "D:/work");
        assert_eq!(work.access(), &[AccessMode::Read, AccessMode::Write].into());
        assert!(fixture_scopes(Path::new(r"C:\"), Path::new(r"\\host\share")).is_err());
        Ok(())
    }

    #[test]
    fn return_visit_revocation_removes_only_the_disposable_visitor() -> EvidenceResult {
        let root = tempfile::tempdir()?;
        let executable = std::env::current_exe()?.canonicalize()?;
        let mut model = super::super::model::Model::start(root.path())?;
        let configured = configure(
            root.path(),
            &executable,
            "a",
            &model,
            Mode::ReturnVisits(&executable),
        )?;
        model.finish()?;
        assert!(configured.visitor.is_some());
        let mut issued: DaemonConfig = toml::from_str(&fs::read_to_string(&configured.config)?)?;
        let revoked: DaemonConfig = toml::from_str(&fs::read_to_string(
            configured.config.with_file_name("revoked.toml"),
        )?)?;
        let visitor = issued.actors.pop().ok_or("missing visitor")?;
        assert_eq!(visitor.actor, "human:comparison-visitor");
        assert!(
            issued
                .secret_sources
                .remove(&visitor.credential_ref)
                .is_some()
        );
        assert_eq!(issued.actors.len(), 1);
        assert_eq!(toml::to_string(&issued)?, toml::to_string(&revoked)?);
        Ok(())
    }

    #[test]
    fn comparison_adds_one_owner_and_pins_the_verifier_inputs_and_output() -> EvidenceResult {
        let root = tempfile::tempdir()?;
        let executable = std::env::current_exe()?.canonicalize()?;
        let mut model = super::super::model::Model::start(root.path())?;
        let configured = configure(
            root.path(),
            &executable,
            "a",
            &model,
            Mode::Comparison(&executable),
        )?;
        model.finish()?;
        let configuration: DaemonConfig = toml::from_str(&fs::read_to_string(configured.config)?)?;
        let [owner] = configuration.actors.as_slice() else {
            return Err("comparison must have one actor".into());
        };
        assert_eq!(owner.preset, AuthorityPresetConfig::WorkflowOwner);
        assert!(!owner.authority.resources.daemon.configuration);
        assert_eq!(owner.authority.resources.network, NetworkScope::empty());
        let document: Value = serde_json::from_slice(&fs::read(
            root.path().join("daemon-a/compare-delivery-profile.json"),
        )?)?;
        let profile = document.get("profile").ok_or("missing profile")?;
        assert_eq!(profile.get("executable"), Some(&json!(executable)));
        assert_eq!(
            profile.pointer("/implementation/content_digest"),
            Some(&json!(hash_file(&executable)?.0))
        );
        assert_eq!(profile.get("arguments"), Some(&json!(["verify"])));
        assert_eq!(
            profile.get("inputs"),
            Some(&json!([
                {"input":"first","relative_path":"first.json"},
                {"input":"second","relative_path":"second.json"}
            ]))
        );
        assert_eq!(
            profile.get("outputs"),
            Some(&json!([
                {"name":"verdict","relative_path":"verdict.txt","media_type":"text/plain","required":true}
            ]))
        );
        Ok(())
    }

    #[test]
    fn only_the_dedicated_grant_changes_before_browser_review() -> EvidenceResult {
        let root = tempfile::tempdir()?;
        let mut model = super::super::model::Model::start(root.path())?;
        let configured = configure(
            root.path(),
            &std::env::current_exe()?.canonicalize()?,
            "a",
            &model,
            Mode::Serve { canvas_cases: true },
        )?;
        model.finish()?;
        let seed = configured.grant_review.ok_or("grant review missing")?;
        let mut original: DaemonConfig = toml::from_str(&fs::read_to_string(seed.initial_config)?)?;
        let current: DaemonConfig = toml::from_str(&fs::read_to_string(configured.config)?)?;
        assert_eq!(
            original.actors.len(),
            7 + usize::from(cfg!(target_os = "linux"))
        );
        for (credential, preset, expected) in [
            (
                "credential:method",
                AuthorityPresetConfig::MethodOwner,
                true,
            ),
            (
                "credential:project",
                AuthorityPresetConfig::ProjectOwner,
                cfg!(target_os = "linux"),
            ),
        ] {
            let actor = original
                .actors
                .iter()
                .find(|actor| actor.credential_ref == credential);
            assert_eq!(actor.is_some(), expected);
            if let Some(actor) = actor {
                assert_eq!(actor.preset, preset);
                assert!(!actor.authority.resources.daemon.configuration);
            }
        }
        assert_eq!(original.secret_sources, current.secret_sources);
        let Some(SecretSourceConfig::File { path }) =
            original.secret_sources.get("credential:grant-owner")
        else {
            return Err("missing owner credential file".into());
        };
        assert!(!path.starts_with(root.path().join("daemon-a")));
        assert!(fs::read_to_string(path)? == seed.owner_token);
        assert!(seed.owner_token != configured.token);
        let owner = original
            .actors
            .iter_mut()
            .find(|actor| actor.credential_ref == "credential:grant-owner")
            .ok_or("grant review owner missing")?;
        assert_eq!(owner.grant_revision, 1);
        assert_eq!(owner.revocation_generation, 0);
        assert_eq!(owner.authority.budget.invocations, Some(1));
        owner.grant_revision = 9_007_199_254_740_993;
        owner.revocation_generation = 9_007_199_254_740_995;
        owner.authority.budget.invocations = Some(2);
        assert_eq!(original.actors, current.actors);
        Ok(())
    }

    #[test]
    fn generated_browser_config_compiles_complete_serving_defaults() -> EvidenceResult {
        for (mode, actors, renewal) in [
            (
                Mode::Serve {
                    canvas_cases: false,
                },
                1,
                false,
            ),
            (
                Mode::Serve { canvas_cases: true },
                6 + usize::from(cfg!(target_os = "linux")),
                true,
            ),
            (Mode::Assessment, 1, false),
            (
                Mode::Baseline {
                    active: false,
                    steered: false,
                },
                2,
                true,
            ),
            (
                Mode::Baseline {
                    active: true,
                    steered: false,
                },
                2,
                true,
            ),
            (
                Mode::Baseline {
                    active: true,
                    steered: true,
                },
                2,
                true,
            ),
        ] {
            let root = tempfile::tempdir()?;
            let mut model = super::super::model::Model::start(root.path())?;
            let configured = configure(
                root.path(),
                &std::env::current_exe()?.canonicalize()?,
                "fixture",
                &model,
                mode,
            )?;
            model.finish()?;
            let plan = DaemonConfig::load(&configured.config)?;
            assert!(plan.bind().ip().is_loopback());
            assert!(!configured.token.is_empty());
            assert!(configured.grant_review.is_none());
            assert_eq!(configured.limited_token.is_some(), mode.canvas_cases());
            assert_eq!(configured.method.is_some(), mode.canvas_cases());
            assert_eq!(
                configured.project.is_some(),
                mode.canvas_cases() && cfg!(target_os = "linux")
            );
            assert_eq!(configured.renewer_token.is_some(), renewal);
            assert_eq!(configured.manager_token.is_some(), mode.canvas_cases());
            assert_eq!(configured.retention_token.is_some(), mode.canvas_cases());
            let document: DaemonConfig = toml::from_str(&fs::read_to_string(&configured.config)?)?;
            assert_eq!(document.actors.len(), actors);
            assert_eq!(document.secret_sources.len(), actors);
            assert_eq!(
                document
                    .actors
                    .iter()
                    .any(|actor| actor.preset == AuthorityPresetConfig::WorkflowAssessor),
                matches!(mode, Mode::Assessment)
            );
            if mode.canvas_cases() {
                let manager = document
                    .actors
                    .iter()
                    .find(|actor| actor.credential_ref == "credential:storage")
                    .ok_or("manager missing")?;
                assert_eq!(manager.preset, AuthorityPresetConfig::StorageManager);
                assert!(manager.authority.resources.daemon.configuration);
                assert!(manager.authority.resources.daemon.detailed_health);
                assert!(manager.authority.resources.filesystem.is_empty());
                assert_ne!(configured.manager_token, configured.renewer_token);
                assert_ne!(configured.manager_token, configured.retention_token);
                let actor = document
                    .actors
                    .iter()
                    .find(|actor| actor.credential_ref == "credential:limited")
                    .ok_or("restricted actor missing")?;
                assert_eq!(actor.preset, AuthorityPresetConfig::Controller);
                assert!(actor.authority.resources.filesystem.is_empty());
                assert!(!actor.authority.resources.daemon.configuration);
                assert_eq!(
                    actor.authority.resources.artifacts.sensitivities(),
                    Some(&std::collections::BTreeSet::from([
                        milkdrift_workspace::ArtifactSensitivity::Public
                    ]))
                );
            }
            let path = root.path().join("credentials-fixture/renewer.token");
            for source in document.secret_sources.values() {
                let SecretSourceConfig::File { path } = source else {
                    return Err("fixture credentials must use private files".into());
                };
                assert!(!path.starts_with(root.path().join("daemon-fixture")));
            }
            assert_eq!(path.try_exists()?, renewal);
            if let Some(token) = configured.renewer_token.as_deref() {
                assert!(!token.is_empty() && token != configured.token);
                assert!(Some(token) != configured.limited_token.as_deref());
                assert!(fs::read_to_string(&path)? == token);
                assert_eq!(
                    document.secret_sources.get("credential:renewer"),
                    Some(&SecretSourceConfig::File { path })
                );
                let actor = document
                    .actors
                    .iter()
                    .find(|actor| actor.credential_ref == "credential:renewer")
                    .ok_or("renewal actor missing")?;
                assert_eq!(actor.actor, "human:browser-fixture-renewer");
                assert_eq!(actor.grant_id, "grant:browser-fixture-renewer");
                assert_eq!(actor.preset, AuthorityPresetConfig::WorkflowRenewer);
                assert_eq!(actor.authority.budget, AuthorityBudget::default());
                let resources = &actor.authority.resources;
                assert!(resources.capability.denies_all());
                assert!(resources.filesystem.is_empty());
                assert!(resources.secrets.is_empty());
                assert_eq!(resources.network, NetworkScope::empty());
                assert_eq!(resources.artifacts, ArtifactAuthorityScope::none());
                assert!(!resources.daemon.configuration);
            }
        }
        Ok(())
    }
}
