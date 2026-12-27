//! The standalone probes deliberately lack a matching edit. Only the paired
//! investigation carries both clients' original bytes into the comparison.
use super::{ControlClient, DaemonConfig, TestResult, WorkflowReceipt, change, wait};
use milkdrift_blueprint::MAX_TASK_TEXT_BYTES;
use milkdrift_control_protocol::tasks::{
    DependencyPredicateDto, InputBinding, InputValue, TaskChangeDto, TaskStateDto,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Instant,
};

pub(super) const CLOCK: &str = "K · Publish the monotonic calibration";
pub(super) const RECHECK: &str = "K · Report both local clock samples after restart";
pub(super) const SAMPLE: &str = "Smallest positive local monotonic step in 4096 samples was";
pub(super) const FIRST: &str = "First client setup";
pub(super) const SECOND: &str = "Second client setup";
pub(super) const VERIFIER: &str = "Check paired delivery observations";
pub(super) const PUBLISH: &str = "publish-interval";
pub(super) const COMPARE: &str = "compare-intervals";
pub(super) const PAIRED: &str = "compare-paired";
pub(super) const UNPAIRED: &str = "compare-unpaired";

pub(in super::super) struct Traces {
    pub(super) first: String,
    pub(super) second: String,
}

impl Traces {
    pub(super) fn read() -> TestResult<Self> {
        let directory = PathBuf::from(
            std::env::var_os("MILKDRIFT_DELIVERY_PAIR").ok_or("missing MILKDRIFT_DELIVERY_PAIR")?,
        );
        Self::from_directory(&directory)
    }

    fn from_directory(directory: &Path) -> TestResult<Self> {
        let metadata = directory.symlink_metadata()?;
        if !directory.is_absolute()
            || !metadata.is_dir()
            || metadata.permissions().mode() & 0o077 != 0
        {
            return Err("select an absolute, private delivery pair directory".into());
        }
        // Capture each input once. The original comparison's verdict stays
        // outside this workflow. The new pinned verifier must decide again.
        let read = |file: &str| -> TestResult<String> {
            let path = directory.join(file);
            let metadata = path.symlink_metadata()?;
            let limit = u64::try_from(MAX_TASK_TEXT_BYTES)?;
            if !metadata.is_file() || !(1..=limit).contains(&metadata.len()) {
                return Err(format!("expected a nonempty bounded regular file for {file}").into());
            }
            let mut text = String::new();
            fs::File::open(path)?
                .take(limit + 1)
                .read_to_string(&mut text)?;
            if u64::try_from(text.len())? != metadata.len() || text.trim().is_empty() {
                return Err(format!("empty or changed delivery trace {file}").into());
            }
            Ok(text)
        };
        Ok(Self {
            first: read("first.json")?,
            second: read("second.json")?,
        })
    }
}

#[test]
fn trace_capture_is_bounded_and_preserves_the_original_bytes() -> TestResult {
    let root = tempfile::tempdir()?;
    let dir = root.path();
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    let first = dir.join("first.json");
    let second = dir.join("second.json");
    let read = || Traces::from_directory(dir);
    fs::write(&first, b"{ \"client_id\": \"first\" }\r\n")?;
    assert!(read().is_err());
    for rejected in [
        vec![],
        vec![b' '],
        vec![0xff],
        vec![b'x'; MAX_TASK_TEXT_BYTES + 1],
    ] {
        fs::write(&second, rejected)?;
        assert!(read().is_err());
    }
    fs::remove_file(&second)?;
    std::os::unix::fs::symlink(&first, &second)?;
    assert!(read().is_err());
    fs::remove_file(&second)?;
    fs::write(&second, vec![b'x'; MAX_TASK_TEXT_BYTES])?;
    let captured = read()?;
    fs::write(&first, b"different contents")?;
    assert_eq!(captured.first, "{ \"client_id\": \"first\" }\r\n");
    assert_eq!(captured.second.len(), MAX_TASK_TEXT_BYTES);
    fs::set_permissions(dir, fs::Permissions::from_mode(0o750))?;
    assert!(read().is_err());
    Ok(())
}

