//! An assessment selects all published outputs, including separate copies
//! of the answer and accounting data. Keep every input and its provenance
//! but send identical content only once in the review prompt.
use super::{MaterializedContextPart, PROVIDER_METADATA_MEDIA, RESPONSE_MEDIA};
use milkdrift_capability::{InvocationRequest, InvocationValueReference};
use milkdrift_model::{MODEL_TASK_INPUT_NAME, ModelResponseDocument};
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeMap;

pub(super) fn link_copies(request: &InvocationRequest, parts: &mut [MaterializedContextPart]) {
    link_fields(&mut selected(request, parts));
}

pub(super) fn compact(request: &InvocationRequest, parts: &mut [MaterializedContextPart]) {
    link_accounting(&mut selected(request, parts));
}

// A format retry can include several rejected proposals. Repeating each
// invalid example as both text and parsed JSON crowds out the correction.
pub(super) fn link_proposals(request: &InvocationRequest, parts: &mut [MaterializedContextPart]) {
    for (name, media, text) in selected(request, parts) {
        if media == RESPONSE_MEDIA
            && (name == "rejected_response"
                || name
                    .strip_prefix("rejected_response_")
                    .is_some_and(|n| n.parse::<u32>().is_ok()))
        {
            link_structured(text);
        }
    }
}

fn canonical_response(text: &str) -> Option<serde_json::Value> {
    let document = ModelResponseDocument::from_json(text.as_bytes()).ok()?;
    let response = serde_json::to_value(document).ok()?;
    // Re-encoding must not change any other bytes in the document.
    (serde_json::to_string(&response).ok()? == text).then_some(response)
}

fn link_structured(text: &mut String) {
    let Some(mut response) = canonical_response(text) else {
        return;
    };
    let Some(parsed) = response
        .pointer("/response/text")
        .and_then(serde_json::Value::as_str)
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
    else {
        return;
    };
    let Some(value) = response.pointer_mut("/response/structured") else {
        return;
    };
    if ["changes", "steps"]
        .iter()
        .any(|key| parsed.get(key).is_some_and(serde_json::Value::is_array))
        && *value == parsed
    {
        *value = json!({"same_json_as":"response.text"});
        if let Ok(compact) = serde_json::to_string(&response)
            && compact.len() < text.len()
        {
            *text = compact;
        }
    }
}

fn selected<'a>(
    request: &'a InvocationRequest,
    parts: &'a mut [MaterializedContextPart],
) -> Vec<(&'a str, &'a str, &'a mut String)> {
    // Match the exact order used by load_context_parts. All inputs have
    // already been authorized, read, verified and charged in full.
    request
        .inputs()
        .iter()
        .filter(|input| input.name() != MODEL_TASK_INPUT_NAME)
        .zip(parts)
        .filter_map(|(input, part)| {
            let InvocationValueReference::Artifact { reference } = input.value() else {
                return None;
            };
            let MaterializedContextPart::Text { text, .. } = part else {
                return None;
            };
            Some((input.name(), reference.media_type()?, text))
        })
        .collect()
}

// Only numbered review inputs can supply fields for other inputs.
fn observation(name: &str) -> Option<usize> {
    let (source, output) = name.strip_prefix("source_")?.split_once('_')?;
    output.parse::<usize>().ok()?;
    source.parse().ok()
}

fn link_fields(parts: &mut [(&str, &str, &mut String)]) {
    let mut responses = BTreeMap::new();
    for &(name, media, ref text) in parts.iter() {
        if media == RESPONSE_MEDIA
            && let Some(source) = observation(name)
            && let Ok(document) = ModelResponseDocument::from_json(text.as_bytes())
        {
            responses.insert(source, (name, document));
        }
    }
    for (name, media, text) in parts {
        let Some((original, document)) = observation(name).and_then(|id| responses.get(&id)) else {
            continue;
        };
        let response = document.body();
        let field = match *media {
            "text/plain" if response.text() == text.as_str() => "text",
            PROVIDER_METADATA_MEDIA
                if serde_json::to_string(response.provider_metadata())
                    .is_ok_and(|value| value == **text) =>
            {
                "provider_metadata"
            }
            _ => continue,
        };
        let link = if field == "provider_metadata" {
            format!(
                "See input {original} at response.provider_metadata. Follow any same_field_as_input links."
            )
        } else {
            format!("Identical content in input {original} at response.{field}.")
        };
        if link.len() < text.len() {
            **text = link;
        }
    }
}

