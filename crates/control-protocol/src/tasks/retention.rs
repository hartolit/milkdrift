//! Operators see counts and charges without opening anyone's work.
use serde::{Deserialize, Serialize};

// A missing period must never silently turn off collection. Using the
// Option reader explicitly requires the key even when its value is null.

/// Preview a proposed age for settled detail. Supply null to disable collection.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct RetentionPreviewRequest {
    /// Installation whose policy would change.
    pub daemon_id: String,
    /// Proposed seconds since settlement, or an explicit null.
    #[serde(with = "Option")]
    #[cfg_attr(feature = "web-codegen", ts(type = "number | null"))]
    pub period_seconds: Option<u32>,
}

/// One bounded observation. New work and releases can change the eventual
/// result. Bytes measure task rows and their facts before replacement.
#[derive(Clone, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct RetentionPreviewDto {
    /// Installation that made the observation.
    pub daemon_id: String,
    /// Policy generation, independent of workflow edits.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub generation: u64,
    /// Effective seconds since settlement, or null when off.
    #[serde(with = "Option")]
    #[cfg_attr(feature = "web-codegen", ts(type = "number | null"))]
    pub current_seconds: Option<u32>,
    /// Proposed seconds since settlement, or null to turn it off.
    #[serde(with = "Option")]
    #[cfg_attr(feature = "web-codegen", ts(type = "number | null"))]
    pub period_seconds: Option<u32>,
    /// Durable clock sample in milliseconds.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub observed_at: u64,
    /// Inclusive settlement cutoff in milliseconds, if any.
    #[serde(with = "Option")]
    #[cfg_attr(feature = "web-codegen", ts(type = "number | null"))]
    pub cutoff: Option<u64>,
    /// Tasks that currently pass the age and reference checks.
    pub eligible_tasks: u32,
    /// Detail bytes for those tasks, before accounting for compact evidence.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub eligible_bytes: u64,
    /// Other sampled tasks, including recent and unfinished work.
    pub protected_tasks: u32,
    /// Bytes for those other tasks.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub protected_bytes: u64,
    /// More detail exists outside this sample.
    pub more: bool,
    /// Proof of a preview for this actor, installation, policy and proposed period.
    pub preview: String,
}

/// Change the policy after inspecting a preview. Only future collection
/// turns use the new period. Longer retention cannot restore expired detail.
#[derive(Clone, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct SetRetentionRequest {
    /// Stable actor-local request key.
    pub request_id: String,
    /// Exact destination installation.
    pub daemon_id: String,
    /// Policy generation at preview.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub expected_generation: u64,
    /// Approved seconds since settlement, or an explicit null.
    #[serde(with = "Option")]
    #[cfg_attr(feature = "web-codegen", ts(type = "number | null"))]
    pub period_seconds: Option<u32>,
    /// Why the operator approves this period.
    pub reason: String,
    /// Original proof from the preview response.
    pub preview: String,
}

// Diagnostics can identify the decision without exposing the proof or
// the operator's justification.
impl std::fmt::Debug for RetentionPreviewDto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RetentionPreviewDto")
            .field("daemon_id", &self.daemon_id)
            .field("generation", &self.generation)
            .field("period_seconds", &self.period_seconds)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for SetRetentionRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SetRetentionRequest")
            .field("daemon_id", &self.daemon_id)
            .field("expected_generation", &self.expected_generation)
            .field("period_seconds", &self.period_seconds)
            .finish_non_exhaustive()
    }
}

/// The original decision remains available after the policy changes.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "web-codegen", derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct RetentionReceipt {
    /// Original actor-local request key.
    pub request_id: String,
    /// Installation where this change took effect.
    pub daemon_id: String,
    /// Operator who approved the change.
    pub actor: String,
    /// Policy generation immediately after this change.
    #[cfg_attr(feature = "web-codegen", ts(type = "number"))]
    pub generation: u64,
    /// Earlier seconds since settlement, or null when disabled.
    #[serde(with = "Option")]
    #[cfg_attr(feature = "web-codegen", ts(type = "number | null"))]
    pub previous_seconds: Option<u32>,
    /// Approved seconds since settlement, or null when disabled.
    #[serde(with = "Option")]
    #[cfg_attr(feature = "web-codegen", ts(type = "number | null"))]
    pub period_seconds: Option<u32>,
    /// Original justification.
    pub reason: String,
}
