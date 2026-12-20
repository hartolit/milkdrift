use super::*;
use milkdrift_persistence::WorkflowLoad;

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/daemon-config-v14.toml")
}

fn fixture_document() -> Result<DaemonConfig, Box<dyn std::error::Error>> {
    Ok(toml::from_str(&fs::read_to_string(fixture_path())?)?)
}

#[test]
fn shared_name_seed_defaults_and_uses_the_same_validation_as_rename()
-> Result<(), Box<dyn std::error::Error>> {
    let mut config = fixture_document()?;
    assert_eq!(config.name, "Milkdrift");
    config.name = "  Studio 🌒  ".into();
    let base = fixture_path()
        .parent()
        .ok_or("fixture parent absent")?
        .to_owned();
    assert_eq!(config.clone().validate(&base)?.name.as_str(), "Studio 🌒");
    for name in [String::new(), " ".into(), "Studio\n".into(), "x".repeat(81)] {
        config.name = name;
        assert!(config.clone().validate(&base).is_err());
    }
    config.name = "🌒".repeat(80);
    assert!(config.validate(&base).is_ok());
    Ok(())
}

#[test]
fn maintained_operator_configuration_uses_the_production_reader()
-> Result<(), Box<dyn std::error::Error>> {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/operator/daemon.toml");
    let plan = DaemonConfig::load(&path)?;
    let document: DaemonConfig = toml::from_str(&fs::read_to_string(&path)?)?;
    assert!(plan.bind().ip().is_loopback());
    assert!(
        document
            .actors
            .first()
            .ok_or("actor absent")?
            .authority
            .dangerous_allow_broad_authority
    );
    assert!(matches!(
        document
            .actors
            .first()
            .ok_or("actor absent")?
            .authority
            .resources
            .workflow_run,
        WorkflowRunScope::Any
    ));
    assert_eq!(document.runtime, RuntimeHostConfig::default());
    assert_eq!(document.shutdown, ShutdownConfig::default());
    assert!(document.adapters.process_profiles.is_empty());
    assert!(document.adapters.model_profiles.is_empty());
    assert_eq!(
        plan.storage.data_root,
        path.parent().ok_or("parent")?.canonicalize()?.join("data")
    );
    Ok(())
}

#[test]
fn active_limits_default_only_when_omitted_and_appear_in_effective_config()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("daemon.toml");
    let source = fs::read_to_string(fixture_path())?;
    fs::write(&path, &source)?;
    let default = DaemonConfig::load(&path)?;
    assert_eq!(default.runtime.active_limits, WorkflowLoad::DEFAULT_LIMITS);
    assert_eq!(
        RuntimeHostConfig::default().active_limits,
        default.runtime.active_limits
    );
    fs::write(&path, toml::to_string(&fixture_document()?)?)?;
    assert_eq!(
        DaemonConfig::load(&path)?.normalized_digest(),
        default.normalized_digest()
    );

    let limits = WorkflowLoad {
        rows: 300,
        edges: 700,
        checks: 800,
        reservations: 90,
        bytes: 1_000_000_000,
    };
    let table = toml::to_string(&limits)?;
    fs::write(&path, format!("{source}\n[runtime.active_limits]\n{table}"))?;
    let plan = DaemonConfig::load(&path)?;
    assert_eq!(plan.runtime.active_limits, limits);
    assert_ne!(plan.normalized_digest(), default.normalized_digest());
    let effective: toml::Table = toml::from_str(plan.redacted_toml())?;
    let runtime: RuntimeHostConfig = effective
        .get("runtime")
        .ok_or("runtime absent")?
        .clone()
        .try_into()?;
    assert_eq!(runtime.active_limits, limits);
    Ok(())
}

#[test]
fn active_limits_reject_incomplete_unknown_and_invalid_ceilings()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("daemon.toml");
    let source = fs::read_to_string(fixture_path())?;
    let table = format!("{source}\n[runtime.active_limits]\n");
    let complete = toml::to_string(&WorkflowLoad::DEFAULT_LIMITS)?;
    for invalid in [
        format!("{table}rows = 12"),
        format!("{table}{complete}\nunknown = 1"),
        source.replace("[runtime]", "[runtime]\nactive_limits = [1, 2, 3, 4, 5]"),
    ] {
        fs::write(&path, invalid)?;
        assert!(matches!(
            DaemonConfig::load(&path),
            Err(ConfigError::Toml(_))
        ));
    }
    for bytes in [0, u64::MAX] {
        let mut config = fixture_document()?;
        config.runtime.active_limits.bytes = bytes;
        assert!(matches!(
            config.validate(directory.path()),
            Err(ConfigError::Invalid(reason)) if reason.contains("workflow.active.bytes")
        ));
    }
    Ok(())
}

