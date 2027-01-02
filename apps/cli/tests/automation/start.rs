//! Exercise simple submission and refusal through the real CLI and public wire format.
use super::{Server, TestResult, negotiation, response};
use serde_json::{Value, json};

pub(super) fn choices() -> TestResult<Value> {
    let fixture: Value = serde_json::from_slice(include_bytes!(
        "../../../../crates/control-protocol/tests/fixtures/task-session.json"
    ))?;
    let mut session = fixture.get("value").ok_or("missing session")?.clone();
    *session.get_mut("authoring").ok_or("missing authoring")? = json!([{
        "capability": session.pointer("/capabilities/0").ok_or("missing capability")?, "generation":3,"label":"Report",
        "category":"process","side_effect":"read_only","requires_allow_writes":false,
        "supports_assessment":false,"inputs":[{"name":"manifest","label":"Manifest","required":true,
        "accepts_artifacts":true,"media_type":"text/plain","max_bytes":512}],
        "allows_additional_inputs":false,"outputs":[],"default_output":null
    }]);
    Ok(session)
}

fn pinned_post(bytes: &[u8], path: &str) -> std::io::Result<Value> {
    let request = std::str::from_utf8(bytes).map_err(std::io::Error::other)?;
    let (headers, body) = request
        .split_once("\r\n\r\n")
        .ok_or_else(|| std::io::Error::other("missing body"))?;
    assert!(headers.starts_with(&format!("POST {path} ")));
    assert!(
        headers
            .to_ascii_lowercase()
            .contains("x-milkdrift-daemon: fixture-daemon-a")
    );
    Ok(serde_json::from_str(body)?)
}

pub(super) fn workflow_page(count: u32, ready: bool) -> TestResult<Value> {
    let status = if ready { "completed" } else { "running" };
    Ok(json!({
        "id":"review", "title":"Review","description":"","generation":2,"state":status,
        "capacity":super::capacity::window(!ready),
        "account":{"revision":1,"tasks":256,"model_batches":32,"active_execution_ms":3600000},
        "can_edit":true,"can_stop":true,"can_renew":false,"spending_currency":null,
        "admitted_tasks":count,"admitted_model_batches":0,"rejected_responses":0,
        "active_execution_ms":1,"admissions":[],"created_at":1,"updated_at":2,
        "limits":choices()?.get("limits"),"task_count":count,"expired_tasks":0,
        "next_task_cursor":(count > 1).then_some("next"),
        "tasks":[{"id":"first","version":1,"title":"Report","description":"","dependencies":[],
            "state":status,"entered":true,"started_at":1,"ended_at":ready.then_some(2),
            "stop_requested":false,"stop_request_id":"stop","has_result":ready}]
    }))
}

fn renewal_args(digest: &str) -> Vec<&str> {
    vec![
        "workflow",
        "renew",
        "review",
        "--request",
        "grant-change",
        "--generation",
        "2",
        "--account",
        "1",
        "--reason",
        "Use the reviewed permissions",
        "--grant-id",
        "owner",
        "--grant-revision",
        "9007199254740993",
        "--grant-digest",
        digest,
        "--revocation-generation",
        "9007199254740995",
    ]
}

#[test]
fn start_names_only_known_active_limits_without_echoing_diagnostics() -> TestResult {
    let root = tempfile::tempdir()?;
    let file = root.path().join("manifest.txt");
    std::fs::write(&file, "fixture")?;
    for (limit, message) in [
        ("workflow.active.rows", "active task or wait"),
        ("workflow.active.edges", "active dependency"),
        ("workflow.active.checks", "active check"),
        ("workflow.active.reservations", "executor cleanup"),
        ("workflow.active.bytes", "active byte"),
        ("workflow.active.private-fixture", "may still be running"),
    ] {
        let refusal = json!({"protocol":super::ProtocolVersion::CURRENT,"request_id":null,
            "code":"overload","message":"private-fixture","retryable":true,"details":{"limit":limit}});
        let server = Server::new(vec![
            negotiation(),
            response(choices()?),
            super::http(429, refusal.to_string()),
        ])?;
        let (exit, records, stderr) = server.invoke(
            &[
                "workflow",
                "start",
                "Inspect",
                "--text-file",
                file.to_str().ok_or("invalid path")?,
            ],
            false,
        )?;
        assert_eq!(exit, 5);
        let error = records
            .first()
            .and_then(|item| item.get("error"))
            .ok_or("missing error")?;
        assert_eq!(error.get("retryable"), Some(&json!(true)));
        assert!(
            error
                .get("detail")
                .and_then(Value::as_str)
                .is_some_and(|s| s.contains(message)),
            "{records:?}"
        );
        assert!(!format!("{records:?}{stderr:?}").contains("private-fixture"));
    }
    Ok(())
}