// On pressure, keep each distinct billing and token contract once. Use
// the first occurrence of each field so references never form a chain.
// The per-call reservation, digest, usage and any errors stay in place.
fn link_accounting(parts: &mut [(&str, &str, &mut String)]) {
    let mut first = BTreeMap::new();
    for (name, media, text) in parts {
        if *media != RESPONSE_MEDIA || observation(name).is_none() {
            continue;
        }
        let Some(mut response) = canonical_response(text) else {
            continue;
        };
        let Some(accounting) =
            response.pointer_mut("/response/provider_metadata/org.milkdrift~1model-accounting")
        else {
            continue;
        };
        let Some((billing, limits)) = accounting
            .get("billing")
            .zip(accounting.get("token_limits"))
        else {
            continue;
        };
        if crate::BillingTerms::deserialize(billing).is_err()
            || crate::ModelTokenLimits::deserialize(limits).is_err()
        {
            continue;
        }
        let mut changed = false;
        for field in ["billing", "token_limits"] {
            let Some(value) = accounting.get_mut(field) else {
                continue;
            };
            let Ok(encoded) = serde_json::to_string(value) else {
                continue;
            };
            let size = encoded.len();
            let original = *first.entry((field, encoded)).or_insert(*name);
            if original != *name {
                let link = json!({"same_field_as_input": original});
                if link.to_string().len() < size {
                    *value = link;
                    changed = true;
                }
            }
        }
        if changed && let Ok(compact) = serde_json::to_string(&response) {
            **text = compact;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use milkdrift_capability::{BoundedJson, ExtensionKey};
    use milkdrift_model::{FinishReason, ModelResponse, Usage};
    use serde_json::Value;

    fn document(
        answer: &str,
        metadata: BTreeMap<ExtensionKey, BoundedJson>,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let response = ModelResponse::new(
            answer.to_owned(),
            None,
            vec![],
            FinishReason::Stop,
            Usage {
                input_units: None,
                output_units: None,
                cached_input_units: None,
                cost_micros: None,
                currency: None,
            },
            metadata,
        )?;
        Ok(String::from_utf8(
            ModelResponseDocument::new(response).to_canonical_json()?,
        )?)
    }

    #[test]
    fn only_exact_copies_in_the_same_observation_are_linked()
    -> Result<(), Box<dyn std::error::Error>> {
        let answer = "Observed result ✓".repeat(12);
        let metadata = BTreeMap::from([(
            ExtensionKey::new("org.example/source")?,
            BoundedJson::new(json!({"note":answer}))?,
        )]);
        let mut info = serde_json::to_string(&metadata)?;
        let canonical = document(&answer, metadata)?;
        let mut full = canonical.clone();
        let mut exact = answer.clone();
        let mut other = answer.clone();
        let mut different = format!("{answer} ");
        let mut command = answer.clone();
        let mut malformed = "{".to_owned();
        link_fields(&mut [
            ("source_0_0", "text/plain", &mut exact),
            ("source_1_0", "text/plain", &mut other),
            ("source_0_2", PROVIDER_METADATA_MEDIA, &mut info),
            ("command_results_0", "text/plain", &mut command),
            ("source_0_3", "text/plain", &mut different),
            ("source_0_1", RESPONSE_MEDIA, &mut full),
            ("source_1_1", RESPONSE_MEDIA, &mut malformed),
        ]);
        assert_eq!(full, canonical);
        assert_eq!(other, answer);
        assert_eq!(command, answer);
        assert_eq!(different, format!("{answer} "));
        assert_eq!(
            exact,
            "Identical content in input source_0_1 at response.text."
        );
        assert_eq!(
            info,
            "See input source_0_1 at response.provider_metadata. Follow any same_field_as_input links."
        );
        Ok(())
    }

    fn accounted(
        answer: &str,
        billing: &Value,
        limits: &Value,
    ) -> Result<String, Box<dyn std::error::Error>> {
        document(
            answer,
            BTreeMap::from([(
                ExtensionKey::new("org.milkdrift/model-accounting")?,
                BoundedJson::new(json!({
                    "billing": billing, "token_limits": limits, "request_digest": answer,
                    "accounting_error": "keep this error"
                }))?,
            )]),
        )
    }

    #[test]
    fn retries_keep_original_text_and_share_only_its_exact_parsed_proposal()
    -> Result<(), Box<dyn std::error::Error>> {
        let proposal = json!({"changes":[{"kind":"revise","title":"missing identifier"}]});
        let answer = serde_json::to_string_pretty(&proposal)?;
        let mut original: Value = serde_json::from_str(&document(&answer, BTreeMap::new())?)?;
        for parsed in [proposal.clone(), json!({"changes":[{"kind":"finish"}]})] {
            *original
                .pointer_mut("/response/structured")
                .ok_or("missing structured field")? = parsed.clone();
            let mut projected = serde_json::to_string(&original)?;
            link_structured(&mut projected);
            let result: Value = serde_json::from_str(&projected)?;
            if parsed == proposal {
                assert_eq!(
                    result.pointer("/response/structured/same_json_as"),
                    Some(&json!("response.text"))
                );
                assert_eq!(result.pointer("/response/text"), Some(&json!(answer)));
            } else {
                assert_eq!(result, original);
            }
        }
        Ok(())
    }

    #[test]
    fn pressure_links_each_exact_contract_to_its_first_occurrence()
    -> Result<(), Box<dyn std::error::Error>> {
        let billing = json!({"type":"unbilled","source":"local testing on this host"});
        let other = json!({"type":"unbilled","source":"local testing on another host"});
        let limits = json!({"type":"byte_bpe","template_tokens_per_message":32,
            "template_tokens_per_request":64,"maximum_input_tokens":65536,
            "maximum_output_tokens":4096,"output_control":"max_tokens","source":"review tests"});
        let mut first = accounted("first", &billing, &limits)?;
        let mut second = accounted("second", &other, &limits)?;
        let mut last = accounted("last", &other, &limits)?;
        let mut metadata = serde_json::to_string(
            ModelResponseDocument::from_json(last.as_bytes())?
                .body()
                .provider_metadata(),
        )?;
        let mut parts = [
            ("source_0_1", RESPONSE_MEDIA, &mut first),
            ("source_1_1", RESPONSE_MEDIA, &mut second),
            ("source_2_1", RESPONSE_MEDIA, &mut last),
            ("source_2_2", PROVIDER_METADATA_MEDIA, &mut metadata),
        ];
        link_fields(&mut parts);
        link_accounting(&mut parts);
        let original = json!({"same_field_as_input":"source_0_1"});
        let later = json!({"same_field_as_input":"source_1_1"});
        assert_eq!(first, accounted("first", &billing, &limits)?);
        assert_eq!(second, accounted("second", &other, &original)?);
        assert_eq!(last, accounted("last", &later, &original)?);
        assert_eq!(
            metadata,
            "See input source_2_1 at response.provider_metadata. Follow any same_field_as_input links."
        );
        Ok(())
    }

    #[test]
    fn tiny_contracts_and_unrecognized_evidence_stay_exact()
    -> Result<(), Box<dyn std::error::Error>> {
        let short = json!({"type":"unknown"});
        let billing = json!({"type":"unbilled","source":"local testing on this host"});
        let unsupported = json!({"type":"future","source":"some other counting model"});
        let mut first = accounted("first", &billing, &short)?;
        let mut tiny = accounted("tiny", &short, &short)?;
        let mut command = first.clone();
        let mut plain = first.clone();
        let mut malformed = "{".to_owned();
        let mut future = accounted("future", &billing, &unsupported)?;
        let mut padded = format!(" {first}");
        link_accounting(&mut [
            ("source_0_1", RESPONSE_MEDIA, &mut first),
            ("source_1_1", RESPONSE_MEDIA, &mut tiny),
            ("command_results_2", RESPONSE_MEDIA, &mut command),
            ("source_3_1", "text/plain", &mut plain),
            ("source_4_1", RESPONSE_MEDIA, &mut malformed),
            ("source_5_1", RESPONSE_MEDIA, &mut future),
            ("source_6_1", RESPONSE_MEDIA, &mut padded),
        ]);
        assert_eq!(first, accounted("first", &billing, &short)?);
        assert_eq!(tiny, accounted("tiny", &short, &short)?);
        assert_eq!(command, first);
        assert_eq!(plain, first);
        assert_eq!(malformed, "{");
        assert_eq!(future, accounted("future", &billing, &unsupported)?);
        assert_eq!(padded, format!(" {first}"));
        Ok(())
    }
}
