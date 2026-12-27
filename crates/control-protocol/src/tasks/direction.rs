//! Direct review of future work and its evidence.
use super::{PathAccess, TaskStateDto};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One reviewed selection and the maximum effects allowed through it.
/// An operation still requires the execution grant at each entry.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct WorkflowOperationDto {
    /// Configured capability identity.
    pub capability: String,
    /// Exact operation of that capability.
    pub operation: String,
    /// Reviewed descriptor revision.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub generation: u64,
    /// Allow a task to use explicitly authorized tools within this boundary.
    pub allow_tools: bool,
    /// Permit declared writers. A task still needs its own path claims.
    pub allow_writes: bool,
}

/// A named obligation anchored in the exact task that will verify it.
/// Runtime protects its definition, incoming edges and transitive sources.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct ProtectedCheckDto {
    /// Unique name for a decision within this direction.
    pub name: String,
    /// Accepted verifier task, including its selected sources.
    pub verifier: String,
    /// Named verdict publication on a successful invocation.
    pub output: String,
    /// Exact positive UTF-8 bytes required of that publication.
    pub positive: String,
    /// Reserve closing this check to the original owner.
    pub owner_approval: bool,
}

/// A manual change bound to the reviewed workflow generation and preview.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkflowDecisionDto {
    /// Authorize bounded, unattended review within the current workflow grant.
    Assess {
        /// Protected requirement, or objective for a workflow without checks.
        check: String,
        /// Reviewed model.generate capability.
        reviewer: String,
        /// Explicit sources of evidence. A selected pending review must settle first.
        sources: Vec<String>,
        /// Cumulative assessment ceiling, including repairs.
        round_limit: u16,
        /// Consecutive rounds without evidence progress before asking the owner.
        stall_limit: u8,
        /// Why the owner authorized these reviews.
        reason: String,
    },
    /// End permission for future automated reviews of a check.
    DisableAssessment {
        /// Check whose assessment should end.
        check: String,
        /// Owner explanation for withdrawing permission.
        reason: String,
    },
    /// Adopt manual steering without inferring consent from the original task.
    Enroll {
        /// Outcome the owner now wants to pursue.
        objective: String,
        /// Why the work should continue.
        reason: String,
        /// Actual operations available for this investigation.
        operations: Vec<WorkflowOperationDto>,
        /// Evidence contracts to protect from ordinary edits.
        checks: Vec<ProtectedCheckDto>,
        /// Existing tasks explicitly included in the initial direction.
        carry: Vec<String>,
    },
    /// Replace the objective and fence old work unless reviewed for reuse.
    Redirect {
        /// New outcome.
        objective: String,
        /// Why the earlier direction changed.
        reason: String,
        /// Retained challenge that motivated this change.
        dissent: Option<String>,
        /// Reviewed independent tasks, including their prerequisites.
        carry: Vec<String>,
    },
    /// Replace the protected set prospectively and reopen its decisions.
    Amend {
        /// Explain what the replacement gives up.
        reason: String,
        /// Complete replacement, including unchanged requirements.
        checks: Vec<ProtectedCheckDto>,
    },
    /// Close one protected check against its exact reviewed evidence.
    Attest {
        /// Name of the check.
        check: String,
        /// Why the evidence is sufficient.
        reason: String,
    },
    /// Withdraw unstarted work and request cancellation of remaining effects.
    Stop {
        /// Why further work is no longer authorized.
        reason: String,
    },
    /// Request completion after confirming all evidence decisions.
    Finish {
        /// Why the work is ready to close.
        reason: String,
    },
}

/// Scheduling requirement, independent of how any output is consumed.
#[derive(Clone, Copy, Eq, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DependencyPredicateDto {
    /// Producer must succeed.
    Success,
    /// Producer must have a terminal outcome.
    Settled,
}

/// Proposal bound to the workflow version on the screen.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct DirectionPreviewRequest {
    /// Last observed workflow generation.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub expected_generation: u64,
    /// Complete proposed action.
    pub decision: WorkflowDecisionDto,
}

/// Effect of a decision on one reviewed task.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct DirectionImpactDto {
    /// Accepted task identity.
    pub task: String,
    /// Accepted definition version.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub version: u64,
    /// Display title.
    pub title: String,
    /// Outcome or outstanding work before this decision.
    pub state: TaskStateDto,
    /// Whether a start has committed.
    pub frozen: bool,
    /// Entry may already have had effects.
    pub entered: bool,
    /// Included in the earlier authorization.
    pub currently_permitted: bool,
    /// Included in the proposed direction.
    pub permitted: bool,
    /// Acceptance will request a stop. Already entered work can still have effects.
    pub requests_stop: bool,
    /// Declared resource claims.
    pub paths: Vec<PathAccess>,
}

/// Immutable evidence currently available for review.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct DirectionEvidenceDto {
    /// Source task.
    pub task: String,
    /// Published output.
    pub output: String,
    /// Exact artifact identity.
    pub artifact_id: String,
    /// Digest of the retained bytes.
    pub digest: String,
}