#[test]
fn grant_renewal_requires_every_field_before_contacting_the_daemon() -> TestResult {
    let digest = format!("b3_{}", "2".repeat(64));
    for missing in [
        "--grant-id",
        "--grant-revision",
        "--grant-digest",
        "--revocation-generation",
    ] {
        let mut args = renewal_args(&digest);
        let position = args.iter().position(|arg| *arg == missing).ok_or("flag")?;
        args.remove(position);
        args.remove(position);
        let server = Server::with_request_hook(Vec::new(), |_, _| {
            Err(std::io::Error::other("partial grant reached the daemon"))
        })?;
        let (exit, records, _) = server.invoke(&args, false)?;
        assert_eq!(exit, 2, "{missing}: {records:?}");
    }
    Ok(())
}

#[test]
fn grant_only_renewal_retries_the_exact_offer_without_another_lookup() -> TestResult {
    let digest = format!("b3_{}", "2".repeat(64));
    let previous = json!({"grant_id":"owner","grant_revision":"1",
        "grant_digest":format!("b3_{}", "1".repeat(64)),"revocation_generation":"0"});
    let offered = json!({"grant_id":"owner","grant_revision":"9007199254740993",
        "grant_digest":digest,"revocation_generation":"9007199254740995"});
    let mut snapshot = workflow_page(1, false)?;
    let fields = snapshot.as_object_mut().ok_or("workflow missing")?;
    fields.insert("can_renew".into(), json!(true));
    fields.insert("execution_grant".into(), previous.clone());
    fields.insert("offered_grant".into(), offered.clone());
    let server = Server::new(vec![negotiation(), response(snapshot)])?;
    let (exit, records, _) = server.invoke(&["workflow", "show", "review"], false)?;
    assert_eq!(exit, 0, "{records:?}");
    let view = records.first().ok_or("missing workflow")?;
    assert_eq!(view.pointer("/value/execution_grant"), Some(&previous));
    assert_eq!(view.pointer("/value/offered_grant"), Some(&offered));

    let approval = json!({"expected_account":1,"tasks":0,"model_batches":0,"active_execution_ms":0,
        "reason":"Use the reviewed permissions","currency":null,"grant":offered});
    let receipt = json!({"request_id":"grant-change","workflow_id":"review","generation":3,"aliases":{},
        "renewal":{"actor":"reviewer","request":approval,"previous_grant":previous,
            "before":{"revision":1,"tasks":256,"model_batches":32,"active_execution_ms":3600000},
            "after":{"revision":2,"tasks":256,"model_batches":32,"active_execution_ms":3600000}}});
    let unknown = json!({"protocol":super::ProtocolVersion::CURRENT,"request_id":"unconfirmed",
        "code":"uncertain","message":"Acceptance unknown","retryable":true,"details":{}});
    let server = Server::with_request_hook(
        vec![
            negotiation(),
            super::http(409, unknown.to_string()),
            negotiation(),
            response(receipt.clone()),
        ],
        move |index, bytes| {
            if index == 1 || index == 3 {
                let wire = std::str::from_utf8(bytes).map_err(std::io::Error::other)?;
                assert!(wire.starts_with("POST /v1/workflows/review/changes "));
                let (_, body) = wire
                    .split_once("\r\n\r\n")
                    .ok_or_else(|| std::io::Error::other("missing body"))?;
                assert_eq!(
                    serde_json::from_str::<Value>(body)?,
                    json!({"request_id":"grant-change","expected_generation":2,
                        "changes":[{"kind":"renew","renewal":approval}]})
                );
            }
            Ok(())
        },
    )?;
    let args = renewal_args(&digest);
    let (exit, records, _) = super::invoke(&server.endpoint, &args, false)?;
    assert_eq!(exit, 4, "{records:?}");
    let (exit, records, _) = server.invoke(&args, false)?;
    assert_eq!(exit, 0, "{records:?}");
    assert_eq!(
        records.first().and_then(|row| row.get("value")),
        Some(&receipt)
    );

    for (field, wrong) in [
        ("/renewal/previous_grant", Value::Null),
        (
            "/renewal/request/grant/grant_revision",
            json!("9007199254740994"),
        ),
    ] {
        let mut mismatch = receipt.clone();
        *mismatch.pointer_mut(field).ok_or("grant field absent")? = wrong;
        let server = Server::new(vec![negotiation(), response(mismatch)])?;
        let (exit, records, _) = server.invoke(&args, false)?;
        assert_eq!(exit, 2, "{records:?}");
        assert!(
            records
                .first()
                .and_then(|row| row.pointer("/error/detail"))
                .and_then(Value::as_str)
                .is_some_and(|detail| detail.contains("receipt"))
        );
    }
    Ok(())
}

