//! Capacity is an observation. A concurrent settlement can free a slot,
//! while new work in a different workflow can consume it. The daemon
//! checks the actual allowances again at admission.
use serde::{Deserialize, Serialize};

/// Commitments for unfinished work. The workflow projection ends at
/// settlement. The host total includes pending executor cleanup as well.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct WorkflowLoadDto {
    /// Live tasks, unresolved proposal sources and workflow waits.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub rows: u64,
    /// Producer and correction links.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub edges: u64,
    /// Dependency, binding, publication and review obligations.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub checks: u64,
    /// Slots reserved for future or unresolved executions.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub reservations: u64,
    /// Active allowance covering current definitions and potential execution.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub bytes: u64,
}

/// Independent causes for waiting. Each count covers the whole workflow.
/// A single task may contribute to more than one count.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct WorkflowWaitsDto {
    /// Queued tasks that need an absent supplied value.
    pub missing_input: u32,
    /// Tasks awaiting a producer, a usable output or a dependency update.
    pub dependencies: u32,
    /// Tasks with unresolved resource contention.
    pub busy: u32,
    /// Starts awaiting conclusive evidence.
    pub uncertain: u32,
    /// Open starts with a stop request.
    pub stopping: u32,
    /// Settled work whose required outcome is still missing.
    pub unmet: u32,
    /// Outstanding corrective lineages at their failure limit.
    pub exhausted_lineages: u32,
}

/// Current commitments for one readable workflow. Read the host's shared
/// ceilings and remaining capacity separately with detailed health scope.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct WorkflowCapacityDto {
    /// The workflow's contribution before pending executor releases.
    pub active: WorkflowLoadDto,
    /// Unsettled tasks, including those waiting for input.
    pub live_tasks: u32,
    /// Pending proposal slots that no longer share a live task's slot.
    pub open_proposals: u32,
    /// Terminal attempts still awaiting executor cleanup at the time of the read.
    pub pending_releases: u32,
    /// Bounds live tasks plus pending proposals, and separately live tasks plus releases.
    pub live_limit: u32,
    /// Task detail slots available to a workflow, including withdrawn tasks.
    pub retained_limit: u32,
    /// Occupied execution slots, including uncertain starts.
    pub active_starts: u32,
    /// The tighter of the workflow and execution grant ceilings.
    pub effective_concurrency: u32,
    /// Space runtime protects for future records and mandatory transitions.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub runtime_reserved_bytes: u64,
    /// Receipt slots protected for mandatory control requests.
    pub reserved_receipts: u32,
    /// Output ceilings for unfinished work before deducting actual publications.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub promised_output_bytes: u64,
    /// Encoded task rows and immutable task facts.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub task_bytes: u64,
    /// Source of the current proposal hold, independent of a user pause.
    pub model_admission_wait: Option<String>,
    /// Reasons that may still matter after resuming.
    pub waits: WorkflowWaitsDto,
    /// Workflow limits reached. A limit can affect only some operations.
    pub exhausted: Vec<String>,
}

/// One retained storage account. Protected capacity is included in the
/// charge and remains unavailable to ordinary submissions.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct StorageCapacityDto {
    /// Total charged, including the protected portion.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub charged: u64,
    /// Protected for future writes and unresolved publication.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub protected: u64,
    /// Current configured ceiling in the same units.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub limit: u64,
}

/// Shared storage and active work at session read time. No task, actor or
/// workflow identities are included in these aggregates.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct HostCapacityDto {
    /// Storage account generation, independent of lifecycle and task changes.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub generation: u64,
    /// This sample permits offering an increase. Every write and recovery
    /// rechecks the current manager grant.
    pub can_increase: bool,
    /// An independent operator may preview and approve a retention change.
    pub can_manage_retention: bool,
    /// Seconds after settlement, null when disabled or outside the grant.
    pub retention_seconds: Option<u32>,
    /// Largest possible retained storage account.
    pub maximums: super::StorageAmountsDto,
    /// Across workflows, including unsettled executor releases.
    pub active: WorkflowLoadDto,
    /// Configured ceilings. An existing charge can exceed a reduced ceiling.
    pub active_limits: WorkflowLoadDto,
    /// Active and storage accounts at or above their ceilings.
    pub exhausted: Vec<String>,
    /// Task history, outstanding commitments and artifact storage.
    pub history_bytes: StorageCapacityDto,
    /// Exact requests, compact replies and reserved control space.
    pub receipt_bytes: StorageCapacityDto,
    /// Receipts already issued and slots reserved for mandatory controls.
    pub receipt_entries: StorageCapacityDto,
}
