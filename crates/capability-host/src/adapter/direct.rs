//! Explicit request inputs, without a workflow-history lookup or an implicit filesystem source.
use crate::InvocationDataError;
use milkdrift_capability::{
    ArtifactReference, InputReference, InvocationRequest, InvocationValueReference,
};

/// A frozen direct selection derived from the exact accepted request.
/// Construction checks shape and byte ceilings; the serving owner must authorize every referenced
/// artifact against stored metadata before constructing an adapter context.
#[derive(Clone, Debug, PartialEq)]
pub struct DirectInputSelection {
    request: InvocationRequest,
    artifacts: Vec<ArtifactReference>,
    canonical: String,
}

impl DirectInputSelection {
    /// Selects only supplied inline values and exact immutable artifact references.
    ///
    /// # Errors
    /// Rejects incomplete artifact metadata, byte overflow, or inputs exceeding
    /// the allowance. Canonical encoding failures are also returned.
    pub fn new(
        request: &InvocationRequest,
        maximum_bytes: u64,
    ) -> Result<Self, InvocationDataError> {
        let mut artifacts = Vec::new();
        let mut selected = Vec::new();
        let mut bytes = 0_u64;
        for input in request.inputs() {
            let (size, fact) = match input.value() {
                InvocationValueReference::Inline { value } => {
                    let content = serde_json::to_vec(value.value())
                        .map_err(|error| rejected(&error.to_string()))?;
                    let size = u64::try_from(content.len())
                        .map_err(|_| rejected("direct input size overflow"))?;
                    (
                        size,
                        serde_json::json!({"name": input.name(), "type": "inline", "digest": blake3::hash(&content).to_hex().as_str(), "size_bytes": size}),
                    )
                }
                InvocationValueReference::Artifact { reference } => {
                    let size = reference.size_bytes().ok_or_else(|| {
                        rejected("direct artifact input requires an exact byte size")
                    })?;
                    if reference.media_type().is_none() {
                        return Err(rejected(
                            "direct artifact input requires an exact media type",
                        ));
                    }
                    if !artifacts.contains(reference) {
                        artifacts.push(reference.clone());
                    }
                    (
                        size,
                        serde_json::json!({"name": input.name(), "type": "artifact", "reference": reference}),
                    )
                }
            };
            bytes = bytes
                .checked_add(size)
                .ok_or_else(|| rejected("direct input byte accounting overflow"))?;
            if bytes > maximum_bytes {
                return Err(rejected(
                    "direct selection exceeds its input byte allowance",
                ));
            }
            selected.push(fact);
        }
        let canonical = serde_json::to_string(&serde_json::json!({
            "schema_version": 1, "origin": "direct", "policy": "explicit_inputs_only",
            "maximum_bytes": maximum_bytes, "selected_bytes": bytes, "inputs": selected
        }))
        .map_err(|error| rejected(&error.to_string()))?;
        Ok(Self {
            request: request.clone(),
            artifacts,
            canonical,
        })
    }

    /// Canonical bounded selection evidence suitable for a model's selection header.
    #[must_use]
    pub fn canonical_json(&self) -> &str {
        &self.canonical
    }

    /// Checks the immutable request facts after the serving owner scopes invocation identities.
    ///
    /// # Errors
    /// Rejects changes to the frozen capability, operation, profile, inputs or extensions.
    pub fn validate_request(&self, request: &InvocationRequest) -> Result<(), InvocationDataError> {
        if self.request.capability() != request.capability()
            || self.request.operation() != request.operation()
            || self.request.provider_profile() != request.provider_profile()
            || self.request.inputs() != request.inputs()
            || self.request.extensions() != request.extensions()
        {
            return Err(rejected("request differs from its frozen direct selection"));
        }
        Ok(())
    }

    // The host rewrites the task document. All named evidence must still match
    // the dispatch whose selection the provider will show to the model.
    pub(super) fn validate_model_turn(
        &self,
        turn: &InvocationRequest,
    ) -> Result<(), InvocationDataError> {
        use milkdrift_model::MODEL_TASK_INPUT_NAME;

        let evidence = |input: &&InputReference| input.name() != MODEL_TASK_INPUT_NAME;
        if self.request.invocation() != turn.invocation()
            || self.request.capability() != turn.capability()
            || self.request.operation() != turn.operation()
            || self.request.provider_profile() != turn.provider_profile()
            || self.request.idempotency_key() != turn.idempotency_key()
            || self.request.extensions() != turn.extensions()
            || !self
                .request
                .inputs()
                .iter()
                .any(|input| input.name() == MODEL_TASK_INPUT_NAME)
            || !turn.inputs().iter().any(|input| {
                input.name() == MODEL_TASK_INPUT_NAME
                    && matches!(input.value(), InvocationValueReference::Inline { .. })
            })
            || self
                .request
                .inputs()
                .iter()
                .filter(evidence)
                .ne(turn.inputs().iter().filter(evidence))
        {
            return Err(rejected("model turn differs from its dispatched task"));
        }
        Ok(())
    }

    pub(crate) fn require_input(&self, input: &InputReference) -> Result<(), InvocationDataError> {
        if !self.request.inputs().contains(input) {
            return Err(rejected("input is outside the frozen direct selection"));
        }
        Ok(())
    }

    /// Refuses nested or substituted references before a data-access implementation reads them.
    ///
    /// # Errors
    /// Rejects references absent from the exact accepted input set, including substituted metadata.
    pub fn require_artifact(
        &self,
        reference: &ArtifactReference,
    ) -> Result<(), InvocationDataError> {
        if !self.artifacts.contains(reference) {
            return Err(rejected("artifact is outside the frozen direct selection"));
        }
        Ok(())
    }
}

fn rejected(message: &str) -> InvocationDataError {
    InvocationDataError::Rejected(message.to_owned())
}
