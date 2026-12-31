//! Spend the endpoint's available input on selected evidence and recent
//! tool results. Only the final encoded body is reserved and sent.
use super::{
    AdapterError, AdapterInvocation, ContentPart, EndpointProfile, HttpError,
    InvocationAdmissionEnvelope, InvocationRequest, InvocationValueReference,
    MODEL_TASK_INPUT_NAME, MaterializedContextPart, ModelTaskRequest, ProviderProtocol, review,
    tool_history,
};
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) fn encode(
    profile: &EndpointProfile,
    invocation: &AdapterInvocation<'_>,
    task: &ModelTaskRequest,
    parts: &mut [MaterializedContextPart],
    render: impl Fn(&[MaterializedContextPart]) -> Result<Value, HttpError>,
) -> Result<(Vec<u8>, InvocationAdmissionEnvelope), AdapterError> {
    let request = invocation.request();
    let assessment = task
        .structured_output()
        .is_some_and(|output| output.name() == "milkdrift_assessment");
    if assessment {
        review::link_copies(request, parts);
    } else if task
        .structured_output()
        .is_some_and(|output| matches!(output.name(), "milkdrift_task_batch" | "milkdrift_plan"))
    {
        review::link_proposals(request, parts);
    }
    let build = |parts: &[MaterializedContextPart]| {
        render(parts).map_err(|error| AdapterError::rejected(error.to_string()))
    };
    let mut wire = build(parts)?;
    // Both mappings keep message count stable when linking text or
    // shortening a tool result. Count after joining the initial user turn.
    let count = wire
        .get("messages")
        .and_then(Value::as_array)
        .ok_or_else(|| AdapterError::rejected("model request lacks messages"))?
        .len();
    let budget = profile
        .request_byte_budget(count)
        .map_err(AdapterError::rejected)?;
    let budget = usize::try_from(budget).unwrap_or(usize::MAX);
    let mut bytes = encoded(&wire)?;
    // Rendering a task image would read its artifact again. Only re-render
    // text requests from the already checked and charged bytes.
    if bytes.len() > budget
        && parts.len() > 1
        && !task
            .messages()
            .iter()
            .flat_map(|message| message.parts())
            .any(|part| matches!(part, ContentPart::Image { .. }))
    {
        if assessment {
            review::compact(request, parts);
        } else {
            link_identical(request, parts);
        }
        wire = build(parts)?;
        bytes = encoded(&wire)?;
    }
    if bytes.len() > budget
        && matches!(
            profile.protocol(),
            ProviderProtocol::OpenAiCompatible { .. }
        )
        && invocation
            .context()
            .is_some_and(|context| context.workflow().is_some())
        && super::is_tool_loop(request)
    {
        tool_history::fit(&mut wire, bytes.len() - budget)?;
        bytes = encoded(&wire)?;
    }
    if bytes.len() > budget {
        let limit = if budget as u64 == profile.limits().max_request_bytes {
            "endpoint request-body bound"
        } else {
            "input token contract after template overhead"
        };
        return Err(AdapterError::rejected(format!(
            "The required context needs {} encoded bytes. The {limit} allows {budget}. Narrow the selected inputs, split the task or choose a model with a larger input allowance.",
            bytes.len()
        )));
    }
    let envelope = profile
        .prepared_envelope(&wire, &bytes)
        .map_err(AdapterError::rejected)?;
    Ok((bytes, envelope))
}

fn encoded(wire: &Value) -> Result<Vec<u8>, AdapterError> {
    serde_json::to_vec(wire).map_err(|_| AdapterError::rejected("model request encoding failed"))
}

// Two bindings can select the same bytes under different names. Compare
// the verified contents and media type, leaving each original label and
// the complete system selection in place. Never use a link as a source.
fn link_identical(request: &InvocationRequest, parts: &mut [MaterializedContextPart]) {
    let mut originals = BTreeMap::new();
    for (input, part) in request
        .inputs()
        .iter()
        .filter(|input| input.name() != MODEL_TASK_INPUT_NAME)
        .zip(parts)
    {
        let InvocationValueReference::Artifact { reference } = input.value() else {
            continue;
        };
        let MaterializedContextPart::Text { text, .. } = part else {
            continue;
        };
        let key = (reference.media_type(), reference.digest());
        if let Some(&(name, original)) = originals.get(&key) {
            let link = format!("Identical content in input {name}.");
            if link.len() < text.len() && original == text.as_str() {
                *text = link;
            }
        } else {
            originals.insert(key, (input.name(), text.as_str()));
        }
    }
}
