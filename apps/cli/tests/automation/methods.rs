//! An editor who reaches a shared history limit can still recover or withdraw their own use.
use super::{ProtocolVersion, Server, TestResult, http, json, negotiation, response};

#[test]
fn method_limits_offer_withdrawal_and_keep_the_original_request_key() -> TestResult {
    for (limit, label) in [
        ("method.receipt_entries", "receipt slots"),
        ("method.history_bytes", "history is full"),
    ] {
        let refusal = json!({"protocol":ProtocolVersion::CURRENT,"request_id":null,
            "code":"overload","message":"private-fixture","retryable":false,
            "details":{"limit":limit}});
        let server = Server::new(vec![negotiation(), http(429, refusal.to_string())])?;
        let source = tempfile::tempdir()?;
        let file = source.path().join("delete.json");
        std::fs::write(
            &file,
            br#"{"kind":"delete","method_id":"clock","expected_generation":2}"#,
        )?;
        let (exit, records, errors) = server.invoke(
            &["method", "submit", file.to_str().ok_or("command path")?],
            false,
        )?;
        assert_eq!(exit, 7, "{records:?} {errors}");
        let record = records.first().ok_or("missing error")?;
        let detail = record
            .pointer("/error/detail")
            .and_then(|v| v.as_str())
            .ok_or("guidance")?;
        assert!(detail.contains(label), "{detail}");
        assert!(detail.contains("method withdraw USE_ID --expected-version VERSION"));
        assert!(!record.to_string().contains("private-fixture"));
    }
    let accepted = json!({"request_id":"command-fixture","id":"use:clock","generation":3,
        "workflow_id":"delivery","aliases":{},"exports":{}});
    let server = Server::with_request_hook(
        vec![negotiation(), response(accepted.clone())],
        |index, bytes| {
            if index == 1 {
                assert!(bytes.starts_with(b"POST /v1/method-commands "));
                let start = bytes
                    .windows(4)
                    .position(|w| w == b"\r\n\r\n")
                    .ok_or_else(|| std::io::Error::other("missing body"))?;
                let body: serde_json::Value = serde_json::from_slice(
                    bytes
                        .get(start + 4..)
                        .ok_or_else(|| std::io::Error::other("short request"))?,
                )?;
                assert_eq!(
                    body,
                    json!({"request_id":"command-fixture","command":{"kind":"withdraw","use_id":"use:clock","expected_version":3}})
                );
            }
            Ok(())
        },
    )?;
    let (exit, records, errors) = server.invoke(
        &["method", "withdraw", "use:clock", "--expected-version", "3"],
        false,
    )?;
    assert_eq!(exit, 0, "{records:?} {errors}");
    let result = records.first().ok_or("missing withdrawal")?;
    assert_eq!(result.get("value"), Some(&accepted));
    let server = Server::new(vec![negotiation(), response(accepted.clone())])?;
    let (exit, records, errors) =
        server.invoke(&["method", "receipt", "command-fixture"], false)?;
    assert_eq!(exit, 0, "{records:?} {errors}");
    assert_eq!(
        records.first().and_then(|v| v.get("value")),
        Some(&accepted)
    );
    Ok(())
}
