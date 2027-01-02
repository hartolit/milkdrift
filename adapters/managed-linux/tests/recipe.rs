//! Strict typed input, private manager ownership, and immutable descriptor evidence without Podman.
use milkdrift_capability::managed::{DataDisposition, MANAGED_BINDING_EXTENSION, ManagedName};
use milkdrift_capability_host::managed::ManagedPlatform;
use milkdrift_managed_linux::{
    LinuxManagedPlatform, LinuxManagerConfig, LinuxRecipe, ModelService, WorkerNetwork,
};
use std::{fs, path::Path};
type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

fn recipe() -> Result<LinuxRecipe> {
    Ok(LinuxRecipe {
        schema_version: 2,
        name: ManagedName::new("slotbook")?,
        worker_image: format!("sha256:{}", "a".repeat(64)),
        temporary_builds: false,
        worker_network: WorkerNetwork::None,
        worker_limits: milkdrift_managed_linux::ContainerLimits {
            memory_bytes: 536_870_912,
            cpu_percent: 100,
            pids: 64,
            temporary_bytes: 67_108_864,
        },
        task_timeout_ms: 30000,
        output_bytes: 65536,
        minimum_free_bytes: 1_073_741_824,
        data_disposition: DataDisposition::Preserve,
        model_service: ModelService::Disabled {},
    })
}
fn write_private(path: &Path, bytes: &[u8]) -> Result {
    fs::write(path, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

#[test]
fn temporary_builds_require_an_explicit_image_approval() -> Result {
    let original = recipe()?;
    let mut document = serde_json::to_value(&original)?;
    assert!(document.get("temporary_builds").is_none());
    let read = |value: &serde_json::Value| -> Result<LinuxRecipe> {
        Ok(LinuxRecipe::from_json(&serde_json::to_vec(value)?)?)
    };
    assert_eq!(read(&document)?, original);
    let fields = document.as_object_mut().ok_or("missing recipe object")?;
    fields.insert("temporary_builds".into(), false.into());
    assert_eq!(read(&document)?.reference()?, original.reference()?);
    *document
        .get_mut("temporary_builds")
        .ok_or("missing setting")? = true.into();
    let approved = read(&document)?;
    assert!(approved.temporary_builds);
    assert_ne!(approved.reference()?, original.reference()?);
    assert_eq!(serde_json::to_value(approved)?, document);
    Ok(())
}

#[test]
fn typed_recipe_refuses_raw_engine_unit_injection_and_floating_inputs() -> Result {
    let valid = serde_json::to_value(recipe()?)?;
    for (key, bad) in [
        ("worker_image", serde_json::json!("rust:latest")),
        (
            "worker_image",
            serde_json::json!(format!("--option@sha256:{}", "0".repeat(64))),
        ),
        (
            "worker_image",
            serde_json::json!(format!("image@@sha256:{}", "0".repeat(64))),
        ),
        ("engine_args", serde_json::json!(["--privileged"])),
        ("unit", serde_json::json!("[Service]\nExecStart=/bin/sh")),
        ("memory_bytes", serde_json::json!(0)),
        ("worker_network", serde_json::json!("host")),
        ("temporary_builds", serde_json::json!("true")),
        ("temporary_builds", serde_json::Value::Null),
        ("family", serde_json::json!("arbitrary")),
        (
            "model_service",
            serde_json::json!({"type":"disabled","engine_args":["--privileged"]}),
        ),
    ] {
        let mut value = valid.clone();
        value
            .as_object_mut()
            .ok_or("recipe object absent")?
            .insert(key.to_owned(), bad);
        assert!(
            LinuxRecipe::from_json(&serde_json::to_vec(&value)?).is_err(),
            "{key}"
        );
    }
    assert!(LinuxRecipe::from_json(br#"{"schema_version":1,"schema_version":1}"#).is_err());
    assert!(LinuxRecipe::from_json(&vec![b' '; 65537]).is_err());
    let original = recipe()?;
    let reformatted = LinuxRecipe::from_json(&serde_json::to_vec_pretty(&original)?)?;
    assert_eq!(original.reference()?, reformatted.reference()?);
    let mut changed = original;
    changed.worker_network = WorkerNetwork::Outbound;
    assert_ne!(changed.reference()?, reformatted.reference()?);
    Ok(())
}

#[test]
fn manager_namespace_is_exclusive_and_changed_generation_is_exact() -> Result {
    if !cfg!(target_os = "linux") {
        return Ok(());
    }
    let root = tempfile::tempdir()?;
    let quadlets = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700))?;
        fs::set_permissions(quadlets.path(), fs::Permissions::from_mode(0o700))?;
    }
    let path = root.path().join("recipe.json");
    let recipe = recipe()?;
    write_private(&path, &serde_json::to_vec(&recipe)?)?;
    let config = LinuxManagerConfig {
        state_root: root.path().to_path_buf(),
        systemd_directory: quadlets.path().to_path_buf(),
        quadlet_directory: quadlets.path().to_path_buf(),
        recipes: vec![path],
    };
    let platform = LinuxManagedPlatform::new(config.clone())?;
    assert!(LinuxManagedPlatform::new(config.clone()).is_err());
    let setup = platform.plan(
        &ManagedName::new("slotbook")?,
        &recipe.reference()?,
        &format!("b3_{}", "1".repeat(64)),
        1,
    )?;
    assert_eq!(setup.capabilities.len(), 1);
    for modification in 0..3 {
        let mut inconsistent = setup.clone();
        match modification {
            0 => inconsistent
                .resources
                .first_mut()
                .ok_or("resource absent")?
                .identity
                .push_str("-foreign"),
            1 => {
                inconsistent
                    .resources
                    .first_mut()
                    .ok_or("resource absent")?
                    .ownership = milkdrift_capability::managed::ResourceOwnership::Shared
            }
            _ => inconsistent.capabilities.clear(),
        }
        assert!(platform.requirements(&inconsistent).is_err());
    }

    assert!(
        setup
            .capabilities
            .first()
            .ok_or("capability absent")?
            .extensions()
            .keys()
            .any(|k| k.as_str() == MANAGED_BINDING_EXTENSION)
    );
    assert!(
        setup
            .resources
            .iter()
            .all(|r| r.identity != root.path().display().to_string())
    );
    let next = platform.plan(
        &ManagedName::new("slotbook")?,
        &recipe.reference()?,
        &setup.ownership,
        2,
    )?;
    assert_eq!(setup.resources, next.resources);
    assert_ne!(setup.capabilities, next.capabilities);
    // A second store can receive the same actor/grant/command digest. Its different manager root
    // must still select distinct platform resources, never adopt the first store's working data.
    let second_root = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(second_root.path(), fs::Permissions::from_mode(0o700))?;
    }
    let second_config = LinuxManagerConfig {
        state_root: second_root.path().to_path_buf(),
        ..config.clone()
    };
    let second_platform = LinuxManagedPlatform::new(second_config)?;
    let second = second_platform.plan(
        &ManagedName::new("slotbook")?,
        &recipe.reference()?,
        &setup.ownership,
        1,
    )?;
    assert_ne!(setup.platform_owner, second.platform_owner);
    for (first, second) in setup.resources.iter().zip(&second.resources) {
        if first.ownership == milkdrift_capability::managed::ResourceOwnership::Owned {
            assert_ne!(first.identity, second.identity);
        }
    }
    assert!(
        platform
            .plan(
                &ManagedName::new("slotbook")?,
                &milkdrift_capability::managed::RecipeReference {
                    name: recipe.name,
                    digest: format!("b3_{}", "2".repeat(64))
                },
                &setup.ownership,
                1
            )
            .is_err()
    );
    drop(platform);
    LinuxManagedPlatform::new(config)?;
    Ok(())
}

