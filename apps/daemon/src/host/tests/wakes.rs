//! Exercise the real owner, clock, bounded worker pools and loopback provider.
//! The maintenance interval and safety check both exceed the test deadlines.
use super::{
    ControlledDaemonClock, DaemonHost, owner_test_document, queue_test_host, unavailable_models,
};
use crate::host::{OwnerSender, TaskRequest, read_model};
use milkdrift_blueprint::WorkflowId;
use milkdrift_control_protocol::tasks::{CreateWorkflowRequest, WorkflowReceipt};
use milkdrift_persistence::{WorkflowStore, WorkflowWakeReason};
use milkdrift_runtime::{TaskRecord, TaskRuntime, TaskState};
use std::{collections::BTreeSet, fs, net::SocketAddr, path::Path, sync::Arc, time::Duration};
use tokio::time::timeout;

mod expiry;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn plan(root: &Path, address: SocketAddr) -> TestResult<crate::DaemonPlan> {
    let profile = root.join("wake-model.json");
    fs::write(
        &profile,
        unavailable_models::profile(address)?.to_canonical_json()?,
    )?;
    let mut config = owner_test_document(root, &root.join("operator.token"), 32, 60_000);
    config.runtime.global_concurrency = 1;
    config.runtime.effect_threads = 1;
    config.runtime.effect_queue = 1;
    config.runtime.maximum_effect_claim = 1;
    let actor = config.actors.first_mut().ok_or("actor absent")?;
    actor.authority.resources.network = milkdrift_authority::NetworkScope::new(
        BTreeSet::from([milkdrift_authority::NetworkProfileRef::new(
            "writing-profile",
        )?]),
        BTreeSet::from([address.to_string()]),
    )?;
    for capability in ["first-model", "second-model"] {
        config
            .adapters
            .model_profiles
            .push(crate::ModelProfileConfig {
                capability_id: capability.into(),
                profile: profile.clone(),
            });
    }
    Ok(config.validate(root)?)
}

fn start_host(
    plan: crate::DaemonPlan,
    clock: &Arc<ControlledDaemonClock>,
) -> TestResult<DaemonHost> {
    let host = DaemonHost::start_with_clock(plan, clock.clone())?;
    // Serving workers have independent reasons to sample the same clock.
    let peers = host.peer_service().ok_or("serving owner absent")?;
    assert!(peers.shutdown_workers(Duration::from_secs(5)).clean);
    Ok(host)
}

async fn submit(host: &DaemonHost, request: TaskRequest) -> TestResult<WorkflowReceipt> {
    let session = host
        .auth
        .authenticate(b"queue-test-token")
        .ok_or("session absent")?;
    Ok(serde_json::from_value(
        host.task_request(session, None, request)
            .await
            .map_err(|error| error.message)?,
    )?)
}

struct Pair {
    host: DaemonHost,
    clock: Arc<ControlledDaemonClock>,
    runtime: Arc<TaskRuntime>,
    workflows: [WorkflowId; 2],
    calls: tokio::sync::mpsc::Receiver<()>,
    release: Arc<tokio::sync::Semaphore>,
    serving: tokio::task::JoinHandle<std::io::Result<()>>,
    _root: tempfile::TempDir,
}

impl Pair {
    async fn start() -> TestResult<Self> {
        let (root, initial) = queue_test_host()?;
        initial.shutdown().await?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let (entered, mut calls) = tokio::sync::mpsc::channel(2);
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        let gate = release.clone();
        let generate = axum::routing::post(move || {
            let gate = gate.clone();
            let entered = entered.clone();
            async move {
                assert!(entered.try_send(()).is_ok());
                let _permit = gate.acquire().await;
                axum::Json(serde_json::json!({
                    "id":"wake-fixture","model":"controlled-writer",
                    "choices":[{
                        "index":0,"message":{"role":"assistant","content":"Done"},
                        "finish_reason":"stop"
                    }]
                }))
            }
        });
        let model = axum::Router::new().route("/v1/chat/completions", generate);
        let serving = tokio::spawn(async move { axum::serve(listener, model).await });
        let clock = Arc::new(ControlledDaemonClock::new(1_000));
        let host = start_host(plan(root.path(), address)?, &clock)?;
        let runtime = host
            .dispatch(false, |owner| Ok(owner.workflow()?.tasks.clone()))
            .await
            .map_err(|error| error.message)?;
        let mut workflows = Vec::new();
        for capability in ["first-model", "second-model"] {
            let request: CreateWorkflowRequest = serde_json::from_value(serde_json::json!({
                "request_id":capability,"title":"Bounded wake","description":"",
                "tasks":[{"alias":"write","definition":{
                    "title":"Writer","description":"","instructions":"Answer once.",
                    "capability":{"id":capability,"operation":"model.generate"},
                    "inputs":{},"dependencies":[],"required":true,"corrective_of":null,"paths":[]
                }}],"inputs":{},"finish_when_settled":true,"limits":null
            }))?;
            let receipt = submit(
                &host,
                TaskRequest::Create {
                    canonical_request: serde_json::to_vec(&serde_json::to_value(&request)?)?,
                    request,
                },
            )
            .await?;
            assert_eq!(receipt.request_id, capability);
            workflows.push(WorkflowId::new(receipt.workflow_id)?);
            if capability == "first-model" {
                wait_for_entry(&mut calls, &runtime, &workflows, "first workflow").await?;
            }
        }
        Ok(Self {
            host,
            clock,
            runtime,
            workflows: workflows.try_into().map_err(|_| "workflow pair absent")?,
            calls,
            release,
            serving,
            _root: root,
        })
    }

