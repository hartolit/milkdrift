//! Advance only the durable clock while the owner sleeps. Observe the queue
//! directly so a request cannot rescue a missing timer or continuation.
use super::{
    ControlledDaemonClock, DaemonHost, OwnerSender, TaskRequest, TestResult, plan, queue_test_host,
    start_host, submit,
};
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_control_protocol::tasks::{
    ChangeWorkflowRequest, CreateWorkflowRequest, TaskChangeDto, WorkflowReceipt,
};
use milkdrift_persistence::{TimestampMillis, WorkflowReader, WorkflowStore};
use serde_json::json;
use std::{sync::Arc, time::Duration};
use tokio::time::{sleep, timeout};

const MONTH: u64 = 30 * 24 * 60 * 60 * 1_000;
const REQUIRED: u64 = 1_000;
const OPTIONAL: u64 = 1_200;

async fn waiting_tasks(host: &DaemonHost, key: &str) -> TestResult<WorkflowReceipt> {
    let waiting = |alias: &str, required: bool| {
        json!({"alias":alias,"definition":{
            "title":alias,"description":"","instructions":"Read the brief.",
            "capability":{"id":"first-model","operation":"model.generate"},
            "inputs":{"brief":{"kind":"supplied","name":"brief","optional":false}},
            "dependencies":[],"required":required,"corrective_of":null,"paths":[]
        }})
    };
    let request: CreateWorkflowRequest = serde_json::from_value(json!({
        "request_id":key,"title":"Rolling expiry","description":"",
        "tasks":[waiting("required", true),waiting("first", false),waiting("second", false)],
        "inputs":{},"finish_when_settled":true,"limits":null
    }))?;
    submit(
        host,
        TaskRequest::Create {
            canonical_request: serde_json::to_vec(&serde_json::to_value(&request)?)?,
            request,
        },
    )
    .await
}

async fn stopped_tasks() -> TestResult<(tempfile::TempDir, crate::DaemonPlan, WorkflowReceipt)> {
    let (root, initial) = queue_test_host()?;
    initial.shutdown().await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let plan = plan(root.path(), listener.local_addr()?)?;
    let clock = Arc::new(ControlledDaemonClock::new(REQUIRED));
    let host = start_host(plan.clone(), &clock)?;
    // Missing input keeps all three tasks unentered. The stopped required
    // task still needs a resolution, while both optional tasks can expire.
    let created = waiting_tasks(&host, "create").await?;
    let mut generation = created.generation;
    for (alias, at) in [
        ("required", REQUIRED),
        ("first", OPTIONAL),
        ("second", OPTIONAL),
    ] {
        clock.set(at);
        let request = ChangeWorkflowRequest {
            request_id: format!("stop-{alias}"),
            expected_generation: generation,
            changes: vec![TaskChangeDto::Stop {
                task: created.aliases.get(alias).ok_or("missing alias")?.clone(),
            }],
        };
        generation = submit(
            &host,
            TaskRequest::Change {
                workflow: created.workflow_id.clone(),
                canonical_request: serde_json::to_vec(&serde_json::to_value(&request)?)?,
                request,
            },
        )
        .await?
        .generation;
    }
    host.shutdown().await?;
    Ok((root, plan, created))
}

