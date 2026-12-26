//! Check that two clients measured the same edit on each delivery fixture.
//! The operator pins this process generation and its two input bindings. A pass
//! establishes comparability only. The reviewer still needs the original traces.

use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
};

use milkdrift_contracts::{
    JsonLimits, parse_json_without_duplicates, preflight_json_structure, validate_json_value,
};
use serde::Deserialize;

const MAX_FILE_BYTES: u64 = 65_536;
const LIMITS: JsonLimits = JsonLimits {
    maximum_depth: 2,
    maximum_string_bytes: 256,
    maximum_key_bytes: 32,
    maximum_container_items: 20,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Trace {
    client_id: String,
    fresh: Observation,
    populated: Observation,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    installation: String,
    fixture: String,
    workflow: String,
    actor: String,
    request_id: String,
    generation: u64,
    observed_generation: u64,
    clock: String,
    setup_us: u64,
    submit_to_acceptance_us: u64,
    queue_us: u64,
    read_us: u64,
    direct_read_us: u64,
    accepted_us: u64,
    alignment_error_us: u64,
    invalidation_us: u64,
    refresh_started_us: u64,
    refresh_finished_us: u64,
    selected_us: u64,
    rendered_us: u64,
}

fn main() -> Result<(), &'static str> {
    if !std::env::args_os().skip(1).eq(["verify"]) {
        return Err("usage: compare-delivery verify");
    }
    verify(Path::new("."))
}

fn verify(root: &Path) -> Result<(), &'static str> {
    let result = compare(root);
    File::create_new(root.join("verdict.txt"))
        .and_then(|mut file| file.write_all(if result.is_ok() { b"pass" } else { b"fail" }))
        .map_err(|_| "could not create a new verdict.txt")?;
    result
}

fn compare(root: &Path) -> Result<(), &'static str> {
    let first = Trace::read(&root.join("first.json"))?;
    let second = Trace::read(&root.join("second.json"))?;
    if first.client_id == second.client_id {
        return Err("the traces must come from distinct clients");
    }
    for (a, b) in [
        (&first.fresh, &second.fresh),
        (&first.populated, &second.populated),
    ] {
        if a.fixture != b.fixture
            || a.installation != b.installation
            || a.workflow != b.workflow
            || a.actor != b.actor
            || a.request_id != b.request_id
            || a.generation != b.generation
        {
            return Err("clients disagree on the fixture, installation or accepted edit");
        }
    }
    Ok(())
}

fn identifier(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_graphic())
}

impl Trace {
    fn read(path: &Path) -> Result<Self, &'static str> {
        let metadata = path.symlink_metadata().map_err(|_| "missing trace file")?;
        if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
            return Err("expected a regular trace file of at most 65,536 bytes");
        }
        let mut bytes = Vec::new();
        let count = File::open(path)
            .and_then(|file| file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes))
            .map_err(|_| "could not read trace")?;
        if usize::try_from(metadata.len()) != Ok(count) {
            return Err("trace length changed while reading");
        }
        preflight_json_structure(&bytes, LIMITS).map_err(|_| "trace exceeds JSON limits")?;
        let value = parse_json_without_duplicates(&bytes).map_err(|_| "invalid trace JSON")?;
        validate_json_value(&value, LIMITS).map_err(|_| "trace exceeds JSON limits")?;
        // Serde also accepts positional arrays for structs. Require named observations.
        if !["fresh", "populated"]
            .iter()
            .all(|slot| value.get(*slot).is_some_and(serde_json::Value::is_object))
        {
            return Err("both fresh and populated observations are required");
        }
        let trace: Self =
            serde_json::from_value(value).map_err(|_| "missing, unknown or invalid trace field")?;
        if !identifier(&trace.client_id) {
            return Err("missing or invalid client identity");
        }
        let fresh = &trace.fresh;
        let populated = &trace.populated;
        fresh.check("fresh-")?;
        populated.check("populated-")?;
        if fresh.installation == populated.installation
            && ((fresh.actor == populated.actor && fresh.request_id == populated.request_id)
                || (fresh.workflow == populated.workflow
                    && fresh.generation == populated.generation))
        {
            return Err("the two store conditions require distinct edits");
        }
        Ok(trace)
    }
}

