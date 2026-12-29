//! An assessment selects all published outputs, including separate copies
//! of the answer and accounting data. Keep every input and its provenance
//! but send identical content only once in the review prompt.
use super::{MaterializedContextPart, PROVIDER_METADATA_MEDIA, RESPONSE_MEDIA};
use milkdrift_capability::{InvocationRequest, InvocationValueReference};
use milkdrift_model::{MODEL_TASK_INPUT_NAME, ModelResponseDocument};
use std::collections::BTreeMap;

pub(super) fn link_copies(request: &InvocationRequest, parts: &mut [MaterializedContextPart]) {
    // Match the exact order used by load_context_parts. All inputs have
    // already been authorized, read, verified and charged in full.
    let mut selected = request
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
        .collect::<Vec<_>>();
    link_fields(&mut selected);
}

// Only the numbered sibling outputs of one observation may refer to each
// other. A new naming convention simply keeps the full content.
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
        let link = format!("Identical content in input {original} at response.{field}.");
        if link.len() < text.len() {
            **text = link;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use milkdrift_capability::{BoundedJson, ExtensionKey};
    use milkdrift_model::{FinishReason, ModelResponse, Usage};

    #[test]
    fn only_exact_copies_in_the_same_observation_are_linked()
    -> Result<(), Box<dyn std::error::Error>> {
        let answer = "Observed result ✓".repeat(12);
        let metadata = BTreeMap::from([(
            ExtensionKey::new("org.example/source")?,
            BoundedJson::new(serde_json::json!({"note":answer}))?,
        )]);
        let mut info = serde_json::to_string(&metadata)?;
        let response = ModelResponse::new(
            answer.clone(),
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
        let canonical =
            String::from_utf8(ModelResponseDocument::new(response).to_canonical_json()?)?;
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
            "Identical content in input source_0_1 at response.provider_metadata."
        );
        Ok(())
    }
}
