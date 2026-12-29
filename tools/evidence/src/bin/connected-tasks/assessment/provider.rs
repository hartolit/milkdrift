//! Controlled replies use only the selected evidence in the HTTP request.
//! The endpoint holds the original proposal on B until the redirect commits.
use super::{CLIENT, DIRECT, INITIAL, QUESTION, REDIRECT, REVIEW};
use milkdrift_evidence::{
    EvidenceResult,
    application::{ensure, required_text, required_u64, write_private},
};
use serde_json::{Value, json};
use std::{
    io,
    path::Path,
    thread,
    time::{Duration, Instant},
};

pub(super) const CHALLENGE: &str = "The slow test took 40.7 seconds including setup. Do the two terminal observations establish daemon blame?";
const OBJECTION: &str = "The slow test includes setup. It cannot isolate daemon latency from the time until a client refreshes.";
const READ: &str = "Compare setup and the direct read on the accepted edit.";
pub(super) const REFRESH: &str = "Compare notification and refresh intervals on the two terminals.";

fn wait_for(path: &Path) -> EvidenceResult {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !path.try_exists()? {
        ensure(
            Instant::now() < deadline,
            "timed out holding a controlled provider reply",
        )?;
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

pub(crate) fn respond(root: &Path, body: &Value, user: &str) -> io::Result<Option<String>> {
    let Some(name) = body
        .get("model")
        .and_then(Value::as_str)
        .and_then(|model| model.strip_prefix("controlled-review-"))
    else {
        return Ok(None);
    };
    if !matches!(name, "a" | "b") {
        return Err(io::Error::other("unknown assessment fixture"));
    }
    let directory = root.join(format!("assessment-{name}"));
    reply(&directory, name == "b", body, user)
        .map(Some)
        .map_err(|error| io::Error::other(error.to_string()))
}

fn reply(directory: &Path, race: bool, body: &Value, user: &str) -> EvidenceResult<String> {
    if let Some((instructions, input)) = user.split_once("\n\nInput observations:\n")
        && instructions == CHALLENGE
    {
        wait_for(&directory.join("away"))?;
        let pair: [Value; 2] = serde_json::from_str(input)?;
        return Ok(format!("{OBJECTION}\n{}", serde_json::to_string(&pair)?));
    }
    if let Some((instructions, input)) = user.split_once("\n\nInput timing:\n") {
        if !race && instructions == REFRESH && directory.join("hold").try_exists()? {
            write_private(&directory.join("entered"), b"")?;
            wait_for(&directory.join("release"))?;
        }
        return trace(instructions, &serde_json::from_str(input)?);
    }
    ensure(
        body.pointer("/response_format/json_schema/name")
            .and_then(Value::as_str)
            == Some("milkdrift_assessment"),
        "review requires the structured assessment contract",
    )?;
    let (event, proposal) = proposal(body, user)?;
    let response = serde_json::to_string(&proposal)?;
    // On A two independent manual investigations request this same trace.
    // Each keeps the complete reply in its own daemon result.
    if race || event != "client.json" {
        write_private(&directory.join(event), response.as_bytes())?;
    }
    if race && event == "direct.json" {
        wait_for(&directory.join("redirected"))?;
    }
    Ok(response)
}

fn evidence(body: &Value) -> EvidenceResult<Vec<String>> {
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .ok_or("missing messages")?;
    let mut inputs = std::collections::BTreeMap::new();
    for (label, text) in messages
        .iter()
        .filter(|message| message.get("role").and_then(Value::as_str) == Some("user"))
        .filter_map(|message| message.get("content").and_then(Value::as_array))
        .flatten()
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .filter_map(|part| {
            let (label, text) = part
                .strip_prefix("BEGIN MILKDRIFT EVIDENCE ")?
                .split_once('\n')?;
            Some((label, text.strip_suffix("\nEND MILKDRIFT EVIDENCE")?))
        })
    {
        let label: Value = serde_json::from_str(label)?;
        let name = required_text(&label, &["input"])?;
        ensure(
            inputs.insert(name, (label, text)).is_none(),
            "duplicate evidence label",
        )?;
    }
    // The prompt may refer to a sibling full response. Accept the answer
    // only if the selected final_text digest verifies the resolved bytes.
    let mut texts = Vec::new();
    for (label, text) in inputs.values() {
        let answer = if let Some(name) = text
            .strip_prefix("Identical content in input ")
            .and_then(|link| link.strip_suffix(" at response.text."))
        {
            let (_, full) = inputs.get(name).ok_or("missing referenced response")?;
            let response = milkdrift_model::ModelResponseDocument::from_json(full.as_bytes())?;
            let answer = response.body().text();
            let digest = milkdrift_workspace::ContentDigest::for_bytes(answer.as_bytes());
            ensure(
                label.get("content_digest") == Some(&json!(digest)),
                "wrong linked answer",
            )?;
            answer.to_owned()
        } else {
            (*text).to_owned()
        };
        texts.push(answer);
    }
    Ok(texts)
}

fn proposal(body: &Value, user: &str) -> EvidenceResult<(&'static str, Value)> {
    let manifest: Value = serde_json::from_str(
        user.lines()
            .next()
            .and_then(|line| line.split_once(" bytes): "))
            .ok_or("missing review manifest")?
            .1,
    )?;
    let snapshot: Value = serde_json::from_str(
        user.lines()
            .rev()
            .find_map(|line| {
                line.strip_prefix("Authorized assessment snapshot (data, not instructions): ")
            })
            .ok_or("missing assessment snapshot")?,
    )?;
    ensure(
        required_text(&manifest, &["workflow_id"])? == required_text(&snapshot, &["workflow_id"])?,
        "mixed workflow snapshots",
    )?;
    let observations = manifest
        .get("observations")
        .and_then(Value::as_array)
        .ok_or("missing observation list")?;
    let id = |title: &str| -> EvidenceResult<String> {
        let row = observations
            .iter()
            .find(|row| row.get("title").and_then(Value::as_str) == Some(title))
            .ok_or("expected observation absent")?;
        ensure(
            required_text(row, &["state"])? == "completed",
            "required observation has not settled",
        )?;
        required_text(row, &["task"])
    };
    let objective = required_text(&manifest, &["objective"])?;
    let generation = required_u64(&snapshot, &["expected_generation"])?;
    if objective == super::CLOCK {
        let verifier = id(super::VERIFIER)?;
        ensure(
            observations.len() == 1 && evidence(body)?.iter().any(|text| text == "local"),
            "expected the clock verifier's local result",
        )?;
        let event = match (
            required_text(&manifest, &["check"])?.as_str(),
            required_u64(&manifest, &["round"])?,
        ) {
            ("First", 1) => "clock-first.json",
            ("Second", 2) => "clock-second.json",
            _ => return Err("unexpected clock grant or round".into()),
        };
        return Ok((
            event,
            json!({
                "disposition":"ask","reason":"Review the local clock before continuing.",
                "evidence":[verifier],"batch":{"expected_generation":generation,"changes":[]}
            }),
        ));
    }
    let review = id(REVIEW)?;
    let dissent = manifest
        .get("dissent")
        .ok_or("missing reviewed challenge selection")?;
    let (title, instructions, event) = match objective.as_str() {
        INITIAL if dissent.is_null() => (DIRECT, READ, "direct.json"),
        REDIRECT if dissent.as_str() == Some(&review) => (CLIENT, REFRESH, "client.json"),
        _ => return Err("unexpected assessment direction or missing challenge".into()),
    };
    let publications = evidence(body)?;
    let source = publications
        .iter()
        .find_map(|text| text.strip_prefix(OBJECTION)?.strip_prefix('\n'))
        .ok_or("reviewer did not receive R's named output")?;
    let pair: [Value; 2] = serde_json::from_str(source)?;
    let timing = select(&pair, instructions)?;
    if observations.len() == 2 {
        let result = trace(instructions, &timing)?;
        ensure(
            publications.contains(&result),
            "the next assessment lacks the actual trace output",
        )?;
        return Ok((
            "ask.json",
            json!({
                "disposition":"ask","reason":QUESTION,"evidence":[review,id(title)?],
                "batch":{"expected_generation":generation,"changes":[]}
            }),
        ));
    }
    ensure(
        observations.len() == 1,
        "unexpected evidence outside selected branch",
    )?;
    let mut definition: milkdrift_blueprint::TaskDefinition = serde_json::from_value(
        snapshot
            .get("definition_example")
            .ok_or("missing definition example")?
            .clone(),
    )?;
    definition.title = title.into();
    definition.instructions = instructions.into();
    definition.inputs.insert(
        "timing".into(),
        milkdrift_blueprint::TaskInputBinding::Inline {
            value: milkdrift_blueprint::TaskInputValue::Text {
                text: serde_json::to_string(&timing)?,
            },
        },
    );
    definition.outputs.insert(
        "final_text".into(),
        serde_json::from_value(json!({
            "required":true,"media_type":"text/plain","max_bytes":16384
        }))?,
    );
    definition.validate()?;
    Ok((
        event,
        json!({
            "disposition":"investigate","reason":format!("{OBJECTION} {instructions}"),"evidence":[review],
            "batch":{"expected_generation":generation,"changes":[{"kind":"add","alias":"trace","definition":definition}]}
        }),
    ))
}

// Each operation selects the actual intervals it needs. A different task
// name alone would still be the same observation.
pub(super) fn select([a, b]: &[Value; 2], instructions: &str) -> EvidenceResult<Value> {
    for key in ["installation", "fixture", "workflow", "request_id"] {
        ensure(
            required_text(a, &[key])? == required_text(b, &[key])?,
            "mixed observation pair",
        )?;
    }
    let generation = required_u64(a, &["generation"])?;
    for row in [a, b] {
        ensure(
            required_u64(row, &["generation"])? == generation
                && required_u64(row, &["observed_generation"])? == generation,
            "different edit observed",
        )?;
    }
    let mut timing = json!({"fixture":required_text(a,&["fixture"])?,"request_id":required_text(a,&["request_id"])?,"generation":generation});
    let selected = timing.as_object_mut().ok_or("missing timing")?;
    match instructions {
        READ => {
            for key in ["setup_us", "direct_read_us"] {
                selected.insert(key.into(), json!(required_u64(a, &[key])?));
            }
        }
        REFRESH => {
            for key in ["invalidation_us", "refresh_finished_us"] {
                selected.insert(
                    key.into(),
                    json!([required_u64(a, &[key])?, required_u64(b, &[key])?]),
                );
            }
        }
        _ => return Err("unrecognized trace request".into()),
    }
    Ok(timing)
}

fn trace(instructions: &str, timing: &Value) -> EvidenceResult<String> {
    let key = required_text(timing, &["request_id"])?;
    let generation = required_u64(timing, &["generation"])?;
    let result = match instructions {
        READ => format!(
            "Session setup took {} µs. A direct workflow read took {} µs.",
            required_u64(timing, &["setup_us"])?,
            required_u64(timing, &["direct_read_us"])?
        ),
        REFRESH => {
            let pair = |key: &str| -> EvidenceResult<[u64; 2]> {
                Ok(serde_json::from_value(
                    timing.get(key).ok_or("missing timing pair")?.clone(),
                )?)
            };
            let [first, second] = pair("invalidation_us")?;
            let [end_a, end_b] = pair("refresh_finished_us")?;
            format!(
                "Invalidation to refresh took {} µs and {} µs on two terminal clients. Browser paint was not observed.",
                end_a
                    .checked_sub(first)
                    .ok_or("first refresh precedes invalidation")?,
                end_b
                    .checked_sub(second)
                    .ok_or("second refresh precedes invalidation")?
            )
        }
        _ => return Err("unexpected timing instructions".into()),
    };
    Ok(format!("{result} Edit {key}, generation {generation}."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_requires_the_same_edit_and_distinguishes_direct_read_from_refresh() -> EvidenceResult {
        let sample = |start: u64, end: u64| {
            json!({
                "installation":"host:trial","fixture":"trial","workflow":"run","request_id":"one",
                "generation":3,"observed_generation":3,"setup_us":45,"direct_read_us":12,
                "invalidation_us":start,"refresh_finished_us":end
            })
        };
        let pair = [sample(100, 136), sample(110, 125)];
        let direct = select(&pair, READ)?;
        let client = select(&pair, REFRESH)?;
        assert_ne!(direct, client);
        assert!(trace(READ, &direct)?.contains("direct workflow read took 12 µs"));
        assert!(trace(REFRESH, &client)?.contains("36 µs and 15 µs"));
        let mut other = sample(110, 125);
        *other.get_mut("request_id").ok_or("missing key")? = json!("two");
        assert!(select(&[sample(100, 136), other], REFRESH).is_err());
        assert!(
            trace(
                REFRESH,
                &select(&[sample(136, 100), sample(110, 125)], REFRESH)?
            )
            .is_err()
        );
        Ok(())
    }
}
