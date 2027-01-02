//! The host retains the original calls and process results. Shorten only
//! the provider's copy, keeping the latest round available for the next turn.
use milkdrift_capability::{ArtifactReference, InvocationFailure};
use milkdrift_capability_host::AdapterError;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub(super) fn fit(wire: &mut Value, excess_bytes: usize) -> Result<(), AdapterError> {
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
    reduce(older, excess_bytes)
        .map_err(|_| AdapterError::rejected("process history encoding failed"))
}

fn reduce(older: &mut [Value], mut excess: usize) -> serde_json::Result<()> {
    let mut failures = Vec::new();
    let mut commands = Vec::new();
    for round in
        older.chunk_by_mut(|_, next| next.get("role").and_then(Value::as_str) == Some("tool"))
    {
        let Some((assistant, replies)) = round.split_first_mut() else {
            continue;
        };
        if assistant.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let Some(calls) = assistant
            .get_mut("tool_calls")
            .and_then(Value::as_array_mut)
        else {
            continue;
        };
        // IDs may repeat across turns. Require one ordered match per call
        // within this turn before using any of its results.
        let mut ids = BTreeSet::new();
        if calls.len() != replies.len()
            || calls.iter().zip(replies.iter()).any(|(call, reply)| {
                call.get("id")
                    .and_then(Value::as_str)
                    .is_none_or(|id| id.is_empty() || !ids.insert(id))
                    || call.get("id") != reply.get("tool_call_id")
            })
        {
            continue;
        }
        for (call, reply) in calls.iter_mut().zip(replies) {
            if excess == 0 {
                return Ok(());
            }
            let (Some(arguments), Some(Value::String(content))) =
                (process_arguments(call), reply.get_mut("content"))
            else {
                continue;
            };
            let Some(feedback) = process_feedback(content) else {
                continue;
            };
            if feedback.get("status").and_then(Value::as_str) == Some("failure") {
                failures.push((content, feedback));
            } else if omit_echoes(content, feedback, &mut excess)? {
                commands.push(arguments);
            }
        }
    }
    for (content, feedback) in failures {
        if excess == 0 {
            return Ok(());
        }
        omit_echoes(content, feedback, &mut excess)?;
    }
    // Keep commands until even the older output reductions fall short.
    // This marker must not be a valid argument object for either tool.
    for arguments in commands {
        if excess == 0 {
            break;
        }
        let marker = json!({
            "omitted_argument_bytes": arguments.len(),
            "blake3": blake3::hash(arguments.as_bytes()).to_hex().as_str(),
        })
        .to_string();
        let saving = serde_json::to_vec(arguments)?
            .len()
            .saturating_sub(serde_json::to_vec(&marker)?.len());
        if saving > 0 {
            *arguments = marker;
            excess = excess.saturating_sub(saving);
        }
    }
    Ok(())
}

fn process_arguments(call: &mut Value) -> Option<&mut String> {
    let name = call.pointer("/function/name")?.as_str()?;
    let (kind, index) = name.split_once('_')?;
    if call.get("type")?.as_str()? != "function" || index.parse::<u32>().ok()?.to_string() != index
    {
        return None;
    }
    let arguments = call.pointer("/function/arguments")?.as_str()?;
    let value = serde_json::from_str::<Value>(arguments).ok()?;
    // Compare the canonical encoding, including every escape. Comparing
    // parsed values alone would accept duplicate fields in the source.
    if value.as_object()?.len() != 1 || serde_json::to_string(&value).ok()? != arguments {
        return None;
    }
    match kind {
        "process" => {
            value.get("inputs")?.as_object()?;
        }
        "build" => {
            let argv = value.get("argv")?.as_array()?;
            if !argv.first()?.as_str()?.starts_with('/')
                || !argv
                    .iter()
                    .all(|arg| arg.as_str().is_some_and(|s| !s.contains('\0')))
            {
                return None;
            }
        }
        _ => return None,
    }
    match call.pointer_mut("/function/arguments")? {
        Value::String(value) => Some(value),
        _ => None,
    }
}

fn process_feedback(content: &str) -> Option<Value> {
    let feedback = serde_json::from_str::<Value>(content).ok()?;
    let status = feedback.get("status")?.as_str()?;
    if feedback
        .as_object()
        .is_none_or(|fields| match fields.get("remaining_calls") {
            None => fields.len() != 3,
            Some(count) => {
                fields.len() != 4 || count.as_u64().and_then(|n| u32::try_from(n).ok()).is_none()
            }
        })
        || feedback.get("failure").is_none_or(|failure| match status {
            "success" => !failure.is_null(),
            "failure" => InvocationFailure::deserialize(failure).is_err(),
            _ => true,
        })
        || serde_json::to_string(&feedback).ok()? != content
    {
        return None;
    }
    Some(feedback)
}

// Only a complete set of verified echoes qualifies a successful command
// for argument omission. A partial set can still save verified output bytes.
fn omit_echoes(
    content: &mut String,
    mut feedback: Value,
    excess: &mut usize,
) -> serde_json::Result<bool> {
    let Some(outputs) = feedback.get_mut("outputs").and_then(Value::as_object_mut) else {
        return Ok(false);
    };
    let initial = *excess;
    let mut verified = !outputs.is_empty();
    for output in outputs.values_mut() {
        if *excess == 0 {
            break;
        }
        let Some(compact) = verified_reference(output) else {
            verified = false;
            continue;
        };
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
    Ok(verified)
}

fn verified_reference(output: &Value) -> Option<Value> {
    let text = output.get("text")?.as_str()?;
    let source = output.get("reference")?;
    let reference = ArtifactReference::deserialize(source).ok()?;
    if output.as_object()?.len() != 2
        || reference.size_bytes() != Some(u64::try_from(text.len()).ok()?)
        || reference.digest() != blake3::hash(text.as_bytes()).to_hex().as_str()
    {
        return None;
    }
    Some(json!({"reference":source,"omitted_bytes":text.len()}))
}

#[cfg(test)]
mod tests;
