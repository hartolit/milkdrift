//! Fill the real receipt account after the timed work. Two paused tasks
//! protect separate stops. Repeated edits to an unrelated input consume
//! receipt space without creating more starts or changing the measured work.
use super::{alias, client, probe, ready, renewal};
use crate::Daemon;
use milkdrift_blueprint::{MAX_TASK_BATCH_ACTIONS, MAX_TASK_TEXT_BYTES};
use milkdrift_control_client::{BearerCredential, ClientConfig, ClientError, ControlClient};
use milkdrift_control_protocol::{
    ErrorCode,
    tasks::{
        ChangeWorkflowRequest, CreateWorkflowRequest, HostCapacityDto, IncreaseStorageRequest,
        InputValue, NewTaskDto, StorageAmountsDto, StorageIncreaseReceipt, TaskChangeDto,
        TaskStateDto, WorkflowReceipt,
    },
};
use milkdrift_evidence::{EvidenceResult, application::ensure};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

const PAYLOAD: usize = MAX_TASK_BATCH_ACTIONS * MAX_TASK_TEXT_BYTES;
const CONTROL_BYTES: u64 = 8192;
const RECEIPT_LIMIT: &str = "workflow.storage.receipt_bytes";

fn manager(instance: &Daemon) -> EvidenceResult<ControlClient> {
    let mut config = ClientConfig::new(instance.endpoint.parse()?);
    config.request_timeout = Duration::from_secs(10);
    config.safe_query_retries = 0;
    let token = instance
        .manager_token
        .clone()
        .ok_or("missing storage manager")?;
    Ok(ControlClient::new(config, BearerCredential::new(token)?)?)
}

async fn capacity(api: &ControlClient) -> EvidenceResult<HostCapacityDto> {
    api.task_session()
        .await?
        .host_capacity
        .ok_or_else(|| "storage manager cannot inspect capacity".into())
}

fn ordinary(generation: u64, bytes: usize) -> ChangeWorkflowRequest {
    ChangeWorkflowRequest {
        request_id: format!("pressure-{generation}-{bytes}"),
        expected_generation: generation,
        changes: (0..bytes)
            .step_by(MAX_TASK_TEXT_BYTES)
            .map(|offset| TaskChangeDto::BindInput {
                name: "scratch".into(),
                value: InputValue::Text {
                    text: "x".repeat((bytes - offset).min(MAX_TASK_TEXT_BYTES)),
                },
            })
            .collect(),
    }
}

async fn no_receipt(api: &ControlClient, key: &str) -> EvidenceResult {
    ensure(
        matches!(api.workflow_receipt(key).await,
            Err(ClientError::Api(error)) if error.code == ErrorCode::NotFound),
        "refused edit has a receipt or lookup failed",
    )
}

struct Full {
    balance: HostCapacityDto,
    refused: ChangeWorkflowRequest,
    accepted: u64,
    refusals: u64,
}

async fn fill(
    api: &ControlClient,
    reviewer: &ControlClient,
    prior: &WorkflowReceipt,
    before: &HostCapacityDto,
    mut bytes: usize,
) -> EvidenceResult<Full> {
    let mut generation = prior.generation;
    let mut accepted = 0_u64;
    let mut refusals = 0_u64;
    // At the default 256 MiB ceiling the full requests alone need about
    // 128 acceptances. Halving on a byte refusal also tests small edits
    // without depending on the exact encoding cost of a receipt.
    for _ in 0..256 {
        let request = ordinary(generation, bytes);
        match api.change_workflow(&prior.workflow_id, &request).await {
            Ok(receipt) => {
                ensure(
                    receipt.request_id == request.request_id
                        && receipt.workflow_id == prior.workflow_id
                        && generation.checked_add(1) == Some(receipt.generation),
                    "pressure edit returned the wrong acceptance",
                )?;
                accepted += 1;
                generation = receipt.generation;
            }
            Err(ClientError::Api(error))
                if error.code == ErrorCode::Overload
                    && !error.retryable
                    && error.details.get("limit").map(String::as_str) == Some(RECEIPT_LIMIT) =>
            {
                refusals += 1;
                no_receipt(api, &request.request_id).await?;
                if bytes > 1 {
                    bytes /= 2;
                    continue;
                }
                let balance = capacity(reviewer).await?;
                ensure(
                    api.workflow(&prior.workflow_id).await?.generation == generation
                        && balance.generation == before.generation
                        && balance.receipt_entries.protected == before.receipt_entries.protected
                        && balance.receipt_entries.charged
                            == before.receipt_entries.charged + accepted
                        && balance.receipt_bytes.protected == before.receipt_bytes.protected
                        && balance.receipt_bytes.limit == before.receipt_bytes.limit
                        && balance.receipt_bytes.charged <= balance.receipt_bytes.limit
                        && balance.receipt_bytes.limit - balance.receipt_bytes.charged
                            < CONTROL_BYTES,
                    "receipt refusal changed the generation, lost reservations or left unexpected room",
                )?;
                return Ok(Full {
                    balance,
                    refused: request,
                    accepted,
                    refusals,
                });
            }
            Err(error) => return Err(error.into()),
        }
    }
    Err("receipt pressure failed to reach refusal within 256 requests".into())
}

