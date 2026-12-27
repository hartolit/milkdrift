//! Combine the peer interruption with an in-flight assessment. The controlled
//! HTTP endpoint holds responses. It never submits work on the owner's behalf.
#[path = "redirect/allowance.rs"]
mod allowance;
#[path = "redirect/completion.rs"]
mod completion;
#[path = "redirect/observation.rs"]
mod observation;
#[path = "redirect/pair.rs"]
mod pair;
#[path = "redirect/provider.rs"]
mod provider;
#[path = "redirect/return_visit.rs"]
mod return_visit;
#[path = "redirect/services.rs"]
mod services;
use super::{
    Accepted, BinaryDaemon, ClientError, ControlClient, DaemonConfig, ErrorCode, Ipv4Addr,
    OPERATOR_TOKEN, OWNER_TOKEN, Path, PathBuf, REVIEW_TOKEN, Recovery, Relay, TcpListener,
    TempDir, TestResult, Url, control_client, fs, investigation, origin_configuration,
    placement_config, remote_request, start_plan, wait_status,
};
use futures_util::FutureExt;
use milkdrift_control_protocol::{
    task_execution::{TaskExecutionDto, TaskProjectAccessDto},
    tasks::{
        AssessmentDto, ChangeWorkflowRequest, CreateWorkflowRequest, DirectionPreviewRequest,
        InputBinding, InputValue, NewTaskDto, PathAccess, ProtectedCheckDto, TaskChangeDto,
        TaskDefinitionDto, TaskReadDto, TaskStateDto, TaskToolDto, WorkflowDecisionDto,
        WorkflowOperationDto, WorkflowReadDto, WorkflowReceipt,
    },
};
use observation::{wait, wait_after};
pub(super) use pair::{Traces, comparison};
use provider::{Provider, Responses};
use serde_json::json;
use services::Services;
use std::{
    os::unix::fs::PermissionsExt, panic::AssertUnwindSafe, sync::atomic::Ordering, time::Duration,
};
use tokio::time::timeout;