    async fn shutdown(mut self) -> TestResult {
        self.host.shutdown().await?;
        assert!(
            self.calls.try_recv().is_err(),
            "unexpected extra provider call"
        );
        self.serving.abort();
        Ok(())
    }
}

fn task(runtime: &TaskRuntime, workflow: &WorkflowId) -> TestResult<TaskRecord> {
    let record = runtime.workflow(workflow)?.ok_or("workflow absent")?;
    assert_eq!(record.tasks.len(), 1);
    Ok(record.tasks.values().next().ok_or("task absent")?.clone())
}

fn diagnostics(runtime: &TaskRuntime, workflows: &[WorkflowId]) -> String {
    let states = workflows
        .iter()
        .map(|workflow| {
            task(runtime, workflow)
                .ok()
                .map(|task| (task.state, task.stop_requested, task.cancellation_sent))
        })
        .collect::<Vec<_>>();
    format!("(state, stop requested, cancellation acknowledged) {states:?}")
}

async fn wait_for_entry(
    calls: &mut tokio::sync::mpsc::Receiver<()>,
    runtime: &TaskRuntime,
    workflows: &[WorkflowId],
    stage: &str,
) -> TestResult {
    if !matches!(
        timeout(Duration::from_secs(5), calls.recv()).await,
        Ok(Some(()))
    ) {
        return Err(format!("{stage} did not enter, {}", diagnostics(runtime, workflows)).into());
    }
    Ok(())
}

// Read the runtime directly so a client request cannot be the reason the owner woke.
async fn wait_for_task(
    pair: &Pair,
    workflow: &WorkflowId,
    stage: &str,
    observed: impl Fn(&TaskRecord) -> bool,
) -> TestResult<TaskRecord> {
    timeout(Duration::from_secs(2), async {
        loop {
            let current = task(&pair.runtime, workflow)?;
            if observed(&current) {
                return Ok(current);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .map_err(|_| {
        format!(
            "{stage} timed out, {}",
            diagnostics(&pair.runtime, &pair.workflows)
        )
    })?
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deadline_wakes_a_full_owner_and_late_uncertainty_keeps_the_slot() -> TestResult {
    let mut pair = Pair::start().await?;
    let [first, second] = &pair.workflows;
    // Let the owner see the deadline just ahead, then advance the injected
    // clock without another notification once the timer is armed.
    let wake = OwnerSender::workflow_wake(Arc::downgrade(&pair.host.sender));
    let near = pair.clock.clone();
    let due = pair
        .host
        .dispatch(false, move |owner| {
            let due = owner
                .store
                .next_workflow_wake(WorkflowWakeReason::Deadline)
                .map_err(|error| read_model::invalid(&error.to_string()))?
                .ok_or_else(|| read_model::invalid("missing running deadline"))?;
            near.set(due.get().saturating_sub(100));
            wake();
            Ok(due)
        })
        .await
        .map_err(|error| error.message)?;
    pair.host
        .dispatch(false, |_| Ok(()))
        .await
        .map_err(|error| error.message)?;
    assert!(!task(&pair.runtime, first)?.stop_requested);
    pair.clock.set(due.get());
    let stopping = wait_for_task(&pair, first, "deadline cancellation", |task| {
        task.cancellation_sent
    })
    .await?;
    assert!(stopping.stop_requested);
    assert!(stopping.ended_at.is_none());
    assert!(!pair.runtime.execution_slots_available()?);

    // A response after the stop allowance was exhausted cannot establish
    // successful settlement. Neither acknowledgment nor uncertainty frees capacity.
    pair.release.add_permits(1);
    let late = wait_for_task(&pair, first, "late response", |task| {
        task.state == TaskState::Uncertain
    })
    .await?;
    assert!(late.ended_at.is_none());
    assert!(!pair.runtime.execution_slots_available()?);
    assert!(
        timeout(Duration::from_millis(250), pair.calls.recv())
            .await
            .is_err()
    );
    assert_eq!(task(&pair.runtime, second)?.state, TaskState::Queued);
    pair.shutdown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn settlement_wakes_the_next_workflow_before_periodic_maintenance() -> TestResult {
    let mut pair = Pair::start().await?;
    let [first, second] = &pair.workflows;
    assert!(!pair.runtime.execution_slots_available()?);
    assert_eq!(task(&pair.runtime, second)?.state, TaskState::Queued);
    // Let the owner finish checking the second admission. Even with an
    // overdue Schedule key it can now sleep until settlement or a deadline.
    let clock = pair.clock.clone();
    let before = pair
        .host
        .dispatch(false, move |_| Ok(clock.samples()))
        .await
        .map_err(|error| error.message)?;
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(
        pair.clock.samples(),
        before,
        "polled while all slots were occupied"
    );
    pair.release.add_permits(1);
    wait_for_entry(
        &mut pair.calls,
        &pair.runtime,
        &pair.workflows,
        "second workflow after settlement",
    )
    .await?;
    assert_eq!(task(&pair.runtime, first)?.state, TaskState::Completed);
    wait_for_task(&pair, second, "second settlement", |task| {
        task.state == TaskState::Completed
    })
    .await?;
    assert!(pair.runtime.execution_slots_available()?);
    pair.shutdown().await
}
