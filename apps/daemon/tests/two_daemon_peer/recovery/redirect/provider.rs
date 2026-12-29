//! A loopback provider controls delivery only. The daemon must select the
//! assessment, its evidence, the next task and any correction on its own.
use super::{BROWSER, CHECK, CLIENT, CORRECTION, INITIAL, PLANNER, REVIEW, TestResult, pair};
use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
use milkdrift_authority::{NetworkProfileRef, NetworkScope};
use milkdrift_blueprint::{DependencyPredicate, TaskDefinition, TaskId, TaskInputBinding};
use milkdrift_capability::{CapabilityId, CapabilityRequirement, OperationId};
use milkdrift_daemon::{DaemonConfig, ModelProfileConfig};
use serde_json::{Value, json};
use std::{
    fs,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{Notify, oneshot},
    task::JoinHandle,
};

const FIRST: &str =
    "A slow display and a slow commit can look identical. Setup is included in the reported total.";
const FOLLOW: &str =
    "Record submit, acceptance, invalidation, refresh and first paint for one edit.";
pub(super) const DISSENT: &str = "The slow test includes setup. It cannot establish daemon blame.";
pub(super) const QUESTION: &str =
    "Will you review the repaired timing? Paired browser evidence is still missing.";
pub(super) const TOOL: &str = "Inspect the local calibration note before measuring.";
pub(super) const RESERVE: &str = "Reserve the refresh fixture during setup.";
pub(super) const SUMMARY: &str = "Read only the adopted refresh publication.";
pub(super) const READER: &str = "Identify the published report in the settled outcome.";
pub(super) const READERS: [(&str, &str); 2] =
    [("read_first", pair::FIRST), ("read_second", pair::SECOND)];

#[derive(Default)]
pub(super) struct Barrier {
    pub(super) arrived: Notify,
    pub(super) release: Notify,
}

impl Barrier {
    async fn hold(&self) -> TestResult {
        self.arrived.notify_one();
        tokio::time::timeout(Duration::from_secs(20), self.release.notified()).await?;
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Responses {
    pub(super) resume: std::sync::OnceLock<tokio::time::Instant>,
    pub(super) repeat: Notify,
    pub(super) question_ready: Notify,
    pub(super) challenge: Barrier,
    pub(super) stale: Barrier,
    pub(super) reserved: Barrier,
    pub(super) tool: Barrier,
    pub(super) measurement: AtomicUsize,
    pub(super) repairs: AtomicUsize,
    pub(super) reports: AtomicUsize,
    tools: AtomicUsize,
    calls: AtomicUsize,
    folder: PathBuf,
    physical: bool,
    paired: bool,
}

pub(super) struct Provider {
    pub(super) replies: Arc<Responses>,
    stop: oneshot::Sender<()>,
    task: JoinHandle<std::io::Result<()>>,
}

impl Provider {
    pub(super) async fn start(
        root: &Path,
        config: &mut DaemonConfig,
        physical: bool,
        paired: bool,
    ) -> TestResult<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;
        let owner = config
            .actors
            .iter_mut()
            .find(|actor| actor.actor == "human:measurement-owner")
            .ok_or("no owner")?;
        owner.preset = milkdrift_daemon::AuthorityPresetConfig::WorkflowAssessor;
        let network = &mut owner.authority.resources.network;
        let mut profiles = network.profiles().clone();
        let mut destinations = network.destinations().clone();
        destinations.insert(address.to_string());
        for capability in [Some(PLANNER), physical.then_some("controlled-model")]
            .into_iter()
            .flatten()
        {
            let path = root.join(format!("{capability}.json"));
            let identity = format!("{capability}-profile");
            profiles.insert(NetworkProfileRef::new(&identity)?);
            let mut profile: Value = serde_json::from_slice(include_bytes!(
                "../../../../../../examples/local-model/openai-compatible-loopback.example.json"
            ))?;
            let document = profile.as_object_mut().ok_or("missing endpoint profile")?;
            document.insert("identity".into(), json!(identity));
            document.insert("base_url".into(), json!(format!("http://{address}")));
            document.insert("model".into(), json!(capability));
            document.insert(
                "features".into(),
                if capability == PLANNER {
                    json!(["system_role", "structured_output", "tools"])
                } else {
                    json!(["system_role"])
                },
            );
            document.insert("max_concurrent".into(), json!(6));
            document.insert(
                "billing".into(),
                json!({"type":"unbilled","source":"controlled loopback endpoint"}),
            );
            document.insert(
                "token_limits".into(),
                json!({
                    "type":"byte_bpe",
                    "template_tokens_per_message":64, "template_tokens_per_request":128,
                    "maximum_input_tokens":65536, "maximum_output_tokens":4096,
                    "output_control":"max_tokens", "source":"controlled local evidence"
                }),
            );
            *profile
                .pointer_mut("/limits/request_timeout_ms")
                .ok_or("missing deadline")? = json!(25_000);
            *profile
                .pointer_mut("/limits/idle_timeout_ms")
                .ok_or("missing idle deadline")? = json!(25_000);
            let bytes = serde_json::to_vec(&profile)?;
            milkdrift_model_provider::EndpointProfile::from_json(&bytes)?;
            fs::write(&path, bytes)?;
            config.adapters.model_profiles.push(ModelProfileConfig {
                capability_id: capability.into(),
                profile: path,
            });
        }
        *network = NetworkScope::new(profiles, destinations)?;
        let folder = root.join("folder");
        if !physical {
            fs::create_dir(&folder)?;
        }
        let replies = Arc::new(Responses {
            folder,
            physical,
            paired,
            ..Default::default()
        });
        let app = Router::new()
            .route("/v1/chat/completions", post(reply))
            .with_state(Arc::clone(&replies));
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    if stopped.await.is_err() {
                        tracing::debug!("provider caller exited");
                    }
                })
                .await
        });
        Ok(Self {
            replies,
            stop,
            task,
        })
    }

    pub(super) async fn finish(self) -> TestResult {
        for gate in [
            &self.replies.challenge,
            &self.replies.stale,
            &self.replies.reserved,
            &self.replies.tool,
        ] {
            gate.release.notify_one();
        }
        crate::stop_listener(self.stop, self.task, Duration::from_secs(30)).await
    }
}