const PLANNER: &str = "controlled-planner";
const REVIEW: &str = "R · Challenge the daemon explanation";
const INITIAL: &str = "Test whether the old store causes the delay.";
const BROWSER: &str = "Measure browser refresh independently of the daemon.";
const CHECK: &str = "Paired client delivery";
const CLIENT: &str = "C · Trace the browser refresh";
const CORRECTION: &str = "Repair the refresh trace";
const WAIT: Duration = Duration::from_secs(12);

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn lost_peer_reply_does_not_restore_the_old_direction_or_repeat_a_paused_measurement()
-> TestResult {
    run(false, None).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
#[ignore = "requires the approved local Podman image, isolated rootless user session and compare-delivery"]
async fn project_method_redirect_and_late_peer_proof() -> TestResult {
    run(true, None).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
#[ignore = "requires a fresh pair of client observations, the approved Podman worker and compare-delivery"]
async fn interrupted_pair_requires_owner_approval_before_finish() -> TestResult {
    let traces = Traces::read()?;
    run(true, Some(&traces)).await
}

async fn run(physical: bool, traces: Option<&Traces>) -> TestResult {
    observation::enable_delivery_log()?;
    let parent = if physical {
        PathBuf::from(std::env::var("MILKDRIFT_LINUX_EVIDENCE_PARENT")?)
    } else {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target")
    }
    .canonicalize()?;
    let mut origin = tempfile::Builder::new()
        .prefix("redirect-")
        .tempdir_in(&parent)?;
    let mut serving = tempfile::Builder::new()
        .prefix("serving-")
        .tempdir_in(&parent)?;
    for root in [&origin, &serving] {
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700))?;
    }
    if physical {
        origin.disable_cleanup(true);
        serving.disable_cleanup(true);
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let mut services = Services::new(Relay::start(Recovery::Redirect, &listener).await?);
    // Keep resources outside the unwind boundary. Only shutdown may use
    // them after an assertion failed, and the original panic still fails the test.
    let result = AssertUnwindSafe(investigate(
        &mut services,
        &origin,
        &serving,
        listener,
        physical,
        traces,
    ))
    .catch_unwind()
    .await;
    let shutdown = services
        .shutdown(&origin, matches!(result, Ok(Ok(_))))
        .await;
    let workflow = match result {
        Ok(Ok(workflow)) => workflow,
        Ok(Err(error)) => {
            return Err(format!("investigation failed ({error}), shutdown {shutdown:?}").into());
        }
        Err(panic) => {
            observation::report(format_args!(
                "after assertion failure, shutdown {shutdown:?}"
            ));
            std::panic::resume_unwind(panic);
        }
    };
    shutdown?;
    assert_eq!(
        fs::read_to_string(serving.path().join("entries"))?,
        super::MEASUREMENT
    );
    return_visit::verify_steps(&origin, &workflow)?;
    if physical {
        serving.close()?;
    }
    Ok(())
}

async fn investigate(
    services: &mut Services,
    origin: &TempDir,
    serving: &TempDir,
    listener: TcpListener,
    physical: bool,
    traces: Option<&Traces>,
) -> TestResult<String> {
    let relay = &mut services.relay;
    let mut config = origin_configuration(origin, &relay.endpoint, Recovery::Redirect)?;
    let provider = services
        .provider
        .insert(Provider::start(origin.path(), &mut config, physical, traces.is_some()).await?);
    let network = config
        .actors
        .iter()
        .find(|actor| actor.actor == "human:measurement-owner")
        .ok_or("no owner")?
        .authority
        .resources
        .network
        .clone();
    config
        .actors
        .first_mut()
        .ok_or("no operator")?
        .authority
        .resources
        .network = network;
    pair::configure(origin.path(), &mut config, physical)?;
    if physical {
        investigation::prepare(origin, &mut config)?;
    }
    let folder = origin.path().join("folder");
    for subdir in ["trace", "notes", "old"] {
        fs::create_dir(folder.join(subdir))?;
    }
    fs::write(folder.join("notes/brief"), "Independent local calibration.")?;
    let path = origin.path().join("daemon.toml");
    fs::write(&path, toml::to_string(&config)?)?;
    let first = services.first.insert(
        BinaryDaemon::start(
            &path,
            Url::parse("http://127.0.0.1:0/")?,
            origin.path(),
            |endpoint| control_client(endpoint, OWNER_TOKEN),
            |dir| fs::read_to_string(dir.join("daemon.stderr")).unwrap_or_default(),
        )
        .await?,
    );
    let mut host = placement_config(serving, "peer-a", "peer-b", &first.endpoint, "measurement")?;
    normal_maintenance(&mut host);
    // Spare capacity ensures a reworded M must be refused on its substance
    // even while the original invocation occupies a real serving permit.
    let profile = host
        .adapters
        .process_profiles
        .first()
        .ok_or("no serving process")?;
    let mut serving_process: serde_json::Value = serde_json::from_slice(&fs::read(profile)?)?;
    *serving_process
        .pointer_mut("/profile/max_concurrent")
        .ok_or("missing serving bound")? = json!(2);
    fs::write(profile, serde_json::to_vec(&serving_process)?)?;
    if physical {
        investigation::measurement(serving, &host, &mut services.fixture).await?;
    }
    let server = services
        .server
        .insert(start_plan(host.validate(serving.path())?, listener).await?);
    let operator = control_client(&first.endpoint, OPERATOR_TOKEN)?;
    assert!(operator.peer_action("peer-a", "connect").await?.connected);
    let request = opening(&first.client, &folder, physical).await?;
    let receipt = if physical {
        investigation::begin(
            origin,
            &operator,
            &first.client,
            request,
            &first.endpoint,
            traces,
            &mut services.installation,
        )
        .await?
    } else {
        first.client.create_workflow(&request).await?
    };
    drop(operator);
    let workflow = &receipt.workflow_id;
    let measured = alias(&receipt, "repository-0")?;
    let accepted = relay.acceptance().await?;
    let original = first.client.task(workflow, measured).await?;
    assert_eq!(original.state, TaskStateDto::Running);
    assert!(original.frozen.as_ref().is_some_and(|s| s.entered));
    if !physical {
        let reports = comparison(&first.client, workflow, None).await?;
        let initial: Vec<_> = receipt.aliases.values().cloned().collect();
        enroll(
            &first.client,
            &reports,
            &original.definition.capability.id,
            &initial,
            &[],
        )
        .await?;
    }
    let key = if traces.is_some() {
        pair::PAIRED
    } else {
        pair::UNPAIRED
    };
    let reports = first.client.workflow_receipt(key).await?;
    assert_eq!(reports.workflow_id, *workflow);
    let carry = authorize(
        &first.client,
        &receipt,
        &reports,
        physical && traces.is_none(),
    )
    .await?;
    // Drop the client's connection pool, including its idle HTTP connections.
    // The binary owner keeps only an unused handle until cleanup.
    drop(std::mem::replace(
        &mut first.client,
        control_client(&first.endpoint, OWNER_TOKEN)?,
    ));
    let replies = &provider.replies;
    timeout(WAIT, replies.challenge.arrived.notified()).await?;
    replies.challenge.release.notify_one();
    timeout(WAIT, replies.stale.arrived.notified()).await?;
    let second = control_client(&first.endpoint, OWNER_TOKEN)?.with_daemon_identity("peer-b")?;
    let generation = redirect(&second, &receipt, carry, traces.is_some()).await?;
    replies.stale.release.notify_one();
    let rejected = wait_after(&second, workflow, replies.repeat.notified(), WAIT, |view| {
        assessment(view).is_ok_and(|p| p.decisions.len() >= 2)
    })
    .await?;
    let policy = assessment(&rejected)?;
    assert_eq!(policy.status, "waiting", "{policy:?}");
    let [repeat, stale] = policy.decisions.as_slice() else {
        return Err(format!("expected two declined proposals: {policy:?}").into());
    };
    assert_eq!(stale.disposition, "conflict");
    assert!(generation < stale.generation && stale.generation < repeat.generation);
    assert_eq!(repeat.disposition, "refused");
    assert!(repeat.reason.contains("already tried"), "{repeat:?}");
    assert!(repeat.tasks.is_empty() && stale.tasks.is_empty());
    assert_eq!(rejected.admitted_model_batches, 0);
    let operator = control_client(&first.endpoint, OPERATOR_TOKEN)?;
    let paused = pause(&second, &operator, workflow, &folder, replies, physical).await?;
    drop(operator);
    drop(second);
    assert_eq!(relay.lookups(), 0);
    services
        .first
        .take()
        .ok_or("origin never started")?
        .stop()?;
    relay.origin_exited();
    let resumed = services.resumed.insert(
        start_plan(
            DaemonConfig::load(&path)?,
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?,
        )
        .await?,
    );
    let owner = control_client(&resumed.endpoint, OWNER_TOKEN)?;
    let held = wait_status(&owner, workflow, measured, "waiting").await?;
    assert_eq!(held.frozen, original.frozen);
    assert_eq!(held.state, TaskStateDto::Uncertain);
    assert_eq!(relay.lookups(), 3);
    pair::recheck(&owner, workflow, physical).await?;
    return_visit::repair(&owner, workflow, paused, replies).await?;
    return_visit::resolve(
        &owner,
        &resumed.endpoint,
        &server.endpoint,
        &receipt,
        &accepted,
        &held,
        physical,
    )
    .await?;
    // A terminal proof settles the task. Releasing its executor can still
    // require a separate wake after the workflow has no active starts.
    let released = wait(&owner, workflow, |view| view.capacity.pending_releases == 0).await?;
    assert_eq!(released.capacity.active_starts, 0);
    assert_eq!(released.capacity.waits.uncertain, 0);
    assert_eq!(relay.lookups(), 4);
    if physical {
        investigation::check_measurement(serving, origin, &owner, workflow, measured).await?;
        if let Some(traces) = traces {
            completion::finish(origin, &resumed.endpoint, &owner, &receipt, traces).await?;
        }
        investigation::verify_brief(origin, workflow)?;
        fs::write(
            origin.path().join("redirect.json"),
            serde_json::to_vec_pretty(&owner.workflow(workflow).await?)?,
        )?;
    }
    Ok(workflow.clone())
}

// Workflow progress is signalled by commits and deadlines. The accelerated
// retention fixture also samples durable clocks on every maintenance pass.
// Use the daemon's ordinary cadence across all three cooperating hosts.
pub(super) fn normal_maintenance(config: &mut DaemonConfig) {
    config.runtime.maintenance_interval_ms =
        milkdrift_daemon::RuntimeHostConfig::default().maintenance_interval_ms;
}

async fn opening(
    owner: &ControlClient,
    folder: &Path,
    physical: bool,
) -> TestResult<CreateWorkflowRequest> {
    let mut request = remote_request(owner, "investigate-delay", &["peer-a"]).await?;
    request.finish_when_settled = false;
    let m = request.tasks.first_mut().ok_or("no remote task")?;
    m.definition.title = "M · Measure the old store".into();
    if !physical {
        m.definition.paths.push(claim(folder, "old", true));
    }
    let mut review = model(REVIEW)?;
    review.inputs.insert("report".into(), supplied("report"));
    let mut writer = model("K · Calibrate in the shared store")?;
    writer
        .inputs
        .insert("permission".into(), supplied("permission"));
    if !physical {
        writer.paths.push(claim(folder, "old", true));
    }
    let mut old = model("Publish the old daemon explanation")?;
    old.dependencies.push("repository-0".into());
    old.dependency_predicates.insert(
        "repository-0".into(),
        milkdrift_control_protocol::tasks::DependencyPredicateDto::Success,
    );
    for (alias, definition) in [("review", review), ("writer", writer), ("old-report", old)] {
        request.tasks.push(NewTaskDto {
            alias: alias.into(),
            definition,
        });
    }
    Ok(request)
}

fn supplied(name: &str) -> InputBinding {
    InputBinding::Supplied {
        name: name.into(),
        optional: false,
    }
}

fn claim(folder: &Path, subdir: &str, write: bool) -> PathAccess {
    PathAccess {
        path: folder.join(subdir).to_string_lossy().into_owned(),
        write,
    }
}

fn model(title: &str) -> TestResult<TaskDefinitionDto> {
    Ok(serde_json::from_value(json!({
        "title":title, "description":title, "instructions":title,
        "capability":{"id":PLANNER,"operation":"model.generate"},
        "dependencies":[], "inputs":{}, "paths":[],
        "outputs":{"final_text":{"required":true,"media_type":"text/plain","max_bytes":16384}}
    }))?)
}

fn alias<'a>(receipt: &'a WorkflowReceipt, key: &str) -> TestResult<&'a str> {
    receipt
        .aliases
        .get(key)
        .map(String::as_str)
        .ok_or_else(|| format!("missing task alias {key}").into())
}

