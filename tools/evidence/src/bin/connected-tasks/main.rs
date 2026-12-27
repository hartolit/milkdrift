//! Shared production-daemon fixture for finite task evidence and browser journeys.
mod animation;
mod animation_check;
mod assessment;
mod canvas_seeds;
mod check;
mod comparison;
mod delivery;
mod grant_review;
mod growth;
mod model;
mod peer_read;
mod pressure;
mod report;
mod setup;

use clap::{Parser, Subcommand, ValueEnum};
use milkdrift_evidence::{
    EvidenceResult,
    application::{OwnedChild, ensure, write_private},
};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Parser)]
struct Arguments {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Time one read of the peer's separately populated loopback fixture.
    PeerRead {
        #[arg(long)]
        root: PathBuf,
        #[arg(long)]
        port: u16,
        #[arg(long)]
        workflow: String,
    },
    /// Exercise a public client action in the isolated paired comparison.
    Visit {
        #[arg(long)]
        root: PathBuf,
        #[arg(long)]
        cli: PathBuf,
        #[arg(value_enum)]
        step: comparison::Visit,
    },
    /// Create bounded canvas review cases through the running fixture's public command API.
    Seed {
        #[arg(long)]
        root: PathBuf,
    },
    /// Recover the canvas follow-up in the CLI and attach it to a pending task.
    ConnectAnswer {
        #[arg(long)]
        root: PathBuf,
        #[arg(long)]
        cli: PathBuf,
    },
    /// Produce bounded configured outputs for correction review fixtures.
    CanvasReport {
        #[arg(long)]
        kind: String,
    },
    /// Publish one configured observation in the process adapter's isolated working directory.
    DeliveryReport {
        #[arg(value_enum)]
        kind: comparison::Publication,
    },
    /// Observe one guarded edit per store and prepare the trace tasks for operator review.
    Trace {
        #[arg(long)]
        root: PathBuf,
    },
    /// Prepare a comparison requirement from the operator's accepted task identities.
    Criterion {
        #[arg(long)]
        root: PathBuf,
    },
    /// Create a fresh private root and serve independently authorized production daemons.
    Serve {
        #[arg(long)]
        root: PathBuf,
        #[arg(long)]
        daemon: PathBuf,
        #[arg(long, default_value_t = 3600)]
        lifetime_secs: u64,
        /// Enable the extra controlled executors and actors for the canvas acceptance suite.
        #[arg(long)]
        canvas_cases: bool,
        /// Configure a manual investigation and two independent stores. Supply the verifier executable.
        #[arg(long, conflicts_with = "canvas_cases")]
        comparison: Option<PathBuf>,
        /// Include the controlled model and a revocable client in the comparison.
        #[arg(long, requires = "comparison")]
        return_visits: bool,
        /// Exercise absent-owner review and a late proposal across a redirect before serving.
        #[arg(long, conflicts_with_all = ["canvas_cases", "comparison"])]
        assessment: bool,
    },
    /// Exercise the actual CLI and public client against isolated production task daemons.
    Check {
        #[arg(long)]
        root: PathBuf,
        #[arg(long)]
        daemon: PathBuf,
        #[arg(long)]
        cli: PathBuf,
    },
    /// Compare discovery, reads and stop delivery across two controlled stores.
    Pressure {
        #[arg(long)]
        root: PathBuf,
        #[arg(long)]
        daemon: PathBuf,
    },
    /// Run the bounded text producer configured only in the pressure fixture.
    PressureOutput,
    /// Measure the cost of continuing one workflow across independent renewals.
    Baseline {
        /// Run controlled starts and results at each checkpoint.
        #[arg(long)]
        active: bool,
        /// Repeat the active run under one unchanged enrolled direction.
        #[arg(long, requires = "active")]
        steered: bool,
        #[arg(long)]
        root: PathBuf,
        #[arg(long)]
        daemon: PathBuf,
    },
    /// Analyze the exact task-supplied Cargo manifest. Used by the configured process adapter.
    CargoReport {
        #[arg(long, default_value = "Cargo.toml")]
        file: PathBuf,
        #[arg(long, default_value_t = 5000)]
        delay_ms: u64,
        #[arg(long, hide = true)]
        growth_barrier: bool,
    },
    /// Ask the running Rust fixture owner to perform a bounded lifecycle operation.
    Control {
        #[arg(long)]
        root: PathBuf,
        #[arg(value_enum)]
        operation: Control,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Control {
    RevokeVisitor,
    RestartA,
    RestartB,
    CrashA,
    CrashB,
    Stop,
}

impl Control {
    fn publish(self, root: &Path) -> EvidenceResult {
        use std::io::Write as _;
        let operation = match self {
            Self::RevokeVisitor => "revoke-visitor",
            Self::RestartA => "restart-a",
            Self::RestartB => "restart-b",
            Self::CrashA => "crash-a",
            Self::CrashB => "crash-b",
            Self::Stop => "stop",
        };
        // The watcher consumes the file as soon as its name appears.
        // Publish the full command without replacing another pending request.
        let mut request = tempfile::NamedTempFile::new_in(root)?;
        request.write_all(operation.as_bytes())?;
        request.persist_noclobber(root.join("control-request"))?;
        Ok(())
    }
}

#[tokio::main]
async fn main() -> EvidenceResult {
    match Arguments::parse().action {
        Action::Pressure { root, daemon } => run_fixture(&root, &daemon, 900, Mode::Pressure).await,
        Action::PressureOutput => pressure::output(),
        Action::PeerRead {
            root,
            port,
            workflow,
        } => {
            tokio::time::timeout(
                Duration::from_secs(3),
                peer_read::measure(&root, port, &workflow),
            )
            .await?
        }
        Action::Visit { root, cli, step } => {
            // A timer cannot interrupt a blocking child wait. Share the same
            // cutoff so the browser watchdog still leaves time to reap it.
            let deadline = Instant::now() + Duration::from_secs(120);
            tokio::time::timeout_at(
                deadline.into(),
                comparison::visit(&root, &cli, step, deadline),
            )
            .await??;
            ensure(Instant::now() < deadline, "visit exceeded its deadline")
        }
        Action::Seed { root } => canvas_seeds::seed(&root).await,
        Action::ConnectAnswer { root, cli } => canvas_seeds::connect_answer(&root, &cli).await,
        Action::CanvasReport { kind } => canvas_seeds::report(&kind),
        Action::DeliveryReport { kind } => comparison::publish(kind),
        Action::Trace { root } => {
            tokio::time::timeout(Duration::from_secs(120), comparison::trace(&root)).await?
        }
        Action::Criterion { root } => comparison::criterion(&root).await,
        Action::Serve {
            root,
            daemon,
            lifetime_secs,
            canvas_cases,
            comparison,
            return_visits,
            assessment,
        } => {
            let mode = if assessment {
                Mode::Assessment
            } else if return_visits {
                Mode::ReturnVisits(comparison.as_deref().ok_or("missing comparison verifier")?)
            } else {
                comparison
                    .as_deref()
                    .map_or(Mode::Serve { canvas_cases }, Mode::Comparison)
            };
            run_fixture(&root, &daemon, lifetime_secs, mode).await
        }
        Action::Check { root, daemon, cli } => {
            run_fixture(&root, &daemon, 300, Mode::Check(&cli)).await
        }
        Action::Baseline {
            root,
            daemon,
            active,
            steered,
        } => run_fixture(&root, &daemon, 1200, Mode::Baseline { active, steered }).await,
        Action::CargoReport {
            file,
            delay_ms,
            growth_barrier,
        } => report::run(&file, delay_ms, growth_barrier),
        Action::Control { root, operation } => operation.publish(&root),
    }
}

struct Daemon {
    child: OwnedChild,
    // Drop the writer before the reader on a setup error or unwind.
    delivery: Option<delivery::Capture>,
    config: PathBuf,
    endpoint: String,
    token: String,
    renewer_token: Option<String>,
    manager_token: Option<String>,
    retention_token: Option<String>,
    cost: Option<growth::cost::Capture>,
    log: PathBuf,
}

// A failed signal or shutdown deadline can leave the child holding its
// delivery pipe open. Reap it before draining readers, while keeping the
// original failure even if forced termination succeeds.
fn shutdown_daemon(
    child: &mut OwnedChild,
    shutdown: impl FnOnce(&mut OwnedChild) -> EvidenceResult,
) -> EvidenceResult {
    if let Err(error) = shutdown(child) {
        let pid = child.id();
        return match child.terminate() {
            Ok(()) => Err(format!("daemon {pid} shutdown failed ({error}), cleanup=reaped").into()),
            Err(cleanup) => Err(format!(
                "daemon {pid} shutdown failed ({error}), child cleanup unconfirmed: {cleanup}"
            )
            .into()),
        };
    }
    Ok(())
}

impl Daemon {
    fn retention_client(&self) -> EvidenceResult<milkdrift_control_client::ControlClient> {
        use milkdrift_control_client::{BearerCredential, ClientConfig, ControlClient};
        let token = self
            .retention_token
            .clone()
            .ok_or("missing retention operator")?;
        let mut config = ClientConfig::new(self.endpoint.parse()?);
        config.request_timeout = Duration::from_secs(30);
        config.safe_query_retries = 0;
        Ok(ControlClient::new(config, BearerCredential::new(token)?)?)
    }

    fn relaunch(&mut self, executable: &Path) -> EvidenceResult {
        self.child = spawn(
            executable,
            &self.config,
            &self.log,
            self.cost.as_mut(),
            None,
        )?;
        Ok(())
    }
}

fn start(executable: &Path, config: &Path, log: &Path) -> EvidenceResult<OwnedChild> {
    spawn(executable, config, log, None, None)
}

fn spawn(
    executable: &Path,
    config: &Path,
    log: &Path,
    cost: Option<&mut growth::cost::Capture>,
    delivery: Option<&mut delivery::Capture>,
) -> EvidenceResult<OwnedChild> {
    let stderr = fs::OpenOptions::new().create(true).append(true).open(log)?;
    let mut command = Command::new(executable);
    command
        .arg("--config")
        .arg(config)
        .stderr(Stdio::from(stderr));
    if let Some(cost) = cost {
        return cost.spawn(&mut command);
    }
    if let Some(capture) = delivery {
        return capture.spawn(&mut command);
    }
    OwnedChild::spawn_daemon(command.stdout(Stdio::null()))
}

async fn ready(daemon: &mut Daemon) -> EvidenceResult {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        ensure(
            daemon.child.try_wait()?.is_none(),
            "production daemon exited before readiness; inspect private daemon log",
        )?;
        if let Ok(reply) = client
            .get(format!("{}/v1/session", daemon.endpoint))
            .bearer_auth(&daemon.token)
            .send()
            .await
            && reply.status().is_success()
        {
            return Ok(());
        }
        ensure(
            Instant::now() < deadline,
            "production daemon did not become ready within 30 seconds",
        )?;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[derive(Clone, Copy)]
enum Mode<'a> {
    Pressure,
    Serve { canvas_cases: bool },
    Comparison(&'a Path),
    ReturnVisits(&'a Path),
    Assessment,
    Check(&'a Path),
    Baseline { active: bool, steered: bool },
}

impl Mode<'_> {
    fn canvas_cases(self) -> bool {
        matches!(self, Self::Serve { canvas_cases: true })
    }
}

async fn run_fixture(
    root: &Path,
    daemon: &Path,
    lifetime_secs: u64,
    mode: Mode<'_>,
) -> EvidenceResult {
    ensure(
        (30..=14_400).contains(&lifetime_secs),
        "fixture lifetime must be 30..=14400 seconds",
    )?;
    let daemon_source = daemon.canonicalize()?;
    let fixture_source = std::env::current_exe()?.canonicalize()?;
    let root = setup::fresh_root(root)?;
    let tool_root = root.join("tools");
    fs::create_dir(&tool_root)?;
    let daemon = tool_root.join(if cfg!(windows) {
        "milkdrift-daemon.exe"
    } else {
        "milkdrift-daemon"
    });
    fs::copy(&daemon_source, &daemon)?;
    ensure(
        milkdrift_evidence::application::hash_file(&daemon_source)?
            == milkdrift_evidence::application::hash_file(&daemon)?,
        "immutable daemon executable copy differs from the built daemon",
    )?;
    let fixture = tool_root.join(if cfg!(windows) {
        "cargo-report.exe"
    } else {
        "cargo-report"
    });
    fs::copy(&fixture_source, &fixture)?;
    ensure(
        milkdrift_evidence::application::hash_file(&fixture_source)?
            == milkdrift_evidence::application::hash_file(&fixture)?,
        "immutable report executable copy differs from the built tool",
    )?;
    let mut instances = Vec::new();
    let mut model = model::Model::start(&root)?;
    let mut connections = serde_json::Map::new();
    let verifier = tool_root.join(format!("compare-delivery{}", std::env::consts::EXE_SUFFIX));
    let (mode, hosts) = if let Mode::Comparison(source) | Mode::ReturnVisits(source) = mode {
        fs::copy(source, &verifier)?;
        ensure(
            milkdrift_evidence::application::hash_file(source)?
                == milkdrift_evidence::application::hash_file(&verifier)?,
            "copied comparison verifier differs from the selected binary",
        )?;
        (
            if matches!(mode, Mode::ReturnVisits(_)) {
                Mode::ReturnVisits(&verifier)
            } else {
                Mode::Comparison(&verifier)
            },
            ["a", "b", "c"].as_slice(),
        )
    } else if matches!(mode, Mode::Pressure) {
        (mode, ["b", "c"].as_slice())
    } else {
        (mode, ["a", "b"].as_slice())
    };
    for &name in hosts {
        let configured = setup::configure(&root, &fixture, name, &model, mode)?;
        let log = root.join(format!("daemon-{name}.log"));
        write_private(&log, b"")?;
        let launch = configured
            .grant_review
            .as_ref()
            .map_or(&configured.config, |review| &review.initial_config);
        let mut cost = (name == "a" && matches!(mode, Mode::Baseline { active: true, .. }))
            .then(growth::cost::Capture::default);
        let mut delivery = if matches!(mode, Mode::Pressure | Mode::ReturnVisits(_)) && name != "a"
        {
            Some(delivery::Capture::new(&root, name)?)
        } else {
            None
        };
        let child = spawn(&daemon, launch, &log, cost.as_mut(), delivery.as_mut())?;
        let mut instance = Daemon {
            child,
            delivery,
            config: configured.config,
            endpoint: configured.endpoint,
            token: configured.token,
            renewer_token: configured.renewer_token,
            manager_token: configured.manager_token,
            retention_token: configured.retention_token,
            cost,
            log,
        };
        ready(&mut instance).await?;
        if let Some(review) = configured.grant_review {
            let seed = grant_review::seed(&mut instance, &daemon, review.owner_token).await?;
            connections.insert("grant_review".into(), seed);
        }
        if matches!(mode, Mode::Comparison(_)) && name == "a" {
            let seed =
                tokio::time::timeout(Duration::from_secs(60), comparison::seed(&root, &instance))
                    .await??;
            connections.insert("comparison".into(), seed);
        }
        let connection = |token: &str| json!({"url":instance.endpoint,"identity":format!("host:browser-{name}"),"token":token});
        connections.insert(name.to_owned(), connection(&instance.token));
        if let Some(token) = configured.visitor {
            let seed = tokio::time::timeout(
                Duration::from_secs(60),
                comparison::visit_seed(&root, &instance),
            )
            .await??;
            connections.insert("comparison".into(), seed);
            connections.insert("return_visits".into(), json!(true));
            connections.insert("a_visitor".into(), connection(&token));
        }
        if let Some(token) = configured.method {
            connections.insert(format!("{name}_method"), connection(&token));
        }
        if let Some((token, folder)) = configured.project {
            let mut project = connection(&token);
            project
                .as_object_mut()
                .ok_or("invalid project connection")?
                .insert("folder".into(), json!(folder));
            connections.insert(format!("{name}_project"), project);
        }
        if mode.canvas_cases() {
            for (role, token) in [
                ("limited", configured.limited_token.as_deref()),
                ("renewer", instance.renewer_token.as_deref()),
                ("storage", instance.manager_token.as_deref()),
                ("retention", instance.retention_token.as_deref()),
            ] {
                connections.insert(
                    format!("{name}_{role}"),
                    connection(token.ok_or("canvas fixture credential missing")?),
                );
            }
        }
        instances.push(instance);
    }
    if matches!(mode, Mode::Assessment) {
        connections.insert(
            "assessment".into(),
            json!({"reviewer":assessment::REVIEWER}),
        );
    } else {
        let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()?;
        connections.insert("capability".into(), json!("cargo-report"));
        connections.insert("model_capability".into(), json!("controlled-model"));
        connections.insert("planning_capability".into(), json!("controlled-planner"));
        connections.insert("canvas_cases".into(), json!(mode.canvas_cases()));
        connections.insert(
            "planning_expect".into(),
            json!([
                "Animation composition",
                "Corrected render research",
                "Adopt corrected research",
                "Final animation report"
            ]),
        );
        connections.insert(
            "planning_research_titles".into(),
            json!([
                "Research motion representation",
                "Research training data",
                "Research render validation"
            ]),
        );
        connections.insert(
            "planning_project_root".into(),
            json!(root.join("daemon-a/animation-project")),
        );
        connections.insert(
            "model_expect".into(),
            json!(["Controlled analysis", "detected_sections", "input_digest"]),
        );
        connections.insert("input_a".into(), json!(repository.join("Cargo.toml")));
        connections.insert(
            "input_b".into(),
            json!(repository.join("crates/runtime/Cargo.toml")),
        );
        connections.insert(
            "expect_a".into(),
            json!([
                "Workspace members:",
                "Workspace dependency: milkdrift-runtime"
            ]),
        );
        connections.insert(
            "expect_b".into(),
            json!([
                "Package: milkdrift-runtime",
                "Dependency: milkdrift-blueprint"
            ]),
        );
        connections.insert("report_delay_ms".into(), json!(5000));
    }
    let connections = serde_json::Value::Object(connections);
    if matches!(mode, Mode::Assessment) {
        let owner = instances.first_mut().ok_or("assessment owner absent")?;
        tokio::time::timeout(
            Duration::from_secs(120),
            assessment::run(&root, &connections, &model, &daemon, owner),
        )
        .await??;
    }
    write_private(
        &root.join("browser.json"),
        &serde_json::to_vec_pretty(&connections)?,
    )?;
    write_private(
        &root.join("ready.json"),
        &serde_json::to_vec_pretty(&json!({
            "daemon_binary":daemon,"daemon_source_binary":daemon_source,"fixture_binary":fixture,"fixture_source_binary":fixture_source,"root":root,
            "daemons":instances.iter().map(|instance|json!({"endpoint":instance.endpoint,"pid":instance.child.id()})).collect::<Vec<_>>(),
            "lifetime_secs":lifetime_secs,"browser_config":root.join("browser.json")
        }))?,
    )?;
    #[expect(
        clippy::print_stdout,
        reason = "The evidence executable reports the non-secret path used by the browser test driver."
    )]
    {
        println!(
            "Production browser fixture ready: {}",
            root.join("browser.json").display()
        );
    }
    let outcome = if matches!(mode, Mode::Pressure) {
        match tokio::time::timeout(
            Duration::from_secs(lifetime_secs),
            Box::pin(pressure::run(&root, &instances)),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err("delivery measurement exceeded its deadline".into()),
        }
    } else if let Mode::Baseline { active, steered } = mode {
        match tokio::time::timeout(
            Duration::from_secs(lifetime_secs),
            Box::pin(growth::run(&root, &daemon, &mut instances, active, steered)),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err("growth exercise exceeded its deadline".into()),
        }
    } else if let Mode::Check(cli) = mode {
        match tokio::time::timeout(
            Duration::from_secs(90),
            check::run(&root, cli, &daemon, &mut instances),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err("connected task scenario exceeded its 90-second deadline".into()),
        }
    } else {
        serve_loop(&root, &daemon, lifetime_secs, &mut instances)
            .await
            .map(|()| json!({"browser_fixture":"closed"}))
    };
    let mut cleanup = Vec::new();
    for instance in &mut instances {
        if let Err(error) = shutdown_daemon(&mut instance.child, OwnedChild::shutdown) {
            cleanup.push(error.to_string());
        } else if let Some(cost) = instance.cost.take()
            && let Err(error) = cost.save(&root)
        {
            cleanup.push(error.to_string());
        }
    }
    for instance in &mut instances {
        if let Some(capture) = instance.delivery.take()
            && let Err(error) = capture.finish()
        {
            cleanup.push(error.to_string());
        }
    }
    if let Err(error) = model.finish() {
        cleanup.push(error.to_string());
    }
    let report = match (outcome, cleanup.is_empty()) {
        (Ok(report), true) => report,
        (Err(error), true) => return Err(error),
        (Ok(_), false) => {
            return Err(format!("fixture cleanup unconfirmed: {}", cleanup.join("; ")).into());
        }
        (Err(error), false) => {
            return Err(format!(
                "{error}; fixture cleanup unconfirmed: {}",
                cleanup.join("; ")
            )
            .into());
        }
    };
    let report_name = match mode {
        Mode::Check(_) => "check.json",
        Mode::Pressure => "pressure.json",
        Mode::Baseline { steered: true, .. } => "steered.json",
        Mode::Baseline { active: true, .. } => "active.json",
        Mode::Baseline { active: false, .. } => "baseline.json",
        Mode::Serve { .. } | Mode::Comparison(_) | Mode::ReturnVisits(_) | Mode::Assessment => {
            return Ok(());
        }
    };
    write_private(
        &root.join(report_name),
        &serde_json::to_vec_pretty(&report)?,
    )?;
    Ok(())
}

async fn serve_loop(
    root: &Path,
    daemon: &Path,
    lifetime_secs: u64,
    instances: &mut [Daemon],
) -> EvidenceResult {
    let deadline = Instant::now() + Duration::from_secs(lifetime_secs);
    let control = root.join("control-request");
    while Instant::now() < deadline {
        if control.try_exists()? {
            let request = fs::read_to_string(&control)?;
            fs::remove_file(&control)?;
            if request == "stop" {
                break;
            }
            let (index, abrupt) = match request.as_str() {
                "revoke-visitor" | "restart-a" => (0, false),
                "restart-b" => (1, false),
                "crash-a" => (0, true),
                "crash-b" => (1, true),
                _ => return Err("unknown fixture lifecycle request".into()),
            };
            let instance = instances
                .get_mut(index)
                .ok_or("fixture daemon index absent")?;
            if request == "revoke-visitor" {
                let revoked = instance.config.with_file_name("revoked.toml");
                ensure(
                    revoked.is_file() && revoked != instance.config,
                    "no active disposable visitor",
                )?;
                instance.config = revoked;
            }
            if abrupt {
                instance.child.terminate()?;
            } else {
                instance.child.shutdown()?;
            }
            instance.child = start(daemon, &instance.config, &instance.log)?;
            ready(instance).await?;
            if request == "revoke-visitor" {
                write_private(&root.join("visitor-revoked"), b"ready")?;
            }
        }
        for instance in instances.iter_mut() {
            ensure(
                instance.child.try_wait()?.is_none(),
                "owned production daemon exited during browser fixture",
            )?;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_request_preserves_a_pending_revoke_before_stop() -> EvidenceResult {
        let root = tempfile::tempdir()?;
        let control = root.path().join("control-request");
        Control::RevokeVisitor.publish(root.path())?;
        assert!(Control::Stop.publish(root.path()).is_err());
        assert_eq!(fs::read_to_string(&control)?, "revoke-visitor");
        fs::remove_file(&control)?;
        Control::Stop.publish(root.path())?;
        assert_eq!(fs::read_to_string(&control)?, "stop");
        assert_eq!(fs::read_dir(root.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn failed_daemon_shutdown_reaps_the_writer_and_keeps_the_error() -> EvidenceResult {
        use std::io::Read as _;
        const CHILD: &str = "MILKDRIFT_HELD_DELIVERY_WRITER";
        if std::env::var_os(CHILD).is_some() {
            std::thread::sleep(Duration::from_secs(10));
            return Ok(());
        }
        let mut child = OwnedChild::spawn(
            Command::new(std::env::current_exe()?)
                .args([
                    "--exact",
                    "tests::failed_daemon_shutdown_reaps_the_writer_and_keeps_the_error",
                ])
                .env(CHILD, "1")
                .stdout(Stdio::piped()),
        )?;
        let pipe = child.take_stdout().ok_or("missing held writer")?;
        let failure = shutdown_daemon(&mut child, |child| {
            assert!(child.try_wait()?.is_none());
            Err("signal delivery failed".into())
        });
        assert!(
            matches!(failure, Err(error) if error.to_string().contains("signal delivery failed")
            && error.to_string().contains("cleanup=reaped"))
        );
        assert!(child.try_wait()?.is_some_and(|status| !status.success()));
        let mut bytes = Vec::new();
        assert!(pipe.take(4096).read_to_end(&mut bytes)? < 4096);
        Ok(())
    }
}
