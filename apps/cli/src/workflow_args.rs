use clap::{Args, Subcommand};
use std::path::PathBuf;

#[derive(Args)]
pub(crate) struct WorkflowArgs {
    #[command(subcommand)]
    pub(crate) command: WorkflowCommand,
}

#[derive(Subcommand)]
pub(crate) enum WorkflowCommand {
    /// Start one task from instructions. The daemon supplies its available executors.
    Start {
        instructions: String,
        /// Select the capability ID when the daemon offers more than one.
        #[arg(long)]
        agent: Option<String>,
        /// Include bounded UTF-8 file contents as a text input (use - for stdin).
        #[arg(long)]
        text_file: Option<PathBuf>,
    },
    /// Add a model task using a completed answer as its input.
    FollowUp {
        workflow: String,
        instructions: String,
        /// Source task ID, required when the workflow has more than one task.
        #[arg(long)]
        from: Option<String>,
        /// Choose a model explicitly instead of reusing the source model.
        #[arg(long)]
        agent: Option<String>,
    },
    /// Discover recent workflows across every permitted scope.
    List {
        #[arg(long, default_value = "")]
        search: String,
        #[arg(long, default_value_t = 50)]
        limit: u32,
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Read one page of a workflow's task summaries and actual times.
    Show {
        workflow: String,
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Submit a typed JSON task request; the daemon allocates all identities.
    Create { file: PathBuf },
    /// Apply a complete typed, generation-guarded future-work batch.
    Edit {
        workflow: String,
        file: PathBuf,
        /// Read current guards and display the exact request without submitting it.
        #[arg(long)]
        preview: bool,
    },
    /// Find exact durable acceptance after a lost reply.
    Receipt { request: String },
    /// Compare original JSON with a saved receipt. Never submit the request.
    VerifyReceipt {
        /// Original create or edit request, including request_id.
        file: PathBuf,
        /// Original major.minor control version, for example 3.3.
        #[arg(long)]
        protocol: String,
        /// Original destination for an edit. Omit for a create.
        #[arg(long)]
        workflow: Option<String>,
    },
    /// Read one task and its frozen execution facts.
    Task { workflow: String, task: String },
    /// Read a retained result. Omit TASK for a workflow with exactly one task.
    Result {
        workflow: String,
        task: Option<String>,
    },
    /// Request cancellation; a request alone does not prove stopped.
    Stop { workflow: String, task: String },
    /// Prevent new entry. An already entered operation can still finish.
    Pause { workflow: String, question: String },
    /// Answer the specific pause shown by workflow show. Other holds remain in force.
    Resume {
        workflow: String,
        pause_generation: u64,
    },
    /// Upload and freeze UTF-8 file bytes for task inputs.
    Upload {
        file: PathBuf,
        #[arg(long)]
        request: String,
    },
    /// Inspect this daemon identity, actor and configured task choices.
    Capabilities,
}