impl Observation {
    fn check(&self, fixture_prefix: &str) -> Result<(), &'static str> {
        if !self
            .fixture
            .strip_prefix(fixture_prefix)
            .is_some_and(identifier)
            || !identifier(&self.installation)
            || !identifier(&self.workflow)
            || !identifier(&self.actor)
            || !identifier(&self.request_id)
        {
            return Err("wrong fixture condition or invalid receipt identity");
        }
        if self.generation == 0 || self.generation != self.observed_generation {
            return Err("the displayed generation must match the accepted edit");
        }
        if self.clock != "monotonic_us" || self.alignment_error_us == 0 {
            return Err("expected monotonic microseconds and a positive alignment error bound");
        }
        // Project acceptance into this client's clock. The notification may precede
        // the estimate when it still falls within calibration uncertainty.
        let earliest = self
            .accepted_us
            .checked_sub(self.alignment_error_us)
            .ok_or("acceptance interval begins before the clock origin")?;
        let latest = self
            .accepted_us
            .checked_add(self.alignment_error_us)
            .ok_or("acceptance interval overflows")?;
        let ready = self
            .setup_us
            .checked_add(self.submit_to_acceptance_us)
            .ok_or("setup and submission overflow")?;
        let possible = earliest.max(ready);
        if possible > latest.min(self.invalidation_us)
            || possible.checked_add(self.direct_read_us).is_none()
        {
            return Err("inconsistent acceptance, invalidation or direct read timing");
        }
        if ![
            self.invalidation_us,
            self.refresh_started_us,
            self.refresh_finished_us,
            self.selected_us,
            self.rendered_us,
        ]
        .is_sorted()
        {
            return Err("client observations run backwards");
        }
        let read_complete = self
            .refresh_started_us
            .checked_add(self.queue_us)
            .and_then(|start| start.checked_add(self.read_us));
        if read_complete.is_none_or(|end| end > self.refresh_finished_us) {
            return Err("queue and read time exceed the observed refresh interval");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use milkdrift_evidence::EvidenceResult;
    use serde_json::{Value, json};

    use super::verify;

    fn examples() -> EvidenceResult<(Value, Value)> {
        let (_, section) = include_str!("../../README.md")
            .split_once("## Compare delivery traces")
            .ok_or("missing delivery example")?;
        let mut blocks = section.split("```json").skip(1);
        let mut next = || -> EvidenceResult<Value> {
            let (trace, _) = blocks
                .next()
                .and_then(|block| block.split_once("```"))
                .ok_or("missing JSON trace")?;
            Ok(serde_json::from_str(trace)?)
        };
        Ok((next()?, next()?))
    }

    fn set(trace: &mut Value, path: &str, value: Value) -> EvidenceResult {
        *trace.pointer_mut(path).ok_or("missing example field")? = value;
        Ok(())
    }

    fn verdict(first: &Value, second: &Value) -> EvidenceResult<bool> {
        let root = tempfile::tempdir()?;
        fs::write(root.path().join("first.json"), serde_json::to_vec(first)?)?;
        fs::write(root.path().join("second.json"), serde_json::to_vec(second)?)?;
        let passed = verify(root.path()).is_ok();
        let expected = if passed { b"pass" } else { b"fail" };
        assert_eq!(fs::read(root.path().join("verdict.txt"))?, expected);
        Ok(passed)
    }

    #[test]
    fn documented_clients_have_independent_clock_origins() -> EvidenceResult {
        let (first, second) = examples()?;
        assert!(verdict(&first, &second)?);
        assert!(verdict(&second, &first)?);
        assert!(!verdict(&first, &first)?);
        Ok(())
    }

    #[test]
    fn equal_generation_cannot_join_different_edits() -> EvidenceResult {
        let (first, second) = examples()?;
        for slot in ["fresh", "populated"] {
            for field in ["installation", "fixture", "workflow", "actor", "request_id"] {
                let mut changed = second.clone();
                let path = format!("/{slot}/{field}");
                set(&mut changed, &path, json!(format!("{slot}-other")))?;
                assert!(!verdict(&first, &changed)?, "{path}");
            }
        }
        Ok(())
    }

    #[test]
    fn both_committed_and_displayed_generations_must_agree() -> EvidenceResult {
        let (mut first, mut second) = examples()?;
        set(&mut second, "/fresh/observed_generation", json!(3))?;
        assert!(!verdict(&first, &second)?);
        set(&mut second, "/fresh/generation", json!(3))?;
        assert!(!verdict(&first, &second)?);
        for trace in [&mut first, &mut second] {
            set(trace, "/fresh/generation", json!(0))?;
            set(trace, "/fresh/observed_generation", json!(0))?;
        }
        assert!(!verdict(&first, &second)?);
        Ok(())
    }

    #[test]
    fn missing_observations_cannot_default_to_zero() -> EvidenceResult {
        let (first, second) = examples()?;
        for slot in ["fresh", "populated"] {
            let mut missing = second.clone();
            missing.as_object_mut().ok_or("missing trace")?.remove(slot);
            assert!(!verdict(&first, &missing)?);
            for field in second
                .get(slot)
                .and_then(Value::as_object)
                .ok_or("missing slot")?
                .keys()
            {
                let mut changed = second.clone();
                changed
                    .get_mut(slot)
                    .and_then(Value::as_object_mut)
                    .ok_or("missing slot")?
                    .remove(field);
                assert!(!verdict(&first, &changed)?, "{slot}/{field}");
            }
        }
        Ok(())
    }

    #[test]
    fn agreeing_on_an_empty_identity_or_wrong_store_is_insufficient() -> EvidenceResult {
        for (path, value) in [
            ("/client_id", ""),
            ("/fresh/installation", ""),
            ("/fresh/fixture", "fresh-"),
            ("/fresh/workflow", " "),
            ("/fresh/actor", ""),
            ("/populated/request_id", ""),
            ("/populated/fixture", "fresh-2"),
            ("/fresh/fixture", "populated-2"),
        ] {
            let (mut first, mut second) = examples()?;
            set(&mut first, path, json!(value))?;
            if path != "/client_id" {
                set(&mut second, path, json!(value))?;
            }
            assert!(!verdict(&first, &second)?, "{path}");
        }
        Ok(())
    }

    #[test]
    fn relabeling_a_single_edit_cannot_cover_two_store_conditions() -> EvidenceResult {
        let (mut first, mut second) = examples()?;
        for trace in [&mut first, &mut second] {
            set(trace, "/populated/installation", json!("daemon-a"))?;
        }
        assert!(!verdict(&first, &second)?);
        for trace in [&mut first, &mut second] {
            set(trace, "/populated/generation", json!(3))?;
            set(trace, "/populated/observed_generation", json!(3))?;
        }
        assert!(verdict(&first, &second)?);
        for trace in [&mut first, &mut second] {
            set(trace, "/populated/request_id", json!("edit-1"))?;
        }
        assert!(!verdict(&first, &second)?);
        Ok(())
    }

    #[test]
    fn reject_invalid_clocks_impossible_orders_and_interval_overflow() -> EvidenceResult {
        let (first, second) = examples()?;
        for (field, bad) in [
            ("clock", json!("wall_us")),
            ("clock", json!("monotonic_ms")),
            ("alignment_error_us", json!(0)),
            ("alignment_error_us", json!(-1)),
            ("alignment_error_us", json!(1.5)),
            ("alignment_error_us", json!(5001)),
            ("accepted_us", json!(u64::MAX)),
            ("setup_us", json!(u64::MAX)),
            ("submit_to_acceptance_us", json!(5000)),
            ("direct_read_us", json!(u64::MAX)),
            ("invalidation_us", json!(4989)),
            ("refresh_started_us", json!(5029)),
            ("refresh_finished_us", json!(5039)),
            ("selected_us", json!(5099)),
            ("rendered_us", json!(5119)),
            ("queue_us", json!(36)),
            ("read_us", json!(49)),
            ("queue_us", json!(u64::MAX)),
            ("read_us", json!(u64::MAX)),
        ] {
            let mut changed = second.clone();
            set(&mut changed, &format!("/fresh/{field}"), bad)?;
            assert!(!verdict(&first, &changed)?, "{field}");
        }
        Ok(())
    }

    #[test]
    fn accept_an_observation_at_the_edge_of_calibration_error() -> EvidenceResult {
        let (first, mut second) = examples()?;
        set(&mut second, "/fresh/invalidation_us", json!(4990))?;
        set(&mut second, "/fresh/queue_us", json!(35))?;
        assert!(verdict(&first, &second)?);
        set(&mut second, "/fresh/setup_us", json!(4891))?;
        assert!(!verdict(&first, &second)?);
        Ok(())
    }

    #[test]
    fn refuse_ambiguous_shape_extra_fields_and_overlong_identifiers() -> EvidenceResult {
        let (first, second) = examples()?;
        let mut extra = second.clone();
        extra
            .as_object_mut()
            .ok_or("missing trace")?
            .insert("unexpected".into(), json!(true));
        assert!(!verdict(&first, &extra)?);
        let mut oversized = second.clone();
        set(&mut oversized, "/client_id", json!("x".repeat(257)))?;
        assert!(!verdict(&first, &oversized)?);
        let positional = json!([
            second.get("client_id"),
            second.get("fresh"),
            second.get("populated")
        ]);
        assert!(!verdict(&first, &positional)?);
        Ok(())
    }

    #[test]
    fn reject_duplicate_keys_trailing_documents_and_oversized_files() -> EvidenceResult {
        let (first, second) = examples()?;
        let root = tempfile::tempdir()?;
        let input = root.path().join("second.json");
        fs::write(root.path().join("first.json"), serde_json::to_vec(&first)?)?;
        let text = serde_json::to_string(&second)?;
        let mut padded = text.as_bytes().to_vec();
        padded.resize(65_536, b' ');
        fs::write(&input, &padded)?;
        super::compare(root.path())?;
        padded.push(b' ');
        fs::write(&input, padded)?;
        assert!(super::compare(root.path()).is_err());
        fs::write(&input, format!("{text} {{}}"))?;
        assert!(super::compare(root.path()).is_err());
        fs::write(
            &input,
            text.replacen('{', r#"{"client\u005fid":"browser-b","#, 1),
        )?;
        assert!(super::compare(root.path()).is_err());
        Ok(())
    }

    #[test]
    fn missing_inputs_fail_and_existing_verdict_is_never_replaced() -> EvidenceResult {
        let (first, second) = examples()?;
        let root = tempfile::tempdir()?;
        fs::write(root.path().join("first.json"), serde_json::to_vec(&first)?)?;
        assert!(verify(root.path()).is_err());
        fs::write(
            root.path().join("second.json"),
            serde_json::to_vec(&second)?,
        )?;
        assert!(verify(root.path()).is_err());
        assert_eq!(fs::read(root.path().join("verdict.txt"))?, b"fail");
        Ok(())
    }
}
