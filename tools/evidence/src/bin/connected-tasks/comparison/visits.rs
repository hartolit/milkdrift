//! Exchange a first answer between independent client sessions. Only the
//! original browser request crosses the disconnect, never an execution plan.
mod browsers;
mod guards;
mod terminal;
use super::{client, completed, investigate, save};
use clap::ValueEnum;
use milkdrift_control_client::{ClientError, ControlClient};
use milkdrift_control_protocol::{
    ErrorCode, ProtocolVersion,
    tasks::{
        InputBinding, TaskResultDto, WorkflowPageDto, WorkflowReadDto, WorkflowReceipt,
        WorkflowReceiptQuery,
    },
};
use milkdrift_evidence::{
    EvidenceResult,
    application::{
        CliOutput, CliRunner, assert_error, ensure, path_text, required_text, run_command_until,
        write_private,
    },
    http_fixture::{LoopbackServer, read_request},
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    path::Path,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const REPORT: &str = "[redacted-delay-example] Two browsers on one daemon. A later update took 40.7 seconds including setup.";
const CLI_GOAL: &str = "Explain why the second browser sees an edit late. Keep the cause open without paired evidence.";
const WEB_GOAL: &str =
    "Distinguish a delayed commit from a slow display before blaming the daemon.";
const QUESTION: &str = "Which timestamps would distinguish the explanations?";
const START: &str = "delivery-first-answer";

pub(super) fn brief(root: &Path) -> EvidenceResult<Value> {
    write_private(&root.join("delay-report.txt"), REPORT.as_bytes())?;
    let goals = json!({"cli":CLI_GOAL,"browser":WEB_GOAL,"question":QUESTION});
    save(root, "goals.json", &goals)?;
    Ok(goals)
}

fn load<T: DeserializeOwned>(root: &Path, file: &str) -> EvidenceResult<T> {
    let mut bytes = vec![];
    fs::File::open(root.join(file))?
        .take(131_073)
        .read_to_end(&mut bytes)?;
    ensure(bytes.len() <= 131_072, "oversized visit record")?;
    Ok(serde_json::from_slice(&bytes)?)
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Visit {
    /// Start a CLI task and drop its accepted response.
    Start,
    /// Recover the browser submission and follow up in a new CLI process.
    Follow,
    /// Confirm both results and continue the first workflow.
    Investigate,
    /// Create B and C probes with one and seventeen completed workflows.
    Prepare,
    /// Submit the next measured pause or intervening resume on B.
    Fresh,
    /// Submit the next measured pause or intervening resume on C.
    Populated,
    /// Compare all browser pairs and admit the designated pair.
    Publish,
    /// Attempt to replace the verifier and remove a protected input.
    Protected,
    /// Return by CLI and try to reopen without a new direction.
    Closed,
    /// Recover both decisions after a prospective redirect.
    Reopened,
}

struct VisitCli {
    cli: CliRunner,
    deadline: Instant,
}

impl VisitCli {
    fn run(&self, arguments: &[&str], input: Option<&[u8]>) -> EvidenceResult<CliOutput> {
        self.cli.run_until(arguments, input, self.deadline)
    }

    fn success(&self, arguments: &[&str]) -> EvidenceResult<Value> {
        self.cli.success_until(arguments, None, self.deadline)
    }

    fn lookup(&self, key: &str) -> EvidenceResult<WorkflowReceipt> {
        value(self.success(&["workflow", "receipt", key])?)
    }
}

fn run_probe(
    command: &mut Command,
    limit: Duration,
    deadline: Instant,
) -> EvidenceResult<CliOutput> {
    run_command_until(command, None, deadline.min(Instant::now() + limit))
}

pub(crate) async fn visit(
    root: &Path,
    cli: &Path,
    step: Visit,
    deadline: Instant,
) -> EvidenceResult {
    let browser: Value = load(root, "browser.json")?;
    ensure(
        browser.get("return_visits") == Some(&json!(true)),
        "use a fresh --return-visits fixture",
    )?;
    let owner = client(&browser, "a")?;
    let runner = VisitCli {
        cli: CliRunner {
            executable: cli.canonicalize()?,
            endpoint: required_text(&browser, &["a", "url"])?,
            token_file: root.join("credentials-a/operator.token"),
            forbidden_storage_path: root.join("daemon-a/data"),
        },
        deadline,
    };
    match step {
        Visit::Start => start(root, runner),
        Visit::Follow => follow(root, &runner, &owner, &browser).await,
        Visit::Investigate => continue_visit(root, &runner, &owner).await,
        Visit::Prepare => browsers::prepare(root, &browser).await,
        Visit::Fresh => browsers::edit(root, &browser, "fresh").await,
        Visit::Populated => browsers::edit(root, &browser, "populated").await,
        Visit::Protected => {
            terminal::review(root, &runner, "cli-protected.json")?;
            guards::protected(&owner).await
        }
        Visit::Closed => {
            terminal::review(root, &runner, "cli-closed.json")?;
            guards::closed(root, &runner, &owner).await
        }
        Visit::Reopened => {
            terminal::review(root, &runner, "cli-reopened.json")?;
            guards::reopened(root, &runner, &owner).await
        }
        Visit::Publish => {
            terminal::review(root, &runner, "cli-interrupted.json")?;
            browsers::publish(root, &browser, &owner, deadline).await?;
            let workflow = required_text(&load(root, "investigation.json")?, &["workflow"])?;
            let input = root.join("trace-changes.json");
            let file = path_text(&input)?;
            let preview = runner.success(&["workflow", "edit", &workflow, file, "--preview"])?;
            ensure(
                preview.pointer("/value/generation_matches") == Some(&json!(true))
                    && preview.pointer("/value/request")
                        == Some(&load(root, "trace-changes.json")?),
                "CLI preview altered the expected trace inputs",
            )?;
            let receipt: WorkflowReceipt =
                value(runner.success(&["workflow", "edit", &workflow, file])?)?;
            save(root, "trace-receipt.json", &receipt)?;
            super::prepare_criterion(root, &owner, &workflow).await?;
            guards::verdict(root, &owner, &workflow).await
        }
    }
}

// Complete protocol negotiation and session discovery. Relay only the
// request for the final workflow creation and drop its successful reply.
fn start(root: &Path, mut runner: VisitCli) -> EvidenceResult {
    let target: SocketAddr = runner
        .cli
        .endpoint
        .strip_prefix("http://")
        .ok_or("expected loopback")?
        .parse()?;
    ensure(target.ip().is_loopback(), "expected a local test endpoint")?;
    let mut next = [
        "POST /v1/version ",
        "GET /v1/session ",
        "POST /v1/workflows ",
    ]
    .into_iter();
    let dropped = Arc::new(AtomicBool::new(false));
    let observed = dropped.clone();
    let mut relay = LoopbackServer::start(move |stream| {
        let request = read_request(stream)?;
        let route = next
            .next()
            .ok_or_else(|| std::io::Error::other("unexpected CLI retry"))?;
        if !request.starts_with(route) {
            return Err(std::io::Error::other(
                "unexpected request during CLI submission",
            ));
        }
        let timeout = Duration::from_secs(5);
        let mut daemon = TcpStream::connect_timeout(&target, timeout)?;
        daemon.set_read_timeout(Some(timeout))?;
        daemon.set_write_timeout(Some(timeout))?;
        let request = request.replacen("\r\n\r\n", "\r\nConnection: close\r\n\r\n", 1);
        daemon.write_all(request.as_bytes())?;
        let mut reply = vec![];
        daemon.take(1_048_577).read_to_end(&mut reply)?;
        if reply.len() > 1_048_576 || !reply.starts_with(b"HTTP/1.1 2") {
            return Err(std::io::Error::other(
                "unexpected daemon response during CLI submission",
            ));
        }
        if route != "POST /v1/workflows " {
            stream.write_all(&reply)?;
        } else {
            observed.store(true, Ordering::SeqCst);
        }
        Ok(())
    })?;
    runner.cli.endpoint = format!("http://{}", relay.address());
    let start = Instant::now();
    let lost = runner.run(
        &[
            "--command-id",
            START,
            "workflow",
            "start",
            CLI_GOAL,
            "--agent",
            "controlled-model",
            "--text-file",
            path_text(&root.join("delay-report.txt"))?,
        ],
        None,
    );
    let lost = match (lost, relay.finish()) {
        (Err(error), Err(relay)) => return Err(format!("{error}; relay: {relay}").into()),
        (Ok(_), Err(error)) => return Err(error.into()),
        (result, Ok(())) => result?,
    };
    ensure(
        dropped.load(Ordering::SeqCst),
        "no successful creation reply was dropped",
    )?;
    assert_error(&lost, 5, "unavailable", None)?;
    ensure(
        required_text(&lost.final_json()?, &["command_id"])? == START,
        "lost CLI request did not expose a recovery key",
    )?;
    save(
        root,
        "cli-disconnected.json",
        &json!({"key":START,"elapsed_us":super::micros(start)?, "dropped_after_success":true}),
    )
}

fn value<T: DeserializeOwned>(record: Value) -> EvidenceResult<T> {
    Ok(serde_json::from_value(
        record.get("value").ok_or("CLI omitted result")?.clone(),
    )?)
}

async fn follow(
    root: &Path,
    runner: &VisitCli,
    owner: &ControlClient,
    browser: &Value,
) -> EvidenceResult {
    let start = Instant::now();
    let page: WorkflowPageDto =
        value(runner.success(&["workflow", "list", "--search", WEB_GOAL])?)?;
    let [found] = page.items.as_slice() else {
        return Err("expected one discoverable browser workflow".into());
    };
    let discovery_us = super::micros(start)?;
    let original: Value = load(root, "browser-request.json")?;
    let key = required_text(&original, &["request_id"])?;
    let receipt = runner.lookup(&key)?;
    let receipt_us = super::micros(start)? - discovery_us;
    let controls = Instant::now();
    let version = ProtocolVersion::CURRENT;
    let query = WorkflowReceiptQuery {
        major: version.major,
        minor: version.minor,
        workflow: None,
    };
    ensure(
        found.id == receipt.workflow_id
            && receipt == owner.verify_workflow_receipt(&query, &original).await?,
        "discovery and receipt verification identified different work",
    )?;
    let mut changed = original;
    *changed.get_mut("title").ok_or("browser title missing")? = json!("Another objective");
    assert_error(
        &runner.run(
            &["workflow", "create", "-"],
            Some(&serde_json::to_vec(&changed)?),
        )?,
        4,
        "conflict",
        Some("conflict"),
    )?;
    let cli = runner.lookup(START)?;
    assert_error(
        &runner.run(
            &[
                "--command-id",
                START,
                "workflow",
                "start",
                "Change the goal",
                "--agent",
                "controlled-model",
                "--text-file",
                path_text(&root.join("delay-report.txt"))?,
            ],
            None,
        )?,
        4,
        "conflict",
        Some("conflict"),
    )?;
    let other = VisitCli {
        cli: CliRunner {
            executable: runner.cli.executable.clone(),
            endpoint: required_text(browser, &["b", "url"])?,
            token_file: root.join("credentials-b/operator.token"),
            forbidden_storage_path: root.join("daemon-b/data"),
        },
        ..*runner
    };
    let visitor = VisitCli {
        cli: CliRunner {
            executable: runner.cli.executable.clone(),
            endpoint: runner.cli.endpoint.clone(),
            token_file: root.join("credentials-a/visitor.token"),
            forbidden_storage_path: runner.cli.forbidden_storage_path.clone(),
        },
        ..*runner
    };
    let replaced =
        super::pinned_client(browser, "b", &required_text(browser, &["a", "identity"])?)?;
    for key in [key.as_str(), START] {
        ensure(
            matches!(replaced.workflow_receipt(key).await,Err(ClientError::Api(error)) if error.code==ErrorCode::DaemonIdentityMismatch),
            "a receipt lookup did not refuse a different installation at the saved endpoint",
        )?;
        assert_error(
            &other.run(&["workflow", "receipt", key], None)?,
            6,
            "not_found",
            Some("not_found"),
        )?;
        assert_error(
            &visitor.run(&["workflow", "receipt", key], None)?,
            3,
            "authorization",
            Some("unauthenticated"),
        )?;
    }
    let controls_us = super::micros(controls)?;
    let wait = Instant::now();
    completed(owner, &receipt, 1).await?;
    let wait_us = super::micros(wait)?;
    terminal::find(root, runner, &receipt)?;
    let reading = Instant::now();
    let result: TaskResultDto = value(runner.success(&["workflow", "result", &found.id])?)?;
    ensure(
        result.text.starts_with("A slow display and a slow commit")
            && result.follow_up_output.as_deref() == Some("final_text"),
        "CLI did not recover the named browser answer",
    )?;
    let result_us = super::micros(reading)?;
    let follow = Instant::now();
    let next: WorkflowReceipt = value(runner.success(&[
        "--command-id",
        "return-from-cli",
        "workflow",
        "follow-up",
        &found.id,
        QUESTION,
    ])?)?;
    ensure(
        runner.lookup(&next.request_id)? == next,
        "CLI follow-up receipt changed",
    )?;
    save(
        root,
        "cli-return.json",
        &json!({"cli":cli,"browser":receipt,"next":next,"elapsed_us":super::micros(start)?,
            "discovery_us":discovery_us,"receipt_us":receipt_us,"controls_us":controls_us,
            "wait_us":wait_us,"result_us":result_us,"follow_and_confirm_us":super::micros(follow)?}),
    )
}

fn single(receipt: &WorkflowReceipt) -> EvidenceResult<&str> {
    ensure(receipt.aliases.len() == 1, "expected one task")?;
    receipt
        .aliases
        .values()
        .next()
        .map(String::as_str)
        .ok_or_else(|| "missing task".into())
}

async fn check_answer(
    owner: &ControlClient,
    first: &WorkflowReceipt,
    next: &WorkflowReceipt,
) -> EvidenceResult<WorkflowReadDto> {
    ensure(
        first.workflow_id == next.workflow_id
            && first == &owner.workflow_receipt(&first.request_id).await?
            && next == &owner.workflow_receipt(&next.request_id).await?,
        "lost submission or second task receipt changed",
    )?;
    let view = completed(owner, next, 2).await?;
    let source = single(first)?;
    let result = owner.task_result(&view.id, source).await?;
    let answer = result
        .outputs
        .get("final_text")
        .ok_or("missing named answer")?;
    let artifact = answer.artifact_id.as_deref().ok_or("answer unreadable")?;
    let body = owner
        .artifact_range(
            artifact,
            0,
            answer.bytes.checked_sub(1).ok_or("empty answer")?,
        )
        .await?;
    let expected = crate::model::delay_review(&[json!({"role":"user","content":REPORT})])
        .ok_or("missing fixture answer")?;
    ensure(
        result.follow_up_output.as_deref() == Some("final_text")
            && body.complete_size == answer.bytes
            && body.bytes == expected.as_bytes(),
        "named bytes differ from the original answer",
    )?;
    let follow = owner.task(&view.id, single(next)?).await?;
    let definition = &follow.definition;
    let frozen = follow.frozen.as_ref().ok_or("follow-up never started")?;
    ensure(
        definition.instructions == QUESTION
            && definition.tools.is_empty()
            && definition.paths.is_empty()
            && definition.actions.is_none()
            && definition.inputs.len() == 1
            && matches!(definition.inputs.get("context"), Some(InputBinding::TaskOutput{task,output,optional:false}) if task==source && output=="final_text")
            && frozen.inputs.len() == 1
            && frozen
                .inputs
                .get("context")
                .and_then(|input| input.artifact_id.as_deref())
                == Some(artifact)
            && follow
                .result
                .is_some_and(|result| result.text.contains("first paint of that revision")),
        "follow-up changed source, inherited tools or missed the answer",
    )?;
    Ok(view)
}

async fn continue_visit(root: &Path, runner: &VisitCli, owner: &ControlClient) -> EvidenceResult {
    let returned: Value = load(root, "cli-return.json")?;
    let receipt = |name: &str| -> EvidenceResult<WorkflowReceipt> {
        Ok(serde_json::from_value(
            returned.get(name).ok_or("missing CLI receipt")?.clone(),
        )?)
    };
    let browser: WorkflowReceipt = load(root, "browser-follow.json")?;
    ensure(
        runner.lookup(&browser.request_id)? == browser,
        "browser follow-up was not confirmed by the CLI",
    )?;
    let goal = check_answer(owner, &receipt("cli")?, &browser).await?;
    terminal::select(root, runner, &browser)?;
    let other = check_answer(owner, &receipt("browser")?, &receipt("next")?).await?;
    ensure(
        goal.id != other.id && owner.workflows("", None, 5).await?.items.len() == 2,
        "an extra workflow was accepted",
    )?;
    let captures = root.join("controlled-model");
    let count = fs::read_dir(&captures)?
        .take(9)
        .collect::<Result<Vec<_>, _>>()?
        .len();
    ensure(
        count == 8,
        "expected four model requests and their four responses",
    )?;
    for (index, instructions) in [CLI_GOAL, WEB_GOAL, QUESTION, QUESTION]
        .into_iter()
        .enumerate()
    {
        let request: Value = load(&captures, &format!("request-{index}.json"))?;
        let response: Value = load(&captures, &format!("response-{index}.txt"))?;
        let messages = request
            .get("messages")
            .and_then(Value::as_array)
            .ok_or("missing messages")?;
        ensure(
            messages.iter().any(|message| {
                message
                    .get("content")
                    .and_then(Value::as_str)
                    .and_then(|text| text.lines().next())
                    == Some(instructions)
            }) && crate::model::delay_review(messages)
                .is_some_and(|expected| response.get("content") == Some(&json!(expected))),
            "model received different instructions or lost selected context",
        )?;
    }
    let sample = load(root, "measurement.json")?;
    investigate(
        root,
        owner,
        &owner.task_session().await?,
        &sample,
        Some(&goal),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn exhausted_visit_refuses_json_and_terminal_commands_before_spawn() -> EvidenceResult {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        save(
            root,
            "browser.json",
            &json!({"return_visits": true, "a": {
                "url": "http://127.0.0.1:9", "identity": "host:browser-a", "token": "fixture"
            }}),
        )?;
        save(root, "investigation.json", &json!({"workflow": "sample"}))?;
        // A directory resolves as a path but cannot be executed. A launch
        // attempt would expose an OS error instead of deadline exhaustion.
        let deadline = Instant::now();
        for step in [Visit::Start, Visit::Follow, Visit::Protected] {
            let error = visit(root, root, step, deadline)
                .await
                .err()
                .ok_or("expired visit succeeded")?;
            assert!(
                error
                    .to_string()
                    .contains("deadline exhausted before spawn"),
                "{error}"
            );
        }
        Ok(())
    }
}
