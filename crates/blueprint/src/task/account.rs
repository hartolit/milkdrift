//! An accepted account bounds policy edits even after the policy was tightened.
//! Each separately approved renewal can add at most one initial allowance.
#![deny(clippy::arithmetic_side_effects)]

use super::{TaskDefinitionError, WorkflowLimits};
use serde::{Deserialize, Serialize};

// Keep all advertised counters exact in both clients, including the browser.
const MAX_TOTAL: u64 = 9_007_199_254_740_991;
pub(super) const TASKS: u64 = 4096;
pub(super) const MODEL_BATCHES: u64 = 4096;
pub(super) const ACTIVE_MS: u64 = 604_800_000;

/// Accepted cumulative ceilings, independent of current policy and live concurrency.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowAccount {
    /// One at creation or offline adoption, then one higher for every accepted renewal.
    pub revision: u64,
    /// Maximum total admissions, including failed and removed tasks.
    pub tasks: u64,
    /// Maximum total accepted model proposals.
    pub model_batches: u64,
    /// Total execution milliseconds across simultaneous attempts.
    pub active_execution_ms: u64,
}

/// Exact public identity of a separately issued execution grant for the
/// workflow owner. Decimal strings keep the full revision and revocation
/// generation intact through browser review.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowGrant {
    /// Immutable grant lineage.
    pub grant_id: String,
    /// Canonical positive decimal revision.
    pub grant_revision: String,
    /// Digest of the operator-issued grant.
    pub grant_digest: String,
    /// Canonical decimal revocation generation.
    pub revocation_generation: String,
}

/// A separate actor may approve more work, bind a newly issued grant for
/// future starts, or do both together. Neither action releases a hold.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowRenewal {
    /// Absent on earlier requests and whenever execution authority is unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<WorkflowGrant>,
    /// The account revision displayed when preparing the request.
    pub expected_account: u64,
    /// Additional task admissions.
    pub tasks: u64,
    /// Additional model proposal admissions.
    pub model_batches: u64,
    /// Additional milliseconds shared by all attempts.
    pub active_execution_ms: u64,
    /// Exact existing spending currency, absent until the workflow has one.
    pub currency: Option<String>,
    /// Operator explanation retained with the accepted request.
    pub reason: String,
}

impl WorkflowAccount {
    /// Captures only what was already accepted at creation or cutover.
    ///
    /// # Errors
    /// Refuses inconsistent limits or an amount beyond the initial allowance.
    pub fn initial(limits: &WorkflowLimits) -> Result<Self, TaskDefinitionError> {
        limits.validate()?;
        Ok(Self {
            revision: 1,
            tasks: limits.tasks,
            model_batches: limits.model_batches,
            active_execution_ms: limits.active_execution_ms,
        })
    }

    /// Checks the current policy against the accepted totals.
    ///
    /// # Errors
    /// Rejects inconsistent accounts and policy increases that need a separate renewal.
    pub fn check(&self, limits: &WorkflowLimits) -> Result<(), TaskDefinitionError> {
        limits.check_policy()?;
        if !(1..=MAX_TOTAL).contains(&self.revision)
            || [
                (self.tasks, TASKS),
                (self.model_batches, MODEL_BATCHES),
                (self.active_execution_ms, ACTIVE_MS),
            ]
            .into_iter()
            .any(|(total, tranche)| total > MAX_TOTAL || total.div_ceil(tranche) > self.revision)
        {
            return Err(invalid(
                "workflow account exceeds its accepted renewal bounds",
            ));
        }
        if limits.tasks > self.tasks
            || limits.model_batches > self.model_batches
            || limits.active_execution_ms > self.active_execution_ms
        {
            return Err(invalid(
                "workflow policy exceeds the approved account. Request a separate renewal",
            ));
        }
        Ok(())
    }

    /// Adds the approved delta to both ceilings, retaining any earlier policy reduction.
    /// The caller checks authority, currency and workflow generation and persists the
    /// old account, request and new account together.
    ///
    /// # Errors
    /// Refuses stale, empty, unreasoned, excessive or overflowing requests without changing policy.
    pub fn renew(
        &self,
        limits: &mut WorkflowLimits,
        request: &WorkflowRenewal,
    ) -> Result<Self, TaskDefinitionError> {
        self.check(limits)?;
        if request.expected_account != self.revision {
            return Err(invalid(
                "the workflow account changed. Read the current limits before renewing",
            ));
        }
        if request.reason.trim().is_empty() || request.reason.len() > 4096 {
            return Err(invalid("a renewal requires a reason of at most 4096 bytes"));
        }
        if request.tasks == 0
            && request.model_batches == 0
            && request.active_execution_ms == 0
            && request.grant.is_none()
        {
            return Err(invalid(
                "a renewal must add tasks, model batches or execution time, or bind a new grant",
            ));
        }
        if request.tasks > TASKS
            || request.model_batches > MODEL_BATCHES
            || request.active_execution_ms > ACTIVE_MS
        {
            return Err(invalid(
                "a renewal can add at most 4096 tasks, 4096 model batches and 604800000 ms",
            ));
        }
        let next = Self {
            revision: add(self.revision, 1)?,
            tasks: add(self.tasks, request.tasks)?,
            model_batches: add(self.model_batches, request.model_batches)?,
            active_execution_ms: add(self.active_execution_ms, request.active_execution_ms)?,
        };
        let policy = WorkflowLimits {
            tasks: add(limits.tasks, request.tasks)?,
            model_batches: add(limits.model_batches, request.model_batches)?,
            active_execution_ms: add(limits.active_execution_ms, request.active_execution_ms)?,
            ..limits.clone()
        };
        next.check(&policy)?;
        *limits = policy;
        Ok(next)
    }
}

fn add(spent: u64, delta: u64) -> Result<u64, TaskDefinitionError> {
    spent
        .checked_add(delta)
        .filter(|total| *total <= MAX_TOTAL)
        .ok_or_else(|| invalid("workflow account total exceeds the supported maximum"))
}

fn invalid(message: &str) -> TaskDefinitionError {
    TaskDefinitionError(message.to_owned())
}
