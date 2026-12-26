use clap::{Args, Subcommand};
use std::path::PathBuf;
#[derive(Args)]
pub(crate) struct MethodArgs {
    #[command(subcommand)]
    pub(crate) command: MethodCommand,
}
#[derive(Subcommand)]
pub(crate) enum MethodCommand {
    /// Discover shared sources and editing rights.
    List,
    /// Inspect a source and its current generation.
    Show { method: String },
    /// Show queued uses by workflow or affected source, including nested calls.
    Uses {
        #[arg(long, required_unless_present = "method", conflicts_with = "method")]
        workflow: Option<String>,
        #[arg(long)]
        method: Option<String>,
    },
    /// Review a selection JSON file. Shared wording can still change before activation.
    Preview { file: PathBuf },
    /// Submit one save, delete, queue or withdrawal command JSON file under --command-id.
    Submit { file: PathBuf },
    /// Recheck current instructions and admit the copy under its stable use ID.
    Activate {
        use_id: String,
        #[arg(long)]
        expected_version: u64,
    },
    /// Withdraw a waiting use even when method history is full. Get the version with method uses.
    Withdraw {
        use_id: String,
        #[arg(long)]
        expected_version: u64,
    },
    /// Recover a command by request ID or an activation by use ID.
    Receipt { request: String },
}
