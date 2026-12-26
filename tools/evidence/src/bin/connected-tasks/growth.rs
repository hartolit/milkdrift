//! Task storage growth exercise on a fresh isolated store.
//! Timing includes client encoding, loopback HTTP, daemon work and response decoding.
mod active;
pub(super) mod cost;
mod renewal;

use super::{Daemon, check::client, ready, start};
use milkdrift_blueprint::{
    MAX_TASK_BATCH_ACTIONS, MAX_TASK_OUTPUT_BYTES, TaskInputValue, WorkflowId,
};
use milkdrift_control_client::ControlClient;
use milkdrift_control_protocol::tasks::{
    ChangeWorkflowRequest, CreateWorkflowRequest, InputValue, TaskChangeDto, TaskDefinitionDto,
    TaskStateDto, WorkflowAccountDto, WorkflowReadDto, WorkflowReceipt,
};
use milkdrift_evidence::{
    EvidenceResult,
    application::{ensure, write_private},
};
use milkdrift_persistence::{MAX_RETAINED_TASK_ROWS, WorkflowStorageLimits, WorkflowStore};
use milkdrift_redb_store::RedbStore;
use milkdrift_runtime::{TaskState, WorkflowRecord};
use serde_json::{Value, json};
use std::{fs, path::Path, time::Instant};

struct PausedWork<'a> {
    held: &'a str,
    pause_generation: u64,
    account: WorkflowAccountDto,
}

impl PausedWork<'_> {
    fn check(
        &self,
        row: &WorkflowReadDto,
        receipt: &WorkflowReceipt,
        admissions: u32,
    ) -> EvidenceResult {
        ensure(
            row.id == receipt.workflow_id
                && row.generation == receipt.generation
                && row.task_count == admissions
                && row.admitted_tasks == u64::from(admissions)
                && row.admitted_model_batches == 0
                && row.active_execution_ms == 0
                && row
                    .pause
                    .as_ref()
                    .is_some_and(|pause| pause.generation == self.pause_generation)
                && row.account == self.account
                && row.limits.tasks == self.account.tasks,
            "workflow identity, pause, spending or allowance changed",
        )
    }
}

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
    active: bool,
    steered: bool,
) -> EvidenceResult<Value> {
    if active {
        // The correction scenario retains several task responses across awaits.
        // Keep its state off the fixture thread's stack in Windows debug builds.
        return Box::pin(active::run(root, binary, instances, steered)).await;
    }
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
    let mut work = PausedWork {
        held,
        pause_generation: receipt.generation,
        account: WorkflowAccountDto {
            revision: 1,
            tasks: limits.tasks,
            model_batches: limits.model_batches,
            active_execution_ms: limits.active_execution_ms,
        },
    };
    let mut samples = Vec::new();
    let mut approvals = Vec::new();
    let mut exhausted = Vec::new();
    let mut admissions = 1u32;
    let batch = u32::try_from(MAX_TASK_BATCH_ACTIONS)?;
    for target in [1, 33, 257, 481, 513, 4096, 4097, 6144, 8192] {
        while admissions < target {
            // From 513 the last batch reaching 4,096 has only 31 additions.
            let count = batch.min(target - admissions);
            close_batch(&api, &mut receipt, definition, count, Closure::Remove).await?;
            admissions = admissions.checked_add(count).ok_or("admission overflow")?;
        }
        // The intermediate approval is separate from the timed samples.
        if target != 6144 {
            let observation =
                checkpoint(root, binary, instance, &mut receipt, admissions, &work).await?;
            write_private(
                &root.join(format!("checkpoint-{admissions}.json")),
                &serde_json::to_vec_pretty(&observation)?,
            )?;
            samples.push(observation);
        }
        if u64::from(admissions) == work.account.tasks {
            let before = api.workflow(&receipt.workflow_id).await?;
            work.check(&before, &receipt, admissions)?;
            renewal::verify_exhaustion(&api, &receipt, definition, &before).await?;
            exhausted.push(admissions);
            if admissions < 8192 {
                let approval = renewal::approve(instance, binary, &receipt, &before).await?;
                receipt = approval.receipt.clone();
                work.account = approval.details()?.after;
                work.check(
                    &api.workflow(&receipt.workflow_id).await?,
                    &receipt,
                    admissions,
                )?;
                approvals.push(approval);
            }
        }
    }
    ensure(
        exhausted == [4096, 6144, 8192] && approvals.len() == 2,
        "missing approval or admission refusal",
    )?;
    let before = api.workflow(&original.workflow_id).await?;
    let mut renewals = Vec::new();
    for approval in &approvals {
        approval.replay(instance).await?;
        renewals.push(approval.details()?);
    }
    renewal::verify_create(&api, &create, &original).await?;
    ensure(
        api.workflow(&original.workflow_id).await? == before,
        "replay or conflict changed the final workflow",
    )?;
    Ok(json!({
        "history_limit_bytes":WorkflowStorageLimits::default().history_bytes,
        "retained_task_limit":MAX_RETAINED_TASK_ROWS,
        "admission_limit":limits.tasks,"batch":batch,
        "observations":samples,"exact_create_replay":true,"renewal_replay":renewals.first(),
        "renewals":renewals,"refused_at":exhausted,"changed_reuse":"conflict"
    }))
}

