//! A workflow read occupies the same daemon queue as the workers under test.
//! Wait for a controlled response when possible, then check durable state.
//! Notification alone says nothing about the daemon's decision or settlement.
use super::{ControlClient, Duration, TestResult, WAIT, WorkflowReadDto, assessment, provider};
use std::{fmt, future::ready, sync::OnceLock};
use tokio::time::{Instant, sleep, timeout_at};

pub(super) fn enable_delivery_log() -> TestResult {
    const FILTER: &str = "milkdrift_delivery=debug";
    if std::env::var("RUST_LOG").as_deref() == Ok(FILTER) {
        static LOG: OnceLock<Result<(), String>> = OnceLock::new();
        LOG.get_or_init(|| {
            let subscriber = tracing_subscriber::fmt()
                .with_env_filter(FILTER)
                .json()
                .finish();
            tracing::subscriber::set_global_default(subscriber).map_err(|error| error.to_string())
        })
        .clone()?;
    }
    Ok(())
}

#[expect(
    clippy::print_stderr,
    reason = "The test harness records stage timings with --nocapture."
)]
pub(super) fn report(args: fmt::Arguments<'_>) {
    eprintln!("peer {args}");
}

pub(super) async fn wait(
    api: &ControlClient,
    id: &str,
    condition: impl Fn(&WorkflowReadDto) -> bool,
) -> TestResult<WorkflowReadDto> {
    wait_after(api, id, ready(()), WAIT, condition).await
}

pub(super) async fn wait_after(
    api: &ControlClient,
    id: &str,
    signal: impl Future<Output = ()>,
    budget: Duration,
    condition: impl Fn(&WorkflowReadDto) -> bool,
) -> TestResult<WorkflowReadDto> {
    let started = Instant::now();
    let until = started + budget;
    timeout_at(until, signal)
        .await
        .map_err(|_| "missing controlled response before deadline")?;
    let mut reads = 0;
    let mut in_reads = Duration::ZERO;
    let mut delay = Duration::from_millis(50);
    let mut last = None;
    while Instant::now() < until {
        let polling = Instant::now();
        reads += 1;
        let result = timeout_at(until, api.workflow(id)).await;
        in_reads += polling.elapsed();
        let Ok(view) = result else { break };
        let view = view?;
        if condition(&view) && Instant::now() < until {
            report(format_args!(
                "wait {:?} reads={reads} in_reads={in_reads:?} generation={} round={:?}",
                started.elapsed(),
                view.generation,
                assessment(&view).ok().map(|p| p.rounds)
            ));
            for task in view
                .tasks
                .iter()
                .filter(|task| task.title == provider::READER)
            {
                report(format_args!(
                    "reader {} state {:?} start_ms={:?} end_ms={:?}",
                    task.id, task.state, task.started_at, task.ended_at
                ));
            }
            return Ok(view);
        }
        last = Some(view);
        if timeout_at(until, sleep(delay)).await.is_err() {
            break;
        }
        delay = (delay * 2).min(Duration::from_millis(500));
    }
    Err(format!("workflow observation deadline after {:?}, reads={reads}, in_reads={in_reads:?}, last={last:?}", started.elapsed()).into())
}

#[tokio::test]
async fn waiting_for_a_response_and_reading_the_workflow_share_one_deadline() -> TestResult {
    use super::{Ipv4Addr, OWNER_TOKEN, TcpListener, Url, control_client};
    use tokio::sync::Notify;

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let owner = control_client(
        &Url::parse(&format!("http://{}/", listener.local_addr()?))?,
        OWNER_TOKEN,
    )?;
    let gate = Notify::new();
    let budget = Duration::from_millis(1600);
    let started = Instant::now();
    let mut observation =
        std::pin::pin!(wait_after(&owner, "held", gate.notified(), budget, |_| {
            true
        }));
    tokio::select! {
        _ = &mut observation => return Err("accepted an absent response".into()),
        _ = listener.accept() => return Err("polled while the provider was still working".into()),
        () = sleep(Duration::from_secs(1)) => gate.notify_one(),
    }
    // Keep an actual request open. The client transport timeout is much
    // longer than this observation and must not extend it.
    let (_socket, _) = tokio::select! {
        _ = &mut observation => return Err("did not attempt an authoritative read".into()),
        connection = listener.accept() => connection?,
    };
    // A fresh budget for the HTTP read would permit at least 2.6 seconds.
    // Allow scheduling slack while still distinguishing those two cases.
    let result = timeout_at(started + Duration::from_millis(2100), observation).await?;
    assert!(started.elapsed() >= budget);
    assert!(matches!(result, Err(error) if error.to_string().contains("deadline")));
    Ok(())
}
