//! A new CLI process must be able to submit the exact reviewed decision,
//! including after a lost reply. The preview itself cannot start work.
use super::{
    ProtocolVersion, Server, TestResult, http, invoke, invoke_mode, negotiation, response, start,
};
use serde_json::{Value, json};
use std::fs;

const PROOF: &str = "private-direction-proof";

fn decision() -> Value {
    json!({"kind":"redirect","objective":"Compare client traces","reason":"Challenge retained",
        "dissent":"R","carry":["K"]})
}

fn check() -> Value {
    json!({"name":"paired","verifier":"V","output":"verdict","positive":"pass\n","owner_approval":true})
}

fn preview() -> Value {
    json!({"proof":PROOF,"generation":7,"tasks":[
        {"task":"M","version":2,"title":"Measure\nserver","state":"running","frozen":true,"entered":true,
            "requests_stop":true,"currently_permitted":true,"permitted":false,"paths":[{"path":"workspace","write":true}]},
        {"task":"K","version":1,"title":"Calibrate","state":"queued","frozen":false,"entered":false,
            "requests_stop":true,"currently_permitted":true,"permitted":true,"paths":[]}
    ], "evidence":[{"task":"R","output":"report","artifact_id":"artifact-r","digest":"digest-r"}],
    "checks":[check()]})
}

fn review() -> Value {
    json!({"daemon_id":"fixture-daemon-a","actor_id":"fixture-actor","workflow_id":"review",
        "decision":decision(),"preview":preview()})
}

#[test]
fn each_decision_round_trips_from_preview_to_one_exact_guide() -> TestResult {
    let operations = json!([{"capability":"report","operation":"process.run","generation":3,
        "allow_tools":false,"allow_writes":false}]);
    for action in [
        json!({"kind":"enroll","objective":"Compare","reason":"Review both clients",
            "operations":operations,"checks":[check()],"carry":["V"]}),
        json!({"kind":"amend","reason":"Replace source","checks":[check()]}),
        json!({"kind":"assess","check":"paired","reviewer":"clock","sources":["K"],
            "round_limit":2,"stall_limit":1,"reason":"Check the clock"}),
        json!({"kind":"disable_assessment","check":"paired","reason":"Pause review"}),
        json!({"kind":"attest","reason":"Reviewed the verdict","check":"paired"}),
        json!({"kind":"stop","reason":"Withdraw outstanding work"}),
        json!({"kind":"finish","reason":"Evidence reviewed"}),
    ] {
        let root = tempfile::tempdir()?;
        let plan = root.path().join("decision.json");
        let path = root.path().join("review.json");
        fs::write(&plan, serde_json::to_vec(&action)?)?;
        let server = Server::with_request_hook(
            vec![
                negotiation(),
                response(start::choices()?),
                response(preview()),
                negotiation(),
                response(
                    json!({"workflow_id":"review","request_id":"choose","generation":8,"aliases":{}}),
                ),
            ],
            move |index, bytes| {
                if index == 2 {
                    assert_eq!(
                        pinned(bytes, "direction-preview")?,
                        json!({"expected_generation":7,"decision":action})
                    );
                }
                if index == 4 {
                    assert_eq!(
                        pinned(bytes, "changes")?,
                        json!({"request_id":"choose","expected_generation":7,
                    "changes":[{"kind":"guide","decision":action,"preview":PROOF}]})
                    );
                }
                Ok(())
            },
        )?;
        let review_file = path.to_str().ok_or("review path")?;
        let (exit, records, errors) = invoke(
            &server.endpoint,
            &[
                "workflow",
                "preview-direction",
                "review",
                plan.to_str().ok_or("decision path")?,
                "--generation",
                "7",
                "--output",
                review_file,
            ],
            false,
        )?;
        assert_eq!(exit, 0, "{records:?} {errors}");
        let (exit, records, errors) = server.invoke(
            &[
                "workflow",
                "guide",
                review_file,
                "--request",
                "choose",
                "--yes",
            ],
            false,
        )?;
        assert_eq!(exit, 0, "{records:?} {errors}");
    }
    Ok(())
}

