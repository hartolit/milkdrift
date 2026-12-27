//! A non-idempotent process can outlive the daemon that requested it.
//! The external append counts entries independently of both daemon stores.

#[cfg(target_os = "linux")]
#[path = "recovery/investigation.rs"]
mod investigation;
#[cfg(target_os = "linux")]
#[path = "recovery/redirect.rs"]
mod redirect;

use super::{
    OPERATOR_TOKEN, RUN_OBSERVATION_TIMEOUT, TestResult,
    binary::BinaryDaemon,
    control_client,
    placement::{placement_config, reopened_workflow},
    read_before,
    relay::{Accepted, Recovery, Relay},
    remote_request, start_plan, write_secret,
};
use milkdrift_authority::PeerAuthorityScope;
use milkdrift_capability::PeerId;
use milkdrift_control_client::{ClientError, ControlClient};
use milkdrift_control_protocol::{
    ErrorCode,
    tasks::{
        ChangeWorkflowRequest, PeerRecoveryDto, TaskChangeDto, TaskReadDto, TaskStateDto,
        WorkflowReceipt,
    },
};
use milkdrift_daemon::{AuthorityPresetConfig, DaemonConfig, PeerHostConfig, SecretSourceConfig};
use std::{
    collections::BTreeSet,
    fs,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tempfile::TempDir;
use tokio::{net::TcpListener, time::Instant};
use url::Url;

const OWNER_TOKEN: &str = "two-daemon-workflow-owner-token";
const REVIEW_TOKEN: &str = "two-daemon-review-token";
const RESTRICTED_TOKEN: &str = "two-daemon-restricted-token";
const MEASUREMENT: &str = "host=peer-a repository=measurement\n";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restart_observes_hot_measurement_after_crash_before_acceptance_reply() -> TestResult {
    interrupt(Recovery::Hot, None).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn archived_measurement_waits_after_miss_denial_and_outage_then_reconciles_once() -> TestResult
{
    interrupt(Recovery::Interrupted, None).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn different_digest_for_accepted_key_parks_the_original_hold_across_restart() -> TestResult {
    interrupt(Recovery::ChangedDigest, None).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn peer_terminal_without_its_artifact_closes_the_clock_but_cannot_supply_a_result()
-> TestResult {
    interrupt(Recovery::MissingArtifact, None).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "manual production browser return with MILKDRIFT_PEER_REVIEW_ROOT"]
async fn browser_reconciles_lost_measurement_after_restart() -> TestResult {
    let root = PathBuf::from(
        std::env::var_os("MILKDRIFT_PEER_REVIEW_ROOT").ok_or("missing private review root")?,
    );
    let parent = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/revival-05")
        .canonicalize()?;
    if !root.is_absolute()
        || root.canonicalize()?.parent() != Some(parent.as_path())
        || fs::read_dir(&root)?.next().is_some()
    {
        return Err("use a fresh empty directory under target/revival-05".into());
    }
    let token = tempfile::Builder::new()
        .prefix("review-")
        .suffix(".token")
        .tempfile_in(&root)?
        .into_temp_path();
    let mut random = [0; 32];
    getrandom::fill(&mut random).map_err(|_| "could not issue a temporary review credential")?;
    write_secret(&token, blake3::hash(&random).to_hex().as_str())?;
    interrupt(Recovery::Interrupted, Some(&token)).await
}

fn origin_configuration(
    root: &TempDir,
    relay: &Url,
    scenario: Recovery,
) -> TestResult<DaemonConfig> {
    let mut origin = placement_config(root, "peer-b", "peer-a", relay, "calibration")?;
    #[cfg(target_os = "linux")]
    if scenario == Recovery::Redirect {
        redirect::normal_maintenance(&mut origin);
    }
    if scenario == Recovery::Interrupted {
        // Leave the five-second process its full allowance, then let the original
        // deadline pass before asking for the retained bytes.
        let PeerHostConfig::Enabled { relationships } = &mut origin.peers else {
            return Err("missing measurement peer".into());
        };
        relationships
            .first_mut()
            .ok_or("missing relationship")?
            .maximum_duration_ms = 8_000;
    }
    // The operator connects the host, the owner creates work, and a third actor
    // may inspect evidence for this peer. The same role without peer scope cannot.
    for (name, secret, preset) in [
        ("owner", OWNER_TOKEN, AuthorityPresetConfig::WorkflowOwner),
        (
            "review",
            REVIEW_TOKEN,
            AuthorityPresetConfig::WorkflowReconciler,
        ),
        (
            "restricted",
            RESTRICTED_TOKEN,
            AuthorityPresetConfig::WorkflowReconciler,
        ),
    ] {
        let mut actor = origin.actors.first().ok_or("missing operator")?.clone();
        actor.preset = preset;
        actor.actor = format!("human:measurement-{name}");
        actor.grant_id = format!("grant:measurement-{name}");
        actor.credential_ref = format!("credential:{name}");
        actor.authority.resources.peers = if name == "restricted" {
            PeerAuthorityScope::none()
        } else {
            PeerAuthorityScope::new(BTreeSet::from([PeerId::new("peer-a")?]), false)?
        };
        let path = root.path().join(format!("{name}.token"));
        write_secret(&path, secret)?;
        origin.secret_sources.insert(
            actor.credential_ref.clone(),
            SecretSourceConfig::File { path },
        );
        origin.actors.push(actor);
    }
    Ok(origin)
}

async fn interrupt(scenario: Recovery, browser_token: Option<&Path>) -> TestResult {
    let target = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .canonicalize()?;
    let origin = TempDir::new_in(&target)?;
    let serving = TempDir::new_in(&target)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let mut relay = Relay::start(scenario, &listener).await?;
    let mut config = origin_configuration(&origin, &relay.endpoint, scenario)?;
    if let Some(token) = browser_token {
        config.serving.browser_origins = vec!["http://127.0.0.1:4173".into()];
        config.secret_sources.insert(
            "credential:review".into(),
            SecretSourceConfig::File {
                path: token.to_owned(),
            },
        );
    }
    let path = origin.path().join("daemon.toml");
    fs::write(&path, toml::to_string(&config)?)?;
    let first = BinaryDaemon::start(
        &path,
        Url::parse("http://127.0.0.1:0/")?,
        origin.path(),
        |endpoint| control_client(endpoint, OWNER_TOKEN),
        |_| "origin failed before peer connection".into(),
    )
    .await?;
    let mut host = placement_config(&serving, "peer-a", "peer-b", &first.endpoint, "measurement")?;
    host.serving.observation_hot_retention_ms = if scenario == Recovery::Hot {
        300_000
    } else {
        1
    };
    let server = start_plan(host.validate(serving.path())?, listener).await?;
    let operator = control_client(&first.endpoint, OPERATOR_TOKEN)?;
    assert!(operator.peer_action("peer-a", "connect").await?.connected);
    let mut request = remote_request(&first.client, "measure-delay", &["peer-a"]).await?;
    request.finish_when_settled = false;
    // The local path is an origin-side reservation. The serving host receives no mount.
    #[cfg(unix)]
    if scenario == Recovery::Interrupted {
        let project = origin.path().join("project");
        fs::create_dir(&project)?;
        request
            .tasks
            .first_mut()
            .ok_or("missing measurement")?
            .definition
            .paths
            .push(milkdrift_control_protocol::tasks::PathAccess {
                path: project.to_string_lossy().into_owned(),
                write: true,
            });
    }
    let receipt = first.client.create_workflow(&request).await?;
    let workflow = &receipt.workflow_id;
    let task = receipt
        .aliases
        .get("repository-0")
        .ok_or("missing measurement alias")?;
    let accepted = match relay.acceptance().await {
        Ok(accepted) => accepted,
        Err(error) => {
            let detail = first.client.task(workflow, task).await?;
            return Err(format!("peer acceptance missing ({error}): {detail:?}").into());
        }
    };
    let original = first.client.task(workflow, task).await?;
    assert_eq!(original.state, TaskStateDto::Running);
    assert!(original.frozen.as_ref().is_some_and(|start| start.entered));
    first.stop()?;
    relay.origin_exited();
    assert_eq!(relay.lookups(), 0);

    // Establish the exact retention class before recovery begins. No scheduling delay
    // decides whether this exercise uses contiguous observations or a tombstone.
    let deadline = Instant::now() + RUN_OBSERVATION_TIMEOUT;
    loop {
        let health = read_before(deadline, server.client.health())
            .await?
            .peer_executions;
        if (health.hot_terminal_count, health.tombstone_count)
            == if scenario == Recovery::Hot {
                (1, 0)
            } else {
                (0, 1)
            }
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "serving execution did not settle: {health:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(
        fs::read_to_string(serving.path().join("entries"))
            .map_err(|error| format!("peer settled without process entry: {error}"))?,
        MEASUREMENT
    );
    let plan = DaemonConfig::load(&path)?;
    let resumed = start_plan(
        plan.clone(),
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?,
    )
    .await?;
    let owner = control_client(&resumed.endpoint, OWNER_TOKEN)?;
    assert_eq!(owner.create_workflow(&request).await?, receipt);
    let manual = if let Some(token) = browser_token {
        if let Err(error) = browser_review(&resumed.endpoint, token, workflow, task).await {
            let (origin, link, peer) = tokio::join!(resumed.stop(), relay.stop(), server.stop());
            origin?;
            link?;
            peer?;
            return Err(error);
        }
        None
    } else if scenario == Recovery::Interrupted {
        Some(reconcile(&owner, &resumed, workflow, task, &relay).await?)
    } else {
        None
    };
    let status = if scenario == Recovery::ChangedDigest {
        "disputed"
    } else {
        "resolved"
    };
    let after = wait_status(&owner, workflow, task, status).await?;
    assert_eq!(after.frozen, original.frozen);
    assert_eq!(after.started_at, original.started_at);
    assert_eq!(after.definition, original.definition);
    verify_outcome(&owner, workflow, &after, &accepted, scenario).await?;
    let calls = relay.lookups();
    assert_eq!(
        calls,
        if browser_token.is_some() {
            4
        } else if scenario == Recovery::Interrupted {
            5
        } else {
            1
        }
    );
    resumed.stop().await?;
    check_retained_binding(&origin, workflow, task, &accepted, scenario)?;

    let restarted = start_plan(plan, TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?).await?;
    let owner = control_client(&restarted.endpoint, OWNER_TOKEN)?;
    if let Some((request, receipt)) = manual {
        let reviewer = control_client(&restarted.endpoint, REVIEW_TOKEN)?;
        assert_eq!(reviewer.change_workflow(workflow, &request).await?, receipt);
    }
    let retained = owner.task(workflow, task).await?;
    assert_eq!(retained.peer_recovery, after.peer_recovery);
    assert_eq!(retained.result, after.result);
    assert_eq!(retained.ended_at, after.ended_at);
    assert_eq!(retained.state, after.state);
    restarted.stop().await?;
    assert_eq!(relay.lookups(), calls);
    relay.stop().await?;
    server.stop().await?;
    assert_eq!(
        fs::read_to_string(serving.path().join("entries"))?,
        MEASUREMENT
    );
    Ok(())
}

// Publish only the connection address and the disposable reviewer's token file.
// Keep the daemon available for inspection until the browser disconnects and
// the operator creates "stop", or until the ten-minute limit expires.
async fn browser_review(endpoint: &Url, token: &Path, workflow: &str, task: &str) -> TestResult {
    let root = token.parent().ok_or("missing review directory")?;
    let reviewer = control_client(endpoint, &fs::read_to_string(token)?)?;
    let held = wait_status(&reviewer, workflow, task, "waiting").await?;
    assert_eq!(held.state, TaskStateDto::Uncertain);
    assert!(
        held.peer_recovery
            .is_some_and(|p| p.attempts == 3 && p.can_reconcile)
    );
    let mut ready = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer(
        &mut ready,
        &serde_json::json!({"endpoint": endpoint.as_str(), "token_file": token}),
    )?;
    ready.persist_noclobber(root.join("ready.json"))?;
    let deadline = Instant::now() + Duration::from_secs(600);
    let stop = root.join("stop");
    while Instant::now() < deadline && !stop.try_exists()? {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let after = reviewer.task(workflow, task).await?;
    if after.peer_recovery.is_none_or(|p| p.status != "resolved") {
        return Err("browser review ended without a reconciliation".into());
    }
    Ok(())
}

async fn wait_status(
    owner: &ControlClient,
    workflow: &str,
    task: &str,
    status: &str,
) -> TestResult<TaskReadDto> {
    let deadline = Instant::now() + RUN_OBSERVATION_TIMEOUT;
    loop {
        let read = read_before(deadline, owner.task(workflow, task)).await?;
        if read
            .peer_recovery
            .as_ref()
            .is_some_and(|p| p.status == status)
        {
            return Ok(read);
        }
        assert!(
            Instant::now() < deadline,
            "expected {status} after origin restart: {read:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn reconcile(
    owner: &ControlClient,
    origin: &super::RunningDaemon,
    workflow: &str,
    task: &str,
    relay: &Relay,
) -> TestResult<(ChangeWorkflowRequest, WorkflowReceipt)> {
    let unresolved = wait_status(owner, workflow, task, "waiting").await?;
    assert_eq!(unresolved.state, TaskStateDto::Uncertain);
    assert!(unresolved.ended_at.is_none());
    let projection = unresolved
        .peer_recovery
        .as_ref()
        .ok_or("missing peer request")?;
    assert_eq!(projection.attempts, 3);
    assert!(!projection.can_reconcile);
    let reviewer = control_client(&origin.endpoint, REVIEW_TOKEN)?;
    let restricted = control_client(&origin.endpoint, RESTRICTED_TOKEN)?;
    assert!(
        reviewer
            .task(workflow, task)
            .await?
            .peer_recovery
            .is_some_and(|p| p.can_reconcile)
    );
    assert!(
        restricted
            .task(workflow, task)
            .await?
            .peer_recovery
            .is_none()
    );
    let held = owner.workflow(workflow).await?;
    assert_eq!(held.capacity.waits.uncertain, 1);
    assert_eq!(held.capacity.active_starts, 1);
    assert_eq!(held.capacity.active.reservations, 1);
    let local = independent_work(owner, &unresolved).await?;
    let expires =
        UNIX_EPOCH + Duration::from_millis(projection.deadline_unix_ms.ok_or("deadline absent")?);
    if let Ok(remaining) = expires.duration_since(SystemTime::now()) {
        assert!(remaining <= Duration::from_secs(8));
        tokio::time::sleep(remaining + Duration::from_millis(10)).await;
    }
    assert!(SystemTime::now() > expires);

    let request = ChangeWorkflowRequest {
        request_id: "observe-original-measurement".into(),
        expected_generation: reviewer.workflow(workflow).await?.generation,
        changes: vec![TaskChangeDto::Reconcile { task: task.into() }],
    };
    for denied in [&origin.client, owner, &restricted] {
        assert!(matches!(denied.change_workflow(workflow, &request).await,
            Err(ClientError::Api(error)) if error.code == ErrorCode::Unauthorized));
    }
    assert_eq!(relay.lookups(), 3);
    let result = reviewer.change_workflow(workflow, &request).await?;
    assert_eq!(reviewer.change_workflow(workflow, &request).await?, result);
    let mut conflict = request.clone();
    conflict.expected_generation = result.generation;
    assert!(
        matches!(reviewer.change_workflow(workflow, &conflict).await,
        Err(ClientError::Api(error)) if error.code == ErrorCode::Conflict)
    );
    assert_eq!(relay.lookups(), 4);
    let settled = owner.task(workflow, task).await?;
    let charged = owner.workflow(workflow).await?.active_execution_ms;
    assert!(charged >= held.active_execution_ms);
    // A genuinely new observation sees the same archived proof. Only this
    // command gets a new receipt. It cannot settle or charge the attempt again.
    conflict.request_id = "confirm-observation".into();
    reviewer.change_workflow(workflow, &conflict).await?;
    assert_eq!(owner.task(workflow, task).await?, settled);
    assert_eq!(owner.workflow(workflow).await?.active_execution_ms, charged);
    super::completed_tasks(owner, &local.workflow_id).await?;
    Ok((request, result))
}

async fn independent_work(
    owner: &ControlClient,
    unresolved: &TaskReadDto,
) -> TestResult<WorkflowReceipt> {
    use milkdrift_control_protocol::tasks::{CreateWorkflowRequest, NewTaskDto};
    let local = |title: &str| {
        let mut definition = unresolved.definition.clone();
        definition.capability.id = "golden-local-process".into();
        definition.title = title.into();
        NewTaskDto {
            alias: title.into(),
            definition,
        }
    };
    let mut calibration = local("calibration");
    calibration.definition.paths.clear();
    let tasks = if cfg!(unix) {
        vec![local("competing-writer"), calibration]
    } else {
        // Native path identity currently refuses on Windows before external entry.
        vec![calibration]
    };
    let receipt = owner
        .create_workflow(&CreateWorkflowRequest {
            project_id: None,
            request_id: "parallel-work".into(),
            title: "Calibrate while the measurement is outstanding".into(),
            description: "Independent work on the originating host".into(),
            tasks,
            inputs: Default::default(),
            limits: None,
            finish_when_settled: true,
        })
        .await?;
    let deadline = Instant::now() + RUN_OBSERVATION_TIMEOUT;
    loop {
        let snapshot = read_before(deadline, owner.workflow(&receipt.workflow_id)).await?;
        let ready = snapshot
            .tasks
            .iter()
            .any(|t| t.title == "calibration" && t.state == TaskStateDto::Completed);
        if ready && (!cfg!(unix) || snapshot.capacity.waits.busy == 1) {
            if cfg!(unix) {
                let writer = snapshot
                    .tasks
                    .iter()
                    .find(|t| t.title == "competing-writer")
                    .ok_or("writer absent")?;
                assert_eq!(writer.state, TaskStateDto::Queued);
                assert!(!writer.entered);
                assert_eq!(writer.reason.as_deref(), Some("Project is in use"));
            }
            return Ok(receipt);
        }
        assert!(
            Instant::now() < deadline,
            "independent calibration failed: {snapshot:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn verify_proof<'a>(
    task: &'a TaskReadDto,
    accepted: &Accepted,
    attempts: u8,
) -> TestResult<&'a PeerRecoveryDto> {
    let proof = task.peer_recovery.as_ref().ok_or("peer outcome absent")?;
    assert_eq!(proof.peer, "peer-a");
    assert_eq!(
        proof.invocation,
        accepted.request.request.invocation().as_str()
    );
    assert_eq!(proof.request, accepted.request.request_id.as_str());
    assert_eq!(proof.request_digest, accepted.request.request_digest);
    assert_eq!(
        proof.deadline_unix_ms,
        Some(accepted.request.deadline_unix_ms)
    );
    assert_eq!(
        Some(proof.generation.clone()),
        task.frozen
            .as_ref()
            .map(|start| start.capability_generation.to_string())
    );
    assert_eq!(proof.attempts, attempts);
    Ok(proof)
}

async fn verify_outcome(
    owner: &ControlClient,
    workflow: &str,
    task: &TaskReadDto,
    accepted: &Accepted,
    scenario: Recovery,
) -> TestResult {
    let attempts = if scenario == Recovery::Interrupted {
        3
    } else {
        1
    };
    let proof = verify_proof(task, accepted, attempts)?;
    let read = owner.workflow(workflow).await?;
    assert_eq!(read.admitted_tasks, 1);
    if scenario == Recovery::ChangedDigest {
        assert_eq!(task.state, TaskStateDto::Uncertain);
        assert!(task.ended_at.is_none() && task.result.is_none());
        assert!(proof.terminal.is_none());
        assert!(proof.dispute.is_some());
        assert!(!proof.can_reconcile);
        assert_eq!(read.capacity.active.reservations, 1);
        assert_eq!(read.capacity.active_starts, 1);
        assert_eq!(read.capacity.waits.uncertain, 1);
        return Ok(());
    }
    assert_eq!(proof.terminal.as_deref(), Some("success"));
    assert_eq!(
        proof.execution.as_deref(),
        Some(accepted.execution.as_str())
    );
    assert!(task.ended_at.is_some());
    assert_eq!(read.capacity.active.reservations, 0);
    assert_eq!(read.capacity.active_starts, 0);
    assert_eq!(read.capacity.waits.uncertain, 0);
    if scenario == Recovery::MissingArtifact {
        assert!(proof.missing_content);
        assert_eq!(task.state, TaskStateDto::Failed);
        assert!(task.result.is_none());
        assert!(owner.task_result(workflow, &task.id).await.is_err());
    } else {
        assert!(!proof.missing_content);
        verify_measurement(owner, task).await?;
    }
    Ok(())
}

async fn verify_measurement(owner: &ControlClient, task: &TaskReadDto) -> TestResult {
    assert_eq!(task.state, TaskStateDto::Completed);
    let result = task.result.as_ref().ok_or("late result absent")?;
    let artifact = result
        .outputs
        .get("host_result")
        .and_then(|output| output.artifact_id.as_deref())
        .ok_or("late measurement artifact absent")?;
    let metadata = owner.artifact_metadata(artifact).await?;
    assert_eq!(metadata.size, u64::try_from(MEASUREMENT.len())?);
    let recovered = owner.artifact_range(artifact, 0, metadata.size - 1).await?;
    assert_eq!(recovered.bytes, MEASUREMENT.as_bytes());
    Ok(())
}

fn check_retained_binding(
    root: &TempDir,
    workflow: &str,
    task: &str,
    accepted: &Accepted,
    scenario: Recovery,
) -> TestResult {
    let record = reopened_workflow(root, workflow)?;
    let row = record
        .tasks
        .get(&milkdrift_blueprint::TaskId::new(task)?)
        .ok_or("measurement absent")?;
    let start = row.frozen.as_ref().ok_or("missing measurement dispatch")?;
    let proof = start.peer.as_ref().ok_or("missing peer binding")?;
    assert_eq!(proof.binding.caller, "peer-b");
    assert_eq!(
        proof.binding.deadline_unix_ms,
        accepted.request.deadline_unix_ms
    );
    assert_eq!(
        proof.binding.catalog_generation,
        accepted.request.catalog_generation
    );
    assert_eq!(
        proof.binding.registration_generation,
        start.dispatch.resolution().descriptor_revision()
    );
    assert!(proof.retry_at.is_none());
    // The crash left no actual observations. Reconciliation may append a resolution
    // but cannot insert the late report into the original worker's evidence.
    assert!(start.reports.is_empty());
    assert!(row.result.is_none());
    if scenario == Recovery::ChangedDigest {
        assert!(proof.dispute.is_some());
        assert!(proof.resolution.is_none());
    } else {
        let resolution = proof.resolution.as_ref().ok_or("missing late settlement")?;
        assert_eq!(resolution.archived, scenario != Recovery::Hot);
        assert_eq!(
            resolution.result.is_none(),
            scenario == Recovery::MissingArtifact
        );
        assert_eq!(row.ended_at, Some(resolution.recorded_at));
        assert_eq!(
            start
                .execution_duration
                .as_ref()
                .map(|clock| clock.accounted_at),
            row.ended_at
        );
    }
    Ok(())
}
