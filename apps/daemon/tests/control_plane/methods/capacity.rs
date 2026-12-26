//! The editor's accepted saves cannot consume the consumer's last withdrawal.
use super::*;
use milkdrift_persistence::method::MAX_METHOD_OPERATIONS;

pub(super) fn withdraw(key: &str, queued: &MethodReceiptDto) -> MethodCommandRequest {
    command(
        key,
        MethodCommandDto::Withdraw {
            use_id: queued.id.clone(),
            expected_version: queued.generation,
        },
    )
}

async fn fill(editor: &ControlClient, mut clock: MethodDto, large: bool) -> TestResult<usize> {
    // Two templates and one waiting use have receipts already.
    let mut accepted = 3;
    let mut width = if large { 15_000 } else { 1 };
    while accepted < MAX_METHOD_OPERATIONS {
        let mut template = clock.template.clone();
        template
            .instructions
            .insert("clock".into(), "x".repeat(width));
        let request = save(&format!("save-{accepted}"), Some(&clock), template);
        match editor.method_command(&request).await {
            Ok(reply) => {
                clock.generation = reply.generation;
                accepted += 1;
            }
            Err(ClientError::Api(error)) if error.code == ErrorCode::Overload => {
                let expected = if large {
                    "method.history_bytes"
                } else {
                    "method.receipt_entries"
                };
                assert_eq!(
                    error.details.get("limit").map(String::as_str),
                    Some(expected)
                );
                assert!(!error.retryable);
                assert!(error.message.contains("withdraw"));
                if width == 1 {
                    refused(
                        editor.method_receipt(&request.request_id).await,
                        ErrorCode::NotFound,
                    );
                    break;
                }
                width = (width / 2).max(1);
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(accepted)
}

async fn withdrawal_at_capacity(large: bool) -> TestResult {
    let fixture = Fixture::new().await?;
    let daemon = fixture.start().await?;
    let user = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let mut case = Comparison::create(&daemon.client, &user).await?;
    case.selection
        .bindings
        .insert("report".into(), supplied("missing"));
    let queued = case.queue(&user, "consumer").await?;
    let accepted = fill(&daemon.client, case.calibration, large).await?;
    drop(user);
    daemon.stop().await?;

    let daemon = fixture.start().await?;
    let user = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    let request = withdraw(&"\\".repeat(512), &queued);
    refused(
        daemon.client.method_command(&request).await,
        ErrorCode::NotFound,
    );
    let mut stale = queued.clone();
    stale.generation += 1;
    let wrong = withdraw(&request.request_id, &stale);
    refused(user.method_command(&wrong).await, ErrorCode::Conflict);
    refused(
        user.method_command(&activate(&queued)).await,
        ErrorCode::InvalidInput,
    );
    let removed = user.method_command(&request).await?;
    assert_eq!(removed.id, queued.id);
    drop(user);
    daemon.stop().await?;

    let daemon = fixture.start().await?;
    let user = client(&daemon.endpoint, OBSERVER_TOKEN)?;
    assert_eq!(user.method_command(&request).await?, removed);
    assert_eq!(user.method_receipt("consumer").await?, queued);
    refused(user.method_command(&wrong).await, ErrorCode::Conflict);
    let workflow = &case.selection.workflow_id;
    assert!(
        user.method_uses(Some(workflow), None)
            .await?
            .items
            .is_empty()
    );
    assert_eq!(user.workflow(workflow).await?.admitted_tasks, 1);
    if large {
        assert!(accepted < MAX_METHOD_OPERATIONS - 1);
    } else {
        assert_eq!(accepted, MAX_METHOD_OPERATIONS - 1);
    }
    fixture.stop(daemon).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn withdraw_after_another_editor_fills_receipt_slots() -> TestResult {
    withdrawal_at_capacity(false).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn withdraw_after_another_editor_fills_history_bytes() -> TestResult {
    withdrawal_at_capacity(true).await
}

#[test]
fn the_public_withdrawal_reader_fits_the_reserved_envelope() -> TestResult {
    use milkdrift_control_protocol::{encode_json, validate_response_capacity};
    use milkdrift_persistence::method::MAX_METHOD_WITHDRAWAL_REQUEST_BYTES;
    let receipt = MethodReceiptDto {
        request_id: "\\".repeat(512),
        id: milkdrift_blueprint::TaskId::new("x".repeat(128))?.to_string(),
        generation: u64::MAX,
        workflow_id: Some(WorkflowId::new("w".repeat(128))?.to_string()),
        aliases: Default::default(),
        exports: Default::default(),
    };
    let request = withdraw(&receipt.request_id, &receipt);
    let canonical = encode_json(&request)?;
    assert_eq!(decode_json::<MethodCommandRequest>(&canonical)?, request);
    assert!(canonical.len() <= MAX_METHOD_WITHDRAWAL_REQUEST_BYTES);
    validate_response_capacity(&receipt)?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn withdrawal_can_race_an_automatic_wake_or_manual_activation() -> TestResult {
    for automatic in [false, true] {
        let fixture = Fixture::new().await?;
        let daemon = fixture.start().await?;
        let user = client(&daemon.endpoint, OBSERVER_TOKEN)?;
        let mut case = Comparison::create(&daemon.client, &user).await?;
        case.selection.automatic = automatic;
        if automatic {
            case.selection
                .bindings
                .insert("report".into(), supplied("trigger"));
        }
        let queued = case.queue(&user, "queue").await?;
        let request = withdraw("withdraw", &queued);
        let activation = activate(&queued);
        let workflow = &case.selection.workflow_id;
        let removed = if automatic {
            let ready = ChangeWorkflowRequest {
                request_id: "ready".into(),
                expected_generation: user.workflow(workflow).await?.generation,
                changes: vec![bind("trigger", "Delayed refresh")],
            };
            let (supplied, withdrawn) = tokio::join!(
                user.change_workflow(workflow, &ready),
                user.method_command(&request)
            );
            supplied?;
            withdrawn
        } else {
            let (activated, withdrawn) = tokio::join!(
                user.method_command(&activation),
                user.method_command(&request)
            );
            if withdrawn.is_ok() {
                refused(activated, ErrorCode::NotFound);
            } else {
                assert_eq!(activated?.aliases.len(), 4);
            }
            withdrawn
        };
        drop(user);
        daemon.stop().await?;
        let daemon = fixture.start().await?;
        let user = client(&daemon.endpoint, OBSERVER_TOKEN)?;
        assert!(
            user.method_uses(Some(workflow), None)
                .await?
                .items
                .is_empty()
        );
        let tasks = user.workflow(workflow).await?.admitted_tasks;
        match removed {
            Ok(receipt) => {
                assert_eq!(tasks, 1);
                assert_eq!(user.method_command(&request).await?, receipt);
                refused(user.method_receipt(&queued.id).await, ErrorCode::NotFound);
            }
            other => {
                refused(other, ErrorCode::NotFound);
                assert_eq!(tasks, 5);
                let receipt = user.method_receipt(&queued.id).await?;
                assert_eq!(user.method_command(&activation).await?, receipt);
                refused(
                    user.method_receipt(&request.request_id).await,
                    ErrorCode::NotFound,
                );
            }
        }
        fixture.stop(daemon).await?;
    }
    Ok(())
}
