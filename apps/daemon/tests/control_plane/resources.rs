//! The administrative client reaches the same configured resource owner with finite refused state.
use super::support::*;
use milkdrift_capability::managed::*;
use serde_json::json;

async fn refuse_retired_actions(
    daemon: &RunningDaemon,
    installation: &ManagedName,
    version: u64,
) -> TestResult {
    let client = reqwest::Client::new();
    let transfer = json!({
        "installation": installation, "generation": 1,
        "parent": "1".repeat(64), "child": "2".repeat(64),
        "parent_claim": 1, "child_claim": 1, "association": "test"
    });
    for action in [
        json!({"type": "handoff", "transfer": transfer}),
        json!({"type": "return", "transfer": transfer, "resume_parent": true}),
        json!({"type": "recover", "transfer": transfer}),
    ] {
        let response = client
            .post(daemon.endpoint.join("v1/resources")?)
            .bearer_auth(CONTROLLER_TOKEN)
            .json(&json!({
                "schema_version": MANAGED_SCHEMA_VERSION,
                "command": "retired-edit", "installation": installation,
                "expected_version": version, "action": action
            }))
            .send()
            .await?;
        assert_eq!(response.status(), reqwest::StatusCode::BAD_REQUEST);
        let refusal: serde_json::Value = response.json().await?;
        assert_eq!(refusal.get("code"), Some(&json!("invalid_input")));
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resource_client_roundtrip_requires_configuration_and_authentication() -> TestResult {
    let directory = tempfile::tempdir()?;
    let daemon = start(configuration(&directory, 16)?, CONTROLLER_TOKEN).await?;
    let request = ManagedRequest {
        schema_version: milkdrift_capability::managed::MANAGED_SCHEMA_VERSION,
        command: ManagedName::new("inspect")?,
        installation: ManagedName::new("slotbook")?,
        expected_version: 0,
        action: ManagedAction::Inspect {},
    };
    let error = daemon
        .client
        .manage_resources(&request)
        .await
        .err()
        .ok_or("unconfigured owner accepted")?;
    assert!(matches!(error, ClientError::Api(ref error) if error.code == ErrorCode::InvalidInput));
    let unauthenticated = client(&daemon.endpoint, "wrong-credential")?;
    assert!(
        matches!(unauthenticated.manage_resources(&request).await, Err(ClientError::Api(ref error)) if error.code == ErrorCode::Unauthenticated)
    );
    daemon.stop().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn configured_resource_owner_retains_exact_failed_platform_intent_across_restart()
-> TestResult {
    if !cfg!(target_os = "linux") {
        return Ok(());
    }
    let directory = tempfile::tempdir()?;
    let manager = directory.path().join("manager");
    let quadlets = directory.path().join("quadlets");
    for path in [&manager, &quadlets] {
        fs::create_dir(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
    }
    // The deliberately absent image prevents this HTTP contract test creating any OS resource.
    let bytes = include_bytes!("../../../../examples/managed-linux/slotbook.json");
    let recipe = milkdrift_managed_linux::LinuxRecipe::from_json(bytes)?;
    let path = manager.join("recipe.json");
    fs::write(&path, bytes)?;
    let mut config = configuration_document_with_process_profiles(&directory, 16, Vec::new())?;
    config.adapters.managed_linux = Some(milkdrift_managed_linux::LinuxManagerConfig {
        state_root: manager,
        systemd_directory: quadlets.clone(),
        quadlet_directory: quadlets,
        recipes: vec![path],
    });
    // An idle HTTP connection may retain a handle after the server finishes draining.
    // Joining the owner must release storage even while that handle remains alive.
    let first = DaemonHost::start(config.clone().validate(directory.path())?)?;
    let idle_connection = first.clone();
    first.shutdown().await?;
    drop(first);
    let daemon = start(config.clone().validate(directory.path())?, CONTROLLER_TOKEN).await?;
    drop(idle_connection);
    let request = ManagedRequest {
        schema_version: milkdrift_capability::managed::MANAGED_SCHEMA_VERSION,
        command: ManagedName::new("apply-exact")?,
        installation: ManagedName::new("slotbook")?,
        expected_version: 0,
        action: ManagedAction::Apply {
            recipe: recipe.reference()?,
        },
    };
    let prepare = ManagedRequest {
        command: ManagedName::new("prepare-diagnostic")?,
        action: ManagedAction::Prepare {
            recipe: recipe.reference()?,
        },
        ..request.clone()
    };
    let diagnosis = daemon.client.manage_resources(&prepare).await?;
    assert_eq!(diagnosis.state, "unprepared");
    assert!(!diagnosis.diagnostics.is_empty());
    assert!(diagnosis.pending.is_none());
    let accepted = daemon.client.manage_resources(&request).await?;
    assert!(accepted.pending.is_some());
    assert_eq!(daemon.client.manage_resources(&request).await?, accepted);
    let inspect = ManagedRequest {
        command: ManagedName::new("inspect")?,
        action: ManagedAction::Inspect {},
        ..request.clone()
    };
    let state = daemon.client.manage_resources(&inspect).await?;
    assert_eq!(state.state, "pending");
    assert!(!state.diagnostics.is_empty());
    assert!(state.capabilities.is_empty());
    refuse_retired_actions(&daemon, &state.installation, state.version).await?;
    let untouched = daemon.client.manage_resources(&inspect).await?;
    assert_eq!(untouched.version, state.version);
    assert_eq!(untouched.generation, state.generation);
    assert_eq!(untouched.pending, state.pending);
    assert_eq!(untouched.blockers, state.blockers);
    assert_eq!(daemon.client.manage_resources(&request).await?, accepted);
    let observer = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    assert!(
        matches!(observer.manage_resources(&request).await, Err(ClientError::Api(ref e)) if e.code == ErrorCode::Unauthorized)
    );
    daemon.stop().await?;
    let reopened = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    assert_eq!(reopened.client.manage_resources(&request).await?, accepted);
    assert_eq!(
        reopened.client.manage_resources(&inspect).await?.pending,
        state.pending
    );
    reopened.stop().await?;
    Ok(())
}