#[test]
fn malformed_review_guidance_includes_both_assessment_decisions() -> TestResult {
    let root = tempfile::tempdir()?;
    let plan = root.path().join("decision.json");
    fs::write(&plan, br#"{"kind":"assess"}"#)?;
    let (exit, records, _) = Server::new(vec![negotiation()])?.invoke(
        &[
            "workflow",
            "preview-direction",
            "review",
            plan.to_str().ok_or("decision path")?,
            "--generation",
            "7",
        ],
        false,
    )?;
    assert_ne!(exit, 0);
    let message = format!("{records:?}");
    for kind in ["assess,", "disable_assessment"] {
        assert!(message.contains(kind), "{message}");
    }
    Ok(())
}

fn failure(status: u16, code: &str) -> String {
    http(
        status,
        json!({"protocol":ProtocolVersion::CURRENT,"request_id":null,
        "code":code,"message":PROOF,"retryable":false,"details":{}})
        .to_string(),
    )
}

#[test]
fn a_displaced_balance_is_reported_only_from_the_assessment_preview() -> TestResult {
    let root = tempfile::tempdir()?;
    let plan = root.path().join("decision.json");
    fs::write(
        &plan,
        serde_json::to_vec(&json!({
            "kind":"assess","check":"Second","reviewer":"clock","sources":[],
            "round_limit":1,"stall_limit":1,"reason":"Check the clock"
        }))?,
    )?;
    let args = [
        "workflow",
        "preview-direction",
        "review",
        plan.to_str().ok_or("plan")?,
        "--generation",
        "7",
    ];
    for (count, expected) in [
        ("1", "This requirement has spent 1"),
        ("32", "No more rounds"),
        (PROOF, "earlier grants"),
        ("0", "earlier grants"),
    ] {
        let refusal = || {
            http(
                409,
                json!({"protocol":ProtocolVersion::CURRENT,"request_id":null,
            "code":"conflict","message":PROOF,"retryable":false,
            "details":{"assessment_rounds_spent":count}})
                .to_string(),
            )
        };
        let server = Server::new(vec![
            negotiation(),
            response(start::choices()?),
            refusal(),
            negotiation(),
            response(start::choices()?),
            refusal(),
        ])?;
        let (exit, _, stderr) = invoke_mode(&server.endpoint, &args, false, false)?;
        assert_eq!(exit, 4);
        assert!(stderr.contains(expected), "{stderr}");
        let (exit, records, errors) = server.invoke(&args, false)?;
        assert_eq!(exit, 4);
        assert!(
            records
                .first()
                .and_then(|r| r.pointer("/error/detail"))
                .and_then(Value::as_str)
                .is_some_and(|s| s.contains(expected))
        );
        assert!(!format!("{records:?}{errors}{stderr}").contains(PROOF));
    }
    Ok(())
}

#[test]
fn direction_conflicts_explain_the_requested_action_without_daemon_diagnostics() -> TestResult {
    let root = tempfile::tempdir()?;
    let plan = root.path().join("decision.json");
    let args = [
        "workflow",
        "preview-direction",
        "review",
        plan.to_str().ok_or("decision path")?,
        "--generation",
        "7",
    ];
    let enroll = json!({"kind":"enroll","objective":"Compare","reason":"Review both clients",
        "operations":[{"capability":"model","operation":"model.generate","generation":3,
            "allow_tools":false,"allow_writes":false}],"checks":[],"carry":[]});
    for (action, details, help) in [
        (
            json!({"kind":"attest","check":"paired","reason":"Review"}),
            json!({}),
            [
                "owner requirement",
                "workflow result WORKFLOW VERIFIER",
                "exact required verdict",
            ],
        ),
        (
            json!({"kind":"finish","reason":"Review complete"}),
            json!({}),
            ["open checks", "unsettled tasks", "readable evidence"],
        ),
        (
            enroll.clone(),
            json!({"requires_allow_writes_index":"0"}),
            [
                "Operation 1 requires allow_writes",
                "external effects",
                "separate permission",
            ],
        ),
        (
            enroll,
            json!({"requires_allow_writes_index":"1"}),
            [
                "Enrollment was refused",
                "generation",
                "workflow capabilities",
            ],
        ),
        (
            json!({"kind":"assess","check":"objective","reviewer":"model","sources":[],
                "round_limit":2,"stall_limit":1,"reason":"Check for drift"}),
            json!({"reviewer_unsupported":"true"}),
            [
                "structured proposals",
                "workflow capabilities",
                "workflow follow-up",
            ],
        ),
    ] {
        fs::write(&plan, serde_json::to_vec(&action)?)?;
        let refusal = http(
            409,
            json!({"protocol":ProtocolVersion::CURRENT,"request_id":null,
                "code":"conflict","message":PROOF,"retryable":false,"details":details})
            .to_string(),
        );
        let server = Server::new(vec![
            negotiation(),
            response(start::choices()?),
            refusal.clone(),
            negotiation(),
            response(start::choices()?),
            refusal,
        ])?;
        let (exit, stdout, stderr) = invoke_mode(&server.endpoint, &args, false, false)?;
        assert_eq!(exit, 4);
        assert!(stdout.is_empty());
        let (exit, records, errors) = server.invoke(&args, false)?;
        assert_eq!(exit, 4);
        assert!(!format!("{records:?}{errors}{stderr}").contains(PROOF));
        let record = records.first().ok_or("missing error")?;
        for field in ["/error/daemon_code", "/error/classification"] {
            assert_eq!(record.pointer(field), Some(&json!("conflict")));
        }
        let detail = record
            .pointer("/error/detail")
            .and_then(Value::as_str)
            .ok_or("missing guidance")?;
        assert!(stderr.contains(detail));
        for hint in help {
            assert!(detail.contains(hint), "missing {hint} in {detail}");
        }
    }
    Ok(())
}

fn pinned(request: &[u8], route: &str) -> std::io::Result<Value> {
    let (headers, body) = std::str::from_utf8(request)
        .map_err(std::io::Error::other)?
        .split_once("\r\n\r\n")
        .ok_or_else(|| std::io::Error::other("missing body"))?;
    assert!(headers.starts_with(&format!("POST /v1/workflows/review/{route} ")));
    assert!(
        headers
            .to_ascii_lowercase()
            .lines()
            .any(|line| line == "x-milkdrift-daemon: fixture-daemon-a")
    );
    Ok(serde_json::from_str(body)?)
}

#[test]
fn direction_preview_shows_consequences_and_saves_exact_proof_only_in_new_file() -> TestResult {
    let root = tempfile::tempdir()?;
    let plan = root.path().join("decision.json");
    let path = root.path().join("review.json");
    fs::write(&plan, serde_json::to_vec(&decision())?)?;
    let args = [
        "workflow",
        "preview-direction",
        "review",
        plan.to_str().ok_or("plan path")?,
        "--generation",
        "7",
        "--output",
        path.to_str().ok_or("review path")?,
    ];
    let server = |sample: String| -> TestResult<_> {
        Server::with_request_hook(
            vec![negotiation(), response(start::choices()?), sample],
            |index, bytes| {
                match index {
                    0 => assert!(bytes.starts_with(b"POST /v1/version ")),
                    1 => assert!(bytes.starts_with(b"GET /v1/session ")),
                    2 => assert_eq!(
                        pinned(bytes, "direction-preview")?,
                        json!({"expected_generation":7,"decision":decision()})
                    ),
                    _ => return Err(std::io::Error::other("unexpected mutation or retry")),
                }
                Ok(())
            },
        )
    };
    for (status, code, expected_exit) in [(403, "unauthorized", 3), (409, "conflict", 4)] {
        let (exit, records, errors) = server(failure(status, code))?.invoke(&args, false)?;
        assert_eq!(exit, expected_exit, "{records:?}");
        assert!(!path.exists());
        if status == 403 {
            assert!(format!("{records:?}").contains("your current permissions in workflow show"));
        }
        assert!(!format!("{records:?}{errors}").contains(PROOF));
    }
    let mut stale = preview();
    *stale.get_mut("generation").ok_or("generation")? = json!(8);
    let (exit, _, _) = server(response(stale))?.invoke(&args, false)?;
    assert_eq!(exit, 2);
    assert!(!path.exists());
    let (exit, records, errors) = server(response(preview()))?.invoke(&args, false)?;
    assert_eq!(exit, 0, "{records:?} {errors}");
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&path)?)?,
        review()
    );
    let mut public = review();
    public
        .get_mut("preview")
        .and_then(Value::as_object_mut)
        .ok_or("preview")?
        .remove("proof");
    assert_eq!(
        records.first().and_then(|row| row.get("value")),
        Some(&public)
    );
    assert!(!format!("{records:?}{errors}").contains(PROOF));
    fs::write(&path, "previous review")?;
    assert_eq!(server(response(preview()))?.invoke(&args, false)?.0, 2);
    assert_eq!(fs::read_to_string(&path)?, "previous review");
    let mut endpoint = server(response(preview()))?;
    let (exit, output, errors) = invoke_mode(
        &endpoint.endpoint,
        args.get(..6).ok_or("preview args")?,
        false,
        false,
    )?;
    endpoint.finish()?;
    assert_eq!(exit, 0, "{errors}");
    assert!(!output.contains(PROOF));
    for label in [
        "Compare client traces",
        "workflow result review R",
        "Measure\\nserver",
        "permission allowed to held",
        "stop requested, effects may still occur",
        "permission allowed to allowed  stops before entry",
        "entry recorded",
        "Write  workspace",
        "artifact-r",
        "digest-r",
        "original owner only",
        "workflow task review V",
        "No change submitted",
    ] {
        assert!(output.contains(label), "missing {label} in {output}");
    }
    Ok(())
}