fn model_choices(supports_actions: bool) -> TestResult<Value> {
    let mut available = choices()?;
    let model = json!({"id":"model","operation":"model.generate"});
    *available.get_mut("capabilities").ok_or("missing choices")? = json!([model]);
    *available.get_mut("authoring").ok_or("missing contract")? = json!([{
        "capability":model,"generation":3,"label":"Model","category":"model","inputs":[],
        "side_effect":"unknown","requires_allow_writes":true,"supports_assessment":false,
        "supports_actions":supports_actions,"supports_tools":true,"supports_file_tools":true,
        "allows_additional_inputs":true,"default_output":"model_response",
        "outputs":[{"name":"model_response","label":"Complete response","required":true,
            "media_type":"application/vnd.milkdrift.model-response.v1+json","max_bytes":1048576}]
    }]);
    Ok(available)
}

fn check_choices() -> TestResult<Value> {
    let mut available = model_choices(true)?;
    *available
        .get_mut("can_inspect_projects")
        .ok_or("projects")? = json!(true);
    available
        .pointer_mut("/authoring/0/outputs")
        .and_then(Value::as_array_mut)
        .ok_or("outputs")?
        .push(json!({
            "name":"project_check","label":"Run project checks","required":false,
            "media_type":"application/vnd.milkdrift.project-check.v1+json","max_bytes":1024
        }));
    Ok(available)
}

fn follow_up_fixture(answer: &str) -> TestResult<(Value, Value)> {
    let available = model_choices(true)?;
    let model = available
        .pointer("/capabilities/0")
        .ok_or("missing model")?;
    let task = json!({
        "id":"first","version":1,"state":"completed","started_at":1,"ended_at":2,
        "stop_requested":false,"stop_request_id":"stop","result_restricted":false,
        "definition":{"title":"First","description":"","instructions":"First","capability":model,
            "inputs":{},"dependencies":[],"paths":[],"actions":{"automatic_repair":true}},
        "frozen":{"inputs":{},"capability_generation":3,"actor_id":"operator","grant_id":"grant","grant_revision":1,"entered":true},
        "result":{"text":"answer plus metadata","text_truncated":true,"digest":"combined",
            "follow_up_output":answer,
            "artifacts":["raw","answer"],"input_digests":{},"outputs":{
                "model_response":{"artifact_id":"raw","media_type":"application/json","bytes":100,"available":true},
                (answer):{"artifact_id":"answer","media_type":"text/plain","bytes":6,"available":true}
            }}
    });
    Ok((available, task))
}

#[test]
fn capabilities_distinguish_operation_effects_from_ongoing_review_support() -> TestResult {
    let model = check_choices()?;
    let server = Server::new(vec![
        negotiation(),
        response(model.clone()),
        negotiation(),
        response(model),
    ])?;
    let arguments = ["workflow", "capabilities"];
    let (exit, output, errors) = super::invoke_mode(&server.endpoint, &arguments, false, false)?;
    assert_eq!(exit, 0, "{errors}");
    for hint in [
        "external effects unknown",
        "requires allow_writes even without tools",
        "Task proposals available",
        "ongoing review unavailable",
        "project checks available",
    ] {
        assert!(output.contains(hint), "{output}");
    }
    let (exit, rows, errors) = server.invoke(&arguments, false)?;
    assert_eq!(exit, 0, "{errors}");
    let model = rows
        .first()
        .and_then(|row| row.pointer("/value/authoring/0"))
        .ok_or("model")?;
    assert_eq!(model.get("side_effect"), Some(&json!("unknown")));
    assert_eq!(model.get("requires_allow_writes"), Some(&json!(true)));
    assert_eq!(model.get("supports_actions"), Some(&json!(true)));
    assert_eq!(model.get("supports_assessment"), Some(&json!(false)));
    Ok(())
}

#[test]
fn standalone_controls_pin_the_daemon_and_submit_only_the_named_decision() -> TestResult {
    for (command, value, change) in [
        (
            "pause",
            "Check the report",
            json!({"kind":"wait","question":"Check the report"}),
        ),
        ("resume", "1", json!({"kind":"resume","pause_generation":1})),
        ("reconcile", "m", json!({"kind":"reconcile","task":"m"})),
    ] {
        let mut workflow = workflow_page(1, false)?;
        if command == "resume" {
            workflow
                .as_object_mut()
                .ok_or("expected workflow object")?
                .insert(
                    "pause".to_owned(),
                    json!({"generation":1,"question":"Check the report"}),
                );
        }
        let receipt = json!({"request_id":"command-fixture","workflow_id":"review","generation":3,"aliases":{}});
        let server = Server::with_request_hook(
            vec![
                negotiation(),
                response(choices()?),
                response(workflow),
                response(receipt),
            ],
            move |index, bytes| {
                if index == 3 {
                    assert_eq!(
                        pinned_post(bytes, "/v1/workflows/review/changes")?,
                        json!({"request_id":"command-fixture","expected_generation":2,"changes":[change]})
                    );
                }
                Ok(())
            },
        )?;
        let (exit, records, _) = server.invoke(&["workflow", command, "review", value], false)?;
        assert_eq!(exit, 0, "{records:?}");
    }
    Ok(())
}