#[derive(Clone, Copy)]
enum Closure {
    Remove,
    Stop,
}

async fn close_batch(
    api: &ControlClient,
    receipt: &mut WorkflowReceipt,
    definition: &TaskDefinitionDto,
    count: u32,
    closure: Closure,
) -> EvidenceResult<ChangeWorkflowRequest> {
    let adds = (0..count)
        .map(|i| TaskChangeDto::Add {
            alias: format!("pending_{i}"),
            definition: definition.clone(),
        })
        .collect();
    edit(api, receipt, adds).await?;
    ensure(
        receipt.aliases.len() == usize::try_from(count)?,
        "incomplete batch acceptance",
    )?;
    let changes = receipt
        .aliases
        .values()
        .map(|task| match closure {
            Closure::Stop => TaskChangeDto::Stop { task: task.clone() },
            Closure::Remove => TaskChangeDto::Remove {
                task: task.clone(),
                expected_version: 1,
            },
        })
        .collect();
    let request = change(receipt, changes);
    *receipt = api.change_workflow(&receipt.workflow_id, &request).await?;
    Ok(request)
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
    work: &PausedWork<'_>,
) -> EvidenceResult<Value> {
    let api = client(instance)?;
    let held = work.held;
    let pages = verify_pages(&api, receipt, admissions, held).await?;
    let mut points = Vec::new();
    let mut reads = Vec::new();
    let mut edits = Vec::new();
    for _ in 0..11 {
        let started = Instant::now();
        let row = api.workflow(&receipt.workflow_id).await?;
        reads.push(started.elapsed().as_micros());
        work.check(&row, receipt, admissions)?;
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
    let (usage, document_bytes, task_row_bytes, work_index_bytes, live_tasks) = {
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
        let index_bytes =
            serde_json::to_vec(snapshot.work_index.as_ref().ok_or("missing work index")?)?.len();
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
        let live_tasks = record.tasks.values().filter(|task| !task.removed).count();
        ensure(
            record.tasks.len() == usize::try_from(admissions)?
                && live_tasks == 1
                && record.tasks.values().all(|task| {
                    task.frozen.is_none()
                        && if task.id.as_str() == held {
                            !task.removed && task.state == TaskState::Queued
                        } else {
                            task.removed && task.state == TaskState::Stopped
                        }
                }),
            "expected one pending obligation and only withdrawn history",
        )?;
        let usage = store.workflow_storage_usage()?;
        ensure(
            usage.artifact_reserved_bytes == MAX_TASK_OUTPUT_BYTES,
            "withdrawn history consumed future output",
        )?;
        (usage, bytes, task_bytes, index_bytes, live_tasks)
    };
    let started = Instant::now();
    instance.child = start(binary, &instance.config, &instance.log)?;
    ready(instance).await?;
    let recovery = started.elapsed().as_micros();
    let api = client(instance)?;
    ensure(
        api.workflow_receipt(&receipt.request_id).await? == *receipt,
        "reopen lost the accepted edit",
    )?;
    work.check(
        &api.workflow(&receipt.workflow_id).await?,
        receipt,
        admissions,
    )?;
    Ok(json!({
        "workflow_id":receipt.workflow_id, "generation":receipt.generation,
        "admissions":admissions, "task_pages":pages, "account_revision":work.account.revision,
        "admission_limit":work.account.tasks, "live_tasks":live_tasks, "task_read_us":points,
        "read_us":reads, "edit_us":edits, "spawn_to_ready_us":recovery,
        "physical_bytes":physical, "workflow_document_bytes":document_bytes,
        "work_index_bytes":work_index_bytes, "task_row_bytes":task_row_bytes, "usage":usage
    }))
}
