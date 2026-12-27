//! Browser clocks have independent origins. Each observer brackets the whole
//! sender process on its own clock. Only the sender knows its HTTP interval.
mod correlation;
use super::{client, load, run_probe, save};
use crate::{
    comparison::{micros, observation, prepare_traces, reviewed},
    delivery,
};
use milkdrift_control_client::ControlClient;
use milkdrift_control_protocol::{
    ProtocolVersion,
    tasks::{
        ChangeWorkflowRequest, TaskChangeDto, WorkflowReadDto, WorkflowReceipt,
        WorkflowReceiptQuery,
    },
};
use milkdrift_evidence::{
    EvidenceResult,
    application::{ensure, required_text},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

const REPETITIONS: u64 = 5;

#[derive(Serialize, Deserialize)]
struct Probe {
    name: String,
    fixture: String,
    installation: String,
    workflow: String,
    title: String,
    actor: String,
    generation: u64,
    repetitions: u64,
}

impl Probe {
    fn read(root: &Path, browser: &Value, condition: &str) -> EvidenceResult<Self> {
        let name = match condition {
            "fresh" => "b",
            "populated" => "c",
            _ => return Err("unrecognized comparison store".into()),
        };
        let probe: Self = load(root, &format!("{condition}.json"))?;
        ensure(
            probe.name == name
                && probe.installation == required_text(browser, &[name, "identity"])?
                && probe.fixture.starts_with(&format!("{condition}-"))
                && probe.repetitions == REPETITIONS
                && !matches!(probe.workflow.as_str(), "" | "." | ".."),
            "probe does not identify this comparison store",
        )?;
        Ok(probe)
    }
}

pub(super) async fn prepare(root: &Path, browser: &Value) -> EvidenceResult {
    ensure(
        required_text(browser, &["b", "identity"])? != required_text(browser, &["c", "identity"])?,
        "comparison stores must be distinct",
    )?;
    for (name, condition, count) in [
        ("b", "fresh", 0),
        ("c", "populated", observation::POPULATION),
    ] {
        let (owner, fixture, target) =
            observation::prepare(browser, name, condition, count).await?;
        let session = owner.task_session().await?;
        let probe = Probe {
            name: name.into(),
            fixture,
            installation: session.daemon_id,
            workflow: target.id,
            title: target.title,
            actor: session.actor_id,
            generation: target.generation,
            repetitions: REPETITIONS,
        };
        save(root, &format!("{condition}.json"), &probe)?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Acceptance {
    receipt: WorkflowReceipt,
    submission_id: u64,
    direct_read_id: u64,
    submission_us: u64,
    direct_read_us: u64,
}

pub(super) async fn edit(root: &Path, browser: &Value, condition: &str) -> EvidenceResult {
    let probe = Probe::read(root, browser, condition)?;
    let endpoint = required_text(browser, &[&probe.name, "url"])?;
    let owner = delivery::Client::new(
        &endpoint,
        &required_text(browser, &[&probe.name, "token"])?,
        &probe.installation,
    )?;
    let mut url = url::Url::parse(&endpoint)?.join("/v1/workflows")?;
    url.path_segments_mut()
        .map_err(|()| "invalid workflow URL")?
        .push(&probe.workflow);
    let path = url.path();
    let changes = format!("{path}/changes");
    let (_, target): (_, WorkflowReadDto) = owner.get(path).await?;
    ensure(
        target.id == probe.workflow && target.title == probe.title,
        "unexpected comparison target",
    )?;
    let delta = target
        .generation
        .checked_sub(probe.generation)
        .ok_or("obsolete probe")?;
    ensure(
        delta < REPETITIONS * 2 - 1,
        "all scheduled pauses already observed",
    )?;
    let index = delta / 2;
    let key = format!("{}-{index}", probe.fixture);
    if let Some(pause) = target.pause {
        ensure(
            delta % 2 == 1
                && pause.generation == target.generation
                && pause.question == observation::question(&key),
            "unexpected pause between observations",
        )?;
        owner
            .post::<WorkflowReceipt>(
                &changes,
                &ChangeWorkflowRequest {
                    request_id: format!("{key}-resume"),
                    expected_generation: target.generation,
                    changes: vec![TaskChangeDto::Resume {
                        pause_generation: pause.generation,
                    }],
                },
            )
            .await?;
        return Ok(());
    }
    ensure(delta % 2 == 0, "a measured pause is missing")?;
    let request = observation::pause_request(target.generation, &key);
    let start = Instant::now();
    let (submission_id, receipt) = owner.post(&changes, &request).await?;
    let submission_us = micros(start)?;
    let start = Instant::now();
    let (direct_read_id, direct) = owner.get(path).await?;
    let direct_read_us = micros(start)?;
    observation::check_pause(&target, &request, &receipt, &direct)?;
    let acceptance = Acceptance {
        receipt,
        submission_id,
        direct_read_id,
        submission_us,
        direct_read_us,
    };
    save(
        root,
        &format!("{condition}-{index}-receipt.json"),
        &acceptance,
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Display {
    client_id: String,
    session_id: u64,
    read_id: u64,
    installation: String,
    actor: String,
    workflow: String,
    request_id: String,
    observed_generation: u64,
    setup_us: u64,
    before_us: u64,
    after_us: u64,
    invalidation_us: u64,
    session_us: u64,
    session_finished_us: u64,
    read_started_us: u64,
    read_finished_us: u64,
    selected_us: u64,
    rendered_us: u64,
    resyncs: u64,
    timeouts: u64,
    overloads: u64,
}

impl Display {
    fn observation(
        &self,
        probe: &Probe,
        acceptance: &Acceptance,
        id: &str,
    ) -> EvidenceResult<Value> {
        let receipt = &acceptance.receipt;
        ensure(
            self.client_id == id
                && self.installation == probe.installation
                && self.actor == probe.actor
                && self.workflow == probe.workflow
                && self.workflow == receipt.workflow_id
                && self.request_id == receipt.request_id
                && self.observed_generation == receipt.generation,
            "browser selected a different actor, installation, workflow or edit",
        )?;
        ensure(
            self.resyncs == 0 && self.timeouts == 0 && self.overloads == 0,
            "browser timed out, required resynchronization or encountered overload",
        )?;
        ensure(
            [
                self.setup_us,
                self.before_us,
                self.after_us,
                self.invalidation_us,
                self.session_us,
                self.session_finished_us,
                self.read_started_us,
                self.read_finished_us,
                self.selected_us,
                self.rendered_us,
            ]
            .is_sorted(),
            "a refresh was already underway or the browser clock moved backwards",
        )?;
        let span = self.after_us - self.before_us;
        ensure(
            acceptance
                .submission_us
                .checked_add(acceptance.direct_read_us)
                .is_some_and(|elapsed| elapsed <= span)
                && self.rendered_us > self.selected_us,
            "submission lies outside the browser bracket or no visible frame followed selection",
        )?;
        let half = span / 2;
        // The extra millisecond covers timer quantization on the fixture's
        // Chromium build. This is intentionally wider than the HTTP midpoint.
        let error = half.checked_add(1_000).ok_or("clock alignment overflow")?;
        Ok(json!({
            "installation":self.installation,"fixture":probe.fixture,"workflow":self.workflow,"actor":self.actor,
            "request_id":self.request_id,"generation":receipt.generation,"observed_generation":self.observed_generation,
            "clock":"monotonic_us","setup_us":self.setup_us,"submit_to_acceptance_us":acceptance.submission_us/2,
            "accepted_us":self.before_us+half,"alignment_error_us":error,"direct_read_us":acceptance.direct_read_us,
            "invalidation_us":self.invalidation_us,"refresh_started_us":self.session_us,
            "queue_us":self.read_started_us-self.session_finished_us,"read_us":self.read_finished_us-self.read_started_us,
            "refresh_finished_us":self.read_finished_us,"selected_us":self.selected_us,"rendered_us":self.rendered_us,
        }))
    }
}

async fn capture(
    root: &Path,
    browser: &Value,
    condition: &str,
    index: u64,
    previous: &mut u64,
) -> EvidenceResult<[Value; 2]> {
    let probe = Probe::read(root, browser, condition)?;
    let acceptance: Acceptance = load(root, &format!("{condition}-{index}-receipt.json"))?;
    let key = format!("{}-{index}", probe.fixture);
    let owner = client(browser, &probe.name)?;
    let session = owner.task_session().await?;
    let version = ProtocolVersion::CURRENT;
    let query = WorkflowReceiptQuery {
        major: version.major,
        minor: version.minor,
        workflow: Some(probe.workflow.clone()),
    };
    let generation = probe
        .generation
        .checked_add(index * 2)
        .ok_or("probe generation overflow")?;
    let request = serde_json::to_value(observation::pause_request(generation, &key))?;
    ensure(
        session.actor_id == probe.actor
            && session.daemon_id == probe.installation
            && generation.checked_add(1) == Some(acceptance.receipt.generation)
            && acceptance.receipt.request_id == key
            && owner.verify_workflow_receipt(&query, &request).await? == acceptance.receipt,
        "recorded submission does not identify this trial's accepted edit",
    )?;
    let first: Display = load(root, &format!("{condition}-{index}-first.json"))?;
    let second: Display = load(root, &format!("{condition}-{index}-second.json"))?;
    let pair = [
        first.observation(&probe, &acceptance, "first")?,
        second.observation(&probe, &acceptance, "second")?,
    ];
    let (end, diagnostics) =
        correlation::record(root, &probe, &acceptance, [&first, &second], *previous).await?;
    save(
        root,
        &format!("{condition}-{index}-delivery.json"),
        &diagnostics,
    )?;
    *previous = end;
    Ok(pair)
}

fn verify(
    root: &Path,
    name: &str,
    traces: &[Value; 2],
    pass: bool,
    deadline: Instant,
) -> EvidenceResult {
    let trial = root.join(name);
    fs::create_dir(&trial)?;
    let [first, second] = traces;
    save(&trial, "first.json", first)?;
    save(&trial, "second.json", second)?;
    let executable = root
        .join("tools")
        .join(format!("compare-delivery{}", std::env::consts::EXE_SUFFIX))
        .canonicalize()?;
    let output = run_probe(
        Command::new(executable).arg("verify").current_dir(&trial),
        Duration::from_secs(5),
        deadline,
    )?;
    let expected = if pass { b"pass" } else { b"fail" };
    ensure(
        output.status.success() == pass && fs::read(trial.join("verdict.txt"))? == expected,
        "comparison verdict disagrees with the observed pair",
    )
}

fn distributions(trials: &[[Value; 2]]) -> EvidenceResult<Value> {
    let mut result = serde_json::Map::new();
    for (client, id) in ["first", "second"].into_iter().enumerate() {
        let mut stores = serde_json::Map::new();
        for condition in ["fresh", "populated"] {
            let mut timings = serde_json::Map::new();
            for (metric, end, start) in [
                ("setup", "setup_us", None),
                ("submission_estimate", "submit_to_acceptance_us", None),
                ("alignment_error", "alignment_error_us", None),
                ("direct", "direct_read_us", None),
                ("invalidation", "invalidation_us", Some("accepted_us")),
                ("dispatch", "refresh_started_us", Some("invalidation_us")),
                ("queue", "queue_us", None),
                ("read", "read_us", None),
                ("refresh", "refresh_finished_us", Some("refresh_started_us")),
                ("selection", "selected_us", Some("refresh_finished_us")),
                ("frame", "rendered_us", Some("selected_us")),
                ("total", "rendered_us", Some("accepted_us")),
            ] {
                let mut samples = Vec::new();
                for pair in trials {
                    let row = pair
                        .get(client)
                        .and_then(|trace| trace.get(condition))
                        .ok_or("missing client")?;
                    let field = |key: &str| {
                        row.get(key)
                            .and_then(Value::as_u64)
                            .ok_or("missing duration")
                    };
                    let duration = field(end)?
                        .checked_sub(start.map(field).transpose()?.unwrap_or(0))
                        .ok_or("negative duration")?;
                    samples.push(duration);
                }
                samples.sort_unstable();
                timings.insert(
                    metric.into(),
                    json!({
                        "median_us":samples.get(samples.len()/2).ok_or("empty distribution")?,
                        "max_us":samples.last().ok_or("missing maximum")?
                    }),
                );
            }
            stores.insert(condition.into(), Value::Object(timings));
        }
        result.insert(id.into(), Value::Object(stores));
    }
    Ok(Value::Object(result))
}

pub(super) async fn publish(
    root: &Path,
    browser: &Value,
    owner: &ControlClient,
    deadline: Instant,
) -> EvidenceResult {
    let investigation = load(root, "investigation.json")?;
    let view = reviewed(owner, &investigation).await?;
    let mut trials = Vec::new();
    let mut fresh_end = 0;
    let mut populated_end = 0;
    for index in 0..REPETITIONS {
        let [a, b] = capture(root, browser, "fresh", index, &mut fresh_end).await?;
        let [c, d] = capture(root, browser, "populated", index, &mut populated_end).await?;
        let pair = [
            json!({"client_id":"first","fresh":a,"populated":c}),
            json!({"client_id":"second","fresh":b,"populated":d}),
        ];
        verify(root, &format!("pair-{index}"), &pair, true, deadline)?;
        trials.push(pair);
    }
    let [first, second, ..] = trials.as_slice() else {
        return Err("multiple pairs required".into());
    };
    let [left, _] = first;
    let [_, right] = second;
    verify(
        root,
        "mixed",
        &[left.clone(), right.clone()],
        false,
        deadline,
    )?;
    let mut missing = first.clone();
    missing
        .first_mut()
        .and_then(|row| row.get_mut("fresh"))
        .and_then(Value::as_object_mut)
        .ok_or("missing first observation")?
        .remove("rendered_us");
    verify(root, "incomplete", &missing, false, deadline)?;
    // Select before measuring. A slow or inconsistent first pair cannot be
    // replaced with a later one to get a positive workflow verdict.
    save(
        root,
        "distribution.json",
        &json!({"trials":trials.len(),"protected_trial":0,"timeouts":0,"resyncs":0,"overloads":0,
        "distributions":distributions(&trials)?}),
    )?;
    prepare_traces(root, owner, &view, first.clone()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exhausted_visit_cannot_start_another_comparison() -> EvidenceResult {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        fs::create_dir_all(
            root.join("tools")
                .join(format!("compare-delivery{}", std::env::consts::EXE_SUFFIX)),
        )?;
        let traces = [json!({}), json!({})];
        let error = verify(root, "mixed", &traces, false, Instant::now())
            .err()
            .ok_or("expired comparison succeeded")?;
        assert_eq!(
            error.to_string(),
            "child command deadline exhausted before spawn"
        );
        Ok(())
    }

    #[test]
    fn both_clock_origins_need_a_complete_refresh_after_the_sender_returns() -> EvidenceResult {
        let probe = Probe {
            name: "b".into(),
            fixture: "fresh-sample".into(),
            installation: "daemon".into(),
            workflow: "probe".into(),
            title: "probe".into(),
            actor: "reader".into(),
            generation: 1,
            repetitions: REPETITIONS,
        };
        let acceptance = Acceptance {
            receipt: WorkflowReceipt {
                renewal: None,
                request_id: "edit".into(),
                workflow_id: "probe".into(),
                generation: 2,
                aliases: Default::default(),
            },
            submission_us: 201,
            direct_read_us: 40,
            submission_id: 1,
            direct_read_id: 2,
        };
        let reading = |origin: u64| Display {
            session_id: 3,
            read_id: 4,
            client_id: "first".into(),
            installation: "daemon".into(),
            actor: "reader".into(),
            workflow: "probe".into(),
            request_id: "edit".into(),
            observed_generation: 2,
            setup_us: 2_000,
            before_us: origin,
            after_us: origin + 501,
            invalidation_us: origin + 600,
            session_us: origin + 610,
            session_finished_us: origin + 640,
            read_started_us: origin + 650,
            read_finished_us: origin + 680,
            selected_us: origin + 700,
            rendered_us: origin + 750,
            resyncs: 0,
            timeouts: 0,
            overloads: 0,
        };
        let row = |display: Display| display.observation(&probe, &acceptance, "first");
        let rows = || {
            [
                (1, "change"),
                (2, "workflow"),
                (3, "session"),
                (4, "workflow"),
                (5, "session"),
                (6, "workflow"),
            ]
            .into_iter()
            .map(|(id, operation)| {
                (
                    id,
                    delivery::Row {
                        id,
                        operation: operation.into(),
                        status: 200,
                        valid: true,
                        enqueued_us: id * 20,
                        dequeued_us: id * 20 + 2,
                        completed_us: id * 20 + 5,
                        response_us: id * 20 + 9,
                        tasks: 0,
                        task_bytes: 0,
                        artifacts: 0,
                        artifact_bytes: 0,
                    },
                )
            })
            .collect()
        };
        let a = reading(2_000);
        let b = Display {
            client_id: "second".into(),
            session_id: 5,
            read_id: 6,
            ..reading(20_000)
        };
        let correlate = |rows, second: &Display, previous| {
            correlation::match_rows(rows, &acceptance, [&a, second], previous)
        };
        let (end, stages) = correlate(rows(), &b, 0)?;
        assert_eq!(end, 129);
        assert_eq!(stages.pointer("/second/read/service_us"), Some(&json!(3)));
        assert!(correlate(rows(), &a, 0).is_err());
        assert!(correlate(rows(), &b, end).is_err());
        for id in [1, 2, 3, 4, 5, 6] {
            let mut missing = rows();
            missing.remove(&id);
            assert!(correlate(missing, &b, 0).is_err());
            let mut wrong = rows();
            wrong.get_mut(&id).ok_or("missing request")?.operation = "search".into();
            assert!(correlate(wrong, &b, 0).is_err());
        }
        for origin in [2_000, 20_000] {
            let measured = row(reading(origin))?;
            assert_eq!(measured.get("accepted_us"), Some(&json!(origin + 250)));
            assert_eq!(measured.get("alignment_error_us"), Some(&json!(1_250)));
            assert_eq!(measured.get("queue_us"), Some(&json!(10)));
            assert_eq!(measured.get("read_us"), Some(&json!(30)));
            assert_eq!(measured.get("submit_to_acceptance_us"), Some(&json!(100)));
            for invalid in [
                Display {
                    request_id: "other".into(),
                    ..reading(origin)
                },
                Display {
                    observed_generation: 1,
                    ..reading(origin)
                },
                Display {
                    installation: "elsewhere".into(),
                    ..reading(origin)
                },
                Display {
                    actor: "other".into(),
                    ..reading(origin)
                },
                Display {
                    after_us: origin + 601,
                    ..reading(origin)
                },
                Display {
                    after_us: origin + 240,
                    ..reading(origin)
                },
                Display {
                    read_started_us: origin + 599,
                    ..reading(origin)
                },
                Display {
                    rendered_us: origin + 700,
                    ..reading(origin)
                },
                Display {
                    resyncs: 1,
                    ..reading(origin)
                },
                Display {
                    timeouts: 1,
                    ..reading(origin)
                },
                Display {
                    overloads: 1,
                    ..reading(origin)
                },
            ] {
                assert!(row(invalid).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn distributions_keep_each_client_and_condition_separate() -> EvidenceResult {
        let sample = |delay: u64| {
            json!({
                "setup_us":20,"submit_to_acceptance_us":2,"alignment_error_us":1,"direct_read_us":5,
                "accepted_us":100,"invalidation_us":100+delay,"queue_us":1,"read_us":2,
                "refresh_started_us":100+delay,"refresh_finished_us":110+delay,
                "selected_us":111+delay,"rendered_us":120+delay,
            })
        };
        let trials = [91, 1, 7, 9, 20].map(|delay| {
            [
                json!({"fresh":sample(delay),"populated":sample(delay+10)}),
                json!({"fresh":sample(delay+20),"populated":sample(delay+30)}),
            ]
        });
        let summary = distributions(&trials)?;
        assert_eq!(
            summary.pointer("/first/fresh/invalidation/median_us"),
            Some(&json!(9))
        );
        assert_eq!(
            summary.pointer("/second/populated/total/max_us"),
            Some(&json!(141))
        );
        assert_eq!(
            summary.pointer("/first/populated/frame/max_us"),
            Some(&json!(9))
        );
        assert!(distributions(&[]).is_err());
        assert!(distributions(&[[json!({}), json!({})]]).is_err());
        Ok(())
    }
}
