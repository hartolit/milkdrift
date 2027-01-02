use clap::{Args, Subcommand};
use std::path::PathBuf;

#[derive(Args)]
pub(crate) struct WorkflowArgs {
    #[command(subcommand)]
    pub(crate) command: WorkflowCommand,
}

#[derive(Args)]
pub(crate) struct StartArgs {
    pub(crate) instructions: String,
    /// Select the capability ID when the daemon offers more than one.
    #[arg(long)]
    pub(crate) agent: Option<String>,
    /// Let a model propose and connect tasks that the daemon runs within your permissions.
    /// Later tasks can use other permitted tools and files.
    /// This also authorizes automatic retries to correct proposal formatting within workflow limits.
    #[arg(long)]
    pub(crate) delegate: bool,
    /// Require a passing project check. With --delegate the final worker must pass it.
    /// Choose a writable Podman project and a model that supports project checks.
    /// For delegated checks, put the whole goal in the instructions and omit --text-file.
    #[arg(long, requires = "project")]
    pub(crate) check_project: bool,
    /// Include bounded UTF-8 file contents as a text input (use - for stdin).
    #[arg(long)]
    pub(crate) text_file: Option<PathBuf>,
    /// Use the reviewed defaults of this project on the selected daemon.
    #[arg(long, requires = "project_generation")]
    pub(crate) project: Option<String>,
    /// Generation shown by project show. Newer settings require a fresh review.
    #[arg(long, requires = "project")]
    pub(crate) project_generation: Option<u64>,
    /// Show the first task's effective access, executor and tools without creating a workflow.
    #[arg(long, requires = "project")]
    pub(crate) preview: bool,
}

// Any grant flag opts in to the entire reviewed offer. Preserve the decimal strings
// exactly so a retry cannot select a newer revision or silently normalize the request.
#[derive(Args)]
#[group(requires_all = ["grant_id", "grant_revision", "grant_digest", "revocation_generation"])]
pub(crate) struct RenewalGrantArgs {
    /// Owner's grant ID offered by workflow show.
    #[arg(long, required = false)]
    pub(crate) grant_id: String,
    /// Exact offered revision.
    #[arg(long, required = false)]
    pub(crate) grant_revision: String,
    /// Full digest of the offered revision.
    #[arg(long, required = false)]
    pub(crate) grant_digest: String,
    /// Revocation generation of the same offer.
    #[arg(long, required = false)]
    pub(crate) revocation_generation: String,
}

#[derive(Subcommand)]
pub(crate) enum WorkflowCommand {
    /// Start one task or delegate the workflow to a model with --delegate.
    Start(StartArgs),
    /// Submit one model task using only the selected answer as prior context.
    ///
    /// File access, tools and permission to propose tasks do not carry over.
    /// For ongoing review, see workflow preview-direction --help.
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
        /// Only workflows in this visible project.
        #[arg(long, conflicts_with = "earlier")]
        project: Option<String>,
        /// Show workflows without a visible project.
        #[arg(long)]
        earlier: bool,
    },
    /// Return to a workflow. Read direction, evidence decisions, spending and a task page.
    Show {
        workflow: String,
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Read current daemon-wide workflow usage and limits with detailed health access.
    Capacity,
    /// Approve additional storage from an exact, generation-guarded JSON request.
    IncreaseCapacity { file: PathBuf },
    /// Recover this actor's storage approval from the original daemon.
    CapacityReceipt {
        daemon_id: String,
        request_id: String,
    },
    /// Sample settled detail across this daemon without changing retention.
    PreviewRetention {
        /// Installation ID from workflow capacity.
        daemon_id: String,
        /// Proposed whole seconds after settlement, from 1 through 315360000.
        #[arg(long, required_unless_present = "disable", conflicts_with = "disable")]
        period_seconds: Option<std::num::NonZeroU32>,
        /// Preview turning off future collection.
        #[arg(long)]
        disable: bool,
        /// Save the preview and proof to a new file in a private directory for approval.
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Approve the saved preview. Confirm interactively or supply --yes.
    SetRetention {
        /// Unchanged output file from workflow preview-retention.
        file: PathBuf,
        /// Use a fresh ID for a new decision. Keep this ID and all arguments for retries.
        #[arg(long)]
        request: String,
        /// Required justification retained with the decision, up to 512 UTF-8 bytes.
        #[arg(long)]
        reason: String,
    },
    /// Recover this operator's retention decision on the original daemon.
    RetentionReceipt {
        daemon_id: String,
        request_id: String,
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
    /// Preview a direction, ongoing review or evidence decision. Submit nothing.
    ///
    /// To delegate ongoing review, use workflow capabilities to find a reviewer.
    /// If there is no direction, preview and submit an enroll decision with objective,
    /// operations, checks, carry and reason. Each operation needs capability, operation, generation,
    /// allow_tools and allow_writes. Review external effects before allowing writes.
    ///
    /// Then read the new generation with workflow show. Preview an assess decision
    /// with check (objective when there are no checks), reviewer (enrolled model ID),
    /// sources (task IDs), round_limit (total), stall_limit (consecutive rounds
    /// without progress) and reason. Use workflow guide separately for each approval.
    PreviewDirection {
        workflow: String,
        /// JSON decision with kind enroll, redirect, amend, assess, disable_assessment, attest, stop or finish.
        decision: PathBuf,
        /// Exact workflow generation shown by workflow show.
        #[arg(long)]
        generation: u64,
        /// Save the decision and review proof to a new file in a private directory.
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Submit one reviewed decision. Confirm interactively or supply --yes after review.
    Guide {
        /// Unchanged file from workflow preview-direction --output.
        review: PathBuf,
        /// Use a fresh ID for a new decision. Keep this ID and file for exact replay.
        #[arg(long)]
        request: String,
    },
    /// Approve more work or a new grant for future starts. Existing pauses stay in force.
    Renew {
        workflow: String,
        /// Keep this identifier and the exact arguments for retry after a lost reply.
        #[arg(long)]
        request: String,
        /// Workflow generation reviewed with workflow show.
        #[arg(long)]
        generation: u64,
        /// Accepted account revision reviewed with workflow show.
        #[arg(long)]
        account: u64,
        /// Additional task admissions, up to 4096.
        #[arg(long, default_value_t = 0)]
        tasks: u64,
        /// Additional model batches, up to 4096.
        #[arg(long, default_value_t = 0)]
        model_batches: u64,
        /// Additional execution time across attempts, in milliseconds.
        #[arg(long, default_value_t = 0)]
        active_execution_ms: u64,
        /// Supply the existing spending currency only when shown.
        #[arg(long)]
        currency: Option<String>,
        /// Why the renewal is needed. Retained with the receipt.
        #[arg(long)]
        reason: String,
        #[command(
            flatten,
            next_help_heading = "Replace the grant for new starts (supply all four or none)"
        )]
        grant: Option<RenewalGrantArgs>,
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
    /// Read a retained result. Omit TASK for a one-task workflow with no expired history.
    Result {
        workflow: String,
        task: Option<String>,
    },
    /// Request cancellation; a request alone does not prove stopped.
    Stop { workflow: String, task: String },
    /// Ask the original peer about an uncertain task without submitting it again.
    Reconcile { workflow: String, task: String },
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
    /// Inspect executor generations, external effects, task proposals and ongoing review.
    Capabilities,
}
