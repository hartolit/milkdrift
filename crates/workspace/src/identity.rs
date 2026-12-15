use std::{fmt, str::FromStr};

use serde::Serialize;

use crate::WorkspaceError;

/// Maximum bytes in run/scope/structured-work identity components.
pub const MAX_STANDARD_ID_BYTES: usize = 128;
/// Maximum bytes in value, artifact, and external-causal identity components.
pub const MAX_EXTENDED_ID_BYTES: usize = 192;

fn validate_identity(
    value: &str,
    type_name: &'static str,
    maximum_bytes: usize,
) -> Result<(), WorkspaceError> {
    if value.is_empty() || value.len() > maximum_bytes {
        return Err(WorkspaceError::InvalidIdentity {
            type_name,
            reason: format!("length must be between 1 and {maximum_bytes} bytes"),
        });
    }
    if !value.is_ascii() {
        return Err(WorkspaceError::InvalidIdentity {
            type_name,
            reason: "must contain ASCII characters only".to_owned(),
        });
    }
    if !value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        || !value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':' | b'/')
        })
    {
        return Err(WorkspaceError::InvalidIdentity {
            type_name,
            reason: "must start with an alphanumeric character and use only alphanumerics, '-', '_', '.', ':', or '/'"
                .to_owned(),
        });
    }
    Ok(())
}

macro_rules! identity_type {
    ($(#[$meta:meta])* $name:ident, $maximum:expr) => {
        milkdrift_contracts::validated_string_type! {
            $(#[$meta])*
            pub struct $name;
            error = WorkspaceError;
            validate = |value, kind| validate_identity(value, kind, $maximum);
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        impl FromStr for $name {
            type Err = WorkspaceError;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::new(value)
            }
        }

        impl TryFrom<String> for $name {
            type Error = WorkspaceError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

    };
}

identity_type!(
    /// Stable identity of one durable run aggregate.
    RunId,
    MAX_STANDARD_ID_BYTES
);
identity_type!(
    /// Stable identity of one workspace scope within a run.
    ScopeId,
    MAX_STANDARD_ID_BYTES
);
identity_type!(
    /// Exact value key retained in foreign artifact provenance.
    ValueKey,
    MAX_EXTENDED_ID_BYTES
);
identity_type!(
    /// Stable logical identity of an artifact metadata record.
    ArtifactId,
    MAX_EXTENDED_ID_BYTES
);
identity_type!(
    /// Bounded opaque identity for an external causal source.
    CausalId,
    MAX_EXTENDED_ID_BYTES
);

/// Nonzero value version retained in foreign artifact provenance.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct ValueVersion(u64);

impl ValueVersion {
    /// First valid version of a value stream.
    pub const FIRST: Self = Self(1);

    /// Constructs a non-zero value version.
    ///
    /// # Errors
    /// Rejects zero because a new stream begins at version one.
    pub fn new(value: u64) -> Result<Self, WorkspaceError> {
        if value == 0 {
            return Err(WorkspaceError::InvalidValue(
                "value version must be greater than zero".to_owned(),
            ));
        }
        Ok(Self(value))
    }

    /// Returns the numeric version.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

milkdrift_contracts::deserialize_via!(ValueVersion, u64, |value| Self::new(value));

impl fmt::Display for ValueVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}