pub(super) async fn replay(
    api: &ControlClient,
    request: &ChangeWorkflowRequest,
    receipt: &WorkflowReceipt,
) -> EvidenceResult {
    let id = &receipt.workflow_id;
    let mut changed = request.clone();
    // Alter the first binding only. In a full batch the final value
    // remains identical, so replay must compare the complete request.
    if let Some(TaskChangeDto::BindInput {
        value: InputValue::Text { text },
        ..
    }) = changed.changes.first_mut()
    {
        text.make_ascii_uppercase();
    } else {
        changed.changes.push(TaskChangeDto::Finish);
    }
    ensure(
        api.change_workflow(id, request).await? == *receipt
            && matches!(api.change_workflow(id, &changed).await, Err(ClientError::Api(error))
                if error.code == ErrorCode::Conflict && error.message.contains("idempotency conflict"))
            && api.workflow_receipt(&request.request_id).await? == *receipt,
        "a repeated or changed command lost its original acceptance",
    )
}

async fn reserved_stop(
    api: &ControlClient,
    workflow: &str,
    task: &str,
    generation: u64,
) -> EvidenceResult<(ChangeWorkflowRequest, WorkflowReceipt)> {
    let stop = ChangeWorkflowRequest {
        request_id: "pressure-stop".into(),
        expected_generation: generation,
        changes: vec![TaskChangeDto::Stop { task: task.into() }],
    };
    // An ordinary batch cannot borrow the reservation it would release.
    let mut mixed = stop.clone();
    mixed.request_id = "pressure-mixed".into();
    mixed.changes.extend(ordinary(generation, 1).changes);
    ensure(
        matches!(api.change_workflow(workflow, &mixed).await, Err(ClientError::Api(error))
            if error.code == ErrorCode::Overload && !error.retryable
                && error.details.get("limit").map(String::as_str) == Some(RECEIPT_LIMIT)),
        "a mixed edit used the reserved stop slot or returned the wrong refusal",
    )?;
    no_receipt(api, &mixed.request_id).await?;
    let receipt = api.change_workflow(workflow, &stop).await?;
    let stopped = api.task(workflow, task).await?;
    ensure(
        receipt.workflow_id == workflow
            && receipt.request_id == stop.request_id
            && generation.checked_add(1) == Some(receipt.generation)
            && stopped.state == TaskStateDto::Stopped
            && stopped.stop_requested
            && stopped.frozen.is_none()
            && stopped.ended_at.is_some(),
        "the reserved control did not stop the queued task before entry",
    )?;
    Ok((stop, receipt))
}

fn amounts(balance: &HostCapacityDto) -> EvidenceResult<StorageAmountsDto> {
    Ok(StorageAmountsDto {
        history_bytes: balance.history_bytes.limit,
        receipt_bytes: balance.receipt_bytes.limit,
        receipt_entries: u32::try_from(balance.receipt_entries.limit)?,
    })
}

fn totals(balance: &HostCapacityDto) -> Value {
    json!({
        "receipt_bytes":balance.receipt_bytes,
        "receipt_entries":balance.receipt_entries,
        "history_bytes":balance.history_bytes
    })
}