#[test]
fn follow_up_connects_the_named_answer_without_inheriting_permissions() -> TestResult {
    assert_follow_up("final_text")?;
    assert_follow_up("review_notes")
}

fn assert_follow_up(answer: &'static str) -> TestResult {
    let (available, task) = follow_up_fixture(answer)?;
    let receipt = json!({"request_id":"command-fixture","workflow_id":"review","generation":3,"aliases":{"work":"next"}});
    let server = Server::with_request_hook(
        vec![
            negotiation(),
            response(available),
            response(workflow_page(1, true)?),
            response(task),
            response(receipt),
        ],
        move |index, bytes| {
            if index == 4 {
                assert_eq!(
                    pinned_post(bytes, "/v1/workflows/review/changes")?,
                    json!({
                        "request_id":"command-fixture","expected_generation":2,
                        "changes":[{"kind":"add","alias":"work","definition":{
                            "title":"Compare","description":"","instructions":"Compare",
                            "capability":{"id":"model","operation":"model.generate"},"authoring_generation":3,
                            "inputs":{"context":{"kind":"task_output","task":"first","output":answer,"optional":false}},
                            "dependencies":["first"],"dependency_predicates":{"first":"success"},
                            "outputs":{},"required":true,"corrective_of":null,
                            "actions":null,"tools":[],"paths":[]
                        }}]
                    })
                );
            }
            Ok(())
        },
    )?;
    let (exit, records, _) =
        server.invoke(&["workflow", "follow-up", "review", "Compare"], false)?;
    assert_eq!(exit, 0, "{records:?}");
    Ok(())
}

#[test]
fn uncertain_follow_up_prints_the_receipt_identity_without_resubmitting() -> TestResult {
    let (available, task) = follow_up_fixture("final_text")?;
    let error = json!({
        "protocol":super::ProtocolVersion::CURRENT,"request_id":"unknown-result",
        "code":"uncertain","message":"private-fixture-token-do-not-echo","retryable":true,"details":{}
    });
    let mut server = Server::new(vec![
        negotiation(),
        response(available),
        response(workflow_page(1, true)?),
        response(task),
        super::http(409, error.to_string()),
    ])?;
    let (exit, _, stderr) = super::invoke_mode(
        &server.endpoint,
        &["workflow", "follow-up", "review", "Compare"],
        false,
        false,
    )?;
    server.finish()?;
    assert_eq!(exit, 4);
    assert!(stderr.contains("outcome is unknown"));
    assert!(stderr.contains("workflow receipt \"command-fixture\""));
    Ok(())
}

#[test]
fn follow_up_refuses_changed_executors_failures_and_unavailable_answers_before_writing()
-> TestResult {
    let (available, task) = follow_up_fixture("final_text")?;
    let page = workflow_page(2, true)?;
    let mut changed = task.clone();
    *changed
        .pointer_mut("/frozen/capability_generation")
        .ok_or("generation")? = json!(1);
    assert_follow_up_refused(&available, &page, &changed, "--agent")?;

    let mut restricted = task.clone();
    *restricted
        .get_mut("result_restricted")
        .ok_or("restricted")? = json!(true);
    *restricted.get_mut("result").ok_or("result")? = Value::Null;
    assert_follow_up_refused(&available, &page, &restricted, "readable result")?;

    let mut unavailable = task;
    *unavailable
        .pointer_mut("/result/follow_up_output")
        .ok_or("answer")? = Value::Null;
    *unavailable
        .pointer_mut("/result/outputs/final_text/available")
        .ok_or("available")? = json!(false);
    assert_follow_up_refused(&available, &page, &unavailable, "workflow edit")?;
    *unavailable.get_mut("state").ok_or("state")? = json!("failed");
    assert_follow_up_refused(&available, &page, &unavailable, "completed task")
}

#[test]
fn follow_up_never_infers_permission_from_a_readable_final_text() -> TestResult {
    let (available, mut task) = follow_up_fixture("final_text")?;
    *task
        .pointer_mut("/result/follow_up_output")
        .ok_or("answer")? = Value::Null;
    let mut page = workflow_page(2, true)?;
    assert_follow_up_refused(&available, &page, &task, "workflow edit")?;
    *page.get_mut("can_edit").ok_or("edit permission")? = json!(false);
    assert_follow_up_refused(&available, &page, &task, "permission to edit")
}

