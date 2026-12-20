//! Task storage growth exercise. Run against a fresh store, one paused task and no other work.
//! Timing includes client encoding, loopback HTTP, daemon work and response decoding.
use super::{Daemon, check::client, ready, start};
use milkdrift_blueprint::{
    MAX_TASK_BATCH_ACTIONS, MAX_TASK_OUTPUT_BYTES, TaskInputValue, WorkflowId,
};
use milkdrift_control_client::{BearerCredential, ClientConfig, ControlClient};
use milkdrift_control_protocol::tasks::{
    ChangeWorkflowRequest, CreateWorkflowRequest, InputValue, TaskChangeDto, TaskStateDto,
    WorkflowReceipt, WorkflowRenewalDto,
};
use milkdrift_evidence::{
    EvidenceResult,
    application::{ensure, write_private},
};
use milkdrift_persistence::{WorkflowStorageLimits, WorkflowStore};
use milkdrift_redb_store::RedbStore;
use milkdrift_runtime::{TaskState, WorkflowRecord};
use serde_json::{Value, json};
use std::{fs, path::Path, time::Instant};

fn change(receipt: &WorkflowReceipt, changes: Vec<TaskChangeDto>) -> ChangeWorkflowRequest {
    ChangeWorkflowRequest {
        request_id: format!("probe-{:06}", receipt.generation),
        expected_generation: receipt.generation,
        changes,
    }
}

async fn edit(
    api: &ControlClient,
    receipt: &mut WorkflowReceipt,
    changes: Vec<TaskChangeDto>,
) -> EvidenceResult {
    *receipt = api
        .change_workflow(&receipt.workflow_id, &change(receipt, changes))
        .await?;
    Ok(())
}

pub(super) async fn run(
    root: &Path,
    binary: &Path,
    instances: &mut [Daemon],
) -> EvidenceResult<Value> {
    let instance = instances.first_mut().ok_or("missing fixture daemon")?;
    let api = client(instance)?;
    let mut limits = api.task_session().await?.limits;
    limits.tasks = 4096;
    let create: CreateWorkflowRequest = serde_json::from_value(json!({
        "request_id":"snapshot-baseline","title":"Snapshot baseline","description":"",
        "tasks":[{"alias":"held","definition":{
            "title":"One pending report","description":"","instructions":"Inspect the supplied manifest.",
            "capability":{"id":"cargo-report","operation":"process.execute"},
            "inputs":{"file":{"kind":"supplied","name":"file","optional":false}},
            "dependencies":[],"required":true,"corrective_of":null,"paths":[]
        }}],
        "inputs":{"probe":{"kind":"text","text":"a"}},"finish_when_settled":false,"limits":limits
    }))?;
    let definition = &create.tasks.first().ok_or("missing task")?.definition;
    let original = api.create_workflow(&create).await?;
    let held = original.aliases.get("held").ok_or("missing first task")?;
    let mut receipt = original.clone();
    edit(
        &api,
        &mut receipt,
        vec![TaskChangeDto::Wait {
            question: "Hold for measurement".into(),
        }],
    )
    .await?;
    let mut samples = Vec::new();
    let mut admissions = 1u32;
    let batch = u32::try_from(MAX_TASK_BATCH_ACTIONS)?;
    let capacity = WorkflowStorageLimits::default().history_bytes;
    loop {
        if matches!(admissions, 1 | 33 | 257 | 481 | 513) {
            let observation =
                checkpoint(root, binary, instance, &mut receipt, admissions, held).await?;
            write_private(
                &root.join(format!("checkpoint-{admissions}.json")),
                &serde_json::to_vec_pretty(&observation)?,
            )?;
            samples.push(observation);
        }
        if admissions == 513 {
            let approval = renew(instance, &receipt).await?;
            instance.child.shutdown()?;
            instance.child = start(binary, &instance.config, &instance.log)?;
            ready(instance).await?;
            let saved = api.workflow(&receipt.workflow_id).await?;
            ensure(
                saved.account.revision == 2
                    && saved.limits.tasks == 8192
                    && saved.admitted_tasks == u64::from(admissions)
                    && saved.pause.is_some()
                    && renew(instance, &receipt).await? == approval,
                "reopen changed the renewal, spending or pause",
            )?;
            ensure(
                api.create_workflow(&create).await? == original,
                "first receipt changed after growth",
            )?;
            return Ok(json!({
                "history_limit_bytes":capacity,"admission_limit":limits.tasks,"batch":batch,
                "observations":samples,"exact_create_replay":true,"renewal_replay":approval.renewal
            }));
        }
        let target = admissions.checked_add(batch).ok_or("admission overflow")?;
        let adds = (0..batch)
            .map(|i| TaskChangeDto::Add {
                alias: format!("pending_{i}"),
                definition: definition.clone(),
            })
            .collect();
        let request = change(&receipt, adds);
        let added = api.change_workflow(&receipt.workflow_id, &request).await?;
        ensure(
            added.aliases.len() == MAX_TASK_BATCH_ACTIONS,
            "incomplete batch acceptance",
        )?;
        let remove = added
            .aliases
            .values()
            .map(|task| TaskChangeDto::Remove {
                task: task.clone(),
                expected_version: 1,
            })
            .collect();
        receipt = added;
        edit(&api, &mut receipt, remove).await?;
        admissions = target;
    }
}

