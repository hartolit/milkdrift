//! Exercise automatic selection through the real CLI and two controlled model endpoints.
use super::*;

const GOAL: &str = "Find the first failing assertion in build.log and suggest a fix.";

fn respond(body: &Value, folder: &std::path::Path) -> Value {
    if let Some(format) = body.get("response_format") {
        let offered = format
            .pointer("/json_schema/schema/oneOf/0/properties/steps/items/properties/use/enum")
            .and_then(Value::as_array)
            .is_some_and(|options| options.contains(&json!("inspect")));
        let action = if offered { "inspect" } else { "project" };
        return answer(&json!({"steps":[
            {"name":"scan","use":action,"instructions":"Read build.log and report the assertion.",
                "done_when":"The line is identified.","after":[]},
            {"name":"report","use":"answer","instructions":"Suggest a fix.",
                "done_when":"The proposed fix is explained.","after":["scan"]}
        ]}).to_string());
    }
    if body.get("tools").is_some() {
        return read_log(body, folder);
    }
    answer("Investigate records lost during parsing.")
}

fn captures(model: &ModelFixture) -> TestResult<Vec<Value>> {
    Ok(std::mem::take(
        &mut *model.requests.lock().map_err(|_| "fixture lock")?,
    ))
}

async fn delegate(
    daemon: &RunningDaemon,
    directory: &TempDir,
    id: &str,
    enabled: bool,
) -> TestResult {
    let generation = if enabled { "2" } else { "1" };
    let mut args = vec![
        "workflow",
        "start",
        GOAL,
        "--agent",
        "writing-model",
        "--delegate",
        "--project",
        id,
        "--project-generation",
        generation,
    ];
    args.push("--preview");
    let (ok, preview) = cli(daemon, directory, "preview", &args, false)?;
    assert!(ok, "{preview}");
    assert_eq!(
        preview.contains("Tool assistant  tool-model"),
        enabled,
        "{preview}"
    );
    if enabled {
        assert!(
            preview.contains("Read only on the host")
                && preview.contains("goal and inspection instructions")
        );
    }
    args.pop();
    let receipt = cli_ok(
        daemon,
        directory,
        if enabled { "with-reader" } else { "single" },
        &args,
    )?;
    let workflow = receipt
        .get("workflow_id")
        .and_then(Value::as_str)
        .ok_or("workflow id")?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let page = daemon.client.workflow(workflow).await?;
        if page.state == "completed" {
            assert_eq!(page.tasks.len(), 3);
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!("delegated workflow did not finish: {page:?}").into());
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_assistant_moves_only_the_file_exchange_to_the_reviewed_endpoint() -> TestResult {
    let directory = TempDir::new()?;
    let project = TempDir::new()?;
    fs::write(project.path().join("build.log"), LOG)?;
    let folder = project.path().to_owned();
    let reader = ModelFixture::serve(move |body| read_log(body, &folder)).await?;
    let folder = project.path().to_owned();
    let writer = ModelFixture::serve(move |body| respond(body, &folder)).await?;
    let config = endpoints(
        &directory,
        project.path(),
        reader.address,
        writer.address,
        &[ModelFeature::StructuredOutput, ModelFeature::Tools],
    )?;
    let daemon = start(config.validate(directory.path())?, CONTROLLER_TOKEN).await?;
    let path = project.path().to_str().ok_or("project path")?;
    let attached = cli_ok(
        &daemon,
        &directory,
        "attach",
        &["project", "attach", "Parser", path],
    )?;
    let id = attached
        .pointer("/project/id")
        .and_then(Value::as_str)
        .ok_or("project id")?;
    let settings = [
        "project",
        "settings",
        id,
        "--expected-generation",
        "1",
        "--environment",
        "host",
    ];
    let configure = |request, generation| {
        let mut args = settings.to_vec();
        args.extend([
            "--tool-assistant",
            "tool-model",
            "--assistant-generation",
            generation,
        ]);
        cli(&daemon, &directory, request, &args, true)
    };
    let (ok, refusal) = configure("old", "99")?;
    assert!(
        !ok && refusal.contains("invalid_input") && refusal.contains("workflow capabilities"),
        "{refusal}"
    );
    delegate(&daemon, &directory, id, false).await?;
    assert!(captures(&reader)?.is_empty());
    let solo = captures(&writer)?;
    assert_eq!(solo.len(), 4);
    assert!(solo.last().is_some_and(|r| r.to_string().contains(FINDING)));
    assert!(
        solo.iter()
            .any(|r| r.to_string().contains("transcript 703"))
    );

    let (ok, receipt) = configure("enable", "1")?;
    assert!(ok, "{receipt}");
    delegate(&daemon, &directory, id, true).await?;
    let reads = captures(&reader)?;
    let [first, second] = reads.as_slice() else {
        return Err("expected one read and one answer".into());
    };
    assert_eq!(
        first.pointer("/tools/0/function/name"),
        Some(&json!("read_file"))
    );
    assert_eq!(
        first.get("tools").and_then(Value::as_array).map(Vec::len),
        Some(1)
    );
    assert!(first.to_string().contains(GOAL) && second.to_string().contains("transcript 703"));
    let primary = captures(&writer)?;
    // Compare the same serialized JSON representation. Token counts depend on the endpoint.
    let bytes = |requests: &[Value]| requests.iter().map(|r| r.to_string().len()).sum::<usize>();
    assert!(bytes(&primary) < bytes(&solo));
    let [planner, report] = primary.as_slice() else {
        return Err("expected planner and report".into());
    };
    assert!(planner.get("response_format").is_some());
    assert!(report.to_string().contains(FINDING));
    assert!(report.get("tools").is_none());
    // The project planner keeps its own tools. The file loop runs on the reader.
    for request in &primary {
        let body = request.to_string();
        assert!(!body.contains("transcript 703") && !body.contains("inspect-log"));
    }
    let cleared = cli_ok(
        &daemon,
        &directory,
        "clear",
        &[
            "project",
            "settings",
            id,
            "--expected-generation",
            "2",
            "--environment",
            "host",
        ],
    )?;
    assert!(
        cleared
            .pointer("/project/settings/tool_assistant")
            .is_none()
    );
    assert_eq!(configure("enable", "1")?, (true, receipt));
    let (ok, conflict) = configure("enable", "2")?;
    assert!(!ok && conflict.contains("conflict"), "{conflict}");
    daemon.stop().await
}
