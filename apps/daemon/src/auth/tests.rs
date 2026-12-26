use super::*;
use crate::config::{
    AdapterConfig, DaemonConfig, PeerHostConfig, RuntimeHostConfig, SecretSourceConfig,
    ShutdownConfig,
};
use milkdrift_control_protocol::tasks::TaskSessionDto;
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

async fn scoped_session(
    preset: AuthorityPresetConfig,
    spelling: &str,
    operation: &str,
) -> Result<TaskSessionDto, Box<dyn std::error::Error>> {
    use crate::{DaemonHost, host::TaskRequest};
    use milkdrift_authority::{
        ArtifactAuthorityScope, CapabilityAuthorityScope, PeerAuthorityScope, WorkflowRunScope,
        WorkspaceAuthorityScope,
    };
    use milkdrift_blueprint::WorkflowId;
    use milkdrift_control_protocol::ErrorCode;

    let root = tempfile::tempdir()?;
    let token = root.path().join("token");
    write_token(&token)?;
    let mut document = config(root.path(), &token);
    let binding = document.actors.first_mut().ok_or("missing binding")?;
    binding.preset = preset;
    binding.authority.dangerous_allow_broad_authority = false;
    let resources = &mut binding.authority.resources;
    resources.workflow_run = WorkflowRunScope::Workflow {
        workflow: WorkflowId::new("workflow:one")?,
    };
    resources.capability = CapabilityAuthorityScope::deny_all();
    resources.filesystem.clear();
    resources.artifacts = ArtifactAuthorityScope::none();
    resources.peers = PeerAuthorityScope::none();
    resources.workspace = WorkspaceAuthorityScope::none();
    resources.daemon.audit = false;
    let source = toml::to_string(&document)?;
    assert!(source.contains(&format!(r#"preset = "{spelling}""#)));
    let path = root.path().join("daemon.toml");
    fs::write(&path, source.replace(spelling, operation))?;
    assert!(matches!(
        DaemonConfig::load(&path),
        Err(ConfigError::Toml(_))
    ));
    fs::write(&path, source)?;

    let host = DaemonHost::start(DaemonConfig::load(&path)?)?;
    let session = host
        .authenticate_header(Some("Bearer first-token"))
        .ok_or("actor could not authenticate")?;
    let readiness = host.authorize_readiness(session.clone()).await;
    let health = host.authorize_health(session.clone()).await;
    let authority = host.own_authority(session.clone()).await;
    let bootstrap = host
        .task_request(session.clone(), None, TaskRequest::Session)
        .await;
    let catalog = host.capabilities(session).await;
    host.shutdown().await?;

    readiness.map_err(|error| error.message)?;
    health.map_err(|error| error.message)?;
    let authority = authority.map_err(|error| error.message)?;
    assert!(authority.operations.iter().any(|op| op == operation));
    let session: TaskSessionDto =
        serde_json::from_value(bootstrap.map_err(|error| error.message)?)?;
    assert_eq!(session.actor_id, "human:operator");
    assert_eq!(
        session.can_create,
        matches!(
            preset,
            AuthorityPresetConfig::WorkflowOwner | AuthorityPresetConfig::WorkflowAssessor
        )
    );
    assert!(!session.can_rename_daemon);
    assert!(session.capabilities.is_empty());
    assert!(session.authoring.is_empty());
    assert!(session.filesystem_roots.is_empty());
    if matches!(
        preset,
        AuthorityPresetConfig::WorkflowOwner
            | AuthorityPresetConfig::WorkflowAssessor
            | AuthorityPresetConfig::WorkflowSteward
            | AuthorityPresetConfig::WorkflowReconciler
            | AuthorityPresetConfig::CriteriaEditor
            | AuthorityPresetConfig::EvidenceApprover
    ) {
        assert!(catalog.map_err(|error| error.message)?.is_empty());
    } else {
        assert!(matches!(catalog, Err(error) if error.code == ErrorCode::Unauthorized));
    }
    Ok(session)
}

#[tokio::test]
async fn configured_workflow_decisions_are_separate_from_daemon_administration()
-> Result<(), Box<dyn std::error::Error>> {
    use AuthorityPresetConfig::{CriteriaEditor, EvidenceApprover, WorkflowOwner, WorkflowSteward};
    for (preset, name, operation) in [
        (WorkflowOwner, "workflow_owner", "approve_workflow_evidence"),
        (
            AuthorityPresetConfig::WorkflowAssessor,
            "workflow_assessor",
            "assess_workflow",
        ),
        (WorkflowSteward, "workflow_steward", "steer_workflow"),
        (
            AuthorityPresetConfig::WorkflowReconciler,
            "workflow_reconciler",
            "reconcile_workflow_peer",
        ),
        (CriteriaEditor, "criteria_editor", "amend_workflow_criteria"),
        (
            EvidenceApprover,
            "evidence_approver",
            "approve_workflow_evidence",
        ),
    ] {
        let session = scoped_session(preset, name, operation).await?;
        assert!(session.can_inspect_workflows);
        let capacity = session.host_capacity.ok_or("capacity absent")?;
        assert!(!capacity.can_increase);
        assert!(!capacity.can_manage_retention);
    }
    Ok(())
}

#[tokio::test]
async fn configured_workflow_renewer_can_connect_without_catalog_or_admin_access()
-> Result<(), Box<dyn std::error::Error>> {
    let session = scoped_session(
        AuthorityPresetConfig::WorkflowRenewer,
        "workflow_renewer",
        "renew_workflow",
    )
    .await?;
    assert!(session.can_inspect_workflows);
    assert!(!session.host_capacity.ok_or("capacity absent")?.can_increase);
    Ok(())
}

#[tokio::test]
async fn configured_storage_manager_can_connect_without_workflow_access()
-> Result<(), Box<dyn std::error::Error>> {
    let session = scoped_session(
        AuthorityPresetConfig::StorageManager,
        "storage_manager",
        "increase_workflow_storage",
    )
    .await?;
    assert!(!session.can_inspect_workflows);
    assert!(session.host_capacity.ok_or("capacity absent")?.can_increase);
    Ok(())
}

#[tokio::test]
async fn configured_retention_manager_has_no_workflow_or_storage_increase_access()
-> Result<(), Box<dyn std::error::Error>> {
    let session = scoped_session(
        AuthorityPresetConfig::RetentionManager,
        "retention_manager",
        "manage_workflow_retention",
    )
    .await?;
    assert!(!session.can_inspect_workflows);
    assert!(!session.host_capacity.ok_or("capacity absent")?.can_increase);
    Ok(())
}
