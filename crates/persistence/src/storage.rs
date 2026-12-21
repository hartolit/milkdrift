//! Increase retained storage for one installation without changing workflow authority.
use crate::{PersistenceError, WorkflowStorageLimits};
use milkdrift_authority::ActorRef;
use milkdrift_capability::PeerId;
use serde::{Deserialize, Serialize};

impl WorkflowStorageLimits {
    /// Largest installation-wide account. Amounts are exact in both clients.
    pub const MAXIMUM: Self = Self {
        // A full live window can promise 8 GiB of output alone. Keep room
        // for its task records and mandatory settlement reserves as well.
        history_bytes: 16 << 30,
        receipt_bytes: 2 << 30,
        receipt_entries: 1_000_000,
    };
}

/// An authorized increase. The request names the installation and the
/// observed limits generation. The original bytes precede validation
/// of the proposed totals so that a lost response can be recovered exactly.
#[derive(Clone, Debug)]
pub struct WorkflowStorageIncrease {
    /// Exact installation receiving this command.
    pub installation: PeerId,
    /// Authenticated caller.
    pub actor: ActorRef,
    /// Stable caller-local request ID in the storage management namespace.
    pub key: String,
    /// The observed account generation, initially one.
    pub expected_generation: u64,
    /// Extra space requested in each category. At least one must increase.
    pub delta: WorkflowStorageLimits,
    /// The manager's unmodified justification.
    pub reason: String,
    /// Exact canonical transport bytes.
    pub canonical_request: Vec<u8>,
}

impl WorkflowStorageIncrease {
    /// A valid key must also be addressable by the receipt route.
    ///
    /// # Errors
    /// Refuses blank, oversized, control-containing and dot-segment keys.
    pub fn validate_key(key: &str) -> Result<(), PersistenceError> {
        if key.trim().is_empty()
            || key.len() > 128
            || matches!(key, "." | "..")
            || key.chars().any(char::is_control)
        {
            return Err(PersistenceError::InvalidDocument(
                "use a nonblank storage request ID of up to 128 bytes without control characters or standalone dot segments".into(),
            ));
        }
        Ok(())
    }

    /// Check that the authorized increase and its canonical request describe
    /// the same installation, generation, amounts and original reason.
    /// The store checks replay before calculating the new limits.
    ///
    /// # Errors
    /// Refuses an invalid key, generation, reason or canonical request.
    pub fn validate(&self) -> Result<(), PersistenceError> {
        Self::validate_key(&self.key)?;
        if self.expected_generation == 0 {
            return Err(PersistenceError::InvalidDocument(
                "storage generations start at one".into(),
            ));
        }
        if self.reason.trim().is_empty() || self.reason.len() > 512 {
            return Err(PersistenceError::InvalidDocument(
                "give a nonblank storage increase reason of up to 512 bytes".into(),
            ));
        }
        let request = serde_json::json!({
            "request_id": self.key,
            "daemon_id": self.installation.as_str(),
            "expected_generation": self.expected_generation,
            "delta": self.delta,
            "reason": self.reason,
        });
        if self.canonical_request.len() > 2048
            || serde_json::to_vec(&request)? != self.canonical_request
        {
            return Err(PersistenceError::InvalidDocument(
                "the storage request must match the approval and fit in 2048 canonical bytes"
                    .into(),
            ));
        }
        Ok(())
    }
}

/// A durable approval, independent of the current account and workflow spending.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowStorageReceipt {
    /// Exact installation that accepted the change.
    pub installation: PeerId,
    /// Authenticated manager.
    pub actor: ActorRef,
    /// Request ID originally submitted by this actor.
    pub key: String,
    /// Resulting generation.
    pub generation: u64,
    /// Limits in effect immediately before acceptance.
    pub previous: WorkflowStorageLimits,
    /// Additional space approved by this request.
    pub delta: WorkflowStorageLimits,
    /// Limits immediately after acceptance.
    pub limits: WorkflowStorageLimits,
    /// Original reason for the change.
    pub reason: String,
}

/// Change the installation's retained storage limits without modifying
/// any workflow's budget, active limits, holds or grant.
pub trait WorkflowStorageManagement: Send + Sync {
    /// Atomically increase the limits and save the exact request and receipt.
    /// Exact replay returns the original receipt before checking current
    /// limits or generation. Acceptance must protect a successor slot.
    ///
    /// # Errors
    /// Refuses foreign installations, stale or conflicting requests,
    /// invalid increases, insufficient successor space and storage failures.
    fn increase_workflow_storage(
        &self,
        increase: WorkflowStorageIncrease,
    ) -> Result<WorkflowStorageReceipt, PersistenceError>;

    /// Recover the original receipt for this installation, actor and key.
    ///
    /// # Errors
    /// Refuses foreign installations, invalid keys and damaged evidence.
    fn workflow_storage_receipt(
        &self,
        installation: &PeerId,
        actor: &ActorRef,
        key: &str,
    ) -> Result<Option<WorkflowStorageReceipt>, PersistenceError>;
}
