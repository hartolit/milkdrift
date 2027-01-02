//! Two independently registered endpoints share one answer through a workflow.
use super::*;
use crate::model::{ModelFixture, answer, configuration_with_features, model_profile};
use milkdrift_authority::{AccessMode, FilesystemScope, NetworkProfileRef};
use milkdrift_control_protocol::{
    projects::{
        ProjectCommandDto, ProjectCommandRequest, ProjectEnvironmentDto, ProjectSettingsDto,
    },
    task_execution::{TaskExecutionDto, TaskProjectAccessDto},
    tasks::TaskToolDto,
};
use milkdrift_model_provider::ModelFeature;
use serde_json::{Value, json};
use std::collections::BTreeSet;

const LOG: &str = "Local build transcript 703\nparser_tests.rs line 27 expected 5, got 3";
const FINDING: &str = "Check parser_tests.rs:27 for the missing two records.";

fn endpoints(
    directory: &TempDir,
    project: &std::path::Path,
    helper: SocketAddr,
    writer: SocketAddr,
    writer_features: &[ModelFeature],
) -> TestResult<DaemonConfig> {
    let mut config = configuration_with_features(directory, writer, 1, writer_features)?;
    config
        .adapters
        .model_profiles
        .push(milkdrift_daemon::ModelProfileConfig {
            capability_id: "tool-model".into(),
            profile: model_profile(
                directory,
                helper,
                1,
                "helper-profile",
                "controlled-reader",
                &[ModelFeature::Tools],
            )?,
        });
    let owner = config.actors.first_mut().ok_or("missing controller")?;
    owner.preset = AuthorityPresetConfig::MethodOwner;
    let resources = &mut owner.authority.resources;
    resources.daemon.configuration = false;
    resources.network = NetworkScope::new(
        BTreeSet::from([
            NetworkProfileRef::new("writing-profile")?,
            NetworkProfileRef::new("helper-profile")?,
        ]),
        BTreeSet::from([helper.to_string(), writer.to_string()]),
    )?;
    resources.filesystem = vec![FilesystemScope::from_canonical_host_path(
        project,
        BTreeSet::from([AccessMode::Read]),
    )?];
    Ok(config)
}

fn read_log(body: &Value, folder: &std::path::Path) -> Value {
    if let Some(last) = body
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|m| m.last())
        && last.get("role").and_then(Value::as_str) == Some("tool")
    {
        let content = last
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default();
        return answer(if content.contains("expected 5, got 3") {
            FINDING
        } else if content.contains("line 42 invalid record") {
            "Check parser_tests.rs:42 for an invalid record."
        } else {
            "Missing evidence."
        });
    }
    let target = if body.to_string().contains("retry.log") {
        "retry.log"
    } else {
        "build.log"
    };
    let args = json!({"path":folder.join(target)}).to_string();
    json!({"index":0,"finish_reason":"tool_calls","message":{
        "role":"assistant","content":"","tool_calls":[{"id":"inspect-log","type":"function",
            "function":{"name":"read_file","arguments":args}}]
    }})
}