// Use a second authenticated actor. Retain the reviewed generation even
// after restart so the retry has to find the original approval.
async fn renew(instance: &Daemon, prior: &WorkflowReceipt) -> EvidenceResult<WorkflowReceipt> {
    let mut config = ClientConfig::new(instance.endpoint.parse()?);
    config.request_timeout = std::time::Duration::from_secs(10);
    config.safe_query_retries = 0;
    let actor = instance
        .renewer_token
        .clone()
        .ok_or("missing renewal fixture")?;
    let reviewer = ControlClient::new(config, BearerCredential::new(actor)?)?;
    let request = change(
        prior,
        vec![TaskChangeDto::Renew {
            renewal: WorkflowRenewalDto {
                expected_account: 1,
                tasks: 4096,
                model_batches: 0,
                active_execution_ms: 0,
                currency: None,
                reason: "Continue the same bounded growth exercise".into(),
            },
        }],
    );
    let approved = reviewer
        .change_workflow(&prior.workflow_id, &request)
        .await?;
    ensure(
        approved.renewal.as_ref().is_some_and(|item| {
            item.before.tasks == 4096 && item.after.tasks == 8192 && item.after.revision == 2
        }),
        "unexpected growth allowance",
    )?;
    Ok(approved)
}

async fn verify_pages(
    api: &ControlClient,
    receipt: &WorkflowReceipt,
    admissions: u32,
    held: &str,
) -> EvidenceResult<u32> {
    let mut cursor = None;
    let mut last = None;
    let mut seen = 0u32;
    let mut pages = 0u32;
    let mut found = false;
    loop {
        let page = api
            .workflow_page(&receipt.workflow_id, cursor.as_deref())
            .await?;
        ensure(
            page.generation == receipt.generation
                && page.task_count == admissions
                && (1..=50).contains(&page.tasks.len()),
            "unexpected task page size or generation",
        )?;
        pages = pages.checked_add(1).ok_or("page count overflow")?;
        for task in page.tasks {
            seen = seen.checked_add(1).ok_or("inventory overflow")?;
            ensure(
                seen <= admissions && last.as_ref().is_none_or(|id: &String| id < &task.id),
                "duplicate, out-of-order or extra task",
            )?;
            found |= task.id == held;
            last = Some(task.id);
        }
        cursor = page.next_task_cursor;
        if cursor.is_none() {
            ensure(seen == admissions && found, "incomplete task inventory")?;
            return Ok(pages);
        }
    }
}

