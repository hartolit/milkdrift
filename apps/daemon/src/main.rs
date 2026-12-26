//! Milkdrift local durable daemon executable.

use std::{io::Write, path::PathBuf};

use clap::Parser;
use milkdrift_daemon::{DaemonConfig, DaemonHost, serve};
use tracing_subscriber::EnvFilter;
mod managed_bootstrap;
mod model_setup;
mod storage_admin;

#[derive(Parser)]
#[command(
    name = "milkdrift-daemon",
    version,
    about = "Milkdrift local durable workflow daemon",
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true
)]
struct Arguments {
    /// Versioned TOML daemon configuration path.
    #[arg(long, env = "MILKDRIFT_DAEMON_CONFIG", required = true)]
    config: Option<PathBuf>,
    /// Validate and print redacted effective configuration, then exit.
    #[arg(long)]
    print_effective_config: bool,
    /// Validate configuration without starting the daemon.
    #[arg(long, conflicts_with = "print_effective_config")]
    check_config: bool,
    /// Serve authenticated recovery controls with execution and peer workers disabled.
    #[arg(long, conflicts_with_all = ["check_config", "print_effective_config"])]
    recovery: bool,
    /// Also begin graceful shutdown when the supervising process closes its stdin pipe.
    #[arg(long, conflicts_with_all = ["check_config", "print_effective_config"])]
    shutdown_on_stdin_eof: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(clap::Subcommand)]
enum Command {
    /// Write a first daemon configuration for one reviewed external model.
    SetupModel(model_setup::Arguments),
    /// Preview or generate private configuration for one approved managed Linux recipe.
    ManagedBootstrap(managed_bootstrap::Arguments),
    /// Offline inspection/backup under OS file-owner authority; never starts a host.
    StorageAdmin(storage_admin::Arguments),
}

fn main() {
    let exit = match run_entry() {
        Ok(()) => 0,
        Err(error) => {
            #[expect(
                clippy::print_stderr,
                reason = "The executable reports its final failure before returning a nonzero exit status."
            )]
            {
                eprintln!("milkdrift-daemon: {error}");
            }
            1
        }
    };
    if exit != 0 {
        std::process::exit(exit);
    }
}

// The descriptor keeper runs in Podman's rootless namespace before starting
// any daemon threads. It never opens a store or accepts control requests.
fn run_entry() -> Result<(), Box<dyn std::error::Error>> {
    let raw: Vec<_> = std::env::args_os().collect();
    if raw
        .get(1)
        .is_some_and(|arg| arg == "--internal-project-pin")
    {
        let [_, _, folder, identity, lifetime] = raw.as_slice() else {
            return Err("Internal project pin requires folder, identity and lifetime".into());
        };
        milkdrift_managed_linux::run_project_pin_helper(
            std::path::Path::new(folder),
            identity.to_str().ok_or("Project identity must be UTF-8")?,
            lifetime
                .to_str()
                .ok_or("Invalid project pin lifetime")?
                .parse()?,
        )?;
        return Ok(());
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(run())
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let arguments = Arguments::parse();
    match arguments.command {
        Some(Command::SetupModel(arguments)) => return model_setup::run(arguments),
        Some(Command::StorageAdmin(arguments)) => return storage_admin::run(arguments),
        Some(Command::ManagedBootstrap(arguments)) => return managed_bootstrap::run(arguments),
        None => {}
    }
    let config = DaemonConfig::load(arguments.config.as_ref().ok_or("--config is required")?)?;
    if arguments.print_effective_config {
        std::io::stdout()
            .lock()
            .write_all(config.redacted_toml().as_bytes())?;
        return Ok(());
    }
    if arguments.check_config {
        return Ok(());
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .json()
        .with_current_span(true)
        .with_span_list(false)
        .init();
    let bind = config.bind();
    let listener = tokio::net::TcpListener::bind(bind).await?;
    let host = if arguments.recovery {
        DaemonHost::start_recovery(config)?
    } else {
        DaemonHost::start(config)?
    };
    serve(
        listener,
        host,
        shutdown_signal(arguments.shutdown_on_stdin_eof),
    )
    .await?;
    Ok(())
}

async fn shutdown_signal(supervised: bool) {
    let interrupt = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::warn!(phase = "shutdown", outcome = "signal_error", "{error}");
        }
    };
    if !supervised {
        return interrupt.await;
    }
    // A blocked console read must not hold up Tokio shutdown after Ctrl-C.
    let (closed, eof) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let result = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
        drop(closed.send(result));
    });
    tokio::select! {
        () = interrupt => {}
        result = eof => {
            if !matches!(result, Ok(Ok(_))) {
                tracing::warn!(phase = "shutdown", outcome = "supervisor_pipe_error");
            }
        }
    }
}
