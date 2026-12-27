//! Occupy both report permits. An unrelated ready model must finish while a
//! third report still waits. Separate workflows isolate each execution clock.
use super::{BRIEF, POLL, TASK_TIMEOUT, brief, client, delay_review, probe, renewal, repair};
use crate::{
    Daemon,
    report::{GrowthBarrier, WALL_MS},
};
use milkdrift_control_client::ControlClient;
use milkdrift_control_protocol::tasks::{
    ChangeWorkflowRequest, CreateWorkflowRequest, InputValue, NewTaskDto, TaskChangeDto,
    TaskDefinitionDto, TaskStateDto, TaskSummaryDto, WorkflowReadDto,
};
use milkdrift_evidence::{EvidenceResult, application::ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

async fn submit(
    api: &ControlClient,
    name: &str,
    definition: TaskDefinitionDto,
    inputs: BTreeMap<String, InputValue>,
) -> EvidenceResult<String> {
    let request = CreateWorkflowRequest {
        project_id: None,
        request_id: format!("fairness-{name}"),
        title: format!("Inspect {name}"),
        description: String::new(),
        tasks: vec![NewTaskDto {
            alias: name.into(),
            definition,
        }],
        inputs,
        finish_when_settled: true,
        limits: None,
    };
    Ok(api.create_workflow(&request).await?.workflow_id)
}

async fn report(api: &ControlClient, name: &str) -> EvidenceResult<String> {
    let manifest = format!("[package]\nname='{name}'\n");
    submit(
        api,
        name,
        repair::report(&manifest, None, true)?,
        BTreeMap::new(),
    )
    .await
}

fn task(row: &WorkflowReadDto) -> EvidenceResult<&TaskSummaryDto> {
    match row.tasks.as_slice() {
        [task] if row.admitted_tasks == 1 && row.task_count == 1 => Ok(task),
        _ => Err("expected exactly one task per fairness workflow".into()),
    }
}

#[derive(Debug)]
enum Observation {
    ChargedAfter(u64),
    Busy,
    Settled(TaskStateDto),
}

async fn observe(
    api: &ControlClient,
    id: &str,
    goal: Observation,
) -> EvidenceResult<WorkflowReadDto> {
    tokio::time::timeout(TASK_TIMEOUT, async {
        loop {
            let row = api.workflow(id).await?;
            let current = task(&row)?;
            let capacity = &row.capacity;
            let reached = match &goal {
                Observation::ChargedAfter(prior) => {
                    current.state == TaskStateDto::Running
                        && current.entered
                        && !current.stop_requested
                        && capacity.active_starts == 1
                        && row.active_execution_ms > *prior
                }
                Observation::Busy => {
                    current.state == TaskStateDto::Queued
                        && !current.entered
                        && capacity.waits.busy == 1
                        && row.active_execution_ms == 0
                }
                Observation::Settled(state) => {
                    current.state == *state
                        && current.entered
                        && current.has_result
                        && current.ended_at.is_some()
                        && capacity.active_starts == 0
                        && capacity.live_tasks == 0
                        && capacity.pending_releases == 0
                        && capacity.waits.busy == 0
                }
            };
            if reached {
                return Ok(row);
            }
            ensure(
                matches!(current.state, TaskStateDto::Queued | TaskStateDto::Running)
                    || matches!(&goal, Observation::Settled(state) if *state == current.state),
                &format!(
                    "workflow {id} expected {goal:?}, observed {:?}",
                    current.state
                ),
            )?;
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .map_err(|_| format!("workflow {id} did not reach {goal:?} in {TASK_TIMEOUT:?}"))?
}

async fn neighbor(api: &ControlClient) -> EvidenceResult<WorkflowReadDto> {
    let answer = delay_review(&[json!({"role":"user","content":BRIEF})])
        .ok_or("controlled endpoint has no timing example")?;
    let inputs = [
        ("brief".into(), brief()),
        (
            "seed".into(),
            InputValue::Text {
                text: answer.clone(),
            },
        ),
    ]
    .into();
    let id = submit(api, "ready", probe(None)?, inputs).await?;
    let row = observe(api, &id, Observation::Settled(TaskStateDto::Completed)).await?;
    let result = api.task_result(&id, &task(&row)?.id).await?;
    ensure(
        result.text.starts_with(&answer) && result.outputs.contains_key("final_text"),
        "the independent ready workflow lost its answer",
    )?;
    Ok(row)
}

// The last charge precedes the workflow update. The clock stays open through
// terminal proof, even if cancellation was already acknowledged in between.
fn retained_charge(start: u64, updated: u64, prior: u64, end: u64, total: u64) -> bool {
    prior > 0
        && end
            .checked_sub(updated)
            .and_then(|ms| prior.checked_add(ms))
            .is_some_and(|minimum| total >= minimum)
        && end
            .checked_sub(start)
            .is_some_and(|maximum| total <= maximum)
}

fn stop_request(before: &WorkflowReadDto) -> EvidenceResult<ChangeWorkflowRequest> {
    let current = task(before)?;
    Ok(ChangeWorkflowRequest {
        request_id: current.stop_request_id.clone(),
        expected_generation: before.generation,
        changes: vec![TaskChangeDto::Stop {
            task: current.id.clone(),
        }],
    })
}

async fn cancel(api: &ControlClient, before: &WorkflowReadDto) -> EvidenceResult<Value> {
    let current = task(before)?;
    let stop = stop_request(before)?;
    let id = &before.id;
    let receipt = api.change_workflow(id, &stop).await?;
    let after = observe(api, id, Observation::Settled(TaskStateDto::Stopped)).await?;
    let stopped = task(&after)?;
    let start = current.started_at.ok_or("cancelled report had no start")?;
    let end = stopped
        .ended_at
        .ok_or("cancelled report had no terminal time")?;
    ensure(
        stopped.id == current.id
            && stopped.started_at == Some(start)
            && stopped.stop_requested
            && before.account == after.account
            && retained_charge(
                start,
                before.updated_at,
                before.active_execution_ms,
                end,
                after.active_execution_ms,
            )
            && api.task_result(id, &current.id).await?.outputs.is_empty(),
        "cancelled report changed its start, lost elapsed time or published an output",
    )?;
    renewal::verify_change(api, &stop, &receipt).await?;
    ensure(
        api.workflow(id).await? == after,
        "stop replay changed settlement or spending",
    )?;
    Ok(json!({
        "workflow":id, "state":stopped.state, "started_at_ms":start, "ended_at_ms":end,
        "observed_before_stop_ms":before.updated_at,
        "charged_before_stop_ms":before.active_execution_ms,
        "charged_at_settlement_ms":after.active_execution_ms,
        "pending_releases":after.capacity.pending_releases,
        "exact_stop_replay":true, "changed_reuse":"conflict"
    }))
}

// A late control still gets its own receipt. It cannot change a successful
// publication into a cancellation or refund any of the executor's time.
async fn late_stop(api: &ControlClient, id: &str) -> EvidenceResult<Value> {
    let before = observe(api, id, Observation::Settled(TaskStateDto::Completed)).await?;
    let current = task(&before)?;
    let detail = api.task(id, &current.id).await?;
    let result = api.task_result(id, &current.id).await?;
    let stop = stop_request(&before)?;
    let receipt = api.change_workflow(id, &stop).await?;
    let after = api.workflow(id).await?;
    ensure(
        !current.stop_requested
            && before.state == "completed"
            && receipt.request_id == stop.request_id
            && receipt.workflow_id == id
            && before.generation.checked_add(1) == Some(receipt.generation)
            && after.generation == receipt.generation
            && after.state == before.state
            && task(&after)? == current
            && after.account == before.account
            && after.active_execution_ms == before.active_execution_ms
            && after.capacity.pending_releases == 0
            && after.capacity.active_starts == 0
            && api.task(id, &current.id).await? == detail
            && api.task_result(id, &current.id).await? == result,
        "late stop changed the completed report, its charge or its release",
    )?;
    renewal::verify_change(api, &stop, &receipt).await?;
    ensure(
        api.workflow(id).await? == after,
        "late stop replay changed the settled workflow",
    )?;
    Ok(json!({
        "workflow":id, "task":current.id, "state":current.state, "digest":result.digest,
        "settled_generation":before.generation, "stop_generation":receipt.generation,
        "charged_ms":after.active_execution_ms, "pending_releases":after.capacity.pending_releases,
        "exact_stop_replay":true, "changed_reuse":"conflict"
    }))
}

#[derive(serde::Serialize)]
struct CompletedReport {
    workflow: String,
    state: TaskStateDto,
    started_at_ms: u64,
    ended_at_ms: u64,
    active_execution_ms: u64,
}

async fn completed_report(
    api: &ControlClient,
    id: &str,
    name: &str,
) -> EvidenceResult<CompletedReport> {
    let row = observe(api, id, Observation::Settled(TaskStateDto::Completed)).await?;
    let report = task(&row)?;
    let result = api.task_result(id, &report.id).await?;
    ensure(
        !report.stop_requested
            && result.text.contains(&format!("Package: {name}"))
            && row.active_execution_ms > 0,
        "report did not finish with its own manifest and elapsed charge",
    )?;
    Ok(CompletedReport {
        workflow: id.into(),
        state: report.state.clone(),
        started_at_ms: report.started_at.ok_or("completed report had no start")?,
        ended_at_ms: report
            .ended_at
            .ok_or("completed report had no settlement")?,
        active_execution_ms: row.active_execution_ms,
    })
}

pub(super) async fn run(instance: &Daemon) -> EvidenceResult<Value> {
    let api = client(instance)?;
    let barrier = GrowthBarrier::prepare(
        instance
            .config
            .parent()
            .ok_or("missing fixture directory")?,
    )?;
    // Admission also requires an available capability. Accept the third
    // definition before filling the pool, then make its input ready last.
    let mut definition = repair::report("", None, true)?;
    definition.inputs.insert(
        "file".into(),
        super::InputBinding::Supplied {
            name: "manifest".into(),
            optional: false,
        },
    );
    let third = submit(&api, "waiting", definition, BTreeMap::new()).await?;
    let deadline = Instant::now() + Duration::from_millis(WALL_MS);
    let first = report(&api, "cancel").await?;
    let second = report(&api, "occupied").await?;
    // The daemon records entry before spawning the child. Require both
    // actual helpers to reach the barrier before making the third ready.
    barrier.wait_for_helpers(deadline).await?;
    let a = observe(&api, &first, Observation::ChargedAfter(0)).await?;
    let b = observe(&api, &second, Observation::ChargedAfter(0)).await?;
    let unbound = api.workflow(&third).await?;
    api.change_workflow(
        &third,
        &ChangeWorkflowRequest {
            request_id: "fairness-bind".into(),
            expected_generation: unbound.generation,
            changes: vec![TaskChangeDto::BindInput {
                name: "manifest".into(),
                value: InputValue::Text {
                    text: "[package]\nname='waiting'\n".into(),
                },
            }],
        },
    )
    .await?;
    let busy = observe(&api, &third, Observation::Busy).await?;
    let ready = neighbor(&api).await?;
    let served = task(&ready)?;
    let delay = served
        .started_at
        .and_then(|start| start.checked_sub(ready.created_at))
        .ok_or("missing or reversed ready neighbor start")?;
    let waiting = observe(&api, &third, Observation::Busy).await?;
    // Both occupied clocks must still be running after the other task's
    // terminal report. This comparison needs no assumed process latency.
    let occupied = observe(
        &api,
        &second,
        Observation::ChargedAfter(b.active_execution_ms),
    )
    .await?;
    let running = observe(
        &api,
        &first,
        Observation::ChargedAfter(a.active_execution_ms),
    )
    .await?;
    // See an additional live clock tick immediately before the stop. A
    // historical entry alone would not demonstrate ongoing execution.
    let before_stop = observe(
        &api,
        &first,
        Observation::ChargedAfter(running.active_execution_ms),
    )
    .await?;
    let cancelled = cancel(&api, &before_stop).await?;
    // Keep the second permit occupied until the waiting report finishes
    // naturally. Only the cancelled process can have freed its place.
    let resumed = completed_report(&api, &third, "waiting").await?;
    let held = observe(
        &api,
        &second,
        Observation::ChargedAfter(occupied.active_execution_ms),
    )
    .await?;
    barrier.confirm_survivor()?;
    barrier.release()?;
    let survivor = completed_report(&api, &second, "occupied").await?;
    ensure(
        retained_charge(
            survivor.started_at_ms,
            held.updated_at,
            held.active_execution_ms,
            survivor.ended_at_ms,
            survivor.active_execution_ms,
        ),
        "the surviving report lost its charge through release",
    )?;
    let late = late_stop(&api, &third).await?;
    let start = resumed.started_at_ms;
    // The binding receipt has no timestamp. The last pre-bind update
    // and the first observed busy update bracket readiness on one clock.
    ensure(
        unbound.updated_at <= busy.updated_at && busy.updated_at <= start,
        "the waiting report's readiness interval is reversed",
    )?;
    Ok(json!({
        "both_helpers_waited":true, "only_survivor_held_before_release":true,
        "busy_before_neighbor":busy.capacity.waits.busy,
        "busy_after_neighbor":waiting.capacity.waits.busy,
        "waiting_created_at_ms":busy.created_at,
        "waiting_before_bind_ms":unbound.updated_at,"waiting_busy_ms":busy.updated_at,
        "waiting_ready_to_start_ms":{"lower":start-busy.updated_at,"upper":start-unbound.updated_at},
        "occupied_charges_before_neighbor_ms":[a.active_execution_ms,b.active_execution_ms],
        "occupied_charges_after_neighbor_ms":[running.active_execution_ms,occupied.active_execution_ms],
        "ready_neighbor":{"workflow":ready.id,"created_at_ms":ready.created_at,
            "started_at_ms":served.started_at,"ended_at_ms":served.ended_at,"ready_delay_ms":delay},
        "cancelled":cancelled,"other_report":survivor,"previously_busy":resumed,
        "charged_before_release_ms":held.active_execution_ms,"late_stop":late
    }))
}

#[test]
fn terminal_charge_covers_the_open_interval_within_the_attempt_lifetime() {
    assert!(retained_charge(10, 40, 20, 70, 50));
    assert!(!retained_charge(10, 40, 20, 70, 49));
    assert!(!retained_charge(10, 40, 20, 70, 61));
    assert!(!retained_charge(10, 40, 20, 39, 20));
}