async fn checkpoint(
    root: &Path,
    binary: &Path,
    instance: &mut Daemon,
    receipt: &mut WorkflowReceipt,
    admissions: u32,
    held: &str,
) -> EvidenceResult<Value> {
    let api = client(instance)?;
    let pages = verify_pages(&api, receipt, admissions, held).await?;
    let mut points = Vec::new();
    let mut reads = Vec::new();
    let mut edits = Vec::new();
    for _ in 0..11 {
        let started = Instant::now();
        let row = api.workflow(&receipt.workflow_id).await?;
        reads.push(started.elapsed().as_micros());
        ensure(
            row.task_count == admissions
                && row.admitted_tasks == u64::from(admissions)
                && row.pause.is_some()
                && row.limits.tasks == 4096,
            "live work or allowance changed",
        )?;
        let started = Instant::now();
        let task = api.task(&receipt.workflow_id, held).await?;
        points.push(started.elapsed().as_micros());
        ensure(
            task.id == held && matches!(task.state, TaskStateDto::Queued) && task.frozen.is_none(),
            "point lookup lost the one waiting task",
        )?;
        let changes = vec![TaskChangeDto::BindInput {
            name: "probe".into(),
            value: InputValue::Text {
                text: if row.generation.is_multiple_of(2) {
                    "b"
                } else {
                    "a"
                }
                .into(),
            },
        }];
        let started = Instant::now();
        edit(&api, receipt, changes).await?;
        edits.push(started.elapsed().as_micros());
    }
    drop(api);
    instance.child.shutdown()?;
    let data = root.join("daemon-a/data");
    let physical = fs::metadata(data.join("milkdrift.redb"))?.len();
    let (usage, document_bytes, task_row_bytes) = {
        let store = RedbStore::open(&data)?;
        let snapshot = store
            .workflow(&WorkflowId::new(&receipt.workflow_id)?)?
            .ok_or("missing persisted workflow")?;
        ensure(
            snapshot.generation == receipt.generation
                && snapshot.unentered_output_bytes == MAX_TASK_OUTPUT_BYTES
                && snapshot.open_outputs.is_empty(),
            "reservation or generation mismatch",
        )?;
        // The public task count includes withdrawn obligations. Verify the one live
        // row across the entire task set, including rows outside the first page.
        let bytes = serde_json::to_vec(&snapshot.document)?.len();
        let task_bytes = snapshot.task_bytes;
        ensure(
            snapshot.document.get("tasks").is_none()
                && snapshot.document.get("inputs").is_none()
                && task_bytes > 0,
            "task or input history leaked back into the workflow document",
        )?;
        ensure(
            snapshot.input_heads.len() == 1
                && snapshot.input_heads.get("probe").is_some_and(|head| {
                    head.generation == receipt.generation && head.ordinal == 0 && !head.cutover
                }),
            "the last accepted probe binding lost its position",
        )?;
        let record = WorkflowRecord::from_snapshot(&store, snapshot)?;
        let expected = if receipt.generation.is_multiple_of(2) {
            "a"
        } else {
            "b"
        };
        ensure(
            matches!(record.inputs.get("probe"), Some(TaskInputValue::Text { text }) if text == expected),
            "reopen lost the current supplied value",
        )?;
        ensure(
            record.tasks.len() == usize::try_from(admissions)?
                && record.tasks.values().filter(|task| !task.removed).count() == 1
                && record.tasks.values().all(|task| {
                    task.frozen.is_none()
                        && task.state
                            == if task.removed {
                                TaskState::Stopped
                            } else {
                                TaskState::Queued
                            }
                }),
            "expected one pending obligation and only withdrawn history",
        )?;
        let usage = store.workflow_storage_usage()?;
        ensure(
            usage.artifact_reserved_bytes == MAX_TASK_OUTPUT_BYTES,
            "withdrawn history consumed future output",
        )?;
        (usage, bytes, task_bytes)
    };
    let started = Instant::now();
    instance.child = start(binary, &instance.config, &instance.log)?;
    ready(instance).await?;
    let recovery = started.elapsed().as_micros();
    let api = client(instance)?;
    ensure(
        api.workflow_receipt(&receipt.request_id).await? == *receipt
            && api.workflow(&receipt.workflow_id).await?.pause.is_some(),
        "reopen lost the accepted edit or pause",
    )?;
    Ok(
        json!({"admissions":admissions,"task_pages":pages,"task_read_us":points,"read_us":reads,"edit_us":edits,"spawn_to_ready_us":recovery,"physical_bytes":physical,"workflow_document_bytes":document_bytes,"task_row_bytes":task_row_bytes,"usage":usage}),
    )
}
