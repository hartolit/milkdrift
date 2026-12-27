//! Manual evidence journey. Prepare requests for review, leaving every
//! direction, protected check and approval to the operator.
mod observation;
mod publication;
mod visits;

use milkdrift_control_client::{BearerCredential, ClientConfig, ControlClient};
use milkdrift_control_protocol::tasks::{
    ChangeWorkflowRequest, CreateWorkflowRequest, TaskDefinitionDto, TaskSessionDto, TaskStateDto,
    TaskUploadRequest, WorkflowDecisionDto, WorkflowReadDto, WorkflowReceipt,
};
use milkdrift_evidence::{
    EvidenceResult,
    application::{ensure, required_text, write_private},
};
pub(super) use observation::run as observe;
pub(super) use publication::{
    CALIBRATE, CHECK_CLOCK, Publication, capabilities, profiles, publish,
};
use publication::{CHALLENGE, MEASURE, Measurement, PRODUCE, VERIFY};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};
pub(super) use visits::{Visit, visit};

const ADD_TRACES: &str = "delivery-add-traces";

fn save(root: &Path, file: &str, document: &impl Serialize) -> EvidenceResult {
    write_private(&root.join(file), &serde_json::to_vec_pretty(document)?)?;
    Ok(())
}

pub(super) fn client(browser: &Value, name: &str) -> EvidenceResult<ControlClient> {
    pinned_client(browser, name, &required_text(browser, &[name, "identity"])?)
}

fn pinned_client(browser: &Value, name: &str, expected: &str) -> EvidenceResult<ControlClient> {
    let url = required_text(browser, &[name, "url"])?;
    let mut config = ClientConfig::new(url.parse()?);
    config.request_timeout = Duration::from_secs(10);
    config.safe_query_retries = 0;
    Ok(ControlClient::new(
        config,
        BearerCredential::new(required_text(browser, &[name, "token"])?)?,
    )?
    .with_daemon_identity(expected)?)
}

fn generation(session: &TaskSessionDto, capability: &str) -> EvidenceResult<u64> {
    session
        .authoring
        .iter()
        .find(|entry| {
            entry.capability.id == capability && entry.capability.operation == "process.execute"
        })
        .map(|entry| entry.generation)
        .ok_or_else(|| format!("configured process {capability} missing from owner session").into())
}

pub(super) fn definition(
    session: &TaskSessionDto,
    capability: &str,
    title: &str,
    inputs: Value,
    dependencies: &[&str],
) -> EvidenceResult<TaskDefinitionDto> {
    let outputs = match capability {
        PRODUCE => {
            json!({"trace":{"required":true,"media_type":"application/json","max_bytes":16384}})
        }
        VERIFY => json!({"verdict":{"required":true,"media_type":"text/plain","max_bytes":4}}),
        _ => json!({"report":{"required":true,"media_type":"text/plain","max_bytes":16384}}),
    };
    let predicates = dependencies
        .iter()
        .map(|&id| (id.to_owned(), json!("success")))
        .collect::<serde_json::Map<_, _>>();
    Ok(serde_json::from_value(json!({
        "title":title,"description":title,"instructions":"Publish the configured observation using only the supplied evidence.",
        "authoring_generation":generation(session,capability)?,
        "capability":{"id":capability,"operation":"process.execute"},
        "inputs":inputs,"outputs":outputs,"dependencies":dependencies,"dependency_predicates":predicates,
        "required":true,"corrective_of":null,"paths":[],"tools":[],"actions":null
    }))?)
}

fn alias<'a>(receipt: &'a WorkflowReceipt, name: &str) -> EvidenceResult<&'a str> {
    receipt
        .aliases
        .get(name)
        .map(String::as_str)
        .ok_or_else(|| format!("missing accepted task for {name}").into())
}

pub(super) async fn completed(
    client: &ControlClient,
    receipt: &WorkflowReceipt,
    count: usize,
) -> EvidenceResult<WorkflowReadDto> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let view = client.workflow(&receipt.workflow_id).await?;
        ensure(
            view.tasks.len() == count
                && receipt
                    .aliases
                    .values()
                    .all(|id| view.tasks.iter().any(|task| task.id == *id)),
            "unexpected tasks before observation",
        )?;
        for task in &view.tasks {
            if matches!(
                task.state,
                TaskStateDto::Failed | TaskStateDto::Uncertain | TaskStateDto::Stopped
            ) {
                return Err(format!("{} did not succeed ({:?})", task.title, task.state).into());
            }
        }
        if view
            .tasks
            .iter()
            .all(|task| task.state == TaskStateDto::Completed && task.has_result)
        {
            return Ok(view);
        }
        ensure(
            Instant::now() < deadline,
            "timed out waiting for the local process",
        )?;
        tokio::time::sleep(Duration::from_millis(75)).await;
    }
}

fn micros(start: Instant) -> EvidenceResult<u64> {
    Ok(u64::try_from(start.elapsed().as_micros())?)
}