pub(super) fn configure(root: &Path, config: &mut DaemonConfig, physical: bool) -> TestResult {
    let source = config
        .adapters
        .process_profiles
        .first()
        .ok_or("missing process profile")?;
    let template: Value = serde_json::from_slice(&fs::read(source)?)?;
    for (capability, output) in [(PUBLISH, "report"), (COMPARE, "verdict")] {
        let mut document = template.clone();
        if physical {
            *document
                .pointer_mut("/profile/filesystem_roots/1/path")
                .ok_or("missing process scratch root")? = json!(config.data_root.join("execution"));
        }
        let profile = document
            .get_mut("profile")
            .and_then(Value::as_object_mut)
            .ok_or("missing process")?;
        profile.insert("capability".into(), json!(capability));
        profile.insert("profile_id".into(), json!(format!("{capability}-profile")));
        profile.insert("side_effect".into(), json!("read_only"));
        profile.insert("max_concurrent".into(), json!(3));
        if physical {
            let limits = profile
                .get_mut("limits")
                .and_then(Value::as_object_mut)
                .ok_or("missing process file limits")?;
            limits.insert("max_file_bytes".into(), json!(MAX_TASK_TEXT_BYTES));
            limits.insert(
                "max_total_materialized_bytes".into(),
                json!(2 * MAX_TASK_TEXT_BYTES),
            );
            if capability == PUBLISH {
                limits.insert("max_total_output_bytes".into(), json!(MAX_TASK_TEXT_BYTES));
            }
        }
        profile.insert("outputs".into(), json!([{
            "name":output, "relative_path":"verdict.txt", "media_type":"text/plain", "required":true
        }]));
        profile.insert(
            "stdout".into(),
            json!({
                "max_capture_bytes":0, "stream_progress":false, "max_progress_events":0,
                "overflow_action":"continue_truncated", "artifact_name":null
            }),
        );
        let mut inputs = vec![json!({"input":"first","relative_path":"first.json"})];
        if capability == COMPARE {
            inputs.push(json!({"input":"second","relative_path":"second.json"}));
        }
        profile.insert("inputs".into(), json!(inputs));
        if capability == COMPARE && physical {
            let verifier = Path::new(
                profile
                    .get("executable")
                    .and_then(Value::as_str)
                    .ok_or("no helper")?,
            )
            .with_file_name("compare-delivery");
            let bytes = fs::read(&verifier)?;
            profile.insert("executable".into(), json!(verifier));
            profile.insert("arguments".into(), json!(["verify"]));
            let implementation = profile
                .get_mut("implementation")
                .and_then(Value::as_object_mut)
                .ok_or("implementation missing")?;
            implementation.insert(
                "content_digest".into(),
                json!(format!("b3_{}", blake3::hash(&bytes))),
            );
            implementation.insert("size_bytes".into(), json!(bytes.len()));
        } else {
            // The ordinary fixture deliberately substitutes the first report
            // for a verdict. Even two successful producers cannot make it pass.
            profile.insert(
                "arguments".into(),
                json!(["copy", "first.json", "verdict.txt"]),
            );
        }
        let path = root.join(format!("{capability}.json"));
        let profile = milkdrift_local_process::ProcessProfileDocument::from_json(
            &serde_json::to_vec(&document)?,
        )?;
        fs::write(&path, profile.to_canonical_json()?)?;
        config.adapters.process_profiles.push(path);
    }
    Ok(())
}