#[test]
fn schema_v14_fixture_is_explicit_safe_and_round_trips() -> Result<(), Box<dyn std::error::Error>> {
    let plan = DaemonConfig::load(&fixture_path())?;
    let document = fixture_document()?;
    let actor = document.actors.first().ok_or("actor absent")?;
    assert_eq!(document.schema_version, DAEMON_CONFIG_SCHEMA_VERSION);
    assert!(!actor.authority.dangerous_allow_broad_authority);
    assert!(matches!(
        actor.authority.resources.workflow_run,
        WorkflowRunScope::Workflow { .. }
    ));
    assert_eq!(
        actor
            .authority
            .resources
            .capability
            .identity_selection()
            .and_then(milkdrift_authority::Selection::only_values)
            .map(BTreeSet::len),
        Some(1)
    );
    assert_eq!(
        actor
            .authority
            .resources
            .capability
            .operation_selection()
            .and_then(milkdrift_authority::Selection::only_values)
            .map(BTreeSet::len),
        Some(1)
    );
    assert_eq!(actor.authority.budget.concurrency, Some(4));
    let encoded = toml::to_string_pretty(&document)?;
    let decoded: DaemonConfig = toml::from_str(&encoded)?;
    decoded.validate(fixture_path().parent().ok_or("fixture parent absent")?)?;
    assert!(plan.redacted_toml().contains("values = \"[redacted]\""));
    assert_eq!(
        plan.storage.data_root,
        fixture_path()
            .parent()
            .ok_or("fixture parent absent")?
            .canonicalize()?
            .join("test-data")
    );
    assert!(plan.normalized_digest().starts_with("b3_"));
    Ok(())
}

#[test]
fn old_and_future_config_versions_are_rejected_truthfully() -> Result<(), Box<dyn std::error::Error>>
{
    let source = fs::read_to_string(fixture_path())?;
    for unsupported in
        (1..DAEMON_CONFIG_SCHEMA_VERSION).chain(std::iter::once(DAEMON_CONFIG_SCHEMA_VERSION + 1))
    {
        assert_eq!(
            ConfigError::UnsupportedVersion(unsupported).to_string(),
            format!(
                "unsupported daemon configuration version {unsupported}; supported version is {DAEMON_CONFIG_SCHEMA_VERSION}"
            ),
        );
        let directory = tempfile::tempdir()?;
        let value = source.replacen(
            "schema_version = 14",
            &format!("schema_version = {unsupported}"),
            1,
        );
        let path = directory.path().join("daemon.toml");
        fs::write(&path, value)?;
        assert!(matches!(
            DaemonConfig::load(&path),
            Err(ConfigError::UnsupportedVersion(found)) if found == unsupported
        ));
    }
    Ok(())
}

#[test]
fn duplicate_unknown_and_json_configuration_are_rejected() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = tempfile::tempdir()?;
    let duplicate = directory.path().join("duplicate.toml");
    fs::write(&duplicate, "schema_version = 14\nschema_version = 14\n")?;
    assert!(matches!(
        DaemonConfig::load(&duplicate),
        Err(ConfigError::Toml(_))
    ));

    let json = directory.path().join("legacy.json");
    fs::write(&json, r#"{"schema_version":9}"#)?;
    assert!(matches!(
        DaemonConfig::load(&json),
        Err(ConfigError::Toml(_))
    ));

    let unknown = directory.path().join("unknown.toml");
    fs::write(
        &unknown,
        fs::read_to_string(fixture_path())?.replacen(
            "schema_version = 14",
            "schema_version = 14\nunexpected = true",
            1,
        ),
    )?;
    assert!(matches!(
        DaemonConfig::load(&unknown),
        Err(ConfigError::Toml(_))
    ));
    Ok(())
}

