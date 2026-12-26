//! An execution host reads its own populated fixture. Only the captured
//! output crosses the peer boundary. The origin has no mount on this host.
use milkdrift_control_client::{BearerCredential, ClientConfig, ControlClient};
use milkdrift_evidence::{EvidenceResult, application::ensure};
use std::{
    fs::{self, File},
    io::Write,
    path::Path,
    time::Instant,
};

pub(super) async fn measure(root: &Path, port: u16, workflow: &str) -> EvidenceResult {
    let setup = Instant::now();
    ensure(
        root.is_absolute() && root.canonicalize()? == root,
        "expected private physical test root",
    )?;
    let token = fs::read_to_string(root.join("timing.token"))?;
    let client = ControlClient::new(
        ClientConfig::new(format!("http://127.0.0.1:{port}/").parse()?),
        BearerCredential::new(token)?,
    )?
    .with_daemon_identity("populated-fixture")?;
    let session = client.task_session().await?;
    ensure(
        session.daemon_id == "populated-fixture" && !session.can_create,
        "expected the fixture observer",
    )?;
    let setup_us = u64::try_from(setup.elapsed().as_micros())?;
    let host = fs::read_to_string(root.join("repository.txt"))?;
    ensure(host == "measurement", "unexpected peer fixture")?;
    fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(root.join("entries"))?
        .write_all(b"host=peer-a repository=measurement\n")?;
    let start = Instant::now();
    let observed = client.workflow(workflow).await?;
    let read_us = u64::try_from(start.elapsed().as_micros())?;
    ensure(
        observed.id == workflow && observed.state == "completed",
        "expected a settled old workflow",
    )?;
    let bytes = serde_json::to_vec(&serde_json::json!({
        "installation":session.daemon_id, "workflow":observed.id, "generation":observed.generation,
        "setup_us":setup_us, "read_us":read_us,
    }))?;
    File::create_new(root.join("observation.json"))?.write_all(&bytes)?;
    std::io::stdout().write_all(&bytes)?;
    Ok(())
}