pub(in super::super) async fn comparison(
    owner: &ControlClient,
    workflow: &str,
    traces: Option<&Traces>,
) -> TestResult<WorkflowReceipt> {
    let mut changes = Vec::new();
    for (alias, title, trace) in [
        ("clock", CLOCK, None),
        ("first", FIRST, traces.map(|t| &t.first)),
        ("second", SECOND, traces.map(|t| &t.second)),
    ] {
        let (input, description, bound) = if let Some(text) = trace {
            (
                json!({"kind":"inline","value":{"kind":"text","text":text}}),
                "Client observations on fresh and populated stores",
                MAX_TASK_TEXT_BYTES,
            )
        } else if alias == "clock" {
            (
                json!({"kind":"supplied","name":"clock","optional":false}),
                "Clock calibration",
                1024,
            )
        } else {
            let started = Instant::now();
            let session = owner.task_session().await?;
            let measurement = json!({
                "observation":alias, "daemon":session.daemon_id, "session_read_us":started.elapsed().as_micros()
            });
            (
                json!({"kind":"inline","value":{"kind":"text","text":measurement.to_string()}}),
                "Unpaired interval",
                1024,
            )
        };
        changes.push(serde_json::from_value(
            json!({"kind":"add","alias":alias,"definition":{
                "title":title, "description":description,
                "instructions":"Publish the supplied report unchanged in the private working directory.",
                "capability":{"id":PUBLISH,"operation":"process.execute"},"inputs":{"first":input},
                "outputs":{"report":{"required":true,"media_type":"text/plain","max_bytes":bound}},
                "paths":[],"dependencies":[],"required":true
            }}),
        )?);
    }
    changes.push(serde_json::from_value(json!({"kind":"add","alias":"verifier","definition":{
        "title":VERIFIER, "description":"Check whether both clients observed the same edits.",
        "instructions":"Check the two reports.",
        "capability":{"id":COMPARE,"operation":"process.execute"},"dependencies":["first","second"],
        "dependency_predicates":{"first":"success","second":"success"},"paths":[],
        "inputs":{
            "first":{"kind":"task_output","task":"first","output":"report","optional":false},
            "second":{"kind":"task_output","task":"second","output":"report","optional":false}
        },
        "outputs":{"verdict":{"required":true,"media_type":"text/plain","max_bytes":1024}},"required":true
    }}))?);
    let key = if traces.is_some() { PAIRED } else { UNPAIRED };
    let receipt = change(owner, workflow, key, changes).await?;
    let view = wait(owner, workflow, |view| {
        view.tasks.iter().any(|t| {
            t.title == VERIFIER && matches!(t.state, TaskStateDto::Completed | TaskStateDto::Failed)
        }) && view.tasks.iter().any(|t| {
            t.title == CLOCK && t.reason.as_deref() == Some("missing supplied input clock")
        })
    })
    .await?;
    for title in [FIRST, SECOND] {
        assert!(
            view.tasks
                .iter()
                .any(|t| t.title == title && t.state == TaskStateDto::Completed)
        );
    }
    Ok(receipt)
}

pub(super) fn calibration() -> TestResult<InputValue> {
    let mut last = Instant::now();
    let mut minimum = None;
    for _ in 0..4096 {
        let current = Instant::now();
        let delta = current
            .checked_duration_since(last)
            .ok_or("clock reversed")?
            .as_nanos();
        if delta > 0 {
            minimum = Some(minimum.map_or(delta, |old: u128| old.min(delta)));
        }
        last = current;
    }
    Ok(InputValue::Text {
        text: format!("{SAMPLE} {} ns.", minimum.ok_or("no clock progress")?),
    })
}

// The reviewer receives the actual K publication alongside a new sample.
// It needs neither project access nor evidence from either measurement.
pub(super) async fn recheck(owner: &ControlClient, id: &str, physical: bool) -> TestResult {
    let view = owner.workflow(id).await?;
    let clock = view
        .tasks
        .iter()
        .find(|t| t.title == CLOCK)
        .ok_or("K missing")?;
    assert!(
        view.review
            .as_ref()
            .is_some_and(|r| r.carried.contains(&clock.id))
    );
    let mut definition = super::model(RECHECK)?;
    definition.dependencies.push(clock.id.clone());
    definition
        .dependency_predicates
        .insert(clock.id.clone(), DependencyPredicateDto::Success);
    definition.inputs.insert(
        "first".into(),
        InputBinding::TaskOutput {
            task: clock.id.clone(),
            output: "report".into(),
            optional: false,
        },
    );
    definition.inputs.insert(
        "second".into(),
        InputBinding::Inline {
            value: calibration()?,
        },
    );
    if physical {
        definition.execution = super::investigation::standalone();
    }
    let accepted = change(
        owner,
        id,
        "clock-after-restart",
        vec![TaskChangeDto::Add {
            alias: "sample".into(),
            definition,
        }],
    )
    .await?;
    let pending = owner.task(id, super::alias(&accepted, "sample")?).await?;
    assert_eq!(pending.state, TaskStateDto::Queued);
    assert!(pending.frozen.is_none());
    Ok(())
}
