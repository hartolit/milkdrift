//! Real HTTP turns and native file effects through the entered production task host.
use super::runtime_session::{Allow, ModelFixture, NoFaults};
use super::*;
use milkdrift_authority::{
    AuthorityBudget, AuthorityDecisionSnapshot, AuthorityError, AuthorityEvaluator,
    AuthorityRequest, DecisionReasonCode,
};
use milkdrift_blueprint::{TaskPathAccess, TaskTool};

#[path = "tool_loop/prefix.rs"]
mod prefix;

fn endpoint(address: &str) -> TestResult<EndpointProfile> {
    let mut profile = serde_json::to_value(super::effect_stages::endpoint(address)?)?;
    *profile
        .get_mut("features")
        .ok_or("profile features absent")? = json!(["system_role", "tools", "structured_output"]);
    Ok(serde_json::from_value(profile)?)
}
fn tool(name: &str, arguments: Value) -> String {
    json!({"choices":[{"message":{"content":"","reasoning_content":"private fragment","tool_calls":[{"id":"call_1","type":"function","function":{"name":name,"arguments":arguments.to_string()}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":2,"completion_tokens":3}}).to_string()
}
fn sequence(
    responses: Vec<String>,
    revoke: Option<Arc<AtomicBool>>,
) -> TestResult<(String, thread::JoinHandle<std::io::Result<Vec<String>>>)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?.to_string();
    Ok((address, serve_sequence(listener, responses, revoke)?))
}

fn serve_sequence(
    listener: TcpListener,
    responses: Vec<String>,
    revoke: Option<Arc<AtomicBool>>,
) -> TestResult<thread::JoinHandle<std::io::Result<Vec<String>>>> {
    listener.set_nonblocking(true)?;
    let server = thread::spawn(move || {
        let mut requests = Vec::new();
        for body in responses {
            let started = std::time::Instant::now();
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && started.elapsed() < Duration::from_secs(5) =>
                    {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(error) => return Err(error),
                }
            };
            // Windows can inherit the listener's polling mode. Wait for the
            // request bytes even when accept wins the race with the first write.
            stream.set_nonblocking(false)?;
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            requests.push(read_request(&mut stream)?);
            if let Some(revoke) = &revoke {
                revoke.store(true, Ordering::SeqCst);
            }
            stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes())?;
        }
        Ok(requests)
    });
    Ok(server)
}

fn process_tool() -> TestResult<TaskTool> {
    Ok(TaskTool::Process {
        capability: milkdrift_capability::CapabilityRequirement::new(OperationId::new(
            "process.execute",
        )?)
        .exact(CapabilityId::new("loop-process")?),
    })
}

fn write_root(project: &Path) -> TestResult<TaskPathAccess> {
    let scope = milkdrift_authority::FilesystemScope::from_canonical_host_path(
        &project.canonicalize()?,
        [
            milkdrift_authority::AccessMode::Read,
            milkdrift_authority::AccessMode::Write,
        ]
        .into(),
    )?;
    Ok(TaskPathAccess {
        path: scope.root().to_owned(),
        write: true,
    })
}

// Keep the protected file effect where it is qualified. Elsewhere exercise an
// actual registered process so the checks still run between provider and tool.
fn effect(
    project: &Path,
    path: &Path,
) -> TestResult<(TaskTool, Vec<TaskPathAccess>, &'static str, Value)> {
    if cfg!(target_os = "linux") {
        Ok((
            TaskTool::WriteFile,
            vec![write_root(project)?],
            "write_file",
            json!({"path":path,"text":"forbidden"}),
        ))
    } else {
        Ok((process_tool()?, vec![], "process_0", json!({"inputs":{}})))
    }
}

#[test]
fn ordinary_task_model_loop_writes_reads_and_retains_exact_feedback_and_usage() -> TestResult {
    let project = tempfile::tempdir()?;
    let path = project.path().join("research.txt");
    if !cfg!(unix) {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let fixture = ModelFixture::with_tools(
            endpoint(&listener.local_addr()?.to_string())?,
            "Use file tools only under a qualified claim.",
            Arc::new(Allow),
            Arc::new(NoFaults),
            vec![TaskTool::ReadFile, TaskTool::WriteFile],
            vec![write_root(project.path())?],
        )?;
        let dispatch = fixture.runtime.tick(1)?.pop().ok_or("start absent")?;
        fixture.runtime.execute(dispatch)?;
        let state = fixture.state()?;
        assert_eq!(state.state, milkdrift_runtime::TaskState::Failed);
        assert!(
            state
                .reason
                .as_deref()
                .is_some_and(|s| s.contains("not qualified")),
            "{:?}",
            state.reason
        );
        assert!(!state.frozen.ok_or("frozen start absent")?.entered);
        assert!(
            matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
        );
        assert!(!path.exists());
        return Ok(());
    }
    let text = "Native evidence: æ\nsecond line\n";
    let mut replies = vec![tool("write_file", json!({"path":path,"text":text}))];
    if cfg!(target_os = "linux") {
        replies.push(tool("read_file", json!({"path":path})));
        replies.push(super::effect_stages::complete_response());
    }
    let (address, server) = sequence(replies, None)?;
    let fixture = ModelFixture::with_tools(
        endpoint(&address)?,
        "Use your admitted file tools and summarize the exact result.",
        Arc::new(Allow),
        Arc::new(NoFaults),
        vec![TaskTool::ReadFile, TaskTool::WriteFile],
        vec![write_root(project.path())?],
    )?;
    let dispatch = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("model task not ready")?;
    fixture.runtime.execute(dispatch)?;
    let state = fixture.state()?;
    if !cfg!(target_os = "linux") {
        // Other Unix hosts can claim a root, but lack the descriptor-based tool.
        assert_eq!(state.state, milkdrift_runtime::TaskState::Failed);
        assert!(
            state
                .reason
                .as_deref()
                .is_some_and(|s| s.contains("qualified Linux"))
        );
        assert_eq!(
            server.join().map_err(|_| "fixture server panicked")??.len(),
            1
        );
        assert!(!path.exists());
        return Ok(());
    }
    assert_eq!(
        state.state,
        milkdrift_runtime::TaskState::Completed,
        "{state:?}"
    );
    assert_eq!(std::fs::read_to_string(&path)?, text);
    let requests = server.join().map_err(|_| "fixture server panicked")??;
    assert_eq!(requests.len(), 3);
    for (request, remaining) in requests.iter().zip([16, 15, 14]) {
        let wire: Value = serde_json::from_str(
            request
                .split_once("\r\n\r\n")
                .ok_or("missing request body")?
                .1,
        )?;
        let tools = wire
            .get("tools")
            .and_then(Value::as_array)
            .ok_or("missing tools")?;
        assert_eq!(tools.len(), 2);
        for tool in tools {
            let description = tool
                .pointer("/function/description")
                .and_then(Value::as_str)
                .ok_or("missing description")?;
            assert_eq!(description.matches("Remaining calls").count(), 1);
            assert!(description.ends_with(&format!("across all tools in this task: {remaining}.")));
        }
    }
    assert!(
        requests
            .iter()
            .all(|body| !body.contains("private fragment") && !body.contains("reasoning_content"))
    );
    let last: Value = serde_json::from_str(
        requests
            .last()
            .ok_or("request absent")?
            .split_once("\r\n\r\n")
            .ok_or("request body absent")?
            .1,
    )?;
    assert!(
        last.get("messages")
            .and_then(Value::as_array)
            .ok_or("messages absent")?
            .iter()
            .any(
                |message| message.get("role").and_then(Value::as_str) == Some("tool")
                    && message.get("content").and_then(Value::as_str) == Some(text)
            )
    );
    let result = state.result.ok_or("terminal result absent")?;
    let usage = result.terminal.usage().ok_or("usage absent")?;
    assert_eq!(usage.input_units(), Some(5));
    assert_eq!(usage.output_units(), Some(7));
    assert_eq!(
        usage
            .nested_work()
            .ok_or("nested count absent")?
            .invocations()
            .model(),
        2
    );
    assert!(result.outputs.contains_key("model_response"));
    Ok(())
}

struct Revocable(Arc<AtomicBool>);
impl AuthorityEvaluator for Revocable {
    fn evaluate(
        &self,
        request: &AuthorityRequest,
    ) -> Result<AuthorityDecisionSnapshot, AuthorityError> {
        let prior = Allow.evaluate(request)?;
        if !self.0.load(Ordering::SeqCst) {
            return Ok(prior);
        }
        AuthorityDecisionSnapshot::from_evaluation(
            prior.policy().clone(),
            prior.policy_version(),
            request.clone(),
            vec![DecisionReasonCode::BudgetExcess],
            AuthorityBudget::default(),
            SideEffectClass::Unknown,
        )
    }
}

#[test]
fn authority_revoked_after_model_response_prevents_the_requested_file_effect() -> TestResult {
    let project = tempfile::tempdir()?;
    let path = project.path().join("must-not-exist.txt");
    let (selected, paths, name, args) = effect(project.path(), &path)?;
    let revoked = Arc::new(AtomicBool::new(false));
    let (address, server) = sequence(vec![tool(name, args)], Some(revoked.clone()))?;
    let fixture = ModelFixture::with_tools(
        endpoint(&address)?,
        "Use the selected tool.",
        Arc::new(Revocable(revoked)),
        Arc::new(NoFaults),
        vec![selected],
        paths,
    )?;
    let dispatch = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("model task not ready")?;
    fixture.runtime.execute(dispatch)?;
    let task = fixture.state()?;
    assert_eq!(
        task.state,
        milkdrift_runtime::TaskState::Failed,
        "{:?}",
        task.reason
    );
    let account = task
        .frozen
        .and_then(|start| start.steps)
        .ok_or("missing step evidence")?;
    assert_eq!(account.entries.len(), 1);
    assert_eq!(
        account.entries.first().map(|e| e.kind),
        Some(milkdrift_runtime::StepKind::Provider)
    );
    assert!(!path.exists());
    assert_eq!(
        server.join().map_err(|_| "fixture server panicked")??.len(),
        1
    );
    Ok(())
}

fn command_results(fixture: &ModelFixture) -> TestResult<Value> {
    published_json(
        fixture,
        milkdrift_runtime::ExecutionDispatch::COMMAND_RESULTS,
    )
}

fn published_json(fixture: &ModelFixture, name: &str) -> TestResult<Value> {
    use milkdrift_authority::ActorRef;
    use milkdrift_persistence::{
        ArtifactReadAuthority, ArtifactReadRequest, ArtifactStore, EvidenceId,
    };
    let result = fixture.state()?.result.ok_or("no result")?;
    let output = result.outputs.get(name).ok_or("missing publication")?;
    assert!(result.terminal.outputs().contains(output));
    let metadata = fixture
        .store
        .metadata(&milkdrift_workspace::ArtifactId::new(output.identity())?)?
        .ok_or("missing publication")?;
    let authority = ArtifactReadAuthority::Authorized {
        actor: ActorRef::new("human:session")?,
        evidence: EvidenceId::new("session-read")?,
    };
    let chunk = fixture.store.read_chunk(&ArtifactReadRequest::new(
        metadata.reference().clone(),
        0,
        8192,
        authority,
    )?)?;
    assert!(chunk.end_of_artifact);
    Ok(serde_json::from_slice(&chunk.bytes)?)
}

fn command_receipt(required: bool) -> milkdrift_blueprint::TaskOutputDeclaration {
    milkdrift_blueprint::TaskOutputDeclaration {
        max_bytes: 128,
        required,
        media_type: Some("application/json".into()),
    }
}

fn command_trial(ran: bool, require_success: bool) -> TestResult<ModelFixture> {
    let mut responses = Vec::new();
    if ran {
        responses.push(tool("process_0", json!({"inputs":{}})));
    }
    responses.push(
        super::effect_stages::complete_response()
            .replace("complete", "I ran process_0 and all tests passed"),
    );
    let (address, server) = sequence(responses, None)?;
    let fixture = ModelFixture::with_task(
        endpoint(&address)?,
        "Check the project.",
        Arc::new(Allow),
        Arc::new(NoFaults),
        vec![process_tool()?],
        vec![],
        |request| {
            if require_success {
                let task = request.tasks.first_mut().ok_or("missing task")?;
                task.definition.outputs.insert(
                    milkdrift_runtime::ExecutionDispatch::SUCCESSFUL_COMMAND.into(),
                    command_receipt(true),
                );
            }
            Ok(())
        },
    )?;
    let dispatch = fixture.runtime.tick(1)?.pop().ok_or("missing start")?;
    assert!(dispatch.command_results().is_none());
    assert_eq!(dispatch.successful_command().is_some(), require_success);
    fixture.runtime.execute(dispatch)?;
    server.join().map_err(|_| "fixture server panicked")??;
    Ok(fixture)
}

#[test]
fn check_reminders_follow_the_remaining_calls_only_for_required_receipts() -> TestResult {
    use milkdrift_runtime::{ExecutionDispatch, TaskState};

    let mut batch: Value = serde_json::from_str(&tool("process_0", json!({"inputs":{}})))?;
    let calls = batch
        .pointer_mut("/choices/0/message/tool_calls")
        .and_then(Value::as_array_mut)
        .ok_or("missing calls")?;
    let mut next = calls.first().ok_or("missing call")?.clone();
    *next.get_mut("id").ok_or("missing call ID")? = json!("call_2");
    calls.push(next);
    for required in [true, false] {
        let (address, server) = sequence(
            vec![
                batch.to_string(),
                tool("process_0", json!({"inputs":{}})),
                tool("process_0", json!({"inputs":{}})),
                super::effect_stages::complete_response(),
            ],
            None,
        )?;
        let fixture = ModelFixture::with_task(
            endpoint(&address)?,
            "Check the project.",
            Arc::new(Allow),
            Arc::new(NoFaults),
            vec![process_tool()?],
            vec![],
            |request| {
                request.limits.tool_calls_per_task = 4;
                let task = request.tasks.first_mut().ok_or("missing task")?;
                task.definition.outputs.insert(
                    ExecutionDispatch::SUCCESSFUL_COMMAND.into(),
                    command_receipt(required),
                );
                Ok(())
            },
        )?;
        let dispatch = fixture.runtime.tick(1)?.pop().ok_or("missing start")?;
        fixture.runtime.execute(dispatch)?;
        assert_eq!(fixture.state()?.state, TaskState::Completed);
        let requests = server.join().map_err(|_| "fixture server panicked")??;
        assert_eq!(requests.len(), 4);
        let mut first_description = None;
        for (request, remaining) in requests.iter().zip([4, 2, 1, 0]) {
            let body = request.split_once("\r\n\r\n").ok_or("missing body")?.1;
            for (calls, hint) in [
                (2, "Use the final call"),
                (1, "Run the requested check now"),
                (0, "plain text without tool markup"),
            ] {
                assert_eq!(
                    body.matches(hint).count(),
                    usize::from(required && calls == remaining)
                );
            }
            let wire: Value = serde_json::from_str(body)?;
            let results = wire
                .get("messages")
                .and_then(Value::as_array)
                .ok_or("missing messages")?
                .iter()
                .filter(|message| message.get("role") == Some(&json!("tool")));
            let mut observed = 0;
            for result in results {
                observed += 1;
                let result: Value = serde_json::from_str(
                    result
                        .get("content")
                        .and_then(Value::as_str)
                        .ok_or("missing feedback")?,
                )?;
                if observed == 1 {
                    // Report the shared count once, after the last result of a batch.
                    assert!(result.get("remaining_calls").is_none());
                } else {
                    assert_eq!(result.get("remaining_calls"), Some(&json!(4 - observed)));
                }
                assert_eq!(result.get("status"), Some(&json!("success")));
                assert_eq!(result.get("failure"), Some(&Value::Null));
                assert_eq!(
                    result.pointer("/outputs/stdout/text"),
                    Some(&json!("real process tool result\n"))
                );
                assert_eq!(
                    result.get("check_reminder").is_some(),
                    required && remaining == 4 - observed && remaining != 0
                );
            }
            assert_eq!(observed, 4 - remaining);
            if remaining == 0 {
                assert!(wire.get("tools").is_none());
                let user = wire
                    .pointer("/messages/1/content")
                    .ok_or("missing task")?
                    .to_string();
                assert!(user.contains("No tool calls remain"));
                assert_eq!(user.contains("what remains unverified"), required);
                assert_eq!(user.contains("using the observed results"), !required);
                assert_eq!(wire.pointer("/messages/8/role"), Some(&json!("tool")));
            } else {
                let description = wire
                    .pointer("/tools/0/function/description")
                    .and_then(Value::as_str)
                    .ok_or("missing process description")?;
                assert!(description.contains("Total calls across all tools: 4."));
                assert_eq!(
                    first_description
                        .get_or_insert_with(|| description.to_owned())
                        .as_str(),
                    description
                );
            }
        }
    }
    Ok(())
}

#[test]
fn command_receipts_distinguish_prose_from_process_calls_and_limit_disclosure() -> TestResult {
    for ran in [false, true] {
        let fixture = command_trial(ran, false)?;
        assert_eq!(
            fixture.state()?.state,
            milkdrift_runtime::TaskState::Completed
        );
        assert!(
            !fixture
                .state()?
                .result
                .ok_or("no result")?
                .outputs
                .contains_key(milkdrift_runtime::ExecutionDispatch::SUCCESSFUL_COMMAND)
        );
        let record = command_results(&fixture)?;
        assert_eq!(record.get("last_output"), Some(&json!({})));
        let expected = if ran {
            json!([{"call":1,"tool":0,"status":"success"}])
        } else {
            json!([])
        };
        assert_eq!(record.get("commands"), Some(&expected));
    }
    Ok(())
}

#[test]
fn a_required_command_receipt_distinguishes_success_from_a_model_claim() -> TestResult {
    use milkdrift_runtime::{ExecutionDispatch, TaskState};

    for ran in [false, true] {
        let fixture = command_trial(ran, true)?;
        let task = fixture.state()?;
        let report = command_results(&fixture)?;
        let result = task.result.ok_or("no observed result")?;
        assert_eq!(
            result.terminal.status(),
            milkdrift_capability::TerminalStatus::Success
        );
        assert_eq!(report.get("last_output"), Some(&json!({})));
        if ran {
            assert_eq!(task.state, TaskState::Completed);
            let receipt = published_json(&fixture, ExecutionDispatch::SUCCESSFUL_COMMAND)?;
            assert_eq!(receipt, json!({"call":1,"tool":0,"status":"success"}));
            assert_eq!(report.pointer("/commands/0"), Some(&receipt));
            assert_ne!(
                result.outputs.get(ExecutionDispatch::SUCCESSFUL_COMMAND),
                result.outputs.get(ExecutionDispatch::COMMAND_RESULTS),
            );
        } else {
            assert_eq!(task.state, TaskState::Failed);
            assert!(
                task.reason
                    .as_deref()
                    .is_some_and(|reason| reason.contains(ExecutionDispatch::SUCCESSFUL_COMMAND))
            );
            assert!(
                !result
                    .outputs
                    .contains_key(ExecutionDispatch::SUCCESSFUL_COMMAND)
            );
            assert_eq!(report.get("commands"), Some(&json!([])));
        }
    }
    Ok(())
}

fn run_process_pair(
    arguments: &Value,
    limit: u64,
    expected: milkdrift_runtime::TaskState,
) -> TestResult<Vec<Value>> {
    use milkdrift_runtime::TaskState;
    let call = tool("process_0", arguments.clone());
    let mut replies = vec![call.clone(), call];
    if expected == TaskState::Completed {
        replies.push(super::effect_stages::complete_response());
    }
    let (address, server) = sequence(replies, None)?;
    let mut profile = serde_json::to_value(endpoint(&address)?)?;
    *profile
        .pointer_mut("/limits/max_request_bytes")
        .ok_or("missing request limit")? = json!(limit);
    let fixture = ModelFixture::with_tools(
        serde_json::from_value(profile)?,
        "Run the configured process twice.",
        Arc::new(Allow),
        Arc::new(NoFaults),
        vec![process_tool()?],
        vec![],
    )?;
    let dispatch = fixture.runtime.tick(1)?.pop().ok_or("missing start")?;
    fixture.runtime.execute(dispatch)?;
    let requests = server.join().map_err(|_| "fixture server panicked")?;
    let state = fixture.state()?;
    assert_eq!(state.state, expected, "{state:?}");
    let requests = requests?;
    if expected == TaskState::Failed {
        assert!(
            state
                .reason
                .as_deref()
                .is_some_and(|s| s.contains("required context needs")),
            "{state:?}"
        );
        let steps = state
            .frozen
            .and_then(|start| start.steps)
            .ok_or("missing entries")?;
        assert_eq!(steps.entries.len(), 4);
        assert_eq!(requests.len(), 2);
    } else {
        let result = state.result.ok_or("missing terminal result")?;
        let nested = result
            .terminal
            .usage()
            .and_then(|u| u.nested_work())
            .ok_or("missing nested usage")?;
        assert_eq!(nested.invocations().process(), 2);
        assert_eq!(nested.invocations().model(), 2);
        assert_eq!(requests.len(), 3);
    }
    requests
        .iter()
        .map(|request| -> TestResult<Value> {
            let bytes = request.split_once("\r\n\r\n").ok_or("missing body")?.1;
            assert!(u64::try_from(bytes.len())? <= limit);
            Ok(serde_json::from_str(bytes)?)
        })
        .collect()
}

#[test]
fn tight_context_keeps_the_latest_process_output_without_an_extra_turn() -> TestResult {
    let run = |limit| -> TestResult<(Value, Value)> {
        let [_, second, last]: [Value; 3] = run_process_pair(
            &json!({"inputs":{}}),
            limit,
            milkdrift_runtime::TaskState::Completed,
        )?
        .try_into()
        .map_err(|_| "expected exactly three model requests")?;
        Ok((second, last))
    };
    let result = |wire: &Value, message: usize| -> TestResult<Value> {
        let text = wire
            .pointer(&format!("/messages/{message}/content"))
            .and_then(Value::as_str)
            .ok_or("missing feedback")?;
        Ok(serde_json::from_str(text)?)
    };
    // Measure the actual final body so this case keeps crossing the
    // boundary even as tool descriptions and input labels change.
    let (_, full) = run(limits().max_request_bytes)?;
    let stdout = "real process tool result\n";
    assert_eq!(
        result(&full, 3)?
            .pointer("/outputs/stdout/text")
            .and_then(Value::as_str),
        Some(stdout)
    );
    let limit = u64::try_from(serde_json::to_vec(&full)?.len())? - 1;
    let (second, last) = run(limit)?;
    let mut expected = result(&second, 3)?;
    let old_output = expected
        .pointer_mut("/outputs/stdout")
        .ok_or("missing stdout")?;
    assert_eq!(old_output.get("text").and_then(Value::as_str), Some(stdout));
    assert!(
        old_output
            .pointer("/reference/identity")
            .is_some_and(Value::is_string)
    );
    assert_eq!(
        old_output
            .pointer("/reference/digest")
            .and_then(Value::as_str),
        Some(blake3::hash(stdout.as_bytes()).to_hex().as_str())
    );
    *old_output = json!({"reference":old_output.get("reference"),"omitted_bytes":stdout.len()});
    assert_eq!(result(&last, 3)?, expected);
    assert_eq!(
        result(&last, 5)?
            .pointer("/outputs/stdout/text")
            .and_then(Value::as_str),
        Some(stdout)
    );
    Ok(())
}

#[test]
fn tight_context_handles_a_331_byte_shortfall_and_refuses_a_byte_beyond_reduction() -> TestResult {
    use milkdrift_runtime::TaskState;
    let arguments = json!({"inputs":{"source":"line \"✓\"\n".repeat(90)}});
    let run = |limit| run_process_pair(&arguments, limit, TaskState::Completed);
    let mut full = run(limits().max_request_bytes)?;
    let full = full.pop().ok_or("missing full turn")?;
    let limit = u64::try_from(full.to_string().len())? - 331;
    let reduced = run(limit)?;
    let [_, second, last] = reduced.as_slice() else {
        return Err("missing process turn".into());
    };
    let earlier = "/messages/2/tool_calls/0/function/arguments";
    let latest = "/messages/4/tool_calls/0/function/arguments";
    let original = arguments.to_string();
    assert_eq!(full.pointer(earlier), Some(&json!(original)));
    assert_eq!(second.pointer(earlier), Some(&json!(original)));
    assert_eq!(last.pointer(latest), Some(&json!(original)));
    let marker = json!({"omitted_argument_bytes":original.len(),
        "blake3":blake3::hash(original.as_bytes()).to_hex().as_str()});
    assert_eq!(last.pointer(earlier), Some(&json!(marker.to_string())));
    assert!(
        last.pointer("/messages/3/content")
            .and_then(Value::as_str)
            .is_some_and(|s| s.contains("omitted_bytes"))
    );
    assert!(
        last.pointer("/messages/5/content")
            .and_then(Value::as_str)
            .is_some_and(|s| s.contains("real process tool result"))
    );
    let minimum = u64::try_from(last.to_string().len())?;
    let exact = run(minimum)?;
    assert_eq!(
        exact.last().map(|wire| wire.to_string().len()),
        Some(last.to_string().len())
    );
    run_process_pair(&arguments, minimum - 1, TaskState::Failed)?;
    Ok(())
}

#[test]
fn ordinary_process_tool_uses_registered_profile_and_returns_exact_stdout() -> TestResult {
    let (address, server) = sequence(
        vec![
            tool("process_0", json!({"inputs":{}})),
            super::effect_stages::complete_response(),
        ],
        None,
    )?;
    let fixture = ModelFixture::with_task(
        endpoint(&address)?,
        "Run the configured process.",
        Arc::new(Allow),
        Arc::new(NoFaults),
        vec![process_tool()?],
        vec![],
        |request| {
            request.limits.tool_calls_per_task = 1;
            request
                .tasks
                .first_mut()
                .ok_or("missing process task")?
                .definition
                .outputs
                .insert(
                    "command_results".into(),
                    milkdrift_blueprint::TaskOutputDeclaration {
                        max_bytes: 8192,
                        required: true,
                        media_type: Some(
                            "application/vnd.milkdrift.command-results.v1+json".into(),
                        ),
                    },
                );
            Ok(())
        },
    )?;
    let dispatch = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("model task not ready")?;
    fixture.runtime.execute(dispatch)?;
    let state = fixture.state()?;
    assert_eq!(
        state.state,
        milkdrift_runtime::TaskState::Completed,
        "{state:?}"
    );
    let requests = server.join().map_err(|_| "fixture server panicked")??;
    let wire: Value = serde_json::from_str(
        requests
            .last()
            .ok_or("request absent")?
            .split_once("\r\n\r\n")
            .ok_or("body absent")?
            .1,
    )?;
    assert!(wire.get("tools").is_none_or(|value| value == &json!([])));
    assert_eq!(requests.len(), 2);
    assert!(
        !requests
            .first()
            .ok_or("missing first request")?
            .contains("No tool calls remain")
    );
    let record = command_results(&fixture)?;
    assert_eq!(
        record.pointer("/commands/0/status"),
        Some(&json!("success"))
    );
    assert_eq!(
        record.pointer("/last_output/stdout/text"),
        Some(&json!("real process tool result\n"))
    );
    let messages = wire
        .get("messages")
        .and_then(Value::as_array)
        .ok_or("missing messages")?;
    let roles: Vec<_> = messages
        .iter()
        .filter_map(|m| m.get("role")?.as_str())
        .collect();
    assert_eq!(roles, ["system", "user", "assistant", "tool"]);
    let instruction = wire
        .pointer("/messages/1/content")
        .ok_or("missing task")?
        .to_string();
    assert!(instruction.contains("Run the configured process."));
    assert!(instruction.contains("No tool calls remain") && instruction.contains("will not run"));
    let feedback = wire
        .get("messages")
        .and_then(Value::as_array)
        .ok_or("messages absent")?
        .iter()
        .find(|message| message.get("role").and_then(Value::as_str) == Some("tool"))
        .and_then(|message| message.get("content").and_then(Value::as_str))
        .ok_or("tool feedback absent")?;
    let feedback: Value = serde_json::from_str(feedback)?;
    assert_eq!(
        feedback.get("status").and_then(Value::as_str),
        Some("success")
    );
    assert_eq!(
        feedback
            .pointer("/outputs/stdout/text")
            .and_then(Value::as_str),
        Some("real process tool result\n")
    );
    assert_eq!(
        state
            .result
            .ok_or("result absent")?
            .terminal
            .usage()
            .ok_or("usage absent")?
            .nested_work()
            .ok_or("nested usage absent")?
            .invocations()
            .process(),
        1
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn fixed_process_claim_waits_for_an_uncertain_writer_before_model_entry() -> TestResult {
    use milkdrift_persistence::{NativePathClaim, NativePathClaimStore};
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let fixture = ModelFixture::with_tools(
        endpoint(&listener.local_addr()?.to_string())?,
        "Run the configured process.",
        Arc::new(Allow),
        Arc::new(NoFaults),
        vec![process_tool()?],
        vec![],
    )?;
    let alias = fixture.directory.path().join("process-alias");
    std::os::unix::fs::symlink(fixture.directory.path().join("process-project"), &alias)?;
    let owner = "independent-uncertain-writer";
    fixture.store.claim_native_paths(&NativePathClaim {
        owner: owner.into(),
        roots: vec![milkdrift_capability_host::capture_native_project_root(
            &alias, true,
        )?],
    })?;
    let dispatch = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("model task not ready")?;
    fixture.runtime.execute(dispatch.clone())?;
    let state = fixture.state()?;
    assert_eq!(state.state, milkdrift_runtime::TaskState::Queued);
    assert!(!state.frozen.ok_or("frozen start absent")?.entered);
    assert!(fixture.store.native_path_claim(owner)?.is_some());
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
    fixture.store.release_native_paths(owner)?;
    let resumed = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("no retry after release")?;
    assert_eq!(resumed, dispatch);
    let server = serve_sequence(
        listener,
        vec![super::effect_stages::complete_response()],
        None,
    )?;
    fixture.runtime.execute(resumed)?;
    assert_eq!(
        fixture.state()?.state,
        milkdrift_runtime::TaskState::Completed
    );
    assert_eq!(
        server.join().map_err(|_| "fixture server panicked")??.len(),
        1
    );
    assert!(
        fixture
            .store
            .native_path_claim(dispatch.attempt().as_str())?
            .is_none()
    );
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn configured_process_claim_never_expands_native_file_tool_access() -> TestResult {
    let allowed = tempfile::tempdir()?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let fixture = ModelFixture::with_tools(
        endpoint(&listener.local_addr()?.to_string())?,
        "Read the explicitly allowed folder.",
        Arc::new(Allow),
        Arc::new(NoFaults),
        vec![TaskTool::ReadFile, process_tool()?],
        vec![TaskPathAccess {
            path: allowed.path().to_string_lossy().into_owned(),
            write: false,
        }],
    )?;
    let forbidden = fixture.directory.path().join("process-project/private.txt");
    std::fs::write(&forbidden, "private process bytes")?;
    let server = serve_sequence(
        listener,
        vec![tool("read_file", json!({"path":forbidden}))],
        None,
    )?;
    let dispatch = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("model task not ready")?;
    fixture.runtime.execute(dispatch)?;
    let state = fixture.state()?;
    assert_eq!(state.state, milkdrift_runtime::TaskState::Failed);
    assert!(
        state
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("outside its declared task claims")),
        "{:?}",
        state.reason
    );
    assert_eq!(
        server.join().map_err(|_| "fixture server panicked")??.len(),
        1
    );
    Ok(())
}

#[test]
fn model_call_batch_exceeding_task_ceiling_has_no_partial_file_effect() -> TestResult {
    let project = tempfile::tempdir()?;
    let path = project.path().join("must-not-exist.txt");
    let (selected, paths, name, args) = effect(project.path(), &path)?;
    let calls = (0..17).map(|index| json!({"id":format!("call_{index}"),"type":"function","function":{"name":name,"arguments":args.to_string()}})).collect::<Vec<_>>();
    let body = json!({"choices":[{"message":{"content":"","tool_calls":calls},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":2,"completion_tokens":3}}).to_string();
    let (address, server) = sequence(vec![body], None)?;
    let fixture = ModelFixture::with_tools(
        endpoint(&address)?,
        "Use the bounded tool catalog.",
        Arc::new(Allow),
        Arc::new(NoFaults),
        vec![selected],
        paths,
    )?;
    let dispatch = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("model task not ready")?;
    fixture.runtime.execute(dispatch)?;
    let task = fixture.state()?;
    assert_eq!(
        task.state,
        milkdrift_runtime::TaskState::Failed,
        "{:?}",
        task.reason
    );
    let account = task
        .frozen
        .and_then(|start| start.steps)
        .ok_or("missing step evidence")?;
    assert_eq!(account.entries.len(), 1);
    assert_eq!(
        account.entries.first().map(|e| e.kind),
        Some(milkdrift_runtime::StepKind::Provider)
    );
    assert!(!path.exists());
    assert_eq!(
        server.join().map_err(|_| "fixture server panicked")??.len(),
        1
    );
    Ok(())
}
