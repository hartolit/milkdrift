//! Exercise one operator's preview, explicit approval and recovery in fresh CLI processes.
use super::{
    ProtocolVersion, Server, TestResult, http, invoke, invoke_mode, negotiation, response, start,
};
use serde_json::{Value, json};
use std::fs;

const PROOF: &str = "private-preview-proof";
const DAEMON: &str = "host:studio";
const KEY: &str = "roll/8%2F";
const REASON: &str = " Review\nretention ";
const LOOKUP: [&str; 4] = ["workflow", "retention-receipt", DAEMON, KEY];

fn preview() -> Value {
    json!({
        "daemon_id":DAEMON,"generation":8,"current_seconds":null,"period_seconds":60,
        "observed_at":90000,"cutoff":30000,"eligible_tasks":2,"eligible_bytes":3021,
        "protected_tasks":7,"protected_bytes":9123,"more":true,"preview":PROOF
    })
}

fn receipt() -> Value {
    json!({
        "request_id":KEY,"daemon_id":DAEMON,"actor":"human:review","generation":9,
        "previous_seconds":null,"period_seconds":60,"reason":REASON
    })
}

fn approval(path: &str) -> [&str; 8] {
    [
        "workflow",
        "set-retention",
        path,
        "--request",
        KEY,
        "--reason",
        REASON,
        "--yes",
    ]
}

fn refusal(status: u16, code: &str) -> String {
    http(
        status,
        json!({"protocol":ProtocolVersion::CURRENT,"request_id":null,
        "code":code,"message":PROOF,"retryable":status == 503,"details":{"diagnostic":PROOF}})
        .to_string(),
    )
}

fn human(value: Value, args: &[&str]) -> TestResult<String> {
    let mut server = Server::new(vec![negotiation(), response(value)])?;
    let (exit, output, errors) = invoke_mode(&server.endpoint, args, false, false)?;
    server.finish()?;
    assert_eq!(exit, 0, "{errors}");
    assert!(errors.is_empty());
    assert!(!output.contains(PROOF));
    Ok(output)
}

#[test]
fn preview_saves_proof_only_in_a_new_file_and_never_approves() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("preview.json");
    let args = [
        "workflow",
        "preview-retention",
        DAEMON,
        "--period-seconds",
        "60",
        "--output",
        path.to_str().ok_or("preview path")?,
        "--yes",
    ];
    let server = || {
        Server::with_request_hook(vec![negotiation(), response(preview())], |index, bytes| {
            if index == 0 {
                assert!(bytes.starts_with(b"POST /v1/version "));
                return Ok(());
            }
            assert_eq!(index, 1, "preview must never change policy");
            let (headers, body) = pinned(bytes)?;
            assert!(headers.starts_with("POST /v1/daemon/workflow-retention/preview "));
            assert_eq!(
                serde_json::from_str::<Value>(body)?,
                json!({"daemon_id":DAEMON,"period_seconds":60})
            );
            Ok(())
        })
    };
    let (exit, records, errors) = server()?.invoke(&args, false)?;
    assert!(!format!("{records:?}{errors}").contains(PROOF));
    assert_eq!(exit, 0, "{errors}");
    let mut public = preview();
    public.as_object_mut().ok_or("preview")?.remove("preview");
    assert_eq!(
        records.first().and_then(|item| item.get("value")),
        Some(&public)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&path)?)?,
        preview()
    );
    fs::write(&path, "other decision")?;
    let (exit, _, _) = server()?.invoke(&args, false)?;
    assert_eq!(exit, 2);
    assert_eq!(fs::read_to_string(path)?, "other decision");

    let text = human(
        preview(),
        &[
            "workflow",
            "preview-retention",
            DAEMON,
            "--period-seconds",
            "60",
        ],
    )?;
    for label in [
        "No change submitted",
        "collection disabled",
        "60 seconds",
        "30000 ms",
        "Partial sample",
        "2 tasks  3021 detail bytes",
        "7 tasks  9123 detail bytes",
        "Actual savings can be smaller",
        "references",
        "submitted text",
        "project files",
    ] {
        assert!(text.contains(label), "missing {label} in {text}");
    }
    Ok(())
}

fn pinned(bytes: &[u8]) -> std::io::Result<(&str, &str)> {
    let (headers, body) = std::str::from_utf8(bytes)
        .map_err(std::io::Error::other)?
        .split_once("\r\n\r\n")
        .ok_or_else(|| std::io::Error::other("missing headers"))?;
    let normalized = headers.to_ascii_lowercase();
    assert!(
        normalized
            .lines()
            .any(|line| line == "x-milkdrift-daemon: host:studio")
    );
    assert!(normalized.contains("\r\nauthorization: bearer "));
    Ok((headers, body))
}

