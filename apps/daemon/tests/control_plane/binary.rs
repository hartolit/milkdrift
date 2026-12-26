//! Verify isolated daemon startup and cleanup through its public listener.
use super::support::*;
use std::{path::Path, time::Instant};

#[path = "../support/binary.rs"]
mod fixture;
use fixture::BinaryDaemon;

#[cfg(unix)]
#[test]
fn child_cleanup_reaps_a_running_child_and_can_be_repeated() -> TestResult {
    let mut owner = fixture::ChildOwner(Some(
        std::process::Command::new("/bin/sleep").arg("60").spawn()?,
    ));
    assert!(
        owner
            .0
            .as_mut()
            .ok_or("child absent")?
            .try_wait()?
            .is_none()
    );
    owner.finish()?;
    assert!(owner.0.is_none());
    owner.finish()?;
    Ok(())
}

async fn start(path: &Path, endpoint: Url, directory: &Path) -> TestResult<BinaryDaemon> {
    BinaryDaemon::start(
        path,
        endpoint,
        directory,
        |url| client(url, CONTROLLER_TOKEN),
        super::diagnostics::child_failure,
    )
    .await
}

#[tokio::test]
async fn daemon_selects_and_reports_its_own_listening_port() -> TestResult {
    let directory = TempDir::new()?;
    let config = configuration_document_with_process_profiles(&directory, 32, vec![])?;
    assert_eq!(config.bind.port(), 0);
    let path = directory.path().join("daemon.toml");
    fs::write(&path, toml::to_string(&config)?)?;
    // The child owns port allocation. No probe listener is released between choosing
    // the address and binding it, even when other fixtures start concurrently.
    let daemon = start(&path, Url::parse("http://127.0.0.1:0/")?, directory.path()).await?;
    assert!(daemon.endpoint.port().is_some_and(|port| port != 0));
    assert!(daemon.client.readiness().await?.ready);
    daemon.stop()?;
    Ok(())
}

#[tokio::test]
async fn failed_startup_retains_evidence_and_reaps_child() -> TestResult {
    let directory = TempDir::new()?;
    let path = directory.path().join("invalid.toml");
    fs::write(&path, "invalid = [")?;
    let started = Instant::now();
    let error = start(&path, Url::parse("http://127.0.0.1:1/")?, directory.path())
        .await
        .err()
        .ok_or("invalid configuration unexpectedly started")?
        .to_string();
    assert!(error.contains("daemon exited before readiness"), "{error}");
    assert!(error.contains("diagnostics:"), "{error}");
    assert!(error.contains("cleanup: Ok(())"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(6));
    Ok(())
}

#[cfg(target_os = "linux")]
#[path = "binary/project_worker.rs"]
mod project_worker;
