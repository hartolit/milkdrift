//! Safe task connector choices from this endpoint's model and publication contract.

use std::collections::BTreeMap;

use milkdrift_capability::OperationId;
use milkdrift_capability_host::{TaskAuthoringContract, TaskAuthoringPort};
use milkdrift_model::MODEL_GENERATE_OPERATION;

use super::{RESPONSE_MEDIA, STRUCTURED_MEDIA};
use crate::{EndpointProfile, ModelFeature};

pub(super) fn contract(profile: &EndpointProfile) -> BTreeMap<OperationId, TaskAuthoringContract> {
    let max_bytes = profile.limits().max_response_bytes;
    let outputs = [
        ("model_response", "Complete response", true, RESPONSE_MEDIA),
        (
            "final_text",
            "Answer text (when returned)",
            false,
            "text/plain",
        ),
        (
            "structured_output",
            "Structured response (when returned)",
            false,
            STRUCTURED_MEDIA,
        ),
    ]
    .into_iter()
    .map(|(name, label, required, media_type)| TaskAuthoringPort {
        name: name.into(),
        label: label.into(),
        required,
        accepts_artifacts: true,
        media_type: Some(media_type.into()),
        max_bytes,
    })
    .collect();
    let Ok(operation) = OperationId::new(MODEL_GENERATE_OPERATION) else {
        return BTreeMap::new();
    };
    BTreeMap::from([(
        operation,
        TaskAuthoringContract {
            label: profile.model().into(),
            inputs: Vec::new(),
            allows_additional_inputs: true,
            supports_actions: profile.features().contains(&ModelFeature::StructuredOutput),
            supports_tools: profile.features().contains(&ModelFeature::Tools),
            supports_file_tools: false,
            outputs,
            default_output: Some("model_response".into()),
        },
    )])
}