#[test]
fn peer_mode_decodes_only_complete_explicit_states() -> Result<(), Box<dyn std::error::Error>> {
    let source = fs::read_to_string(fixture_path())?;
    let enabled = source.replacen("mode = \"disabled\"", "mode = \"enabled\"", 1);
    let document: DaemonConfig = toml::from_str(&enabled)?;
    assert!(matches!(document.peers, PeerHostConfig::Enabled { .. }));

    let nested_identity = enabled.replacen(
        "mode = \"enabled\"",
        "mode = \"enabled\"\nlocal_peer_id = \"obsolete\"",
        1,
    );
    assert!(toml::from_str::<DaemonConfig>(&nested_identity).is_err());

    let legacy = source.replacen("mode = \"disabled\"", "enabled = true", 1);
    assert!(toml::from_str::<DaemonConfig>(&legacy).is_err());
    Ok(())
}

#[test]
fn wildcard_or_unbounded_authority_requires_the_dangerous_flag()
-> Result<(), Box<dyn std::error::Error>> {
    let mut config = fixture_document()?;
    let authority = &mut config.actors.first_mut().ok_or("actor absent")?.authority;
    authority.resources.workflow_run = WorkflowRunScope::Any;
    authority.budget.duration_ms = None;
    authority.valid_until = BoundaryTimeMillis::new(u64::MAX);
    authority.dangerous_allow_broad_authority = false;
    let directory = tempfile::tempdir()?;
    assert!(matches!(
        config.validate(directory.path()),
        Err(ConfigError::Invalid(message))
            if message.contains("dangerous_allow_broad_authority=true")
    ));
    Ok(())
}

#[test]
fn empty_or_legacy_capability_selectors_are_rejected_not_widened()
-> Result<(), Box<dyn std::error::Error>> {
    let source = fs::read_to_string(fixture_path())?;
    let mut empty_only: toml::Value = toml::from_str(&source)?;
    *empty_only
        .get_mut("actors")
        .and_then(|value| value.get_mut(0))
        .and_then(|value| value.get_mut("authority"))
        .and_then(|value| value.get_mut("resources"))
        .and_then(|value| value.get_mut("capability"))
        .and_then(|value| value.get_mut("operations"))
        .and_then(|value| value.get_mut("values"))
        .ok_or("fixture field absent")? = toml::Value::Array(Vec::new());
    assert!(toml::from_str::<DaemonConfig>(&toml::to_string(&empty_only)?).is_err());

    let mut legacy_array: toml::Value = toml::from_str(&source)?;
    *legacy_array
        .get_mut("actors")
        .and_then(|value| value.get_mut(0))
        .and_then(|value| value.get_mut("authority"))
        .and_then(|value| value.get_mut("resources"))
        .and_then(|value| value.get_mut("capability"))
        .and_then(|value| value.get_mut("operations"))
        .ok_or("fixture field absent")? = toml::Value::Array(Vec::new());
    assert!(toml::from_str::<DaemonConfig>(&toml::to_string(&legacy_array)?).is_err());
    Ok(())
}

#[test]
fn daemon_authority_uses_canonical_cross_platform_filesystem_roots()
-> Result<(), Box<dyn std::error::Error>> {
    let mut config = fixture_document()?;
    let authority = &mut config.actors.first_mut().ok_or("actor absent")?.authority;
    authority.resources.filesystem = vec![FilesystemScope::new(
        "C:/work/tools",
        BTreeSet::from([milkdrift_authority::AccessMode::Execute]),
    )?];
    let encoded = toml::to_string(&config)?;
    let decoded: DaemonConfig = toml::from_str(&encoded)?;
    assert_eq!(
        decoded
            .actors
            .first()
            .ok_or("actor absent")?
            .authority
            .resources
            .filesystem
            .first()
            .ok_or("filesystem scope absent")?
            .root(),
        "C:/work/tools"
    );

    let hostile = encoded.replacen("C:/work/tools", "C:\\\\work\\\\tools", 1);
    assert!(toml::from_str::<DaemonConfig>(&hostile).is_err());
    Ok(())
}

#[test]
fn explicit_capability_wildcard_alone_requires_acknowledgement()
-> Result<(), Box<dyn std::error::Error>> {
    let mut config = fixture_document()?;
    let authority = &mut config.actors.first_mut().ok_or("actor absent")?.authority;
    authority.resources.capability = CapabilityAuthorityScope::allow_any(SideEffectClass::ReadOnly);
    authority.dangerous_allow_broad_authority = false;
    let directory = tempfile::tempdir()?;
    assert!(matches!(
        config.validate(directory.path()),
        Err(ConfigError::Invalid(message))
            if message.contains("dangerous_allow_broad_authority=true")
    ));
    Ok(())
}