fn assert_follow_up_refused(
    available: &Value,
    page: &Value,
    task: &Value,
    hint: &str,
) -> TestResult {
    let server = Server::with_request_hook(
        vec![
            negotiation(),
            response(available.clone()),
            response(page.clone()),
            response(task.clone()),
        ],
        |index, _| {
            assert!(index < 4, "refused follow-up issued another request");
            Ok(())
        },
    )?;
    let (exit, records, _) = server.invoke(
        &[
            "workflow",
            "follow-up",
            "review",
            "Compare",
            "--from",
            "first",
        ],
        false,
    )?;
    assert_eq!(exit, 2, "{records:?}");
    assert!(
        records
            .first()
            .and_then(|record| record.pointer("/error/detail"))
            .and_then(Value::as_str)
            .is_some_and(|text| text.contains(hint)),
        "{records:?}"
    );
    Ok(())
}

#[test]
fn result_without_a_task_pins_the_daemon_and_preserves_the_combined_preview() -> TestResult {
    let value = json!({"text":"Å\n{}", "text_truncated":false,"text_unavailable":false,
        "follow_up_output":"final_text",
        "digest":"combined","artifacts":["answer","response"],"input_digests":{},
        "outputs":{"final_text":{"artifact_id":"answer","media_type":"text/plain","bytes":2,"available":true}}});
    let server = Server::with_request_hook(
        vec![
            negotiation(),
            response(choices()?),
            response(workflow_page(1, true)?),
            response(value.clone()),
        ],
        |index, bytes| {
            if index >= 2 {
                let request = std::str::from_utf8(bytes).map_err(std::io::Error::other)?;
                assert!(
                    request
                        .to_ascii_lowercase()
                        .contains("x-milkdrift-daemon: fixture-daemon-a")
                );
                if index == 3 {
                    assert!(request.starts_with("GET /v1/workflows/review/tasks/first/result "));
                }
            }
            Ok(())
        },
    )?;
    let (exit, records, _) = server.invoke(&["workflow", "result", "review"], false)?;
    assert_eq!(exit, 0, "{records:?}");
    assert_eq!(records.first().and_then(|r| r.get("value")), Some(&value));
    Ok(())
}

#[test]
fn result_never_picks_the_first_visible_task_or_guesses_that_work_is_ready() -> TestResult {
    for (count, ready, hint) in [(2, true, "task ID"), (1, false, "task state")] {
        let server = Server::new(vec![
            negotiation(),
            response(choices()?),
            response(workflow_page(count, ready)?),
        ])?;
        let (exit, records, _) = server.invoke(&["workflow", "result", "review"], false)?;
        assert_eq!(exit, 2, "{records:?}");
        assert!(
            records
                .first()
                .and_then(|record| record.pointer("/error/detail"))
                .and_then(Value::as_str)
                .is_some_and(|text| text.contains(hint)),
            "{records:?}"
        );
    }
    Ok(())
}

fn start_receipt() -> Value {
    json!({"request_id":"command-fixture","workflow_id":"accepted",
        "generation":1,"aliases":{"work":"first"}})
}

#[test]
fn start_uses_an_exact_executor_and_the_only_required_slot() -> TestResult {
    let root = tempfile::tempdir()?;
    let file = root.path().join("manifest.txt");
    std::fs::write(&file, "user supplied text")?;
    let server = Server::with_request_hook(
        vec![
            negotiation(),
            response(choices()?),
            response(start_receipt()),
        ],
        |index, bytes| {
            if index == 2 {
                let body = pinned_post(bytes, "/v1/workflows")?;
                assert_eq!(body.get("request_id"), Some(&json!("command-fixture")));
                assert_eq!(body.get("title"), Some(&json!("Review the manifest")));
                let task = body
                    .pointer("/tasks/0/definition")
                    .ok_or_else(|| std::io::Error::other("missing definition"))?;
                assert_eq!(task.get("authoring_generation"), Some(&json!(3)));
                assert_eq!(
                    task.pointer("/inputs/manifest/value/text"),
                    Some(&json!("user supplied text"))
                );
                assert_eq!(task.get("tools"), Some(&json!([])));
                assert_eq!(task.get("actions"), Some(&Value::Null));
                assert_eq!(body.get("finish_when_settled"), Some(&json!(true)));
            }
            Ok(())
        },
    )?;
    let (exit, records, _) = server.invoke(
        &[
            "workflow",
            "start",
            "Review the manifest",
            "--text-file",
            file.to_str().ok_or("invalid path")?,
        ],
        false,
    )?;
    assert_eq!(exit, 0);
    assert_eq!(
        records
            .first()
            .and_then(|r| r.pointer("/value/workflow_id")),
        Some(&json!("accepted"))
    );
    Ok(())
}