async fn approve(
    api: &ControlClient,
    reviewer: &ControlClient,
    prior: &HostCapacityDto,
) -> EvidenceResult<(
    IncreaseStorageRequest,
    StorageIncreaseReceipt,
    HostCapacityDto,
)> {
    let session = reviewer.task_session().await?;
    ensure(
        !session.can_create
            && !session.can_inspect_workflows
            && session.actor_id != api.task_session().await?.actor_id,
        "expected an independent storage manager without workflow access",
    )?;
    let increase = IncreaseStorageRequest {
        request_id: "pressure-approval".into(),
        daemon_id: session.daemon_id,
        expected_generation: prior.generation,
        delta: StorageAmountsDto {
            history_bytes: 0,
            receipt_bytes: 65_536,
            receipt_entries: 0,
        },
        reason: "Fund the refused edit and retain the next approval".into(),
    };
    ensure(
        matches!(api.increase_workflow_storage(&increase).await,
            Err(ClientError::Api(error)) if error.code == ErrorCode::Unauthorized),
        "workflow owner unexpectedly had storage administration",
    )?;
    // A long, escaped reason makes this approval larger than the space
    // left by a refused one-byte input. Its own receipt would fit only
    // by spending the slot for the manager's next decision.
    let mut short = increase.clone();
    short.request_id = "pressure-short".into();
    short.delta.receipt_bytes = 1;
    short.reason = format!("Retain the quoted input {}", "\"".repeat(480));
    ensure(
        matches!(reviewer.increase_workflow_storage(&short).await, Err(ClientError::Api(error))
            if error.code == ErrorCode::Overload && !error.retryable
                && error.details.get("limit").map(String::as_str) == Some("workflow.storage.successor"))
            && matches!(reviewer.workflow_storage_receipt(&short.daemon_id, &short.request_id).await,
                Err(ClientError::Api(error)) if error.code == ErrorCode::NotFound),
        "an underfunded storage approval lost the next slot or left a receipt",
    )?;
    let approved = reviewer.increase_workflow_storage(&increase).await?;
    let funded = capacity(reviewer).await?;
    ensure(
        approved.actor == session.actor_id
            && approved.previous == amounts(prior)?
            && approved.limits == amounts(&funded)?
            && approved.generation == funded.generation
            && funded.receipt_bytes.limit
                == prior.receipt_bytes.limit + increase.delta.receipt_bytes
            && funded.receipt_bytes.protected == prior.receipt_bytes.protected
            && funded.receipt_entries.protected == prior.receipt_entries.protected
            && funded.receipt_entries.charged == prior.receipt_entries.charged + 1
            && funded.history_bytes.limit == prior.history_bytes.limit
            && funded.receipt_entries.limit == prior.receipt_entries.limit,
        "approval changed the wrong account or spent the successor reservation",
    )?;
    Ok((increase, approved, funded))
}

