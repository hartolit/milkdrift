//! Project paths identify folders on the selected daemon, never on the CLI machine.
use clap::{Args, Subcommand, ValueEnum};

#[derive(Args)]
pub(crate) struct ProjectArgs {
    #[command(subcommand)]
    pub(crate) command: ProjectCommand,
}

#[derive(Subcommand)]
pub(crate) enum ProjectCommand {
    /// Discover authorized projects without guessing their identities.
    List {
        #[arg(long, default_value_t = 30)]
        limit: u32,
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Read the folder, availability and current prospective settings.
    Show { project: String },
    /// Browse one bounded page of permitted folders on the daemon.
    Directories {
        #[arg(long)]
        parent: Option<String>,
        #[arg(long)]
        cursor: Option<String>,
        #[arg(long, default_value_t = 30)]
        limit: u32,
    },
    /// Inspect configured compatible host environments.
    Environments,
    /// Resolve a project and task definition from a preview request file.
    Preview { file: std::path::PathBuf },
    /// Register an existing folder with initial read-only host file access.
    Attach { name: String, folder: String },
    /// Rename only the registration, preserving the folder.
    Rename {
        project: String,
        name: String,
        #[arg(long)]
        expected_generation: u64,
    },
    /// Replace project defaults for future tasks. Omit the assistant to turn it off.
    Settings {
        project: String,
        #[arg(long)]
        expected_generation: u64,
        #[command(flatten)]
        settings: EnvironmentArgs,
    },
    /// Remove an unused registration; never delete its folder.
    Remove {
        project: String,
        #[arg(long)]
        expected_generation: u64,
    },
    /// Associate earlier work for later submissions without rewriting history.
    Associate {
        project: String,
        workflow: String,
        #[arg(long)]
        expected_generation: u64,
    },
    /// Recover the original exact command result.
    Receipt { request: String },
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum EnvironmentKind {
    Host,
    Process,
    /// An installed worker with an explicit project mount at /project.
    Podman,
}

#[derive(Args)]
pub(crate) struct EnvironmentArgs {
    /// Optional model that may receive the goal and inspection instructions and read the whole project folder on the host, even with Podman.
    #[arg(long, requires = "assistant_generation")]
    pub(crate) tool_assistant: Option<String>,
    /// Reviewed model generation from workflow capabilities.
    #[arg(long, requires = "tool_assistant")]
    pub(crate) assistant_generation: Option<u64>,
    #[arg(long, value_enum)]
    pub(crate) environment: EnvironmentKind,
    /// Exact configured capability returned by project environments.
    #[arg(long)]
    pub(crate) capability: Option<String>,
    #[arg(long)]
    pub(crate) operation: Option<String>,
    /// Exact configured environment generation reviewed by the caller.
    #[arg(long)]
    pub(crate) environment_generation: Option<u64>,
    /// Deliberately enable project writes for new tasks.
    #[arg(long)]
    pub(crate) allow_changes: bool,
}
