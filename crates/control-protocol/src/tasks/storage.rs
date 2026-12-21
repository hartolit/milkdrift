use serde::{Deserialize, Serialize};

/// Bytes for retained workflow history, bytes for receipts, and receipt slots.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct StorageAmountsDto {
    /// Task records, reservations and artifact bytes.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub history_bytes: u64,
    /// Exact requests, saved results and control reserves.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub receipt_bytes: u64,
    /// Count of receipts and reserved control slots.
    pub receipt_entries: u32,
}

/// Request additional retained storage. Include explicit zeros for unchanged amounts.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct IncreaseStorageRequest {
    /// Stable actor-local request key.
    pub request_id: String,
    /// Exact destination installation.
    pub daemon_id: String,
    /// Storage account generation in the original sample.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub expected_generation: u64,
    /// Additional space in each category.
    pub delta: StorageAmountsDto,
    /// Why the operator approves this increase.
    pub reason: String,
}

/// The exact approval returned by the daemon, including on replay.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct StorageIncreaseReceipt {
    /// Original actor-local request key.
    pub request_id: String,
    /// Installation that accepted the approval.
    pub daemon_id: String,
    /// Authenticated manager.
    pub actor: String,
    /// Generation immediately after the increase.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub generation: u64,
    /// Previous ceilings.
    pub previous: StorageAmountsDto,
    /// Additional space authorized.
    pub delta: StorageAmountsDto,
    /// Resulting ceilings at acceptance.
    pub limits: StorageAmountsDto,
    /// Original reason for the change.
    pub reason: String,
}
