//! Configured processes see only materialized inputs. Client credentials stay
//! with the fixture driver, outside the execution roots.
use clap::ValueEnum;
use milkdrift_evidence::{
    EvidenceResult,
    application::{ensure, hash_file, write_private},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::Instant,
};

pub(super) const MEASURE: &str = "delivery-read";
pub(super) const CHALLENGE: &str = "delivery-challenge";
pub(crate) const CALIBRATE: &str = "delivery-calibration";
pub(crate) const CHECK_CLOCK: &str = "delivery-check-clock";
pub(super) const PRODUCE: &str = "delivery-trace";
pub(super) const VERIFY: &str = "compare-delivery";

pub(crate) fn capabilities(include_verifier: bool) -> &'static [&'static str] {
    if include_verifier {
        &[MEASURE, CHALLENGE, CALIBRATE, PRODUCE, VERIFY]
    } else {
        &[CALIBRATE]
    }
}

pub(crate) fn profiles(
    directory: &Path,
    base: &Path,
    verifier: Option<&Path>,
    processes: &[&str],
) -> EvidenceResult<Vec<PathBuf>> {
    let original: Value = serde_json::from_slice(&fs::read(base)?)?;
    let mut files = Vec::new();
    for &capability in processes {
        let mut document = original.clone();
        let profile = document
            .get_mut("profile")
            .and_then(Value::as_object_mut)
            .ok_or("missing process profile")?;
        profile.insert("profile_id".into(), json!(format!("{capability}-profile")));
        profile.insert("capability".into(), json!(capability));
        let limits = profile
            .get_mut("limits")
            .and_then(Value::as_object_mut)
            .ok_or("missing file limits")?;
        limits.insert("max_file_bytes".into(), json!(65_536));
        limits.insert("max_total_materialized_bytes".into(), json!(131_072));
        limits.insert(
            "max_total_output_bytes".into(),
            json!(if capability == VERIFY { 4 } else { 16_384 }),
        );
        limits.insert("max_output_files".into(), json!(1));
        let (output, file, media) = match capability {
            PRODUCE => ("trace", "trace.json", "application/json"),
            VERIFY => ("verdict", "verdict.txt", "text/plain"),
            _ => ("report", "report.txt", "text/plain"),
        };
        profile.insert(
            "outputs".into(),
            json!([{
                "name":output, "relative_path":file, "media_type":media, "required":true
            }]),
        );
        let implementation = profile
            .get_mut("implementation")
            .and_then(Value::as_object_mut)
            .ok_or("missing implementation")?;
        implementation.insert("package_revision".into(), json!(format!("{capability}-v1")));
        implementation.insert(
            "documentation_reference".into(),
            json!(format!("urn:milkdrift:connected-tasks:{capability}")),
        );
        if capability == VERIFY {
            let verifier = verifier.ok_or("comparison requires an explicit verifier")?;
            let (digest, size) = hash_file(verifier)?;
            implementation.insert("content_digest".into(), json!(digest));
            implementation.insert("size_bytes".into(), json!(size));
            profile.insert("executable".into(), json!(verifier));
            profile.insert("arguments".into(), json!(["verify"]));
            profile.insert(
                "inputs".into(),
                json!([
                    {"input":"first","relative_path":"first.json"},
                    {"input":"second","relative_path":"second.json"}
                ]),
            );
        } else {
            let operation = match capability {
                MEASURE => "measurement",
                CHALLENGE => "challenge",
                CALIBRATE => "calibration",
                CHECK_CLOCK => "check-clock",
                PRODUCE => "trace",
                _ => return Err("unconfigured evidence process".into()),
            };
            profile.insert("arguments".into(), json!(["delivery-report", operation]));
            profile.insert(
                "inputs".into(),
                if capability == CALIBRATE {
                    json!([])
                } else {
                    json!([{"input":"source","relative_path":"source.txt"}])
                },
            );
        }
        let validated = milkdrift_local_process::ProcessProfileDocument::from_json(
            &serde_json::to_vec(&document)?,
        )?;
        files.push(write_private(
            &directory.join(format!("{capability}-profile.json")),
            &validated.to_canonical_json()?,
        )?);
    }
    Ok(files)
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Publication {
    Measurement,
    Challenge,
    Calibration,
    CheckClock,
    Trace,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Measurement {
    pub installation: String,
    pub setup_us: u64,
    pub reads_us: [u64; 3],
}

fn source(root: &Path) -> EvidenceResult<String> {
    let mut text = String::new();
    fs::File::open(root.join("source.txt"))?
        .take(16_385)
        .read_to_string(&mut text)?;
    ensure(
        (1..=16_384).contains(&text.len()),
        "empty or oversized source",
    )?;
    Ok(text)
}

pub(crate) fn publish(kind: Publication) -> EvidenceResult {
    write_output(Path::new("."), kind)
}

fn write_output(root: &Path, kind: Publication) -> EvidenceResult {
    let report = match kind {
        Publication::Measurement => {
            let sample: Measurement = serde_json::from_str(&source(root)?)?;
            format!(
                "Local workflow discovery on {}. Session setup took {} µs. Three authenticated empty-page HTTP reads took {:?} µs.",
                sample.installation, sample.setup_us, sample.reads_us
            )
        }
        Publication::Challenge => {
            let sample = source(root)?;
            ensure(
                sample.starts_with("Local workflow discovery on "),
                "challenge needs the original read report",
            )?;
            format!(
                "The initial delay includes session setup. Empty-page HTTP reads cannot explain when another client sees an edit. Compare invalidation, refresh and rendering for the same receipt on fresh and populated stores.\n\nOriginal observation\n{sample}"
            )
        }
        Publication::Calibration => {
            let start = Instant::now();
            let mut last = start;
            let mut minimum = None;
            for _ in 0..4096 {
                let current = Instant::now();
                let step = current
                    .checked_duration_since(last)
                    .ok_or("local monotonic clock moved backwards")?
                    .as_nanos();
                if step != 0 {
                    minimum = Some(minimum.map_or(step, |old: u128| old.min(step)));
                }
                last = current;
            }
            format!(
                "Local monotonic calibration over 4,096 samples. Smallest observed positive step was {} ns. Each trace uses its own submission and receipt interval to bound acceptance.",
                minimum.ok_or("local monotonic clock did not advance")?
            )
        }
        Publication::CheckClock => {
            ensure(
                source(root)?.starts_with("Local monotonic calibration over 4,096 samples."),
                "expected the clock report",
            )?;
            "local".to_owned()
        }
        Publication::Trace => {
            let original = source(root)?;
            write_private(&root.join("trace.json"), original.as_bytes())?;
            return Ok(());
        }
    };
    write_private(&root.join("report.txt"), report.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenge_reads_the_exact_original_report_and_calibration_needs_no_input() -> EvidenceResult
    {
        let root = tempfile::tempdir()?;
        let path = root.path();
        write_output(path, Publication::Calibration)?;
        assert!(fs::read_to_string(path.join("report.txt"))?.contains("4,096 samples"));
        let check = tempfile::tempdir()?;
        let input = check.path().join("source.txt");
        fs::write(&input, "unrelated")?;
        assert!(write_output(check.path(), Publication::CheckClock).is_err());
        fs::copy(path.join("report.txt"), &input)?;
        write_output(check.path(), Publication::CheckClock)?;
        assert_eq!(fs::read(check.path().join("report.txt"))?, b"local");
        let measure = tempfile::tempdir()?;
        let sample = Measurement {
            installation: "fixture".into(),
            setup_us: 203,
            reads_us: [35, 7, 9],
        };
        fs::write(
            measure.path().join("source.txt"),
            serde_json::to_vec(&sample)?,
        )?;
        write_output(measure.path(), Publication::Measurement)?;
        let report = fs::read_to_string(measure.path().join("report.txt"))?;
        assert!(report.contains("203 µs"));
        assert!(report.contains("[35, 7, 9] µs"));
        let challenge = tempfile::tempdir()?;
        assert!(write_output(challenge.path(), Publication::Challenge).is_err());
        fs::write(challenge.path().join("source.txt"), &report)?;
        write_output(challenge.path(), Publication::Challenge)?;
        assert!(fs::read_to_string(challenge.path().join("report.txt"))?.ends_with(&report));
        Ok(())
    }

    #[test]
    fn trace_publication_preserves_exact_bytes_and_refuses_oversize_or_replacement()
    -> EvidenceResult {
        let root = tempfile::tempdir()?;
        let path = root.path();
        let input = path.join("source.txt");
        fs::write(&input, vec![b'x'; 16_385])?;
        assert!(write_output(path, Publication::Trace).is_err());
        let bytes = b"{ \"client_id\": \"first\" }\r\n";
        fs::write(&input, bytes)?;
        write_output(path, Publication::Trace)?;
        fs::write(input, "{}")?;
        assert!(write_output(path, Publication::Trace).is_err());
        assert_eq!(fs::read(path.join("trace.json"))?, bytes);
        Ok(())
    }
}