#[test]
fn guide_retries_only_the_saved_decision_and_recovers_by_request() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("review.json");
    fs::write(&path, milkdrift_control_protocol::encode_json(&review())?)?;
    let args = [
        "workflow",
        "guide",
        path.to_str().ok_or("review path")?,
        "--request",
        "case-2",
        "--yes",
    ];
    let receipt = json!({"request_id":"case-2","workflow_id":"review","generation":8,"aliases":{}});
    let server = Server::with_request_hook(
        vec![
            negotiation(),
            failure(409, "uncertain"),
            negotiation(),
            response(receipt.clone()),
            negotiation(),
            response(receipt.clone()),
            negotiation(),
            failure(409, "conflict"),
            negotiation(),
            failure(403, "unauthorized"),
        ],
        |index, bytes| {
            match index {
                0 | 2 | 4 | 6 | 8 => assert!(bytes.starts_with(b"POST /v1/version ")),
                1 | 3 | 7 | 9 => assert_eq!(
                    pinned(bytes, "changes")?,
                    json!({"request_id":"case-2","expected_generation":7,
                "changes":[{"kind":"guide","decision":decision(),"preview":PROOF}]})
                ),
                5 => assert!(bytes.starts_with(b"GET /v1/workflow-requests/case-2 ")),
                _ => return Err(std::io::Error::other("unexpected retry or new preview")),
            }
            Ok(())
        },
    )?;
    let (exit, records, errors) = invoke(&server.endpoint, &args, false)?;
    assert_eq!(exit, 4);
    assert!(format!("{records:?}").contains("workflow receipt"));
    assert!(!format!("{records:?}{errors}").contains(PROOF));
    for command in [args.as_slice(), &["workflow", "receipt", "case-2"]] {
        let (exit, records, errors) = invoke(&server.endpoint, command, false)?;
        assert_eq!(exit, 0, "{records:?} {errors}");
        assert_eq!(
            records.first().and_then(|row| row.get("value")),
            Some(&receipt)
        );
    }
    let (exit, records, errors) = invoke(&server.endpoint, &args, false)?;
    assert_eq!(exit, 4);
    assert!(format!("{records:?}").contains("workflow preview-direction"));
    assert!(!format!("{records:?}{errors}").contains(PROOF));
    let (exit, records, errors) = server.invoke(&args, false)?;
    assert_eq!(exit, 3);
    assert!(format!("{records:?}").contains("workflow receipt REQUEST_ID"));
    assert!(!format!("{records:?}{errors}").contains(PROOF));
    Ok(())
}

