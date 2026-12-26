//! Keep the required comparison open. A clock resolution and a setup
//! interval alone do not describe the same accepted edit on two clients.
use super::{ControlClient, DaemonConfig, TestResult, WorkflowReceipt, change, wait};
use milkdrift_control_protocol::tasks::{
    DependencyPredicateDto, InputBinding, InputValue, TaskChangeDto, TaskStateDto,
};
use serde_json::{Value, json};
use std::{fs, path::Path, time::Instant};

pub(super) const CLOCK: &str = "K · Publish the monotonic calibration";
pub(super) const RECHECK: &str = "K · Report both local clock samples after restart";
pub(super) const SAMPLE: &str = "Smallest positive local monotonic step in 4096 samples was";
pub(super) const FIRST: &str = "First client setup";
pub(super) const SECOND: &str = "Second client setup";
pub(super) const VERIFIER: &str = "Check paired delivery observations";
pub(super) const PUBLISH: &str = "publish-interval";
pub(super) const COMPARE: &str = "compare-intervals";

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
) -> TestResult<WorkflowReceipt> {
    let mut changes = Vec::new();
    for (alias, title) in [("clock", CLOCK), ("first", FIRST), ("second", SECOND)] {
        let input = if alias == "clock" {
            json!({"kind":"supplied","name":"clock","optional":false})
        } else {
            let started = Instant::now();
            let session = owner.task_session().await?;
            let measurement = json!({
                "observation":alias, "daemon":session.daemon_id, "session_read_us":started.elapsed().as_micros()
            });
            json!({"kind":"inline","value":{"kind":"text","text":measurement.to_string()}})
        };
        changes.push(serde_json::from_value(
            json!({"kind":"add","alias":alias,"definition":{
                "title":title, "description":"Unpaired interval",
                "instructions":"Publish the supplied interval in the private working directory.",
                "capability":{"id":PUBLISH,"operation":"process.execute"},"inputs":{"first":input},
                "outputs":{"report":{"required":true,"media_type":"text/plain","max_bytes":1024}},
                "paths":[],"dependencies":[],"required":true
            }}),
        )?);
    }
    changes.push(serde_json::from_value(json!({"kind":"add","alias":"verifier","definition":{
        "title":VERIFIER, "description":"Two unpaired intervals cannot establish a cause.",
        "instructions":"Check the two reports.",
        "capability":{"id":COMPARE,"operation":"process.execute"},"dependencies":["first","second"],
        "dependency_predicates":{"first":"success","second":"success"},"paths":[],
        "inputs":{
            "first":{"kind":"task_output","task":"first","output":"report","optional":false},
            "second":{"kind":"task_output","task":"second","output":"report","optional":false}
        },
        "outputs":{"verdict":{"required":true,"media_type":"text/plain","max_bytes":1024}},"required":true
    }}))?);
    let receipt = change(owner, workflow, "compare-unpaired", changes).await?;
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