#[test]
fn deny_all_is_not_broad_and_redaction_preserves_selector_kinds()
-> Result<(), Box<dyn std::error::Error>> {
    let mut config = fixture_document()?;
    let plan = config
        .clone()
        .validate(fixture_path().parent().ok_or("fixture parent absent")?)?;
    let redacted: toml::Value = toml::from_str(plan.redacted_toml())?;
    assert_eq!(
        redacted
            .get("actors")
            .and_then(|value| value.get(0))
            .and_then(|value| value.get("authority"))
            .and_then(|value| value.get("resources"))
            .and_then(|value| value.get("capability"))
            .and_then(|value| value.get("type"))
            .ok_or("fixture field absent")?
            .as_str(),
        Some("allow")
    );
    assert_eq!(
        redacted
            .get("actors")
            .and_then(|value| value.get(0))
            .and_then(|value| value.get("authority"))
            .and_then(|value| value.get("resources"))
            .and_then(|value| value.get("capability"))
            .and_then(|value| value.get("operations"))
            .and_then(|value| value.get("type"))
            .ok_or("fixture field absent")?
            .as_str(),
        Some("only")
    );
    assert_eq!(
        redacted
            .get("secret_sources")
            .and_then(|value| value.get("values"))
            .ok_or("fixture field absent")?
            .as_str(),
        Some("[redacted]")
    );

    let authority = &mut config.actors.first_mut().ok_or("actor absent")?.authority;
    authority.resources.capability = CapabilityAuthorityScope::deny_all();
    authority.dangerous_allow_broad_authority = false;
    let directory = tempfile::tempdir()?;
    config.validate(directory.path())?;
    Ok(())
}

#[test]
fn peer_execution_retention_keeps_explicit_bounds() -> Result<(), Box<dyn std::error::Error>> {
    let mut config = fixture_document()?;
    config.serving = ServingHostConfig {
        maximum_global_active: 64,
        maximum_dispatch_queue: 32,
        maximum_hot_terminal_records: 77,
        archive_batch_size: 7,
        ..ServingHostConfig::default()
    };
    let directory = tempfile::tempdir()?;
    let validated = config.validate(directory.path())?;
    let serving = &validated.serving;
    assert_eq!(serving.maximum_hot_terminal_records, 77);
    assert_eq!(serving.archive_batch_size, 7);
    Ok(())
}

#[test]
fn non_loopback_plaintext_is_rejected_before_storage() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let secret = directory.path().join("token");
    fs::write(&secret, "secret")?;
    let config = DaemonConfig {
        schema_version: DAEMON_CONFIG_SCHEMA_VERSION,
        role: milkdrift_control_protocol::HostRole::WorkflowEnabled,
        host_id: "host:local".to_owned(),
        name: "Milkdrift".to_owned(),
        serving: Default::default(),
        data_root: directory.path().join("data"),
        bind: "0.0.0.0:9734".parse()?,
        secret_sources: BTreeMap::from([(
            "credential:operator".to_owned(),
            SecretSourceConfig::File { path: secret },
        )]),
        actors: vec![ActorBindingConfig {
            credential_ref: "credential:operator".to_owned(),
            actor: "human:operator".to_owned(),
            grant_id: "grant:operator".to_owned(),
            grant_revision: 2,
            revocation_generation: 0,
            preset: AuthorityPresetConfig::Controller,
            authority: ActorGrantConfig::dangerous_administrator(),
            enabled: true,
        }],
        runtime: RuntimeHostConfig::default(),
        adapters: AdapterConfig::default(),
        peers: PeerHostConfig::default(),
        shutdown: ShutdownConfig::default(),
        security_audit_record_bound: 100,
    };
    assert!(config.validate(directory.path()).is_err());
    assert!(!directory.path().join("data").exists());
    Ok(())
}
use milkdrift_authority::{
    BoundaryTimeMillis, CapabilityAuthorityScope, FilesystemScope, WorkflowRunScope,
};
use milkdrift_capability::SideEffectClass;
use std::{collections::BTreeSet, fs};
#[test]
fn administrator_configuration_roundtrips_through_toml() -> Result<(), Box<dyn std::error::Error>> {
    let authority = ActorGrantConfig::dangerous_administrator();
    let text = toml::to_string_pretty(&authority)?;
    let decoded: ActorGrantConfig = toml::from_str(&text)?;
    assert_eq!(decoded, authority);
    Ok(())
}