#[test]
fn approval_retries_only_on_explicit_replay_then_recovers_the_original_receipt() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("preview.json");
    fs::write(&path, serde_json::to_vec(&preview())?)?;
    let args = approval(path.to_str().ok_or("preview path")?);
    let server = Server::with_request_hook(
        vec![
            negotiation(),
            refusal(503, "unavailable"),
            negotiation(),
            response(receipt()),
            negotiation(),
            response(receipt()),
            negotiation(),
            refusal(403, "unauthorized"),
        ],
        |index, bytes| {
            if matches!(index, 0 | 2 | 4 | 6) {
                assert!(bytes.starts_with(b"POST /v1/version "));
                return Ok(());
            }
            let (headers, body) = pinned(bytes)?;
            match index {
                1 | 3 => {
                    assert!(headers.starts_with("POST /v1/daemon/workflow-retention "));
                    assert_eq!(
                        serde_json::from_str::<Value>(body)?,
                        json!({
                            "daemon_id":DAEMON,"request_id":KEY,"expected_generation":8,
                            "period_seconds":60,"reason":REASON,"preview":PROOF
                        })
                    );
                }
                5 | 7 => assert!(
                    headers
                        .starts_with("GET /v1/daemon/workflow-retention/requests/roll%2F8%252F ")
                ),
                _ => return Err(std::io::Error::other("unexpected automatic retry")),
            }
            Ok(())
        },
    )?;
    let (exit, records, errors) = invoke(&server.endpoint, &args, false)?;
    assert_eq!(exit, 5);
    assert!(!format!("{records:?}{errors}").contains(PROOF));
    assert!(
        records
            .first()
            .and_then(|record| record.pointer("/error/detail"))
            .and_then(Value::as_str)
            .is_some_and(|text| text.contains("workflow retention-receipt"))
    );
    let (exit, records, errors) = invoke(&server.endpoint, &args, false)?;
    assert_eq!(exit, 0, "{errors}");
    assert_eq!(
        records.first().and_then(|item| item.get("value")),
        Some(&receipt())
    );
    let (exit, text, errors) = invoke_mode(&server.endpoint, &LOOKUP, false, false)?;
    assert_eq!(exit, 0, "{errors}");
    for label in [
        "generation 9",
        r"Review\nretention",
        "collection disabled",
        "60 seconds",
        "at acceptance",
    ] {
        assert!(text.contains(label), "missing {label} in {text}");
    }
    let (exit, records, errors) = server.invoke(&LOOKUP, false)?;
    assert_eq!(exit, 3);
    assert!(!format!("{records:?}{errors}").contains(PROOF));
    assert_eq!(
        records.first().and_then(|record| record.get("value")),
        Some(&Value::Null)
    );
    Ok(())
}

#[test]
fn only_explicit_disable_submits_null_and_only_after_confirmation() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("preview.json");
    let file = path.to_str().ok_or("preview path")?;
    let disable = json!({
        "daemon_id":DAEMON,"generation":8,"current_seconds":60,"period_seconds":null,
        "observed_at":90000,"cutoff":null,"eligible_tasks":0,"eligible_bytes":0,
        "protected_tasks":9,"protected_bytes":12144,"more":false,"preview":PROOF
    });
    let accepted = json!({"request_id":KEY,"daemon_id":DAEMON,"actor":"human:review",
        "generation":9,"previous_seconds":60,"period_seconds":null,"reason":REASON});
    let server = Server::with_request_hook(
        vec![
            negotiation(),
            response(disable),
            negotiation(),
            negotiation(),
            response(accepted),
        ],
        |index, bytes| {
            if matches!(index, 0 | 2 | 3) {
                assert!(bytes.starts_with(b"POST /v1/version "));
                return Ok(());
            }
            let (headers, body) = pinned(bytes)?;
            match index {
                1 => assert!(headers.starts_with("POST /v1/daemon/workflow-retention/preview ")),
                4 => assert!(headers.starts_with("POST /v1/daemon/workflow-retention ")),
                _ => return Err(std::io::Error::other("unexpected request")),
            }
            assert_eq!(
                serde_json::from_str::<Value>(body)?.get("period_seconds"),
                Some(&Value::Null)
            );
            Ok(())
        },
    )?;
    let args = [
        "workflow",
        "preview-retention",
        DAEMON,
        "--disable",
        "--output",
        file,
    ];
    assert_eq!(invoke(&server.endpoint, &args, false)?.0, 0);
    let args = approval(file);
    assert_eq!(
        invoke(&server.endpoint, args.get(..7).ok_or("arguments")?, false)?.0,
        2
    );
    assert_eq!(server.invoke(&args, false)?.0, 0);
    Ok(())
}