fn assessment(view: &WorkflowReadDto) -> TestResult<&AssessmentDto> {
    let Some([item]) = view.review.as_ref().and_then(|r| r.assessments.as_deref()) else {
        return Err("expected one assessment".into());
    };
    Ok(item)
}

async fn change(
    api: &ControlClient,
    id: &str,
    key: &str,
    changes: Vec<TaskChangeDto>,
) -> TestResult<WorkflowReceipt> {
    let request = ChangeWorkflowRequest {
        request_id: key.into(),
        expected_generation: api.workflow(id).await?.generation,
        changes,
    };
    let accepted = api
        .change_workflow(id, &request)
        .await
        .map_err(|error| format!("change {key}: {error:?}"))?;
    assert_eq!(api.workflow_receipt(key).await?, accepted);
    Ok(accepted)
}

async fn decide(
    api: &ControlClient,
    id: &str,
    key: &str,
    decision: WorkflowDecisionDto,
) -> TestResult<WorkflowReceipt> {
    let expected_generation = api.workflow(id).await?.generation;
    let preview = api
        .preview_direction(
            id,
            &DirectionPreviewRequest {
                expected_generation,
                decision: decision.clone(),
            },
        )
        .await
        .map_err(|error| format!("preview {key}: {error:?}"))?;
    let request = ChangeWorkflowRequest {
        request_id: key.into(),
        expected_generation,
        changes: vec![TaskChangeDto::Guide {
            decision,
            preview: preview.proof,
        }],
    };
    let accepted = api
        .change_workflow(id, &request)
        .await
        .map_err(|error| format!("decision {key}: {error:?}"))?;
    assert_eq!(api.workflow_receipt(key).await?, accepted);
    Ok(accepted)
}

