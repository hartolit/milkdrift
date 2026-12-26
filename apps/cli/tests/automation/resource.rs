use super::{TestResult, invoke};

#[test]
fn resource_help_and_parser_exclude_editing_transfers() -> TestResult {
    let endpoint = "http://127.0.0.1:1/";
    let (exit, records, stderr) = invoke(endpoint, &["resource", "--help"], false)?;
    assert_eq!(exit, 0, "{stderr}");
    let help = records
        .first()
        .and_then(|record| record.pointer("/value/text"))
        .and_then(serde_json::Value::as_str)
        .ok_or("resource help missing")?;
    let commands = help
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .collect::<Vec<_>>();
    for supported in ["evaluate", "publish", "inspect", "recover", "resolve"] {
        assert!(commands.contains(&supported), "{help}");
    }
    for retired in ["handoff", "return"] {
        assert!(!commands.contains(&retired), "{help}");
        let (exit, records, stderr) = invoke(
            endpoint,
            &[
                "resource",
                "--installation",
                "slotbook",
                retired,
                "--generation",
                "1",
                "--parent",
                &"1".repeat(64),
                "--child",
                &"2".repeat(64),
                "--parent-claim",
                "1",
                "--child-claim",
                "1",
                "--association",
                "test",
            ],
            false,
        )?;
        assert_eq!(exit, 2, "{records:?} {stderr}");
        assert_eq!(
            records
                .first()
                .and_then(|record| record.pointer("/error/code"))
                .and_then(serde_json::Value::as_str),
            Some("invalid_input")
        );
    }
    Ok(())
}
