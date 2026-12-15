//! Immutable artifact references, provenance and accounting shared by execution and storage.
//!
//! [ArtifactReference] binds identity, digest, media type and exact length to stored bytes.
//! [ArtifactMetadata] adds sensitivity, retention and causal evidence. [ArtifactOwner]
//! distinguishes task workflows from independent host invocations; neither implies a local
//! directory. Persistence owns publication and authorization-aware reads.
//!
//! [WorkspaceBudget] proposes bounded artifact charges for an owner to commit atomically.
//! Its existing serialized accounting envelope remains readable. Foreign provenance can retain
//! [WorkspaceValueReference] coordinates under a peer assertion, without a local workspace
//! value store, branch runtime or value-input execution path.

mod artifact;
mod budget;
mod error;
mod identity;

pub use artifact::{
    ArtifactMetadata, ArtifactOwner, ArtifactProvenance, ArtifactReference, ArtifactRetention,
    ArtifactSensitivity, CausalReference, ContentDigest, MAX_MEDIA_TYPE_BYTES, MediaType,
    RetentionDeadline, ScopeReference, WorkspaceValueReference,
};
pub use budget::{WorkspaceBudget, WorkspaceUsage};
pub use error::WorkspaceError;
pub use identity::{
    ArtifactId, CausalId, MAX_EXTENDED_ID_BYTES, MAX_STANDARD_ID_BYTES, RunId, ScopeId, ValueKey,
    ValueVersion,
};

mod candidate;
pub use candidate::{CandidateCheck, CandidateEvaluation, CandidateSubject};