#[test]
fn attached_model_profile_retains_exact_service_dependency_and_never_owns_endpoint() -> Result {
    if !cfg!(target_os = "linux") {
        return Ok(());
    }
    let root = tempfile::tempdir()?;
    let quadlets = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700))?;
        fs::set_permissions(quadlets.path(), fs::Permissions::from_mode(0o700))?;
    }
    let mut recipe = recipe()?;
    recipe.model_service = ModelService::Attached {
        api_base: "http://127.0.0.1:1234/v1".to_owned(),
        model_alias: "google/gemma-4-12b-qat".to_owned(),
        endpoint_limits: milkdrift_model_provider::EndpointLimits {
            connect_timeout_ms: 1000,
            request_timeout_ms: 3000,
            idle_timeout_ms: 3000,
            max_headers: 32,
            max_header_bytes: 8192,
            max_request_bytes: 65_536,
            max_response_bytes: 65_536,
            max_stream_line_bytes: 8192,
            max_stream_event_bytes: 16_384,
            max_fragment_bytes: 1024,
        },
        billing: milkdrift_model_provider::BillingTerms::Unbilled {
            source: "local deterministic fixture, no provider charge".to_owned(),
        },
        token_limits: milkdrift_model_provider::ModelTokenLimits::ByteBpe {
            template_tokens_per_message: 0,
            template_tokens_per_request: 0,
            maximum_input_tokens: 8192,
            maximum_output_tokens: 4096,
            output_control: milkdrift_model_provider::OutputTokenControl::MaxTokens,
            source: "deterministic bounded fixture contract; no real-model qualification"
                .to_owned(),
        },
    };
    for field in ["token_limits", "billing"] {
        let mut unknown = serde_json::to_value(&recipe)?;
        *unknown
            .get_mut("model_service")
            .and_then(|v| v.get_mut(field))
            .ok_or("model field absent")? = serde_json::json!({"type":"unknown"});
        assert!(LinuxRecipe::from_json(&serde_json::to_vec(&unknown)?).is_err());
    }
    let path = root.path().join("recipe.json");
    write_private(&path, &serde_json::to_vec(&recipe)?)?;
    let platform = LinuxManagedPlatform::new(LinuxManagerConfig {
        state_root: root.path().to_path_buf(),
        systemd_directory: quadlets.path().to_path_buf(),
        quadlet_directory: quadlets.path().to_path_buf(),
        recipes: vec![path],
    })?;
    let setup = platform.plan(
        &ManagedName::new("slotbook")?,
        &recipe.reference()?,
        &format!("b3_{}", "1".repeat(64)),
        1,
    )?;
    assert_eq!(setup.capabilities.len(), 2);
    let model = setup
        .resources
        .iter()
        .find(|r| r.name.as_str() == "model")
        .ok_or("model resource absent")?;
    assert_eq!(
        model.ownership,
        milkdrift_capability::managed::ResourceOwnership::Attached
    );
    for descriptor in &setup.capabilities {
        assert!(
            descriptor
                .extensions()
                .keys()
                .any(|k| k.as_str() == MANAGED_BINDING_EXTENSION)
        );
    }
    check_planning_bounds(root.path(), platform, setup)?;
    Ok(())
}