async fn wait_for_expiry(
    store: &impl WorkflowStore,
    expected: Option<TimestampMillis>,
) -> TestResult {
    timeout(Duration::from_secs(3), async {
        while store.next_workflow_expiry()? != expected {
            sleep(Duration::from_millis(10)).await;
        }
        Ok(())
    })
    .await
    .map_err(|_| format!("owner did not advance to expiry deadline {expected:?}"))?
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restart_arms_expiry_and_a_protected_head_cannot_block_newer_tasks() -> TestResult {
    let (_root, plan, created) = stopped_tasks().await?;
    let clock = Arc::new(ControlledDaemonClock::new(REQUIRED + MONTH - 100));
    let host = start_host(plan, &clock)?;
    let store = host
        .dispatch(false, |owner| Ok(owner.store.clone()))
        .await
        .map_err(|error| error.message)?;
    let id = WorkflowId::new(&created.workflow_id)?;
    let before = store.workflow(&id)?.ok_or("workflow absent")?;
    assert_eq!(before.activity.task_count, 3);
    assert_eq!(
        store.next_workflow_expiry()?,
        Some(TimestampMillis::new(REQUIRED + MONTH))
    );
    clock.set(REQUIRED + MONTH);
    wait_for_expiry(store.as_ref(), Some(TimestampMillis::new(OPTIONAL + MONTH))).await?;
    assert_eq!(store.workflow(&id)?.as_ref(), Some(&before));

    clock.set(OPTIONAL + MONTH);
    wait_for_expiry(store.as_ref(), None).await?;
    let after = store.workflow(&id)?.ok_or("workflow absent")?;
    assert_eq!(after.generation, before.generation + 2);
    assert_eq!(after.activity.expired_tasks, 2);
    assert_eq!(after.activity.task_count, 1);
    let required = TaskId::new(
        created
            .aliases
            .get("required")
            .ok_or("required task absent")?,
    )?;
    assert!(
        store
            .workflow_task(&id, after.generation, &required)?
            .is_some()
    );
    for alias in ["first", "second"] {
        let task = TaskId::new(created.aliases.get(alias).ok_or("optional task absent")?)?;
        let compact = store
            .workflow_expired_task(&id, after.generation, &task)?
            .ok_or("compact settlement absent")?;
        assert_eq!(compact.get("expired_at"), Some(&json!(OPTIONAL + MONTH)));
    }
    let samples = clock.samples();
    sleep(Duration::from_millis(250)).await;
    assert_eq!(clock.samples(), samples, "polled an idle protected task");
    assert_eq!(
        submit(&host, TaskRequest::Receipt("create".into())).await?,
        created
    );
    assert_eq!(waiting_tasks(&host, "create").await?, created);
    assert_eq!(store.workflow(&id)?.as_ref(), Some(&after));
    host.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clock_rollback_delays_expiry_even_when_workflow_wakes_arrive() -> TestResult {
    let (_root, plan, _) = stopped_tasks().await?;
    let clock = Arc::new(ControlledDaemonClock::new(REQUIRED + MONTH - 100));
    let host = start_host(plan, &clock)?;
    let (store, runtime) = host
        .dispatch(false, |owner| {
            Ok((owner.store.clone(), owner.workflow()?.tasks.clone()))
        })
        .await
        .map_err(|error| error.message)?;
    clock.set(REQUIRED);
    timeout(Duration::from_secs(3), async {
        while host.health().last_failure.is_none() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    assert_eq!(
        host.health().last_failure.as_deref(),
        Some("daemon clock boundary is unavailable or untrustworthy")
    );
    let samples = clock.samples();
    clock.set(OPTIONAL + MONTH);
    let wake = OwnerSender::workflow_wake(Arc::downgrade(&host.sender));
    for _ in 0..3 {
        wake();
        host.dispatch(false, |_| Ok(()))
            .await
            .map_err(|error| error.message)?;
    }
    sleep(Duration::from_millis(250)).await;
    assert_eq!(clock.samples(), samples, "retried a failed expiry too soon");

    // Expiry's retry deadline must leave the scheduler free to assess
    // independent work once the clock can be trusted again.
    let neighbor = waiting_tasks(&host, "neighbor").await?;
    let id = WorkflowId::new(neighbor.workflow_id)?;
    timeout(Duration::from_secs(3), async {
        loop {
            let current = runtime.workflow(&id)?.ok_or("neighbor absent")?;
            if current.tasks.len() == 3
                && current
                    .tasks
                    .values()
                    .all(|task| task.reason.as_deref() == Some("missing supplied input brief"))
            {
                return Ok::<_, Box<dyn std::error::Error>>(());
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await??;
    assert_eq!(
        store.next_workflow_expiry()?,
        Some(TimestampMillis::new(REQUIRED + MONTH))
    );
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn recovery_controls_leave_overdue_detail_untouched() -> TestResult {
    let (_root, plan, _) = stopped_tasks().await?;
    let host = DaemonHost::start_recovery(plan)?;
    let now = host.now().await.map_err(|error| error.message)?;
    assert!(now > OPTIONAL + MONTH);
    let wake = OwnerSender::workflow_wake(Arc::downgrade(&host.sender));
    wake();
    let store = host
        .dispatch(false, |owner| Ok(owner.store.clone()))
        .await
        .map_err(|error| error.message)?;
    host.shutdown().await?;
    assert_eq!(
        store.next_workflow_expiry()?,
        Some(TimestampMillis::new(REQUIRED + MONTH))
    );
    Ok(())
}