#[test]
fn start_requires_opt_in_for_proposals_and_always_requests_finish_when_settled() -> TestResult {
    let root = tempfile::tempdir()?;
    let file = root.path().join("brief.txt");
    std::fs::write(&file, "Two routes")?;
    for delegate in [false, true] {
        let mut available = model_choices(true)?;
        available
            .get_mut("capabilities")
            .and_then(Value::as_array_mut)
            .ok_or("missing choices")?
            .push(json!({"id":"other","operation":"model.generate"}));
        let server = Server::with_request_hook(
            vec![
                negotiation(),
                response(available),
                response(start_receipt()),
            ],
            move |index, bytes| {
                if index == 2 {
                    let actions = delegate.then(|| json!({"automatic_repair":true}));
                    assert_eq!(
                        pinned_post(bytes, "/v1/workflows")?,
                        json!({
                            "request_id":"command-fixture","title":"Compare routes","description":"",
                            "inputs":{},"limits":null,"finish_when_settled":true,
                            "tasks":[{"alias":"work","definition":{
                                "title":"Compare routes","description":"","instructions":"Compare routes",
                                "capability":{"id":"model","operation":"model.generate"},"authoring_generation":3,
                                "inputs":{"context":{"kind":"inline","value":{"kind":"text","text":"Two routes"}}},
                                "dependencies":[],"dependency_predicates":{},"outputs":{},"required":true,
                                "corrective_of":null,"actions":actions,"tools":[],"paths":[]
                            }}]
                        })
                    );
                }
                Ok(())
            },
        )?;
        let mut args = vec![
            "workflow",
            "start",
            "Compare routes",
            "--agent",
            "model",
            "--text-file",
            file.to_str().ok_or("invalid path")?,
        ];
        if delegate {
            args.push("--delegate");
        }
        let (exit, records, _) = server.invoke(&args, false)?;
        assert_eq!(exit, 0, "{records:?}");
        assert_eq!(
            records.first().and_then(|r| r.get("value")),
            Some(&start_receipt())
        );
    }
    Ok(())
}

#[test]
fn delegated_project_preview_and_start_use_the_same_reviewed_defaults() -> TestResult {
    let mut available = model_choices(true)?;
    *available
        .get_mut("can_inspect_projects")
        .ok_or("projects")? = json!(true);
    let folder = json!({"requested":"/notes","physical":"/notes","identity":"fixture"});
    let preview = json!({
        "title":"Review","description":"","instructions":"Review",
        "capability":{"id":"model","operation":"model.generate"},"authoring_generation":3,
        "inputs":{},"dependencies":[],"paths":[],"actions":{"automatic_repair":true},"outputs":{},
        "execution":{"kind":"bound","binding":{
            "project_id":"notes","generation":7,"folder":folder,"access":"read",
            "settings":{"environment":{"kind":"host"},"allow_changes":false},
            "paths":[{"path":"/notes","write":false}],"scopes":[folder],"tools":[{"kind":"read_file"}]
        }}
    });
    assert_preview_and_start(
        available,
        preview,
        &["--delegate"],
        ["Preview only", "Read only", "automatic format retries on"],
    )
}

fn assert_preview_and_start(
    available: Value,
    preview: Value,
    flags: &[&str],
    hints: [&str; 3],
) -> TestResult {
    let actions = preview.get("actions").ok_or("actions")?.clone();
    let outputs = preview.get("outputs").ok_or("outputs")?.clone();
    let mut proposed = None;
    let server = Server::with_request_hook(
        vec![
            negotiation(),
            response(available.clone()),
            response(preview),
            negotiation(),
            response(available),
            response(start_receipt()),
        ],
        move |index, bytes| {
            if index == 2 {
                let request = pinned_post(bytes, "/v1/project-preview")?;
                assert_eq!(request.get("project_id"), Some(&json!("notes")));
                let task = request
                    .get("definition")
                    .ok_or_else(|| std::io::Error::other("task"))?;
                assert_eq!(
                    task.get("execution"),
                    Some(&json!({"kind":"project","expected_generation":7}))
                );
                assert_eq!(task.get("actions"), Some(&actions));
                assert_eq!(task.get("outputs"), Some(&outputs));
                assert_eq!(task.get("tools"), Some(&json!([])));
                assert_eq!(task.get("paths"), Some(&json!([])));
                proposed = Some(task.clone());
            } else if index == 5 {
                let request = pinned_post(bytes, "/v1/workflows")?;
                assert_eq!(request.get("project_id"), Some(&json!("notes")));
                assert_eq!(request.pointer("/tasks/0/definition"), proposed.as_ref());
                assert_eq!(request.get("finish_when_settled"), Some(&json!(true)));
            }
            Ok(())
        },
    )?;
    let mut args = vec!["workflow", "start", "Review"];
    args.extend_from_slice(flags);
    args.extend([
        "--project",
        "notes",
        "--project-generation",
        "7",
        "--preview",
    ]);
    let (exit, output, errors) = super::invoke_mode(&server.endpoint, &args, false, false)?;
    assert_eq!(exit, 0, "{errors}");
    for hint in hints {
        assert!(output.contains(hint), "{output}");
    }
    assert_eq!(args.pop(), Some("--preview"));
    let (exit, records, _) = server.invoke(&args, false)?;
    assert_eq!(exit, 0, "{records:?}");
    Ok(())
}

