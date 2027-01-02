//! Shared browser/native wire fixtures, independent of task scheduling decisions.
use milkdrift_control_protocol::{
    ResponseEnvelope, decode_json, encode_json,
    tasks::{CreateWorkflowRequest, TaskSessionDto},
};

#[test]
fn a_delegated_project_check_requires_explicit_opt_in() -> Result<(), Box<dyn std::error::Error>> {
    use milkdrift_control_protocol::tasks::TaskActionPolicyDto;

    let legacy = br#"{"automatic_repair":true}"#;
    let mut policy: TaskActionPolicyDto = decode_json(legacy)?;
    assert!(!policy.require_project_check);
    assert_eq!(encode_json(&policy)?, legacy);
    policy.require_project_check = true;
    assert_eq!(
        encode_json(&policy)?,
        br#"{"automatic_repair":true,"require_project_check":true}"#
    );
    assert!(
        decode_json::<TaskActionPolicyDto>(
            br#"{"automatic_repair":true,"require_project_check":null}"#
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn retention_requires_an_explicit_period_and_keeps_proofs_out_of_diagnostics()
-> Result<(), Box<dyn std::error::Error>> {
    use milkdrift_control_protocol::tasks::{RetentionPreviewRequest, SetRetentionRequest};

    let missing = br#"{"daemon_id":"studio"}"#;
    assert!(decode_json::<RetentionPreviewRequest>(missing).is_err());
    let off = br#"{"daemon_id":"studio","period_seconds":null}"#;
    let preview: RetentionPreviewRequest = decode_json(off)?;
    assert_eq!(preview.period_seconds, None);
    assert_eq!(encode_json(&preview)?, off);
    let body = r#"{"daemon_id":"studio","request_id":"r","period_seconds":null,"expected_generation":1,"reason":"reviewed","preview":"private-proof"}"#;
    let approval: SetRetentionRequest = decode_json(body.as_bytes())?;
    assert!(!format!("{approval:?}").contains("private-proof"));
    let missing = body.replace(r#""period_seconds":null,"#, "");
    assert!(decode_json::<SetRetentionRequest>(missing.as_bytes()).is_err());
    Ok(())
}

#[test]
fn a_storage_increase_requires_exact_and_complete_amounts() -> Result<(), Box<dyn std::error::Error>>
{
    use milkdrift_control_protocol::tasks::IncreaseStorageRequest;

    let body = r#"{"daemon_id":"studio","request_id":"new","reason":" more space ","expected_generation":1,"delta":{"history_bytes":0,"receipt_bytes":0,"receipt_entries":1}}"#;
    let request: IncreaseStorageRequest = decode_json(body.as_bytes())?;
    assert_eq!(request.reason, " more space ");
    for invalid in [
        body.replace(r#""receipt_bytes":0,"#, ""),
        body.replace(
            r#""history_bytes":0"#,
            r#""history_bytes":0,"history_bytes":1"#,
        ),
        body.replace(r#""receipt_entries":1"#, r#""receipt_entries":4294967296"#),
        body.replace(
            r#""receipt_bytes":0"#,
            r#""receipt_bytes":18446744073709551616"#,
        ),
        body.replace(r#""reason":"#, r#""actor":"manager","reason":"#),
        body.replace("receipt_bytes", "receipt_limit"),
    ] {
        assert!(decode_json::<IncreaseStorageRequest>(invalid.as_bytes()).is_err());
    }
    Ok(())
}

#[test]
fn browser_session_fixture_decodes_and_reencodes_exactly() -> Result<(), Box<dyn std::error::Error>>
{
    let bytes = include_bytes!("fixtures/task-session.json");
    let envelope: ResponseEnvelope<TaskSessionDto> = decode_json(bytes)?;
    envelope.protocol.negotiate()?;
    assert_eq!(envelope.value.daemon_id, "fixture-daemon-a");
    assert_eq!(envelope.value.daemon_name, "Studio A");
    assert_eq!(envelope.value.daemon_name_generation, 1);
    assert!(envelope.value.can_inspect_workflows);
    assert!(envelope.value.can_rename_daemon);
    assert!(envelope.value.host_capacity.is_none());
    assert_eq!(envelope.value.limits.concurrent_tasks, 4);
    let expected: serde_json::Value = serde_json::from_slice(bytes)?;
    let actual: serde_json::Value = serde_json::from_slice(&encode_json(&envelope)?)?;
    assert_eq!(actual, expected);
    Ok(())
}

#[test]
fn older_clients_can_compare_receipts_but_cannot_negotiate_result_reads() {
    use milkdrift_control_protocol::{ProtocolError, ProtocolVersion, tasks::WorkflowReceiptQuery};

    let previous = ProtocolVersion {
        major: 3,
        minor: 25,
    };
    assert!(matches!(
        previous.negotiate(),
        Err(ProtocolError::UnsupportedMinor { .. })
    ));
    for (minor, accepted) in [
        (6, false),
        (7, true),
        (11, true),
        (12, true),
        (13, true),
        (14, true),
        (15, true),
        (16, true),
        (17, true),
        (18, true),
        (19, true),
        (20, true),
        (21, true),
        (22, true),
        (23, true),
        (24, true),
        (25, true),
        (26, true),
        (27, false),
    ] {
        let query = WorkflowReceiptQuery {
            major: 3,
            minor,
            workflow: None,
        };
        assert_eq!(query.supported(), accepted);
    }
}

#[test]
fn task_transport_rejects_duplicate_and_unknown_request_fields() {
    let unknown = br#"{"request_id":"one","title":"Report","description":"","tasks":[],"inputs":{},"finish_when_settled":true,"limits":null,"actor":"forged"}"#;
    assert!(decode_json::<CreateWorkflowRequest>(unknown).is_err());
    let duplicate = br#"{"request_id":"one","request_id":"two","title":"Report","description":"","tasks":[],"inputs":{},"finish_when_settled":true,"limits":null}"#;
    assert!(decode_json::<CreateWorkflowRequest>(duplicate).is_err());
}

#[test]
fn older_session_without_output_allowance_remains_unknown() -> Result<(), Box<dyn std::error::Error>>
{
    let mut fixture: serde_json::Value =
        serde_json::from_slice(include_bytes!("fixtures/task-session.json"))?;
    fixture
        .get_mut("value")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or("fixture session missing")?
        .remove("task_output_limit_bytes");
    let envelope: ResponseEnvelope<TaskSessionDto> = decode_json(&serde_json::to_vec(&fixture)?)?;
    assert_eq!(envelope.value.task_output_limit_bytes, 0);
    Ok(())
}

#[test]
fn session_name_fields_require_the_current_coordinated_protocol()
-> Result<(), Box<dyn std::error::Error>> {
    assert!(matches!(
        milkdrift_control_protocol::ProtocolVersion { major: 3, minor: 1 }.negotiate(),
        Err(milkdrift_control_protocol::ProtocolError::UnsupportedMinor { .. })
    ));
    let fixture: serde_json::Value =
        serde_json::from_slice(include_bytes!("fixtures/task-session.json"))?;
    for field in [
        "daemon_name",
        "daemon_name_generation",
        "can_create",
        "can_rename_daemon",
    ] {
        let mut missing = fixture.clone();
        missing
            .get_mut("value")
            .and_then(serde_json::Value::as_object_mut)
            .ok_or("fixture session missing")?
            .remove(field);
        assert!(
            decode_json::<ResponseEnvelope<TaskSessionDto>>(&serde_json::to_vec(&missing)?)
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn tasks_are_required_unless_the_request_explicitly_waives_the_obligation()
-> Result<(), Box<dyn std::error::Error>> {
    let mut value = serde_json::json!({
        "title":"Analyze supplied project", "description":"", "instructions":"Inspect dependencies",
        "capability":{"id":"cargo-report", "operation":"process.execute"},
        "inputs":{}, "dependencies":[], "corrective_of":null, "paths":[]
    });
    let definition: milkdrift_control_protocol::tasks::TaskDefinitionDto =
        decode_json(&serde_json::to_vec(&value)?)?;
    assert!(definition.required);
    value
        .as_object_mut()
        .ok_or("task definition object missing")?
        .insert("required".to_owned(), serde_json::Value::Bool(false));
    let optional: milkdrift_control_protocol::tasks::TaskDefinitionDto =
        decode_json(&serde_json::to_vec(&value)?)?;
    assert!(!optional.required);
    Ok(())
}
