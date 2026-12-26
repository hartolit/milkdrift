//! An operator can change when retained workflow detail becomes eligible
//! for collection. The daemon checks authority and the preview token. The
//! store serializes changes with collection and keeps the original decision
//! available even when a later operator has replaced the policy.
use crate::PersistenceError;
use milkdrift_authority::ActorRef;
use milkdrift_capability::PeerId;
use serde::{Deserialize, Serialize};

/// A previewed change to one installation's retention period.
#[derive(Clone, Debug)]
pub struct WorkflowRetentionChange {
    /// Installation that issued the preview.
    pub installation: PeerId,
    /// Authenticated operator who reviewed it.
    pub actor: ActorRef,
    /// Actor-local request ID in the retention namespace.
    pub key: String,
    /// Policy generation at preview, initially one.
    pub expected_generation: u64,
    /// Seconds after settlement, from 1 through [`Self::MAX_PERIOD_SECONDS`].
    /// None disables collection.
    pub period_seconds: Option<u32>,
    /// Unmodified reason, nonblank and at most 512 UTF-8 bytes.
    pub reason: String,
    /// Exact canonical JSON including the preview token, at most 2,048 bytes.
    pub canonical_request: Vec<u8>,
}

impl WorkflowRetentionChange {
    /// Largest period an operator can preview and approve.
    pub const MAX_PERIOD_SECONDS: u32 = 315_360_000;
}

/// A saved decision describes the period on each side of the change.
/// The amount of detail eventually collected can differ from the preview
/// as tasks age and references are released.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowRetentionReceipt {
    /// Installation that accepted the decision.
    pub installation: PeerId,
    /// Authenticated operator.
    pub actor: ActorRef,
    /// Original request ID.
    pub key: String,
    /// Policy generation immediately after acceptance.
    pub generation: u64,
    /// Previous period in seconds, or None if collection was disabled.
    pub previous_seconds: Option<u32>,
    /// Approved period in seconds, or None to disable collection.
    pub period_seconds: Option<u32>,
    /// Original justification.
    pub reason: String,
    /// Original request bytes for exact recovery and conflict detection.
    #[serde(with = "request_text")]
    pub canonical_request: Vec<u8>,
}

// Keep the exact UTF-8 bytes, including JSON escapes, without storing a
// decimal number and separator for each byte of a bounded receipt.
mod request_text {
    use serde::{Deserialize, Deserializer, Serializer, ser::Error};

    pub(super) fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(std::str::from_utf8(bytes).map_err(S::Error::custom)?)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(reader: D) -> Result<Vec<u8>, D::Error> {
        String::deserialize(reader).map(String::into_bytes)
    }
}

/// The daemon must check current authority before changing the policy
/// or disclosing a previous decision, including for an exact retry.
pub trait WorkflowRetentionManagement: Send + Sync {
    /// Publish the new period and exact receipt together. A lost reply can
    /// be recovered with the same request even after another change.
    ///
    /// # Errors
    /// Refuses conflicting key reuse, a stale generation, a foreign target,
    /// an invalid or unchanged period, insufficient receipt space or a store
    /// failure. A failure can arrive after commit.
    fn set_workflow_retention(
        &self,
        change: WorkflowRetentionChange,
    ) -> Result<WorkflowRetentionReceipt, PersistenceError>;

    /// Look up an existing approval. A missing key leaves the policy alone.
    ///
    /// # Errors
    /// Refuses a foreign installation, invalid key or damaged evidence.
    fn workflow_retention_receipt(
        &self,
        installation: &PeerId,
        actor: &ActorRef,
        key: &str,
    ) -> Result<Option<WorkflowRetentionReceipt>, PersistenceError>;
}
