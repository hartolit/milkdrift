#![deny(clippy::arithmetic_side_effects)]

use serde::{Deserialize, Serialize};

use crate::{ArtifactMetadata, ArtifactReference, WorkspaceError};

/// Limits for one durable artifact-accounting domain.
///
/// Each first admission charges an artifact and its exact bytes. Persistence de-duplicates
/// later references and commits proposed usage with the corresponding artifact change.
/// Calculating usage here does not reserve capacity against concurrent callers.
///
/// The serialized envelope retains prior value allowances for exact supported-store reads.
/// New budgets disable those allowances; there is no value-admission operation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceBudget {
    max_value_versions: u64,
    max_inline_bytes_per_value: u64,
    max_total_inline_bytes: u64,
    max_artifacts: u64,
    max_bytes_per_artifact: u64,
    max_total_artifact_bytes: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkspaceBudgetWire {
    max_value_versions: u64,
    max_inline_bytes_per_value: u64,
    max_total_inline_bytes: u64,
    max_artifacts: u64,
    max_bytes_per_artifact: u64,
    max_total_artifact_bytes: u64,
}

milkdrift_contracts::deserialize_via!(WorkspaceBudget, WorkspaceBudgetWire, |wire| Self::new(
    wire.max_artifacts,
    wire.max_bytes_per_artifact,
    wire.max_total_artifact_bytes,
)
.and_then(|mut budget| {
    if wire.max_inline_bytes_per_value > wire.max_total_inline_bytes {
        return Err(WorkspaceError::InvalidBudget(
            "per-value inline bytes cannot exceed total inline bytes".to_owned(),
        ));
    }
    budget.max_value_versions = wire.max_value_versions;
    budget.max_inline_bytes_per_value = wire.max_inline_bytes_per_value;
    budget.max_total_inline_bytes = wire.max_total_inline_bytes;
    Ok(budget)
}));

impl WorkspaceBudget {
    /// Constructs artifact limits with retired value allowances disabled.
    ///
    /// # Errors
    /// Rejects a per-artifact byte limit greater than its aggregate limit.
    pub fn new(
        max_artifacts: u64,
        max_bytes_per_artifact: u64,
        max_total_artifact_bytes: u64,
    ) -> Result<Self, WorkspaceError> {
        if max_bytes_per_artifact > max_total_artifact_bytes {
            return Err(WorkspaceError::InvalidBudget(
                "per-artifact bytes cannot exceed total artifact bytes".to_owned(),
            ));
        }
        Ok(Self {
            max_value_versions: 0,
            max_inline_bytes_per_value: 0,
            max_total_inline_bytes: 0,
            max_artifacts,
            max_bytes_per_artifact,
            max_total_artifact_bytes,
        })
    }

    /// Returns the maximum number of artifact metadata records.
    #[must_use]
    pub const fn max_artifacts(&self) -> u64 {
        self.max_artifacts
    }

    /// Returns the maximum exact size of one artifact.
    #[must_use]
    pub const fn max_bytes_per_artifact(&self) -> u64 {
        self.max_bytes_per_artifact
    }

    /// Returns the aggregate maximum bytes of admitted artifacts.
    #[must_use]
    pub const fn max_total_artifact_bytes(&self) -> u64 {
        self.max_total_artifact_bytes
    }

    /// Validates persisted/projected usage against this budget.
    ///
    /// # Errors
    /// Reports the first count or aggregate byte total above its inclusive limit.
    pub fn validate_usage(&self, usage: &WorkspaceUsage) -> Result<(), WorkspaceError> {
        enforce(
            "value versions",
            self.max_value_versions,
            usage.value_versions,
        )?;
        enforce(
            "total inline bytes",
            self.max_total_inline_bytes,
            usage.inline_bytes,
        )?;
        enforce("artifacts", self.max_artifacts, usage.artifacts)?;
        enforce(
            "total artifact bytes",
            self.max_total_artifact_bytes,
            usage.artifact_bytes,
        )
    }

    /// Computes usage after admitting one artifact metadata/content publication.
    ///
    /// # Errors
    /// Propagates the usage, byte/count limit or overflow refusal from
    /// [`Self::admit_artifact_reference`].
    pub fn admit_artifact(
        &self,
        usage: &WorkspaceUsage,
        artifact: &ArtifactMetadata,
    ) -> Result<WorkspaceUsage, WorkspaceError> {
        self.admit_artifact_reference(usage, artifact.reference())
    }

    /// Computes usage after this budget domain first references one already
    /// committed artifact. Repeated references to the same exact artifact must
    /// be de-duplicated by the owning persistence transaction before this call.
    ///
    /// # Errors
    /// Rejects invalid existing usage, accounting overflow, an oversized artifact,
    /// or admission exceeding the artifact count or aggregate byte limit.
    pub fn admit_artifact_reference(
        &self,
        usage: &WorkspaceUsage,
        artifact: &ArtifactReference,
    ) -> Result<WorkspaceUsage, WorkspaceError> {
        self.validate_usage(usage)?;
        let size = artifact.size_bytes();
        enforce("bytes per artifact", self.max_bytes_per_artifact, size)?;
        let artifacts = checked_add(usage.artifacts, 1, "artifact count")?;
        let artifact_bytes = checked_add(usage.artifact_bytes, size, "artifact bytes")?;
        enforce("artifacts", self.max_artifacts, artifacts)?;
        enforce(
            "total artifact bytes",
            self.max_total_artifact_bytes,
            artifact_bytes,
        )?;
        Ok(WorkspaceUsage {
            artifacts,
            artifact_bytes,
            ..*usage
        })
    }
}

/// Accounted artifact usage, including retained counters from the supported storage envelope.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceUsage {
    value_versions: u64,
    inline_bytes: u64,
    artifacts: u64,
    artifact_bytes: u64,
}

impl WorkspaceUsage {
    /// Empty usage for a newly created artifact-accounting domain.
    pub const EMPTY: Self = Self {
        value_versions: 0,
        inline_bytes: 0,
        artifacts: 0,
        artifact_bytes: 0,
    };

    /// Constructs projected usage from durable facts.
    #[must_use]
    pub const fn new(artifacts: u64, artifact_bytes: u64) -> Self {
        Self {
            value_versions: 0,
            inline_bytes: 0,
            artifacts,
            artifact_bytes,
        }
    }

    /// Whether this usage includes every recorded dimension of an earlier charge.
    ///
    /// Storage uses this to validate replay against retained accounting, including
    /// historical counters that current artifact operations do not advance.
    #[must_use]
    pub const fn covers(self, earlier: Self) -> bool {
        self.value_versions >= earlier.value_versions
            && self.inline_bytes >= earlier.inline_bytes
            && self.artifacts >= earlier.artifacts
            && self.artifact_bytes >= earlier.artifact_bytes
    }

    /// Returns the number of admitted artifact records.
    #[must_use]
    pub const fn artifacts(self) -> u64 {
        self.artifacts
    }

    /// Returns aggregate exact artifact bytes.
    #[must_use]
    pub const fn artifact_bytes(self) -> u64 {
        self.artifact_bytes
    }
}

fn enforce(resource: &'static str, limit: u64, attempted: u64) -> Result<(), WorkspaceError> {
    if attempted > limit {
        return Err(WorkspaceError::BudgetExceeded {
            resource,
            limit,
            attempted,
        });
    }
    Ok(())
}

fn checked_add(left: u64, right: u64, resource: &'static str) -> Result<u64, WorkspaceError> {
    left.checked_add(right)
        .ok_or(WorkspaceError::AccountingOverflow(resource))
}