pub(super) async fn seed(root: &Path, instance: &super::Daemon) -> EvidenceResult<Value> {
    let (client, session, sample) = measure(instance).await?;
    investigate(root, &client, &session, &sample, None).await
}

pub(super) async fn visit_seed(root: &Path, instance: &super::Daemon) -> EvidenceResult<Value> {
    let (_, _, sample) = measure(instance).await?;
    save(root, "measurement.json", &sample)?;
    visits::brief(root)
}

async fn measure(
    instance: &super::Daemon,
) -> EvidenceResult<(ControlClient, TaskSessionDto, Measurement)> {
    let start = Instant::now();
    let client = super::check::client(instance)?.with_daemon_identity("host:browser-a")?;
    let session = client.task_session().await?;
    let mut sample = Measurement {
        installation: session.daemon_id.clone(),
        setup_us: micros(start)?,
        reads_us: [0; 3],
    };
    for read in &mut sample.reads_us {
        let begin = Instant::now();
        let page = client.workflows("", None, 1).await?;
        *read = micros(begin)?;
        ensure(
            page.items.is_empty(),
            "the measurement requires a clean investigation store",
        )?;
    }
    Ok((client, session, sample))
}

async fn investigate(
    root: &Path,
    client: &ControlClient,
    session: &TaskSessionDto,
    sample: &Measurement,
    goal: Option<&WorkflowReadDto>,
) -> EvidenceResult<Value> {
    let measurement = definition(
        session,
        MEASURE,
        "M · Local daemon reads",
        json!({
            "source":{"kind":"inline","value":{"kind":"text","text":serde_json::to_string(&sample)?}}
        }),
        &[],
    )?;
    let challenge = definition(
        session,
        CHALLENGE,
        "R · Challenge the daemon explanation",
        json!({
            "source":{"kind":"task_output","task":"measure","output":"report","optional":false}
        }),
        &["measure"],
    )?;
    let created = if let Some(goal) = goal {
        let request: ChangeWorkflowRequest = serde_json::from_value(json!({
            "request_id":"continue-delivery","expected_generation":goal.generation,
            "changes":[{"kind":"add","alias":"measure","definition":measurement},
                       {"kind":"add","alias":"review","definition":challenge}]
        }))?;
        client.change_workflow(&goal.id, &request).await?
    } else {
        let request: CreateWorkflowRequest = serde_json::from_value(json!({
            "request_id":"delivery-open","title":"Why does another client show an old edit?",
            "description":"Compare the same edit on both clients. Separate setup, direct reads and visible refresh before assigning cause.",
            "tasks":[{"alias":"measure","definition":measurement},{"alias":"review","definition":challenge}],
            "inputs":{},"finish_when_settled":false,"limits":null
        }))?;
        client.create_workflow(&request).await?
    };
    let workflow = &created.workflow_id;
    let before = completed(
        client,
        &created,
        goal.map_or(2, |view| view.tasks.len() + 2),
    )
    .await?;
    let measurement = alias(&created, "measure")?;
    let review = alias(&created, "review")?;
    for id in [measurement, review] {
        let result = client.task_result(workflow, id).await?;
        ensure(
            result
                .outputs
                .get("report")
                .is_some_and(|entry| entry.available && entry.artifact_id.is_some()),
            "missing retained measurement or challenge",
        )?;
    }
    let calibration = definition(
        session,
        CALIBRATE,
        "K · Calibrate the local monotonic clock",
        json!({}),
        &[],
    )?;
    let request: ChangeWorkflowRequest = serde_json::from_value(json!({
        "request_id":"delivery-review","expected_generation":before.generation,
        "changes":[{"kind":"add","alias":"clock","definition":calibration},
            {"kind":"wait","question":"Review the objection and the independent calibration before proceeding."}]
    }))?;
    let pause = client.change_workflow(workflow, &request).await?;
    let clock = alias(&pause, "clock")?;
    let paused = client.workflow(workflow).await?;
    ensure(
        paused.pause.is_some()
            && paused
                .tasks
                .iter()
                .any(|task| task.id == clock && task.started_at.is_none()),
        "calibration must remain paused",
    )?;
    let mut operations = Vec::new();
    for &id in capabilities(true) {
        operations.push(json!({"capability":id,"operation":"process.execute","generation":generation(session,id)?,
            "allow_tools":false,"allow_writes":false}));
    }
    let enroll: WorkflowDecisionDto = serde_json::from_value(json!({
        "kind":"enroll","objective":"Investigate whether daemon reads account for delayed updates.",
        "reason":"Review local read evidence and keep independent clock calibration available.",
        "operations":operations,"checks":[],"carry":[clock]
    }))?;
    let redirect: WorkflowDecisionDto = serde_json::from_value(json!({
        "kind":"redirect","objective":"Compare client invalidation and refresh for the same accepted edit on fresh and populated stores.",
        "reason":"The original read sample cannot distinguish client delivery from setup. Clock calibration uses no shared inputs or writes.",
        "dissent":review,"carry":[clock]
    }))?;
    save(root, "enroll.json", &enroll)?;
    save(root, "redirect.json", &redirect)?;
    let summary = json!({"workflow":workflow,"generation":paused.generation,"measurement":measurement,"challenge":review,
        "calibration":clock,"title":paused.title,"operations":operations});
    save(root, "investigation.json", &summary)?;
    Ok(summary)
}