/// Consequences for affected tasks beyond the displayed preview.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct AdditionalImpactsDto {
    /// Currently authorized work that would be held.
    pub withdrawn: u32,
    /// Previously held work that would gain permission.
    pub released: u32,
    /// Authorized work retaining permission.
    pub retained: u32,
    /// Previously held work that stays held.
    pub held: u32,
    /// Of these tasks, how many have an outstanding entry.
    pub outstanding: u32,
    /// Stop requests among these tasks, including superseded review work.
    pub stop_requests: u32,
}

/// Server review to display before committing the same choice.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct DirectionPreviewDto {
    /// Present when the complete task list exceeds the preview window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "web-codegen", ts(optional))]
    pub additional: Option<AdditionalImpactsDto>,
    /// Actor and generation bound proof returned in a guide change.
    pub proof: String,
    /// Generation at review.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub generation: u64,
    /// Tasks affected, in identity order.
    pub tasks: Vec<DirectionImpactDto>,
    /// Authorized publications tied to this review.
    pub evidence: Vec<DirectionEvidenceDto>,
    /// Complete obligations after the change.
    pub checks: Vec<ProtectedCheckDto>,
}

/// Last decision closing a particular check.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct CheckApprovalDto {
    /// Direct approver.
    pub actor: String,
    /// Generation when accepted.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub generation: u64,
    /// Commitment to the verifier, frozen evidence and verdict.
    pub evidence: String,
    /// Explanation from the approver.
    pub reason: String,
}

/// One recent manual decision.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct ReviewedChangeDto {
    /// Acting identity.
    pub actor: String,
    /// Acceptance generation.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub generation: u64,
    /// Name of the accepted action.
    pub action: String,
    /// Supplied explanation.
    pub reason: String,
    /// Prior dispositions reopened by this decision.
    pub superseded: BTreeMap<String, CheckApprovalDto>,
}

/// Current direction independent of task paging.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct DirectionDto {
    /// Generation of the most recent objective.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub version: u64,
    /// Current objective.
    pub objective: String,
    /// Reason for choosing this objective.
    pub reason: String,
    /// Retained dissenting task.
    pub dissent: Option<String>,
    /// Permitted operations and effects.
    pub operations: Vec<WorkflowOperationDto>,
    /// Protected checks.
    pub checks: Vec<ProtectedCheckDto>,
    /// Current dispositions keyed by check.
    pub approvals: BTreeMap<String, CheckApprovalDto>,
    /// Whether further work has been withdrawn.
    pub stopped: bool,
    /// Recent decisions in order of acceptance.
    pub changes: Vec<ReviewedChangeDto>,
}

/// One of this actor's recent direct requests.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct RecentAcceptanceDto {
    /// Exact receipt key.
    pub request_id: String,
    /// Generation at acceptance.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub generation: u64,
}

/// One assessment decision with links to the response and admitted work.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct AssessmentDecisionDto {
    /// Review task supplying this recommendation.
    pub source: String,
    /// Outcome of revalidation.
    pub disposition: String,
    /// Why the daemon accepted or declined the response.
    pub reason: String,
    /// Generation recording this decision.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub generation: u64,
    /// Stable task identities assigned to admitted actions.
    pub tasks: Vec<String>,
}

/// One independently bounded ongoing review.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct AssessmentDto {
    /// Requirement being assessed.
    pub check: String,
    /// Model capability selected by the owner.
    pub reviewer: String,
    /// Owner-selected evidence.
    pub sources: Vec<String>,
    /// Rounds already admitted, including repairs.
    pub rounds: u16,
    /// Cumulative ceiling.
    pub round_limit: u16,
    /// Consecutive rounds without validated progress.
    pub streak: u8,
    /// Streak threshold.
    pub stall_limit: u8,
    /// Current action or wait state.
    pub status: String,
    /// Explanation of the current state.
    pub reason: String,
    /// Evidence still needed.
    pub gap: String,
    /// Outstanding assessment task.
    pub source: Option<String>,
    /// Current direction generation.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub version: u64,
    /// Most recent decisions first.
    pub decisions: Vec<AssessmentDecisionDto>,
}

/// Return to the workflow with the current actor's authority.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct WorkflowReviewDto {
    /// Owner can grant ongoing assessments within the current execution authority.
    pub can_assess: bool,
    /// Withdrawal stays available to an authorized owner after execution authority changes.
    pub can_withdraw_assessment: bool,
    /// Present after the first explicit grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "web-codegen", ts(optional))]
    pub assessments: Option<Vec<AssessmentDto>>,
    /// Can review a direction change.
    pub can_steer: bool,
    /// Can replace protected criteria.
    pub can_amend: bool,
    /// Has direct evidence approval authority.
    pub can_attest: bool,
    /// Is the original workflow owner.
    pub is_owner: bool,
    /// Absent until explicit enrollment.
    pub direction: Option<DirectionDto>,
    /// Recent direct requests by this actor, newest first.
    pub recent: Vec<RecentAcceptanceDto>,
    /// Tasks outside the current permission on this page.
    pub held: Vec<String>,
    /// Tasks protected by checks on this page.
    pub protected: Vec<String>,
    /// Tasks reviewed for reuse on this page.
    pub carried: Vec<String>,
    /// Tasks on this page whose entered effects remain unsettled.
    pub outstanding: Vec<String>,
    /// What the workflow needs from a person now.
    pub next_decision: String,
}