pub(super) async fn run(instance: &mut Daemon, binary: &Path) -> EvidenceResult<Value> {
    let api = client(instance)?;
    let reviewer = manager(instance)?;
    let create = CreateWorkflowRequest {
        request_id: "pressure-create".into(),
        title: "Verify reserved controls".into(),
        description: String::new(),
        tasks: ["stop", "hold"]
            .into_iter()
            .map(|name| {
                Ok(NewTaskDto {
                    alias: name.into(),
                    definition: probe(None)?,
                })
            })
            .collect::<EvidenceResult<_>>()?,
        inputs: Default::default(),
        finish_when_settled: false,
        limits: None,
    };
    let original = api.create_workflow(&create).await?;
    let workflow = &original.workflow_id;
    let target = alias(&original, "stop")?;
    let pause = api
        .change_workflow(
            workflow,
            &ChangeWorkflowRequest {
                request_id: "pressure-pause".into(),
                expected_generation: original.generation,
                changes: vec![TaskChangeDto::Wait {
                    question: "Keep both tasks queued".into(),
                }],
            },
        )
        .await?;
    let before = capacity(&reviewer).await?;
    let waiting = api.workflow(workflow).await?;
    ensure(
        before.can_increase
            && before.receipt_entries.protected >= 3
            && waiting.pause.is_some()
            && waiting.capacity.live_tasks == 2
            && waiting.capacity.reserved_receipts == 2
            && waiting.active_execution_ms == 0,
        "the queued tasks or storage approval lacked their initial reservations",
    )?;
    let full = fill(&api, &reviewer, &pause, &before, PAYLOAD).await?;
    ensure(full.accepted > 0, "no ordinary receipt was accepted")?;
    let bulk = ordinary(pause.generation, PAYLOAD);
    let first = api.workflow_receipt(&bulk.request_id).await?;
    ensure(
        first.workflow_id == *workflow && first.generation == pause.generation + 1,
        "the first full-size edit lost its destination or generation",
    )?;
    replay(&api, &bulk, &first).await?;
    renewal::verify_create(&api, &create, &original).await?;
    let (stop, stopped) =
        reserved_stop(&api, workflow, &target, full.refused.expected_generation).await?;
    let released = capacity(&reviewer).await?;
    ensure(
        released.receipt_entries.charged == full.balance.receipt_entries.charged
            && released.receipt_entries.protected + 1 == full.balance.receipt_entries.protected
            && released.receipt_bytes.protected + CONTROL_BYTES
                == full.balance.receipt_bytes.protected,
        "stop failed to convert exactly one protected slot into a receipt",
    )?;
    // A small stop can return unused bytes. Fill that space before testing
    // the next approval and preserve this exact refusal for a funded retry.
    let retry = fill(
        &api,
        &reviewer,
        &stopped,
        &released,
        usize::try_from(CONTROL_BYTES)?,
    )
    .await?;
    let prior = &retry.balance;
    let held = api.workflow(workflow).await?;
    ensure(
        held.pause == waiting.pause
            && held.capacity.live_tasks == 1
            && held.capacity.reserved_receipts == 1
            && held.active_execution_ms == 0,
        "ordinary input edits changed the remaining hold",
    )?;
    let (increase, approved, funded) = approve(&api, &reviewer, prior).await?;
    instance.child.shutdown()?;
    instance.relaunch(binary)?;
    ready(instance).await?;
    let reviewer = manager(instance)?;
    let api = client(instance)?;
    let mut changed = increase.clone();
    changed.reason.push('.');
    ensure(
        reviewer
            .workflow_storage_receipt(&increase.daemon_id, &increase.request_id)
            .await?
            == approved
            && reviewer.increase_workflow_storage(&increase).await? == approved
            && matches!(reviewer.increase_workflow_storage(&changed).await, Err(ClientError::Api(error))
                if error.code == ErrorCode::Conflict && !error.details.contains_key("actual_generation")),
        "storage approval replay or conflict failed after restart",
    )?;
    renewal::verify_create(&api, &create, &original).await?;
    replay(&api, &bulk, &first).await?;
    replay(&api, &stop, &stopped).await?;
    no_receipt(&api, &retry.refused.request_id).await?;
    let reopened = capacity(&reviewer).await?;
    ensure(
        reopened.generation == funded.generation
            && reopened.receipt_bytes == funded.receipt_bytes
            && reopened.receipt_entries == funded.receipt_entries
            && api.workflow(workflow).await? == held,
        "restart or replay changed the reserved balance or paused work",
    )?;
    let accepted = api.change_workflow(workflow, &retry.refused).await?;
    replay(&api, &retry.refused, &accepted).await?;
    let after = capacity(&reviewer).await?;
    ensure(
        accepted.generation == held.generation + 1
            && accepted.workflow_id == *workflow
            && accepted.request_id == retry.refused.request_id
            && after.receipt_entries.charged == reopened.receipt_entries.charged + 1
            && after.receipt_entries.protected == reopened.receipt_entries.protected
            && after.receipt_bytes.protected == reopened.receipt_bytes.protected
            && after.receipt_bytes.charged > reopened.receipt_bytes.charged,
        "the funded retry failed to add exactly one ordinary receipt",
    )?;
    Ok(json!({
        "limit":RECEIPT_LIMIT, "max_input_bytes_per_edit":PAYLOAD,
        "accepted_fill_edits":full.accepted + retry.accepted,
        "refused_fill_edits":full.refusals + retry.refusals,
        "before":totals(&before),"saturated":totals(&full.balance),"after_stop":totals(&released),
        "before_approval":totals(prior),"after_approval":totals(&reopened),"after_retry":totals(&after),
        "mixed_edit_refused":true,"reserved_stop":true,"underfunded_successor_refused":true,
        "replay_and_conflict_after_restart":true
    }))
}

#[test]
fn pressure_reduces_the_payload_to_a_single_byte_with_distinct_keys() -> EvidenceResult {
    use milkdrift_control_protocol::{decode_json, encode_json};
    let mut seen = std::collections::BTreeSet::new();
    let mut bytes = PAYLOAD;
    while bytes > 0 {
        let request = ordinary(u64::MAX, bytes);
        ensure(
            seen.insert(request.request_id.clone()),
            "reused pressure key",
        )?;
        assert!((1..=MAX_TASK_BATCH_ACTIONS).contains(&request.changes.len()));
        let mut total = 0;
        for change in &request.changes {
            let TaskChangeDto::BindInput {
                name,
                value: InputValue::Text { text },
            } = change
            else {
                return Err("unexpected pressure edit".into());
            };
            assert_eq!(name, "scratch");
            assert!((1..=MAX_TASK_TEXT_BYTES).contains(&text.len()));
            total += text.len();
        }
        assert_eq!(total, bytes);
        let wire = encode_json(&request)?;
        assert!(wire.len() <= 1_000_000);
        assert_eq!(decode_json::<ChangeWorkflowRequest>(&wire)?, request);
        bytes /= 2;
    }
    Ok(())
}
