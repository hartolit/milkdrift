//! Shared templates, reviewed use and the local provenance of an accepted expansion.
use crate::tasks::{DependencyPredicateDto, InputBinding, NewTaskDto};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Whether activation needs a value now or a task can wait for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum MethodParameterDto {
    /// Required before any children are admitted.
    Text,
    /// May remain an unbound required workflow input on the child.
    LateText,
}

/// A reusable procedure with explicitly connected parent parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct MethodCallDto {
    /// Local name used by output consumers.
    pub alias: String,
    /// Stable source on this daemon.
    pub method_id: String,
    /// Child parameter to parent parameter.
    pub bindings: BTreeMap<String, String>,
}
/// A named publication projected from one real task.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct MethodExportDto {
    /// Local alias in a template or accepted task ID in a receipt.
    pub task: String,
    /// Producer output key.
    pub output: String,
}
/// The owned source, independent of any use or workflow grant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct MethodTemplateDto {
    /// Display name.
    pub name: String,
    /// Parameter names and when they must be available.
    pub parameters: BTreeMap<String, MethodParameterDto>,
    /// Named instruction fragments, never evidence checks.
    pub instructions: BTreeMap<String, String>,
    /// Directly authored tasks.
    pub tasks: Vec<NewTaskDto>,
    /// Ordered instruction names by local task alias.
    pub apply_instructions: BTreeMap<String, Vec<String>>,
    /// Referenced procedures expanded at activation.
    pub calls: Vec<MethodCallDto>,
    /// Public output names.
    pub exports: BTreeMap<String, MethodExportDto>,
}
/// One authorized library entry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct MethodSummaryDto {
    /// Stable identity.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Current or historically accepted version.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub generation: u64,
    /// Can edit this shared source under current permissions.
    pub can_edit: bool,
}
/// The complete bounded library visible to the caller.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct MethodPageDto {
    /// Visible entries without template bodies.
    pub items: Vec<MethodSummaryDto>,
}
/// An inspectable source and the generation a change must guard.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct MethodDto {
    /// Stable identity.
    pub id: String,
    /// Version for editing.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub generation: u64,
    /// Actor responsible for the shared source.
    pub owner: String,
    /// Whether this caller may edit it.
    pub can_edit: bool,
    /// Current content.
    pub template: MethodTemplateDto,
}
/// The consumer's intent, separate from the current template text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct MethodSelectionDto {
    /// Existing workflow charged at activation.
    pub workflow_id: String,
    /// Root template.
    pub method_id: String,
    /// Inline text or a required supplied name for each parameter.
    pub bindings: BTreeMap<String, InputBinding>,
    /// Existing tasks whose outcomes must be observed before activation.
    pub prerequisites: BTreeMap<String, DependencyPredicateDto>,
    /// Why the work should be done.
    pub purpose: String,
    /// Permission for unattended activation when ready.
    pub automatic: bool,
    /// Also let this objective reviewer choose this use in an authorized round.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "web-codegen", ts(optional))]
    pub reviewer: Option<String>,
}
/// An outstanding use can be repaired or withdrawn by its consumer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct MethodQueuedDto {
    /// Stable use and activation request identity.
    pub id: String,
    /// Required version for the next change.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub version: u64,
    /// Outstanding choices.
    pub selection: MethodSelectionDto,
    /// Expected parameter and output contract digest.
    pub interface: String,
    /// Reviewed permissions and effects digest.
    pub envelope: String,
    /// Current reason for waiting or required repair.
    pub blocked: Option<String>,
}
/// Authorized uses of one workflow or source.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct MethodUsesDto {
    /// The bounded list of queued uses.
    pub items: Vec<MethodQueuedDto>,
}
/// A prospective expansion. Eligible instructions may change up to activation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct MethodPreviewDto {
    /// Contract digest to retain when queuing.
    pub interface: String,
    /// Effect digest to retain when queuing.
    pub envelope: String,
    /// Local names before the workflow assigns IDs.
    pub tasks: Vec<NewTaskDto>,
    /// All selected templates and their current generations.
    pub sources: Vec<MethodSummaryDto>,
    /// Named output rewrites to local aliases.
    pub exports: BTreeMap<String, MethodExportDto>,
    /// Missing parameter or unmet prerequisite.
    pub blocked: Option<String>,
}
/// A single method change, never a client-expanded task batch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MethodCommandDto {
    /// Create with an absent ID and generation zero or revise an owned source.
    Save {
        /// Existing method if editing.
        method_id: Option<String>,
        /// Reviewed version.
        #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
        expected_generation: u64,
        /// Complete replacement source.
        template: MethodTemplateDto,
    },
    /// Remove an unreferenced source.
    Delete {
        /// Owned source.
        method_id: String,
        /// Reviewed version.
        #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
        expected_generation: u64,
    },
    /// Create with an absent use ID and version zero or replace a waiting use.
    Queue {
        /// Existing use if repairing.
        use_id: Option<String>,
        /// Version the caller reviewed.
        #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
        expected_version: u64,
        /// Consumer's choices.
        selection: MethodSelectionDto,
        /// Reviewed input and output contracts.
        interface: String,
        /// Reviewed effects.
        envelope: String,
    },
    /// Retire the reference without changing workflow tasks.
    Withdraw {
        /// Waiting use.
        use_id: String,
        /// Reviewed version.
        #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
        expected_version: u64,
    },
    /// Request ordinary task admission for the current authorized content.
    Activate {
        /// Waiting use. Also the request ID.
        use_id: String,
        /// Reviewed version.
        #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
        expected_version: u64,
    },
}
/// Exact command replay identity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct MethodCommandRequest {
    /// Actor-scoped request key.
    pub request_id: String,
    /// One guarded decision.
    pub command: MethodCommandDto,
}
/// Compact response recoverable after loss or restart.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct MethodReceiptDto {
    /// Accepted request key.
    pub request_id: String,
    /// Changed source or use.
    pub id: String,
    /// Source, use or accepted workflow generation.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub generation: u64,
    /// Destination when operating on a use.
    pub workflow_id: Option<String>,
    /// Expansion alias to real task identity.
    pub aliases: BTreeMap<String, String>,
    /// Actual producer identities and named outputs.
    pub exports: BTreeMap<String, MethodExportDto>,
}
/// Accepted historical facts for one local task.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct MethodOriginDto {
    /// Stable use.
    pub use_id: String,
    /// This member's local name.
    pub alias: String,
    /// Consumer's stated reason.
    pub purpose: String,
    /// Source versions at activation.
    pub sources: Vec<MethodSummaryDto>,
    /// Whether a local definition revision has been accepted.
    pub local_changes: bool,
    /// Alias map of the accepted expansion.
    pub aliases: BTreeMap<String, String>,
    /// Actual producers and output names.
    pub exports: BTreeMap<String, MethodExportDto>,
}