pub(super) async fn enroll(
    owner: &ControlClient,
    reports: &WorkflowReceipt,
    remote: &str,
    initial: &[String],
    method: &[&TaskDefinitionDto],
) -> TestResult {
    let id = &reports.workflow_id;
    let view = owner.workflow(id).await?;
    let mut all: Vec<_> = reports.aliases.values().cloned().collect();
    let verifier = alias(reports, "verifier")?.to_owned();
    all.extend_from_slice(initial);
    let mut operations = Vec::new();
    let choices = owner.capabilities().await?;
    for capability in [remote, PLANNER, pair::PUBLISH, pair::COMPARE] {
        let generation = choices
            .iter()
            .find(|c| c.capability_id == capability && c.current)
            .ok_or("current capability missing")?
            .generation;
        operations.push(WorkflowOperationDto {
            capability: capability.into(),
            operation: if capability == PLANNER {
                "model.generate"
            } else {
                "process.execute"
            }
            .into(),
            generation,
            allow_tools: capability == PLANNER,
            allow_writes: capability == PLANNER || capability == remote,
        });
    }
    // The local model and worker advertise unknown and writing effects.
    // Review those exact operations here. Neither receives tools, and the
    // separate project and filesystem grants still restrict the mount to read.
    for definition in method {
        operations.push(WorkflowOperationDto {
            capability: definition.capability.id.clone(),
            operation: definition.capability.operation.clone(),
            generation: definition
                .authoring_generation
                .ok_or("method generation absent")?,
            allow_tools: false,
            allow_writes: true,
        });
    }
    let enroll = WorkflowDecisionDto::Enroll {
        objective: INITIAL.into(),
        reason: "Investigate with the exact peer and local reviewer. Require paired evidence."
            .into(),
        operations,
        carry: all,
        checks: vec![ProtectedCheckDto {
            name: CHECK.into(),
            verifier,
            output: "verdict".into(),
            positive: "pass".into(),
            owner_approval: true,
        }],
    };
    let mut invalid = enroll.clone();
    if let WorkflowDecisionDto::Enroll { operations, .. } = &mut invalid {
        operations
            .first_mut()
            .ok_or("remote operation missing")?
            .allow_tools = true;
    }
    let result = owner
        .preview_direction(
            id,
            &DirectionPreviewRequest {
                expected_generation: view.generation,
                decision: invalid,
            },
        )
        .await;
    assert!(
        matches!(result,Err(ClientError::Api(ref e)) if e.code==ErrorCode::Conflict),
        "{result:?}"
    );
    decide(owner, id, "enroll", enroll).await?;
    Ok(())
}