fn checked_preview(delegated: bool) -> Value {
    let folder = json!({"requested":"/notes","physical":"/notes","identity":"fixture"});
    let outputs = json!({"project_check":{
        "required":true,"media_type":"application/vnd.milkdrift.project-check.v1+json","max_bytes":1024
    }});
    let actions = delegated.then(|| json!({"automatic_repair":true,"require_project_check":true}));
    let outputs = if delegated { json!({}) } else { outputs };
    json!({
        "title":"Review","description":"","instructions":"Review",
        "capability":{"id":"model","operation":"model.generate"},"authoring_generation":3,
        "inputs":{},"dependencies":[],"paths":[],"outputs":outputs,"actions":actions,
        "execution":{"kind":"bound","binding":{
            "project_id":"notes","generation":7,"folder":folder,"access":"write",
            "settings":{"environment":{"kind":"podman","capability":"worker",
                "operation":"workspace.execute","generation":1},"allow_changes":true},
            "paths":[{"path":"/notes","write":true}],"scopes":[folder],
            "tools":[{"kind":"process","capability":{"id":"worker","operation":"workspace.execute"}}]
        }}
    })
}

#[test]
fn checked_start_and_preview_require_the_same_worker_result() -> TestResult {
    assert_preview_and_start(
        check_choices()?,
        checked_preview(false),
        &["--check-project"],
        [
            "project check must pass",
            "Rootless Podman",
            "Read and write",
        ],
    )?;
    assert_preview_and_start(
        check_choices()?,
        checked_preview(true),
        &["--delegate", "--check-project"],
        [
            "final worker must pass",
            "planner provides no check receipt",
            "Read and write",
        ],
    )
}

#[test]
fn delegated_preview_rejects_changed_checks_and_worker_access() -> TestResult {
    for (field, value) in [
        ("/actions", json!({"automatic_repair":true})),
        ("/execution/binding/access", json!("read")),
        ("/execution/binding/tools", json!([])),
        ("/execution/binding/generation", json!(8)),
        (
            "/outputs",
            checked_preview(false)
                .get("outputs")
                .ok_or("outputs")?
                .clone(),
        ),
    ] {
        let mut preview = checked_preview(true);
        *preview.pointer_mut(field).ok_or("fixture")? = value;
        let server = Server::new(vec![
            negotiation(),
            response(check_choices()?),
            response(preview),
        ])?;
        let (exit, records, _) = server.invoke(
            &[
                "workflow",
                "start",
                "Review",
                "--delegate",
                "--check-project",
                "--project",
                "notes",
                "--project-generation",
                "7",
                "--preview",
            ],
            false,
        )?;
        assert_eq!(exit, 2, "{records:?}");
        assert!(
            records
                .first()
                .and_then(|row| row.pointer("/error/detail"))
                .and_then(Value::as_str)
                .is_some_and(|detail| detail.contains("Preview did not confirm")),
            "{records:?}"
        );
    }
    Ok(())
}

#[test]
fn checked_goals_direct_planning_questions_and_rejections_to_a_new_goal() -> TestResult {
    let mut snapshot = workflow_page(1, true)?;
    let fields = snapshot.as_object_mut().ok_or("workflow missing")?;
    fields.insert("require_project_check".into(), json!(true));
    fields.insert(
        "pause".into(),
        json!({"generation":2,"question":"Which target?"}),
    );
    for (restart, hint, command) in [
        (
            true,
            "Resume only releases the pause",
            "--delegate --check-project",
        ),
        (
            false,
            "passing project check is required",
            "workflow resume review 2",
        ),
    ] {
        snapshot
            .as_object_mut()
            .ok_or("workflow missing")?
            .insert("checked_goal_needs_restart".into(), json!(restart));
        let server = Server::new(vec![negotiation(), response(snapshot.clone())])?;
        let (exit, output, errors) = super::invoke_mode(
            &server.endpoint,
            &["workflow", "show", "review"],
            false,
            false,
        )?;
        assert_eq!(exit, 0, "{errors}");
        for expected in [hint, command, "Which target?"] {
            assert!(output.contains(expected), "{output}");
        }
    }
    let server = Server::new(vec![
        negotiation(),
        response(check_choices()?),
        response(snapshot),
    ])?;
    let (exit, records, _) = server.invoke(&["workflow", "follow-up", "review", "Again"], false)?;
    assert_eq!(exit, 2, "{records:?}");
    assert!(
        records
            .first()
            .and_then(|row| row.pointer("/error/detail"))
            .and_then(Value::as_str)
            .is_some_and(|detail| detail.contains("Correct a failed worker")),
        "{records:?}"
    );
    Ok(())
}