#[test]
fn guide_refuses_missing_confirmation_malformed_reviews_and_unrelated_receipts() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("review.json");
    let args = [
        "workflow",
        "guide",
        path.to_str().ok_or("review path")?,
        "--request",
        "case-2",
        "--yes",
    ];
    let read_only = || {
        Server::with_request_hook(vec![negotiation()], |index, _| {
            assert_eq!(index, 0, "unexpected change submission");
            Ok(())
        })
    };
    fs::write(&path, milkdrift_control_protocol::encode_json(&review())?)?;
    assert_eq!(
        read_only()?.invoke(args.get(..5).ok_or("args")?, false)?.0,
        2
    );
    let receipt = json!({"request_id":"other","workflow_id":"review","generation":8,"aliases":{}});
    let (exit, records, _) =
        Server::new(vec![negotiation(), response(receipt)])?.invoke(&args, false)?;
    assert_eq!(exit, 2);
    assert!(format!("{records:?}").contains("workflow receipt"));
    let mut missing = review();
    *missing.pointer_mut("/preview/proof").ok_or("proof")? = json!("");
    for invalid in [
        missing,
        preview(),
        decision(),
        json!([
            "fixture-daemon-a",
            "fixture-actor",
            "review",
            decision(),
            preview()
        ]),
    ] {
        fs::write(&path, milkdrift_control_protocol::encode_json(&invalid)?)?;
        let (exit, records, errors) = read_only()?.invoke(&args, false)?;
        assert_eq!(exit, 2);
        assert!(!format!("{records:?}{errors}").contains(PROOF));
    }
    Ok(())
}