async fn authorize(
    owner: &ControlClient,
    receipt: &WorkflowReceipt,
    reports: &WorkflowReceipt,
    expect_failure: bool,
) -> TestResult<Vec<String>> {
    let id = &receipt.workflow_id;
    wait(owner, id, |v| {
        v.tasks
            .iter()
            .filter(|t| {
                t.reason
                    .as_deref()
                    .is_some_and(|r| r.starts_with("missing supplied input"))
            })
            .count()
            >= 3
    })
    .await?;
    assert_eq!(reports.aliases.len(), 4);
    let verifier = alias(reports, "verifier")?;
    let expected = if expect_failure {
        TaskStateDto::Failed
    } else {
        TaskStateDto::Completed
    };
    assert_eq!(owner.task(id, verifier).await?.state, expected);
    let assessment = WorkflowDecisionDto::Assess {
        check: CHECK.into(),
        reviewer: PLANNER.into(),
        sources: vec![
            alias(receipt, "review")?.into(),
            alias(reports, "first")?.into(),
            alias(reports, "second")?.into(),
        ],
        round_limit: 8,
        stall_limit: 8,
        reason: "Test competing explanations when the challenge arrives.".into(),
    };
    decide(owner, id, "authorize", assessment).await?;
    change(
        owner,
        id,
        "supply",
        vec![
            TaskChangeDto::BindInput {
                name: "clock".into(),
                value: pair::calibration()?,
            },
            TaskChangeDto::BindInput {
                name: "report".into(),
                value: InputValue::Text {
                    text: "40.7 seconds including setup".into(),
                },
            },
        ],
    )
    .await?;
    Ok(reports.aliases.values().cloned().collect())
}