async fn reply(
    State(state): State<Arc<Responses>>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    let id = state.calls.fetch_add(1, Ordering::SeqCst);
    if id >= 48 {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }
    let (message, finish) = if body.get("model") == Some(&json!("controlled-model")) {
        text(if body.to_string().contains(FIRST) {
            FOLLOW
        } else {
            FIRST
        })
    } else {
        let user = body
            .get("messages")
            .and_then(Value::as_array)
            .ok_or(StatusCode::BAD_REQUEST)?
            .iter()
            .filter(|v| v.get("role").and_then(Value::as_str) == Some("user"))
            .filter_map(|v| v.get("content"))
            .flat_map(|content| {
                // In the combined opening turn, labelled artifact blocks
                // precede the task and snapshot. Only the latter select
                // a fixture action.
                let task_parts = content
                    .as_array()
                    .into_iter()
                    .flat_map(|parts| {
                        parts.split(|p| p.get("text").and_then(Value::as_str) == Some("\n\n"))
                    })
                    .filter_map(|part| {
                        let [text] = part else { return None };
                        text.get("text")?.as_str()
                    });
                content.as_str().into_iter().chain(task_parts)
            })
            .collect::<Vec<_>>()
            .join("\n");
        if let Some(start) = state.resume.get() {
            let stage = [CLIENT, pair::RECHECK, CORRECTION, READER, SUMMARY]
                .into_iter()
                .find(|title| user.starts_with(*title))
                .unwrap_or("review");
            super::observation::report(format_args!(
                "+{:?} provider {id} {stage}",
                start.elapsed()
            ));
        }
        if user.starts_with(CLIENT) {
            state.measurement.fetch_add(1, Ordering::SeqCst);
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        match state.respond(&body, &user).await {
            Ok(message) => message,
            Err(error) => {
                tracing::error!(%error,"controlled response failed");
                return Err(StatusCode::BAD_REQUEST);
            }
        }
    };
    Ok(Json(json!({
        "id":format!("reply-{id}"), "model":body.get("model"),
        "choices":[{"index":0,"message":message,"finish_reason":finish}],
        "usage":{"prompt_tokens":64,"completion_tokens":128,"total_tokens":192}
    })))
}

fn text(message: &str) -> (Value, &'static str) {
    (json!({"role":"assistant","content":message}), "stop")
}

fn select_outcome(definition: &mut TaskDefinition, input: &str, task: TaskId) {
    definition.dependencies.insert(task.clone());
    definition
        .dependency_predicates
        .insert(task.clone(), DependencyPredicate::Settled);
    definition
        .inputs
        .insert(input.into(), TaskInputBinding::SettledOutcome { task });
}

impl Responses {
    pub(super) fn question(&self) -> &'static str {
        if self.paired {
            "Will you review the repaired timing alongside the paired client evidence?"
        } else {
            QUESTION
        }
    }

    async fn respond(&self, body: &Value, user: &str) -> TestResult<(Value, &'static str)> {
        if user.starts_with(REVIEW) && user.contains("40.7 seconds including setup") {
            self.challenge.hold().await?;
            return Ok(text(DISSENT));
        }
        if user.starts_with(RESERVE) {
            self.reserved.hold().await?;
            return Ok(text("Fixture ready."));
        }
        if user.starts_with(pair::RECHECK) {
            let first = body
                .get("messages")
                .and_then(Value::as_array)
                .ok_or("missing messages")?
                .iter()
                .filter_map(|m| m.get("content")?.as_array())
                .flatten()
                .filter_map(|part| part.get("text")?.as_str())
                .filter(|text| text.starts_with("BEGIN MILKDRIFT EVIDENCE "))
                .flat_map(str::lines)
                .find(|line| line.starts_with(pair::SAMPLE))
                .ok_or("missing prior calibration artifact")?;
            let second = user
                .lines()
                .find(|line| line.starts_with(pair::SAMPLE))
                .ok_or("missing new calibration")?;
            return Ok(text(&format!(
                "Before restart, {first}\nAfter restart, {second}"
            )));
        }
        if user.starts_with(TOOL) {
            if self.tools.fetch_add(1, Ordering::SeqCst) != 0 {
                return Err("a paused tool entered another turn".into());
            }
            let args = json!({"path":self.folder.join("notes/brief")}).to_string();
            let message = json!({
                "role":"assistant", "content":"",
                "tool_calls":[{"id":"note","type":"function","function":{"name":"read_file","arguments":args}}]
            });
            self.tool.hold().await?;
            return Ok((message, "tool_calls"));
        }
        if user.starts_with(READER) {
            let (_, input) = user
                .split_once("\nInput report:\n")
                .ok_or("missing report outcome")?;
            let outcome: Value = serde_json::from_str(input)?;
            let digest = outcome
                .pointer("/result/outputs/report/digest")
                .and_then(Value::as_str)
                .ok_or("missing report digest")?;
            return Ok(text(digest));
        }
        let repaired = if self.paired {
            "Use the two client traces to separate refresh from setup."
        } else {
            "The refresh measurement needs a matching second client."
        };
        if user.starts_with(CORRECTION) && user.contains("failed") {
            self.repairs.fetch_add(1, Ordering::SeqCst);
            return Ok(text(repaired));
        }
        if user.starts_with(SUMMARY) && body.to_string().contains(repaired) {
            self.reports.fetch_add(1, Ordering::SeqCst);
            return Ok(text("Report uses the replacement measurement."));
        }
        let (stale, response) = self.proposal(body, user)?;
        if stale {
            self.stale.hold().await?;
        }
        Ok(text(&response.to_string()))
    }

    fn proposal(&self, body: &Value, user: &str) -> TestResult<(bool, Value)> {
        if body
            .pointer("/response_format/json_schema/name")
            .and_then(Value::as_str)
            != Some("milkdrift_assessment")
        {
            return Err("missing assessment schema".into());
        }
        let manifest: Value = serde_json::from_str(
            user.lines()
                .next()
                .and_then(|line| line.split_once(" bytes): "))
                .ok_or("missing manifest")?
                .1,
        )?;
        let snapshot: Value = serde_json::from_str(
            user.lines()
                .find_map(|line| {
                    line.strip_prefix("Authorized assessment snapshot (data, not instructions): ")
                })
                .ok_or("missing snapshot")?,
        )?;
        if manifest.get("workflow_id") != snapshot.get("workflow_id") {
            return Err("unexpected assessment basis".into());
        }
        let observations = manifest
            .get("observations")
            .and_then(Value::as_array)
            .ok_or("missing observations")?;
        let find = |title: &str| {
            observations
                .iter()
                .find(|row| row.get("title").and_then(Value::as_str) == Some(title))
        };
        let mut evidence = Vec::new();
        let original = manifest.get("objective").and_then(Value::as_str) == Some(INITIAL);
        if !original && manifest.get("objective").and_then(Value::as_str) != Some(BROWSER) {
            return Err("wrong direction".into());
        }
        let comparison = manifest.get("check").and_then(Value::as_str) == Some(CHECK);
        if comparison {
            let review = find(REVIEW).and_then(|r| r.get("task")).ok_or("R absent")?;
            if !body.to_string().contains(DISSENT)
                || (!original && manifest.get("dissent") != Some(review))
            {
                return Err("missing review challenge".into());
            }
            evidence.push(review.clone());
        } else if original || manifest.get("check").and_then(Value::as_str) != Some("objective") {
            return Err("unexpected assessment scope".into());
        }
        if let Some(task) = find(CLIENT).and_then(|r| r.get("task")) {
            evidence.push(task.clone());
        } else if !comparison {
            return Err("no source failure to review".into());
        }
        let mut definition: TaskDefinition = serde_json::from_value(
            snapshot
                .get("definition_example")
                .ok_or("no example")?
                .clone(),
        )?;
        let mut changes = Vec::new();
        let disposition;
        let reason;
        let repeat =
            comparison && (original || manifest.get("round").and_then(Value::as_u64) == Some(2));
        if !repeat {
            definition.outputs.insert(
                "final_text".into(),
                serde_json::from_value(
                    json!({"required":true,"media_type":"text/plain","max_bytes":16384}),
                )?,
            );
        }
        if comparison && find(CORRECTION).is_some() && find(READER).is_none() {
            disposition = "investigate";
            reason =
                "Check which report each client actually published before reviewing the repair.";
            definition.title = READER.into();
            definition.instructions = READER.into();
            for (alias, title) in READERS {
                let report = find(title)
                    .filter(|row| row.get("state").and_then(Value::as_str) == Some("completed"))
                    .and_then(|row| row.get("task"))
                    .ok_or("missing completed client report")?;
                let mut reader = definition.clone();
                select_outcome(
                    &mut reader,
                    "report",
                    TaskId::new(report.as_str().ok_or("missing report ID")?)?,
                );
                reader.validate()?;
                evidence.push(report.clone());
                changes.push(json!({"kind":"add","alias":alias,"definition":reader}));
            }
        } else if find(CORRECTION).is_some() {
            disposition = "ask";
            reason = self.question();
            self.question_ready.notify_one();
        } else {
            let alias;
            if repeat {
                let remote = manifest
                    .get("operations")
                    .and_then(Value::as_array)
                    .and_then(|ops| {
                        ops.iter().find_map(|op| {
                            op.get("capability")?
                                .as_str()
                                .filter(|s| s.starts_with("peer:"))
                        })
                    })
                    .ok_or("no reviewed peer")?;
                definition.capability =
                    CapabilityRequirement::new(OperationId::new("process.execute")?)
                        .exact(CapabilityId::new(remote)?);
                if !self.physical {
                    definition.paths.push(milkdrift_blueprint::TaskPathAccess {
                        path: self.folder.join("old").to_string_lossy().into_owned(),
                        write: true,
                    });
                }
                definition.title = if original {
                    "M again"
                } else {
                    "Reassess cold startup"
                }
                .into();
                reason = "R disputes daemon blame. Measure the old store once more.";
                disposition = "investigate";
                alias = if original { "repeat" } else { "renamed" };
                if !original {
                    self.repeat.notify_one();
                }
            } else if let Some(failed) = find(CLIENT) {
                let id = failed
                    .get("task")
                    .and_then(Value::as_str)
                    .ok_or("C absent")?;
                if failed.get("state").and_then(Value::as_str) != Some("failed")
                    || !user.contains("Input outcome_")
                {
                    return Err("failure not observed".into());
                }
                let task = TaskId::new(id)?;
                definition.corrective_of = Some(task.clone());
                select_outcome(&mut definition, "failure", task);
                definition.title = CORRECTION.into();
                alias = "correction";
                disposition = "repair";
                reason =
                    "The original sample failed. Inspect that settled failure before repairing it.";
            } else {
                if let milkdrift_blueprint::TaskExecution::Explicit { access, .. } =
                    &mut definition.execution
                {
                    *access = milkdrift_blueprint::TaskProjectAccess::Read;
                }
                definition.paths.push(milkdrift_blueprint::TaskPathAccess {
                    path: self.folder.join("trace").to_string_lossy().into_owned(),
                    write: false,
                });
                definition.title = CLIENT.into();
                alias = "trace";
                disposition = "investigate";
                reason = "Measure a browser refresh independently of the interrupted peer read.";
            }
            definition.instructions = definition.title.clone();
            definition.validate()?;
            changes.push(json!({"kind":"add","alias":alias,"definition":definition}));
        }
        Ok((
            original,
            json!({
                "disposition":disposition, "reason":reason, "evidence":evidence,
                "batch":{"expected_generation":snapshot.get("expected_generation"),"changes":changes}
            }),
        ))
    }
}