#[test]
fn direct_json_guide_preserves_proof_and_local_edit_preview_cannot_expose_it() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("changes.json");
    let edit = json!({"request_id":"case-2","expected_generation":7,
        "changes":[{"kind":"guide","decision":{"kind":"attest","check":"paired","reason":"Saw both traces"},"preview":PROOF}]});
    fs::write(&path, serde_json::to_vec(&edit)?)?;
    let args = [
        "workflow",
        "edit",
        "review",
        path.to_str().ok_or("changes path")?,
        "--preview",
    ];
    let server = Server::with_request_hook(vec![negotiation()], |index, _| {
        assert_eq!(index, 0);
        Ok(())
    })?;
    let (exit, records, errors) = server.invoke(&args, false)?;
    assert_eq!(exit, 2);
    assert!(format!("{records:?}").contains("workflow preview-direction"));
    assert!(!format!("{records:?}{errors}").contains(PROOF));
    let receipt = json!({"request_id":"case-2","workflow_id":"review","generation":8,"aliases":{}});
    let server = Server::with_request_hook(
        vec![negotiation(), response(receipt.clone())],
        move |index, bytes| {
            if index == 1 {
                let (_, body) = std::str::from_utf8(bytes)
                    .map_err(std::io::Error::other)?
                    .split_once("\r\n\r\n")
                    .ok_or_else(|| std::io::Error::other("missing body"))?;
                assert!(bytes.starts_with(b"POST /v1/workflows/review/changes "));
                assert_eq!(serde_json::from_str::<Value>(body)?, edit);
            }
            Ok(())
        },
    )?;
    let (exit, records, errors) = server.invoke(args.get(..4).ok_or("edit args")?, false)?;
    assert_eq!(exit, 0, "{records:?} {errors}");
    assert_eq!(
        records.first().and_then(|row| row.get("value")),
        Some(&receipt)
    );
    Ok(())
}

#[test]
fn return_view_distinguishes_earlier_approvals_and_lists_only_projected_acceptances() -> TestResult
{
    let mut page = start::workflow_page(3, false)?;
    let view = json!({
        "can_assess":false,"can_withdraw_assessment":false,"can_steer":true,"can_amend":false,"can_attest":false,"is_owner":false,
        "direction":{
            "version":8,"objective":"Review traces","reason":"Inspect timing","dissent":"R",
            "operations":[{"capability":"report","operation":"process.run","generation":3,
                "allow_tools":false,"allow_writes":false}],
            "checks":[check()],
            "approvals":{"paired":{"actor":"owner","generation":9,"evidence":"verified-new","reason":"Both traces"}},
            "stopped":false,
            "changes":[{"actor":"lead","generation":8,"action":"redirect","reason":"Review again",
                "superseded":{"paired":{"actor":"owner","generation":5,"evidence":"verified-old","reason":"Initial traces"}}}]
        },
        "recent":[{"request_id":"case-2","generation":8}],
        "held":["first"],"protected":["first"],"carried":[],"outstanding":["first"],
        "next_decision":"Resolve the open effect"
    });
    let fields = page.as_object_mut().ok_or("page")?;
    fields.insert("generation".into(), json!(10));
    fields.insert("review".into(), view.clone());
    let server = Server::new(vec![
        negotiation(),
        response(page.clone()),
        negotiation(),
        response(page),
    ])?;
    let args = ["workflow", "show", "review"];
    let (exit, output, errors) = invoke_mode(&server.endpoint, &args, false, false)?;
    assert_eq!(exit, 0, "{errors}");
    for label in [
        "Direction 8",
        "workflow result review R",
        "process.run",
        "workflow task review V",
        "Current approval",
        "verified-new",
        "Superseded approval",
        "verified-old",
        "approve evidence false",
        "Outside the current direction. The recorded entry can still settle.",
        "Protected by",
        "Effect still unsettled",
        "Resolve the open effect",
        "workflow receipt \"case-2\"",
        "Execution (ms)",
        "--cursor next",
    ] {
        assert!(output.contains(label), "missing {label} in {output}");
    }
    let (exit, records, errors) = server.invoke(&args, false)?;
    assert_eq!(exit, 0, "{records:?} {errors}");
    assert_eq!(
        records.first().and_then(|row| row.pointer("/value/review")),
        Some(&view)
    );
    Ok(())
}