async fn redirect(
    owner: &ControlClient,
    receipt: &WorkflowReceipt,
    carry: Vec<String>,
    paired: bool,
) -> TestResult<u64> {
    let id = &receipt.workflow_id;
    let before = wait(owner, id, |v| {
        v.tasks
            .iter()
            .any(|t| t.title == pair::CLOCK && t.state == TaskStateDto::Completed)
    })
    .await?;
    let source = assessment(&before)?
        .source
        .as_ref()
        .ok_or("missing old assessment")?;
    assert!(
        before
            .tasks
            .iter()
            .any(|t| &t.id == source && t.entered && t.state == TaskStateDto::Running)
    );
    let mut proposed = carry.clone();
    proposed.push(alias(receipt, "writer")?.into());
    let decision = |carry| WorkflowDecisionDto::Redirect {
        objective: BROWSER.into(),
        reason: "Setup was included in the old timing. Keep the independent clock and comparison."
            .into(),
        dissent: receipt.aliases.get("review").cloned(),
        carry,
    };
    let denied = owner
        .preview_direction(
            id,
            &DirectionPreviewRequest {
                decision: decision(proposed),
                expected_generation: before.generation,
            },
        )
        .await;
    assert!(
        matches!(denied,Err(ClientError::Api(ref error)) if error.message.contains("independent resources")),
        "{denied:?}"
    );
    let changed = decide(owner, id, "redirect", decision(carry.clone())).await?;
    let view = owner.workflow(id).await?;
    let review = view.review.as_ref().ok_or("no direction")?;
    assert!(carry.iter().all(|task| review.carried.contains(task)));
    assert!(
        review
            .held
            .contains(&alias(receipt, "old-report")?.to_owned())
    );
    let verifier = view
        .tasks
        .iter()
        .find(|t| t.title == pair::VERIFIER)
        .ok_or("verifier absent")?;
    assert!(review.protected.contains(&verifier.id));
    if !paired {
        let denied = owner
            .preview_direction(
                id,
                &DirectionPreviewRequest {
                    expected_generation: view.generation,
                    decision: WorkflowDecisionDto::Attest {
                        check: CHECK.into(),
                        reason: "Try to accept the two incomplete observations.".into(),
                    },
                },
            )
            .await;
        let why = if verifier.state == TaskStateDto::Completed {
            "positive verdict"
        } else {
            "wait for a successful verifier"
        };
        assert!(
            matches!(denied,Err(ClientError::Api(ref error)) if error.message.contains(why)),
            "{denied:?}"
        );
    }
    let remove = ChangeWorkflowRequest {
        request_id: "erase-check".into(),
        expected_generation: view.generation,
        changes: vec![
            TaskChangeDto::Remove {
                task: verifier.id.clone(),
                expected_version: verifier.version,
            },
            TaskChangeDto::Finish,
        ],
    };
    let denied = owner.change_workflow(id, &remove).await;
    assert!(
        matches!(denied,Err(ClientError::Api(ref error)) if error.message.contains("reviewed requirement")),
        "{denied:?}"
    );
    assert_eq!(owner.workflow(id).await?.generation, changed.generation);
    Ok(changed.generation)
}

struct Paused {
    generation: u64,
    trace: TaskReadDto,
    reader: String,
    account: milkdrift_control_protocol::tasks::WorkflowAccountDto,
}

