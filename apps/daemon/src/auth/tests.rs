use super::*;
use crate::config::{
    AdapterConfig, DaemonConfig, PeerHostConfig, RuntimeHostConfig, SecretSourceConfig,
    ShutdownConfig,
};
use std::{collections::BTreeMap, fs, net::SocketAddr};

fn config(root: &std::path::Path, token: &std::path::Path) -> DaemonConfig {
    DaemonConfig {
        schema_version: crate::DAEMON_CONFIG_SCHEMA_VERSION,
        role: milkdrift_control_protocol::HostRole::WorkflowEnabled,
        host_id: "host:local".to_owned(),
        name: "Milkdrift".to_owned(),
        serving: Default::default(),
        data_root: root.join("data"),
        bind: SocketAddr::from(([127, 0, 0, 1], 0)),
        secret_sources: BTreeMap::from([(
            "credential:operator".to_owned(),
            SecretSourceConfig::File {
                path: token.to_path_buf(),
            },
        )]),
        actors: vec![ActorBindingConfig {
            credential_ref: "credential:operator".to_owned(),
            actor: "human:operator".to_owned(),
            grant_id: "grant:operator".to_owned(),
            grant_revision: 2,
            revocation_generation: 0,
            preset: AuthorityPresetConfig::Controller,
            authority: crate::config::ActorGrantConfig::dangerous_administrator(),
            enabled: true,
        }],
        runtime: RuntimeHostConfig::default(),
        adapters: AdapterConfig::default(),
        peers: PeerHostConfig::default(),
        shutdown: ShutdownConfig::default(),
        security_audit_record_bound: 100,
    }
}

fn write_token(token: &std::path::Path) -> std::io::Result<()> {
    fs::write(token, "first-token")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(token, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

#[test]
fn invalid_token_rotation_and_redaction() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let token = root.path().join("token");
    write_token(&token)?;
    let validated = config(root.path(), &token).validate(root.path())?;
    let parts = validated.into_parts();
    let registry = AuthRegistry::from_plan(&parts.authentication)?;
    assert!(registry.authenticate(b"wrong").is_none());
    assert!(registry.authenticate(b"first-token").is_some());
    fs::write(&token, "second-token")?;
    assert!(registry.authenticate(b"first-token").is_none());
    assert!(registry.authenticate(b"second-token").is_some());
    assert!(!format!("{registry:?}").contains("second-token"));
    Ok(())
}

#[tokio::test]
async fn configured_workflow_renewer_can_connect_without_catalog_or_admin_access()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::{DaemonHost, host::TaskRequest};
    use milkdrift_authority::WorkflowRunScope;
    use milkdrift_blueprint::WorkflowId;
    use milkdrift_control_protocol::{ErrorCode, tasks::TaskSessionDto};

    let root = tempfile::tempdir()?;
    let token = root.path().join("token");
    write_token(&token)?;
    let mut document = config(root.path(), &token);
    let binding = document.actors.first_mut().ok_or("missing binding")?;
    binding.preset = AuthorityPresetConfig::WorkflowRenewer;
    binding.authority.resources.workflow_run = WorkflowRunScope::Workflow {
        workflow: WorkflowId::new("workflow:one")?,
    };
    let source = toml::to_string(&document)?;
    assert!(source.contains(r#"preset = "workflow_renewer""#));
    let path = root.path().join("daemon.toml");
    fs::write(&path, source.replace("workflow_renewer", "renew_workflow"))?;
    assert!(matches!(
        DaemonConfig::load(&path),
        Err(ConfigError::Toml(_))
    ));
    fs::write(&path, source)?;

    let host = DaemonHost::start(DaemonConfig::load(&path)?)?;
    let session = host
        .authenticate_header(Some("Bearer first-token"))
        .ok_or("renewer could not authenticate")?;
    let authority = host.own_authority(session.clone()).await;
    let bootstrap = host
        .task_request(session.clone(), None, TaskRequest::Session)
        .await;
    let catalog = host.capabilities(session).await;
    host.shutdown().await?;

    let authority = authority.map_err(|error| error.message)?;
    assert!(authority.operations.iter().any(|op| op == "renew_workflow"));
    let session: TaskSessionDto =
        serde_json::from_value(bootstrap.map_err(|error| error.message)?)?;
    assert_eq!(session.actor_id, "human:operator");
    assert!(!session.can_create);
    assert!(!session.can_rename_daemon);
    assert!(session.capabilities.is_empty());
    assert!(session.authoring.is_empty());
    assert!(session.project_roots.is_empty());
    assert!(matches!(catalog, Err(error) if error.code == ErrorCode::Unauthorized));
    Ok(())
}