fn check_planning_bounds(
    root: &Path,
    platform: LinuxManagedPlatform,
    setup: milkdrift_persistence::managed::ApprovedSetup,
) -> Result {
    use milkdrift_capability_host::{
        CapabilityAdapter, InMemorySecretResolver, StoreInvocationDataAccess,
    };
    use milkdrift_managed_linux::{ManagedModelAdapter, ManagedWorkerAdapter};
    use milkdrift_persistence::ArtifactReadAuthority;
    use milkdrift_redb_store::RedbStore;
    use std::sync::Arc;

    let platform = Arc::new(platform);
    let store = Arc::new(RedbStore::open(root.join("store"))?);
    let data = Arc::new(StoreInvocationDataAccess::new(
        store.clone(),
        root.join("temporary"),
        ArtifactReadAuthority::PublicOnly,
    )?);
    let worker =
        ManagedWorkerAdapter::new(platform.clone(), store.clone(), setup.clone(), data.clone())?;
    let model = ManagedModelAdapter::new(
        platform,
        store,
        setup,
        Arc::new(InMemorySecretResolver::new()),
        data,
    )?;
    let single = model
        .planning_envelope(false)
        .ok_or("missing model bound")?;
    assert_eq!(single.execution_duration_ms().bounded(), Some(&3_000));
    assert_eq!(single.input_units().bounded(), Some(&8_192));
    assert_eq!(single.output_units().bounded(), Some(&4_096));

    let isolated = worker
        .planning_envelope(false)
        .ok_or("missing worker bound")?;
    let attached = worker
        .planning_envelope(true)
        .ok_or("missing project bound")?;
    assert_eq!(isolated.execution_duration_ms().bounded(), Some(&721_240));
    assert_eq!(attached.execution_duration_ms().bounded(), Some(&767_255));
    assert_eq!(isolated.artifact_bytes(), attached.artifact_bytes());
    Ok(())
}