pub(super) async fn trace(root: &Path) -> EvidenceResult {
    let browser: Value = serde_json::from_slice(&fs::read(root.join("browser.json"))?)?;
    let owner = client(&browser, "a")?;
    let view = reviewed(
        &owner,
        browser.get("comparison").ok_or("missing investigation")?,
    )
    .await?;
    let traces = observation::capture(&browser).await?;
    prepare_traces(root, &owner, &view, traces).await
}

async fn reviewed(owner: &ControlClient, investigation: &Value) -> EvidenceResult<WorkflowReadDto> {
    let workflow = required_text(investigation, &["workflow"])?;
    let clock = required_text(investigation, &["calibration"])?;
    let dissent = required_text(investigation, &["challenge"])?;
    let view = owner.workflow(&workflow).await?;
    let reviewed = view.review.as_ref().ok_or("missing investigation review")?;
    ensure(
        view.pause.is_some()
            && reviewed.carried.contains(&clock)
            && reviewed.direction.as_ref().is_some_and(|direction| {
                !direction.stopped && direction.dissent.as_ref() == Some(&dissent)
            }),
        "redirect with the recorded challenge and carry calibration while paused before capturing traces",
    )?;
    Ok(view)
}

async fn prepare_traces(
    root: &Path,
    owner: &ControlClient,
    view: &WorkflowReadDto,
    [first, second]: [Value; 2],
) -> EvidenceResult {
    let session = owner.task_session().await?;
    let mut changes = vec![];
    for (name, trace) in [("first", first), ("second", second)] {
        let file = format!("{name}.json");
        let bytes = serde_json::to_vec_pretty(&trace)?;
        write_private(&root.join(&file), &bytes)?;
        let digest = format!("b3_{}", blake3::hash(&bytes));
        let upload = owner
            .upload_task_input(&TaskUploadRequest {
                request_id: format!("delivery-upload-{name}"),
                name: file,
                media_type: "text/plain".into(),
                text: String::from_utf8(bytes)?,
            })
            .await?;
        ensure(
            upload.digest == digest,
            "upload receipt differs from the original client trace",
        )?;
        let input = format!("trace-{name}");
        let producer = definition(
            &session,
            PRODUCE,
            &format!("C · Publish {name} client trace"),
            json!({
                "source":{"kind":"supplied","name":input,"optional":false}
            }),
            &[],
        )?;
        changes.push(json!({"kind":"bind_input","name":input,"value":{"kind":"uploaded","input_id":upload.input_id}}));
        changes.push(json!({"kind":"add","alias":name,"definition":producer}));
    }
    let verifier = definition(
        &session,
        VERIFY,
        "Verify the paired client observations",
        json!({
            "first":{"kind":"task_output","task":"first","output":"trace","optional":false},
            "second":{"kind":"task_output","task":"second","output":"trace","optional":false}
        }),
        &["first", "second"],
    )?;
    changes.push(json!({"kind":"add","alias":"verifier","definition":verifier}));
    let request: ChangeWorkflowRequest = serde_json::from_value(json!({
        "request_id":ADD_TRACES,"expected_generation":view.generation,"changes":changes
    }))?;
    save(root, "trace-changes.json", &request)
}

pub(super) async fn criterion(root: &Path) -> EvidenceResult {
    let browser: Value = serde_json::from_slice(&fs::read(root.join("browser.json"))?)?;
    let workflow = required_text(&browser, &["comparison", "workflow"])?;
    let owner = client(&browser, "a")?;
    prepare_criterion(root, &owner, &workflow).await
}

async fn prepare_criterion(root: &Path, owner: &ControlClient, workflow: &str) -> EvidenceResult {
    let receipt = owner.workflow_receipt(ADD_TRACES).await?;
    let view = owner.workflow(workflow).await?;
    ensure(
        receipt.workflow_id == workflow
            && view.generation == receipt.generation
            && view.pause.is_some()
            && view
                .review
                .as_ref()
                .and_then(|review| review.direction.as_ref())
                .is_some_and(|direction| direction.checks.is_empty()),
        "expected the paused investigation immediately after adding the trace tasks, with no existing check to replace",
    )?;
    let amend: WorkflowDecisionDto = serde_json::from_value(json!({
        "kind":"amend","reason":"Add a comparison over both client traces before drawing conclusions. No previous criterion is removed.",
        "checks":[{"name":"Paired client delivery","verifier":alias(&receipt,"verifier")?,"output":"verdict","positive":"pass","owner_approval":true}]
    }))?;
    save(root, "amend.json", &amend)
}