#[path = "assistant.rs"]
mod assistant;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_method_reuses_a_reader_and_shares_only_the_named_finding_with_another_model()
-> TestResult {
    let directory = TempDir::new()?;
    let project = TempDir::new()?;
    fs::write(project.path().join("build.log"), LOG)?;
    let folder = project.path().to_owned();
    let second_log = "Local build transcript 819\nparser_tests.rs line 42 invalid record";
    fs::write(project.path().join("retry.log"), second_log)?;
    let helper = ModelFixture::serve(move |body| read_log(body, &folder)).await?;
    let writer =
        ModelFixture::serve(|_| answer("Investigate records lost during parsing.")).await?;
    let config = endpoints(
        &directory,
        project.path(),
        helper.address,
        writer.address,
        &[],
    )?;
    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let settings = ProjectSettingsDto {
        tool_assistant: None,
        environment: ProjectEnvironmentDto::Host,
        allow_changes: false,
    };
    let attached = daemon
        .client
        .project_command(&ProjectCommandRequest {
            request_id: "attach-log-folder".into(),
            command: ProjectCommandDto::Attach {
                name: "Parser".into(),
                folder: project.path().to_string_lossy().into_owned(),
                settings: settings.clone(),
            },
        })
        .await?
        .project;
    let execution = |access, tools| TaskExecutionDto::Explicit {
        expected_generation: attached.generation,
        settings: settings.clone(),
        access,
        tools,
    };
    let api = &daemon.client;
    let reader = model_definition(api, "tool-model").await?;
    let writer_task = model_definition(api, "writing-model").await?;
    let mut inspect = task(
        &reader,
        "inspect",
        "Read the selected log and identify the first failing assertion.",
    );
    inspect
        .definition
        .inputs
        .insert("log".into(), supplied("log"));
    inspect.definition.execution =
        execution(TaskProjectAccessDto::Read, vec![TaskToolDto::ReadFile]);
    let mut report = task(
        &writer_task,
        "report",
        "Use the finding to suggest the next investigation.",
    );
    report.definition.execution = execution(TaskProjectAccessDto::None, Vec::new());
    connect(&mut report, "finding", &output("inspect", "final_text"));
    let mut request = create_request("project-handoff", false);
    request.project_id = Some(attached.id);
    request.finish_when_settled = false;
    request.inputs.insert(
        "log".into(),
        InputValue::Text {
            text: "build.log".into(),
        },
    );
    request.tasks = vec![inspect, report];

    // Both destinations are allowed. The text-only writer cannot replace the reader.
    let mut wrong = request.clone();
    let wrong_reader = &mut wrong.tasks.first_mut().ok_or("no reader")?.definition;
    wrong_reader.capability = writer_task.capability;
    wrong_reader.authoring_generation = writer_task.authoring_generation;
    let denied = daemon.client.create_workflow(&wrong).await;
    assert!(
        matches!(&denied, Err(ClientError::Api(error)) if error.code == ErrorCode::InvalidInput && error.message.contains("tool")),
        "{denied:?}"
    );
    let captured = |endpoint: &ModelFixture| -> TestResult<Vec<Value>> {
        Ok(endpoint
            .requests
            .lock()
            .map_err(|_| "fixture lock")?
            .clone())
    };
    assert!(captured(&helper)?.is_empty() && captured(&writer)?.is_empty());

    let receipt = daemon.client.create_workflow(&request).await?;
    let workflow = &receipt.workflow_id;
    let first = receipt.aliases.get("inspect").ok_or("missing reader")?;
    let next = receipt.aliases.get("report").ok_or("missing writer")?;
    wait_task(&daemon.client, workflow, first, TaskStateDto::Completed).await?;
    let finished = wait_task(&daemon.client, workflow, next, TaskStateDto::Completed).await?;
    let result = daemon.client.task_result(workflow, first).await?;
    let answer_id = result
        .outputs
        .get("final_text")
        .and_then(|o| o.artifact_id.as_ref())
        .ok_or("no finding")?;
    let inputs = finished.frozen.ok_or("missing frozen start")?.inputs;
    assert_eq!(inputs.len(), 1);
    assert_eq!(
        inputs.get("finding").and_then(|i| i.artifact_id.as_ref()),
        Some(answer_id)
    );

    let reads = captured(&helper)?;
    let [first, second] = reads.as_slice() else {
        return Err("expected one read and one answer".into());
    };
    assert_eq!(first.get("model"), Some(&json!("controlled-reader")));
    assert_eq!(
        first.pointer("/tools/0/function/name"),
        Some(&json!("read_file"))
    );
    assert_eq!(
        first.get("tools").and_then(Value::as_array).map(Vec::len),
        Some(1)
    );
    assert!(!first.to_string().contains("transcript 703"));
    let reply = second
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|m| m.last())
        .ok_or("missing tool result")?;
    assert_eq!(reply.get("tool_call_id"), Some(&json!("inspect-log")));
    assert!(reply.to_string().contains("expected 5, got 3"));
    let reports = captured(&writer)?;
    let [report] = reports.as_slice() else {
        return Err("expected one writer turn".into());
    };
    assert_eq!(report.get("model"), Some(&json!("controlled-writer")));
    assert!(report.get("tools").is_none());
    let body = report.to_string();
    assert!(body.contains(FINDING));
    for private in [
        "transcript 703",
        "expected 5",
        "inspect-log",
        "build.log",
        "read_file",
    ] {
        assert!(
            !body.contains(private),
            "unexpected helper context: {private}"
        );
    }
    // Reuse the same selections and dependency with just a new log name.
    let template = MethodTemplateDto {
        name: "Diagnose a failed build".into(),
        parameters: BTreeMap::from([("log".into(), MethodParameterDto::Text)]),
        instructions: BTreeMap::new(),
        tasks: request.tasks,
        apply_instructions: BTreeMap::new(),
        calls: vec![],
        exports: BTreeMap::from([("advice".into(), output("report", "final_text"))]),
    };
    let saved = publish(api, &save("save-diagnosis", None, template)).await?;
    let selection = MethodSelectionDto {
        workflow_id: workflow.clone(),
        method_id: saved.id,
        bindings: BTreeMap::from([("log".into(), text("retry.log"))]),
        prerequisites: BTreeMap::new(),
        purpose: "Diagnose the next failure".into(),
        automatic: false,
        reviewer: None,
    };
    let preview = api.preview_method(&selection).await?;
    let queued = api
        .method_command(&queue("next-log", None, &selection, preview))
        .await?;
    let expanded = api.method_command(&activate(&queued)).await?;
    let latest = alias(&expanded, "report")?;
    assert_ne!(next, latest);
    wait_task(api, workflow, latest, TaskStateDto::Completed).await?;
    let reads = captured(&helper)?;
    assert_eq!(reads.len(), 4);
    assert!(
        reads
            .last()
            .ok_or("missing retry read")?
            .to_string()
            .contains("transcript 819")
    );
    let reports = captured(&writer)?;
    assert_eq!(reports.len(), 2);
    let new_body = reports.last().ok_or("missing retry advice")?.to_string();
    assert!(new_body.contains("parser_tests.rs:42"));
    assert!(!new_body.contains(FINDING) && !new_body.contains("transcript 819"));
    daemon.stop().await
}