#[test]
fn workload_and_model_choices_are_not_example_restrictions() -> Result {
    let mut value: serde_json::Value =
        serde_json::from_slice(include_bytes!("fixtures/owned-recipe-v2.json"))?;
    *value.pointer_mut("/name").ok_or("recipe field absent")? = serde_json::json!("data-analysis");
    *value
        .pointer_mut("/worker_limits/memory_bytes")
        .ok_or("recipe field absent")? = serde_json::json!(274_877_906_944_u64);
    *value
        .pointer_mut("/worker_limits/cpu_percent")
        .ok_or("recipe field absent")? = serde_json::json!(25_000);
    *value
        .pointer_mut("/model_service/context_tokens")
        .ok_or("recipe field absent")? = serde_json::json!(262_144);
    *value
        .pointer_mut("/model_service/threads")
        .ok_or("recipe field absent")? = serde_json::json!(256);
    *value
        .pointer_mut("/model_service/model_bytes")
        .ok_or("recipe field absent")? = serde_json::json!(274_877_906_944_u64);
    let first = LinuxRecipe::from_json(&serde_json::to_vec(&value)?)?;
    assert_eq!(first.task_timeout_ms, 7_200_000);
    let mut changed = value.clone();
    *changed
        .pointer_mut("/model_service/model_alias")
        .ok_or("recipe field absent")? = serde_json::json!("another-org/other-model:Q4");
    *changed
        .pointer_mut("/model_service/model_digest")
        .ok_or("recipe field absent")? = serde_json::json!(format!("b3_{}", "d".repeat(64)));
    assert_ne!(
        first.reference()?,
        LinuxRecipe::from_json(&serde_json::to_vec(&changed)?)?.reference()?
    );
    let roundtrip = LinuxRecipe::from_json(&serde_json::to_vec(&first)?)?;
    assert_eq!(roundtrip, first);
    for legacy in [0, 1, 3] {
        let mut old = value.clone();
        *old.pointer_mut("/schema_version")
            .ok_or("recipe field absent")? = serde_json::json!(legacy);
        assert!(
            LinuxRecipe::from_json(&serde_json::to_vec(&old)?)
                .err()
                .ok_or("old schema accepted")?
                .to_string()
                .contains("unsupported recipe schema")
        );
    }
    Ok(())
}

#[test]
fn recipe_diagnostics_identify_invalid_operating_choices() -> Result {
    let base: serde_json::Value =
        serde_json::from_slice(include_bytes!("fixtures/owned-recipe-v2.json"))?;
    for (pointer, bad, diagnostic) in [
        (
            "/worker_limits/memory_bytes",
            serde_json::json!(0),
            "worker_limits.memory_bytes",
        ),
        (
            "/worker_limits/temporary_bytes",
            serde_json::json!(1_073_741_824),
            "worker_limits.temporary_bytes",
        ),
        (
            "/model_service/limits/pids",
            serde_json::json!(0),
            "model_service.limits.pids",
        ),
        (
            "/task_timeout_ms",
            serde_json::json!(u64::MAX),
            "task_timeout_ms",
        ),
        ("/output_bytes", serde_json::json!(u64::MAX), "output_bytes"),
        (
            "/model_service/timeouts/startup_ms",
            serde_json::json!(0),
            "startup_ms",
        ),
        (
            "/model_service/timeouts/startup_ms",
            serde_json::json!(u64::MAX / 1000),
            "startup_ms",
        ),
        (
            "/model_service/timeouts/shutdown_ms",
            serde_json::json!(u64::MAX),
            "shutdown_ms",
        ),
        (
            "/model_service/endpoint_limits/max_request_bytes",
            serde_json::json!(0),
            "endpoint limits",
        ),
    ] {
        let mut value = base.clone();
        *value.pointer_mut(pointer).ok_or("fixture path missing")? = bad;
        let error = LinuxRecipe::from_json(&serde_json::to_vec(&value)?)
            .err()
            .ok_or("invalid recipe accepted")?;
        assert!(error.to_string().contains(diagnostic), "{pointer}: {error}");
    }
    for alias in [
        "",
        "--model",
        "two,models",
        "x\nExecStart=/bin/sh",
        "model %t",
        "$HOME",
        "x;true",
        "a\"b",
    ] {
        let mut value = base.clone();
        *value
            .pointer_mut("/model_service/model_alias")
            .ok_or("recipe field absent")? = serde_json::json!(alias);
        assert!(
            LinuxRecipe::from_json(&serde_json::to_vec(&value)?).is_err(),
            "{alias}"
        );
    }
    Ok(())
}