async fn pause(
    owner: &ControlClient,
    operator: &ControlClient,
    id: &str,
    folder: &Path,
    replies: &Responses,
    physical: bool,
) -> TestResult<Paused> {
    // This separate fixture holds a real native claim until its controlled
    // response settles. The viewer can now observe C frozen before entry.
    let mut reservation = model(provider::RESERVE)?;
    reservation.paths.push(claim(folder, "trace", true));
    let holder = operator
        .create_workflow(&CreateWorkflowRequest {
            request_id: "reserve-trace".into(),
            project_id: None,
            title: "Prepare independent refresh fixture".into(),
            description: "Keep the fixture reserved through the freeze.".into(),
            tasks: vec![NewTaskDto {
                alias: "reserve".into(),
                definition: reservation,
            }],
            inputs: Default::default(),
            limits: None,
            finish_when_settled: true,
        })
        .await?;
    timeout(WAIT, replies.reserved.arrived.notified()).await?;
    let mut tool = model(provider::TOOL)?;
    tool.required = false;
    tool.paths.push(claim(folder, "notes", false));
    if physical {
        tool.execution = investigation::standalone();
        if let TaskExecutionDto::Explicit { access, tools, .. } = &mut tool.execution {
            *access = TaskProjectAccessDto::Read;
            tools.push(TaskToolDto::ReadFile);
        }
    } else {
        tool.tools.push(TaskToolDto::ReadFile);
    }
    change(
        owner,
        id,
        "review-notes",
        vec![TaskChangeDto::Add {
            alias: "note".into(),
            definition: tool,
        }],
    )
    .await?;
    timeout(WAIT, replies.tool.arrived.notified()).await?;
    change(owner, id, "fresh-approach", vec![TaskChangeDto::Continue]).await?;
    let frozen = wait(owner, id, |v| {
        v.tasks.iter().any(|t| {
            t.title == CLIENT
                && t.state == TaskStateDto::Queued
                && t.reason.as_deref() == Some("Project is in use")
        })
    })
    .await?;
    let policy = assessment(&frozen)?;
    let admitted = policy.decisions.first().ok_or("missing decision")?;
    assert_eq!(admitted.disposition, "investigate");
    let [trace] = admitted.tasks.as_slice() else {
        return Err("expected one new measurement".into());
    };
    let trace = owner.task(id, trace).await?;
    assert_eq!(trace.definition.title, CLIENT);
    assert!(trace.frozen.as_ref().is_some_and(|s| !s.entered));
    let origin = trace
        .origin
        .as_ref()
        .ok_or("missing assessment admission")?;
    let key = origin
        .receipt_key
        .as_deref()
        .ok_or("missing trace receipt")?;
    assert_eq!(
        owner.workflow_receipt(key).await?.generation,
        admitted.generation
    );
    let mut reader = model(provider::SUMMARY)?;
    if physical {
        reader.execution = investigation::standalone();
    }
    reader.dependencies.push(trace.id.clone());
    reader.dependency_predicates.insert(
        trace.id.clone(),
        milkdrift_control_protocol::tasks::DependencyPredicateDto::Success,
    );
    reader.inputs.insert(
        "report".into(),
        InputBinding::TaskOutput {
            task: trace.id.clone(),
            output: "final_text".into(),
            optional: false,
        },
    );
    let pause = change(
        owner,
        id,
        "pause",
        vec![
            TaskChangeDto::Wait {
                question: "Resume from the frozen client trace?".into(),
            },
            TaskChangeDto::Add {
                alias: "consumer".into(),
                definition: reader,
            },
        ],
    )
    .await?;
    replies.tool.release.notify_one();
    replies.reserved.release.notify_one();
    wait(operator, &holder.workflow_id, |v| {
        v.tasks.iter().all(|t| t.state == TaskStateDto::Completed)
    })
    .await?;
    wait(owner, id, |v| {
        v.tasks
            .iter()
            .any(|t| t.title == provider::TOOL && t.state == TaskStateDto::Failed)
    })
    .await?;
    change(
        owner,
        id,
        "unrelated",
        vec![TaskChangeDto::BindInput {
            name: "other".into(),
            value: InputValue::Text {
                text: "Unrelated note".into(),
            },
        }],
    )
    .await?;
    let view = owner.workflow(id).await?;
    assert_eq!(
        view.pause.as_ref().map(|p| p.generation),
        Some(pause.generation)
    );
    assert_eq!(owner.task(id, &trace.id).await?.frozen, trace.frozen);
    assert_eq!(replies.measurement.load(Ordering::SeqCst), 0);
    Ok(Paused {
        generation: pause.generation,
        trace,
        reader: alias(&pause, "consumer")?.into(),
        account: frozen.account,
    })
}