#[test]
fn checked_start_refuses_incompatible_models_before_reading_input_or_submitting() -> TestResult {
    for (field, value) in [
        ("category", json!("process")),
        ("supports_tools", json!(false)),
        ("outputs/1/name", json!("successful_command")),
        ("outputs/1/required", json!(true)),
        ("outputs/1/max_bytes", json!(1)),
        ("outputs/1/media_type", json!("text/plain")),
    ] {
        let mut available = check_choices()?;
        *available
            .pointer_mut(&format!("/authoring/0/{field}"))
            .ok_or("contract")? = value;
        let server =
            Server::with_request_hook(vec![negotiation(), response(available)], |index, _| {
                assert!(index < 2, "unsupported check sent a request");
                Ok(())
            })?;
        let args = [
            "workflow",
            "start",
            "Repair",
            "--check-project",
            "--project",
            "code",
            "--project-generation",
            "7",
            "--text-file",
            "-",
        ];
        let (exit, records, _) = server.invoke(&args, true)?;
        assert_eq!(exit, 2, "{records:?}");
        let detail = records
            .first()
            .and_then(|row| row.pointer("/error/detail"))
            .and_then(Value::as_str)
            .ok_or("missing guidance")?;
        assert!(
            detail.contains("workflow capabilities") && detail.contains("project checks available")
        );
    }
    Ok(())
}

#[test]
fn delegation_refuses_unsupported_executors_before_reading_input_or_submitting() -> TestResult {
    let mut process = choices()?;
    process
        .pointer_mut("/authoring/0")
        .and_then(Value::as_object_mut)
        .ok_or("process contract")?
        .insert("supports_actions".into(), json!(true));
    for available in [process, model_choices(false)?] {
        let server =
            Server::with_request_hook(vec![negotiation(), response(available)], |index, _| {
                assert!(index < 2, "unsupported delegation sent a request");
                Ok(())
            })?;
        let args = [
            "workflow",
            "start",
            "Review",
            "--delegate",
            "--text-file",
            "-",
        ];
        let (exit, records, _) = server.invoke(&args, true)?;
        assert_eq!(exit, 2, "{records:?}");
        let detail = records
            .first()
            .and_then(|row| row.pointer("/error/detail"))
            .and_then(Value::as_str)
            .ok_or("missing guidance")?;
        assert!(detail.contains("--delegate requires a model that can propose tasks"));
        assert!(detail.contains("workflow capabilities") && detail.contains("--agent"));
    }
    Ok(())
}

#[test]
fn start_help_and_flag_errors_need_no_connection() -> TestResult {
    let mut server = Server::with_request_hook(vec![], |_, _| {
        Err(std::io::Error::other("parser contacted the daemon"))
    })?;
    let run = |args: &[&str]| super::invoke_mode(&server.endpoint, args, false, false);
    let (exit, output, errors) = run(&["workflow", "start", "--help"])?;
    assert_eq!(exit, 0, "{errors}");
    let help = output.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(help.contains("--delegate"));
    assert!(help.contains("--check-project"));
    assert!(help.contains("writable Podman project"));
    assert!(
        help.contains("automatic retries to correct proposal formatting within workflow limits")
    );
    for (command, hint) in [
        ("workflow start Repair --check-project", "--project"),
        (
            "workflow start Repair --check-project --project code",
            "--project-generation",
        ),
        (
            "workflow start Repair --check-project --delegate --project code --project-generation 7 --text-file -",
            "omit --text-file",
        ),
        ("workflow start Review --delegate --preview", "--project"),
        (
            "workflow start Review --delegate --project notes",
            "--project-generation",
        ),
        ("workflow follow-up work Review --delegate", "--delegate"),
    ] {
        let (exit, _, errors) = run(&command.split_whitespace().collect::<Vec<_>>())?;
        assert_eq!(exit, 2, "{errors}");
        assert!(errors.contains(hint), "{errors}");
    }
    server.finish()?;
    Ok(())
}

#[test]
fn start_explains_ambiguous_executors_and_missing_inputs_in_json() -> TestResult {
    let mut several = choices()?;
    several
        .get_mut("capabilities")
        .and_then(Value::as_array_mut)
        .ok_or("missing choices")?
        .push(json!({"id":"other","operation":"model.generate"}));
    for (available, guidance) in [(several, "--agent"), (choices()?, "--text-file")] {
        let server = Server::new(vec![negotiation(), response(available)])?;
        let (exit, records, _) =
            server.invoke(&["workflow", "start", "Review the manifest"], false)?;
        assert_eq!(exit, 2);
        assert!(
            records
                .first()
                .and_then(|r| r.pointer("/error/detail"))
                .and_then(Value::as_str)
                .is_some_and(|text| text.contains(guidance)),
            "{records:?}"
        );
    }
    Ok(())
}
