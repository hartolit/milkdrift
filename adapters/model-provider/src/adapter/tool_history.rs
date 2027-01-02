//! The host has already retained the exact process results before asking
//! for another turn. Keep the latest round in full and spend less space
//! repeating earlier output when its immutable reference can stand in for it.
use milkdrift_capability::{ArtifactReference, InvocationFailure};
use milkdrift_capability_host::AdapterError;
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) fn fit(wire: &mut Value, mut excess_bytes: usize) -> Result<(), AdapterError> {
    let Some(messages) = wire.get_mut("messages").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    let Some(latest) = messages.iter().rposition(|m| {
        m.get("role").and_then(Value::as_str) == Some("assistant")
            && m.get("tool_calls").is_some_and(Value::is_array)
    }) else {
        return Ok(());
    };
    let (older, _) = messages.split_at_mut(latest);
    // Keep diagnostics for as long as possible. IDs can be reused across
    // rounds, so only pair results within the turn that requested them.
    for status in ["success", "failure"] {
        for round in
            older.chunk_by_mut(|_, next| next.get("role").and_then(Value::as_str) == Some("tool"))
        {
            let Some((assistant, replies)) = round.split_first_mut() else {
                continue;
            };
            let Some(calls) = assistant.get("tool_calls").and_then(Value::as_array) else {
                continue;
            };
            if assistant.get("role").and_then(Value::as_str) != Some("assistant")
                || calls.len() != replies.len()
                || calls.iter().zip(replies.iter()).any(|(call, reply)| {
                    !call.get("id").is_some_and(Value::is_string)
                        || call.get("id") != reply.get("tool_call_id")
                })
            {
                continue;
            }
            for (call, reply) in calls.iter().zip(replies) {
                if excess_bytes == 0 {
                    return Ok(());
                }
                if process_call(call)
                    && let Some(Value::String(content)) = reply.get_mut("content")
                {
                    omit_echoes(content, status, &mut excess_bytes)
                        .map_err(|_| AdapterError::rejected("process history encoding failed"))?;
                }
            }
        }
    }
    Ok(())
}

fn process_call(call: &Value) -> bool {
    let Some(name) = call.pointer("/function/name").and_then(Value::as_str) else {
        return false;
    };
    call.get("type").and_then(Value::as_str) == Some("function")
        && name
            .strip_prefix("process_")
            .and_then(|index| index.parse::<u32>().ok())
            .is_some_and(|index| name == format!("process_{index}"))
        && call
            .pointer("/function/arguments")
            .and_then(Value::as_str)
            .and_then(|args| serde_json::from_str::<Value>(args).ok())
            .is_some_and(|v| {
                v.get("inputs").is_some_and(Value::is_object)
                    && v.as_object().is_some_and(|m| m.len() == 1)
            })
}

fn omit_echoes(content: &mut String, status: &str, excess: &mut usize) -> serde_json::Result<()> {
    let Ok(mut feedback) = serde_json::from_str::<Value>(content) else {
        return Ok(());
    };
    if feedback.get("status").and_then(Value::as_str) != Some(status)
        || feedback
            .as_object()
            .is_none_or(|fields| match fields.get("remaining_calls") {
                None => fields.len() != 3,
                Some(count) => {
                    fields.len() != 4
                        || count.as_u64().and_then(|n| u32::try_from(n).ok()).is_none()
                }
            })
        || feedback.get("failure").is_none_or(|failure| match status {
            "success" => !failure.is_null(),
            _ => InvocationFailure::deserialize(failure).is_err(),
        })
        || serde_json::to_string(&feedback)? != *content
    {
        return Ok(());
    }
    let Some(outputs) = feedback.get_mut("outputs").and_then(Value::as_object_mut) else {
        return Ok(());
    };
    let initial = *excess;
    for output in outputs.values_mut() {
        if *excess == 0 {
            break;
        }
        let (Some(text), Some(source)) = (
            output.get("text").and_then(Value::as_str),
            output.get("reference"),
        ) else {
            continue;
        };
        let Ok(reference) = ArtifactReference::deserialize(source) else {
            continue;
        };
        if output.as_object().is_none_or(|fields| fields.len() != 2)
            || reference.size_bytes() != u64::try_from(text.len()).ok()
            || reference.digest() != blake3::hash(text.as_bytes()).to_hex().as_str()
        {
            continue;
        }
        let compact = json!({"reference":source,"omitted_bytes":text.len()});
        // The tool reply is itself JSON inside a JSON string. Count both
        // layers of escaping so quotes and newlines spend their actual bytes.
        let encoded =
            |part: &Value| serde_json::to_vec(&serde_json::to_string(part)?).map(|v| v.len());
        let saving = encoded(output)?.saturating_sub(encoded(&compact)?);
        if saving > 0 {
            *output = compact;
            *excess = excess.saturating_sub(saving);
        }
    }
    if *excess < initial {
        *content = serde_json::to_string(&feedback)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