#[test]
fn malformed_or_incomplete_approvals_do_not_reach_the_daemon() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("preview.json");
    let file = path.to_str().ok_or("preview path")?;
    let mut missing = preview();
    missing
        .as_object_mut()
        .ok_or("preview")?
        .remove("period_seconds");
    for document in [
        missing.to_string(),
        json!([
            DAEMON, 8, null, 60, 90000, 30000, 2, 3021, 7, 9123, true, PROOF
        ])
        .to_string(),
        preview()
            .to_string()
            .replace("\"preview\":", "\"preview\":\"first\",\"preview\":"),
        preview().to_string().replace(PROOF, ""),
    ] {
        fs::write(&path, document)?;
        let server = negotiation_only()?;
        let (exit, records, errors) = server.invoke(&approval(file), false)?;
        assert_eq!(exit, 2);
        assert!(!format!("{records:?}{errors}").contains(PROOF));
    }
    fs::write(&path, serde_json::to_vec(&preview())?)?;
    for args in [
        vec!["workflow", "set-retention", file, "--request", KEY, "--yes"],
        vec![
            "workflow",
            "set-retention",
            file,
            "--request",
            KEY,
            "--reason",
            " ",
            "--yes",
        ],
        vec!["workflow", "preview-retention", DAEMON],
        vec![
            "workflow",
            "preview-retention",
            DAEMON,
            "--period-seconds",
            "0",
        ],
        vec![
            "workflow",
            "preview-retention",
            DAEMON,
            "--period-seconds",
            "1.2",
        ],
        vec![
            "workflow",
            "preview-retention",
            DAEMON,
            "--disable",
            "--period-seconds",
            "2",
        ],
    ] {
        assert_eq!(negotiation_only()?.invoke(&args, false)?.0, 2, "{args:?}");
    }
    Ok(())
}

fn negotiation_only() -> TestResult<Server> {
    Server::with_request_hook(vec![negotiation()], |index, bytes| {
        assert_eq!(index, 0, "unexpected policy request");
        assert!(bytes.starts_with(b"POST /v1/version "));
        Ok(())
    })
}

#[test]
fn mismatched_preview_or_receipt_never_confirms_an_approval() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("preview.json");
    let file = path.to_str().ok_or("preview path")?;
    let args = [
        "workflow",
        "preview-retention",
        DAEMON,
        "--period-seconds",
        "60",
        "--output",
        file,
    ];
    for (field, value) in [
        ("daemon_id", json!("other")),
        ("period_seconds", Value::Null),
        ("preview", json!("")),
    ] {
        let mut wrong = preview();
        *wrong.get_mut(field).ok_or("preview field")? = value;
        let (exit, records, errors) =
            Server::new(vec![negotiation(), response(wrong)])?.invoke(&args, false)?;
        assert_eq!(exit, 5);
        assert!(!path.exists());
        assert!(!format!("{records:?}{errors}").contains(PROOF));
    }
    fs::write(&path, serde_json::to_vec(&preview())?)?;
    for (field, value) in [
        ("daemon_id", json!("other")),
        ("request_id", json!("another")),
        ("period_seconds", Value::Null),
        ("previous_seconds", json!(30)),
        ("reason", json!(PROOF)),
        ("generation", json!(10)),
    ] {
        let mut wrong = receipt();
        *wrong.get_mut(field).ok_or("receipt field")? = value;
        let server = || Server::new(vec![negotiation(), response(wrong.clone())]);
        let (exit, records, errors) = server()?.invoke(&approval(file), false)?;
        assert_eq!(exit, 5, "{field}");
        assert!(!format!("{records:?}{errors}").contains(PROOF));
        if matches!(field, "daemon_id" | "request_id") {
            assert_eq!(server()?.invoke(&LOOKUP, false)?.0, 5);
        }
    }
    Ok(())
}

#[test]
fn expired_history_is_visible_and_cannot_silently_change_the_follow_up_source() -> TestResult {
    let mut page = start::workflow_page(1, true)?;
    *page.get_mut("expired_tasks").ok_or("expired count")? = json!(2);
    *page.get_mut("admitted_tasks").ok_or("admissions")? = json!(3);
    let list = json!({"items":[{"id":"review","title":"Review","description":"","generation":2,
        "state":"completed","created_at":1,"updated_at":2,"task_count":1,"expired_tasks":2}],
        "next_cursor":null,"truncated":false});
    let text = human(list, &["workflow", "list", "--search", "review"])?;
    assert!(text.contains("Retained tasks  1    Tasks with expired detail  2"));
    let text = human(page.clone(), &["workflow", "show", "review"])?;
    assert!(text.contains("Tasks with expired detail  2"));
    assert!(text.contains("Receipts can still contain submitted text"));
    for args in [
        vec!["workflow", "result", "review"],
        vec!["workflow", "follow-up", "review", "Investigate"],
    ] {
        let server = Server::new(vec![
            negotiation(),
            response(start::choices()?),
            response(page.clone()),
        ])?;
        let (exit, records, _) = server.invoke(&args, false)?;
        assert_eq!(exit, 2);
        assert!(
            records
                .first()
                .and_then(|r| r.pointer("/error/detail"))
                .and_then(Value::as_str)
                .is_some_and(|detail| detail.contains("select a retained task ID"))
        );
    }
    let server = Server::new(vec![negotiation(), refusal(404, "not_found")])?;
    let (exit, records, errors) =
        server.invoke(&["workflow", "result", "review", "unknown"], false)?;
    assert_eq!(exit, 6);
    assert!(!format!("{records:?}{errors}").contains(PROOF));
    let detail = records
        .first()
        .and_then(|r| r.pointer("/error/detail"))
        .and_then(Value::as_str)
        .ok_or("detail")?;
    assert!(detail.contains("retained history") && !detail.contains("expired"));
    Ok(())
}
