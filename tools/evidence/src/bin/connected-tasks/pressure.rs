//! Use separate stores for a controlled contention experiment. The browser
//! comparison measures visible delivery on its own clean fixtures.
mod fixture;
mod report;

use super::{
    Daemon, check,
    delivery::{self, Client},
};
use fixture::{Control, Fixture};
use milkdrift_control_client::ControlClient;
use milkdrift_control_protocol::tasks::{
    TaskChangeDto, TaskStateDto, WorkflowPageDto, WorkflowReadDto, WorkflowReceipt,
};
use milkdrift_evidence::{
    EvidenceResult,
    application::{ensure, write_private},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs::File,
    io::Read,
    path::Path,
    time::{Duration, Instant},
};

const REPETITIONS: usize = 3;

pub(super) fn output() -> EvidenceResult {
    let mut size = String::new();
    File::open("size.txt")?.take(32).read_to_string(&mut size)?;
    let bytes = match size.as_str() {
        "large" => vec![b'x'; fixture::LARGE],
        "small" => b"short reference".to_vec(),
        "hold" => {
            std::thread::sleep(Duration::from_secs(20));
            return Err("stop was never delivered".into());
        }
        _ => return Err("unknown pressure output".into()),
    };
    write_private(Path::new("report.txt"), &bytes)?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Search {
    None,
    Early,
    Nonmatch,
}

#[derive(Serialize)]
struct Request {
    id: u64,
    operation: &'static str,
    sent_us: u64,
    received_us: u64,
}

fn elapsed(start: Instant) -> EvidenceResult<u64> {
    Ok(u64::try_from(start.elapsed().as_micros())?)
}

async fn search(
    client: &Client,
    fixture: &Fixture,
    query: Search,
    start: Instant,
) -> EvidenceResult<Vec<Request>> {
    let (term, expected) = match query {
        Search::None => return Ok(Vec::new()),
        Search::Early => (fixture::EARLY, &fixture.first),
        Search::Nonmatch => (fixture::LATE, &fixture.second),
    };
    let mut next = None::<String>;
    let mut seen = BTreeSet::new();
    let mut requests = Vec::new();
    // The matching title is immediately after all fifty nonmatching rows.
    // Yielded requests must resume without repeating an opaque cursor.
    for _ in 0..=fixture::COUNT {
        let query = {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            query.append_pair("search", term).append_pair("limit", "1");
            if let Some(cursor) = &next {
                query.append_pair("cursor", cursor);
            }
            query.finish()
        };
        let sent_us = elapsed(start)?;
        let (id, page) = client
            .get::<WorkflowPageDto>(&format!("/v1/workflows?{query}"))
            .await?;
        requests.push(Request {
            id,
            operation: "search",
            sent_us,
            received_us: elapsed(start)?,
        });
        if let [hit] = page.items.as_slice() {
            ensure(&hit.id == expected, "search selected the wrong workflow")?;
            return Ok(requests);
        }
        ensure(
            page.items.is_empty(),
            "search exceeded requested result count",
        )?;
        let cursor = page.next_cursor.ok_or("search missed the selected title")?;
        ensure(seen.insert(cursor.clone()), "search cursor did not advance")?;
        next = Some(cursor);
    }
    Err("search failed to make bounded progress".into())
}

async fn direct(client: &Client, fixture: &Fixture, start: Instant) -> EvidenceResult<Request> {
    let sent_us = elapsed(start)?;
    let (id, view) = client
        .get::<WorkflowReadDto>(&format!("/v1/workflows/{}", fixture.second))
        .await?;
    ensure(
        view.id == fixture.second && view.tasks.len() == 1,
        "wrong reference read",
    )?;
    Ok(Request {
        id,
        operation: "workflow",
        sent_us,
        received_us: elapsed(start)?,
    })
}

#[derive(Serialize)]
struct Action {
    request: Request,
    start_seen_us: u64,
    settled_us: u64,
}

async fn action(
    client: &Client,
    api: &ControlClient,
    control: &Control,
    start: Instant,
) -> EvidenceResult<Action> {
    let sent_us = elapsed(start)?;
    let (id, receipt) = client
        .post::<WorkflowReceipt>(
            &format!("/v1/workflows/{}/changes", control.workflow),
            &control.request,
        )
        .await?;
    let received_us = elapsed(start)?;
    ensure(
        receipt.request_id == control.request.request_id && receipt.workflow_id == control.workflow,
        "edit response does not name this trial",
    )?;
    let (task, expected, operation) = match control.request.changes.as_slice() {
        [TaskChangeDto::Stop { task }] => (task, TaskStateDto::Stopped, "stop"),
        [TaskChangeDto::Add { .. }] => (
            receipt.aliases.get("sample").ok_or("missing ready alias")?,
            TaskStateDto::Completed,
            "change",
        ),
        _ => return Err("unexpected trial edit".into()),
    };
    let mut seen = None;
    loop {
        let view = api.workflow(&control.workflow).await?;
        let row = view
            .tasks
            .iter()
            .find(|row| &row.id == task)
            .ok_or("action target disappeared")?;
        let now = elapsed(start)?;
        if row.started_at.is_some() {
            seen.get_or_insert(now);
        }
        if row.state == expected {
            ensure(
                row.ended_at.is_some() && (expected != TaskStateDto::Stopped || row.stop_requested),
                "missing terminal proof",
            )?;
            return Ok(Action {
                request: Request {
                    id,
                    operation,
                    sent_us,
                    received_us,
                },
                start_seen_us: seen.ok_or("no accepted start")?,
                settled_us: now,
            });
        }
        ensure(
            matches!(row.state, TaskStateDto::Running | TaskStateDto::Queued),
            "competing task failed or remains uncertain",
        )?;
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[derive(Serialize)]
struct Trial {
    search: Search,
    active_observer: bool,
    repetition: usize,
    pages: Vec<Request>,
    direct: Request,
    stop: Option<Action>,
    ready: Option<Action>,
}

struct Driver {
    api: ControlClient,
    observer: ControlClient,
    measured: Client,
    fixture: Fixture,
}

impl Driver {
    async fn observe(&self, active: bool) -> EvidenceResult {
        if active {
            for _ in 0..3 {
                self.observer.task_session().await?;
                self.observer.workflows("", None, 20).await?;
                let row = self.observer.workflow(&self.fixture.second).await?;
                ensure(
                    row.id == self.fixture.second,
                    "active observer changed selection",
                )?;
            }
        }
        Ok(())
    }

    async fn trial(
        &self,
        number: usize,
        query: Search,
        active: bool,
        controls: bool,
        repetition: usize,
    ) -> EvidenceResult<Trial> {
        let actions = if controls {
            Some(self.fixture.prepare(&self.api, number).await?)
        } else {
            None
        };
        let start = Instant::now();
        let competing = async {
            // Fixed offset from search dispatch. Check actual overlap on the
            // owner's clock, never assume that the client won a scheduling race.
            tokio::time::sleep(Duration::from_millis(50)).await;
            let controls = async {
                if let Some((stop, ready)) = &actions {
                    let (stop, ready) = tokio::try_join!(
                        action(&self.measured, &self.api, stop, start),
                        action(&self.measured, &self.api, ready, start)
                    )?;
                    Ok::<_, milkdrift_evidence::EvidenceError>((Some(stop), Some(ready)))
                } else {
                    Ok((None, None))
                }
            };
            tokio::try_join!(
                direct(&self.measured, &self.fixture, start),
                controls,
                self.observe(active)
            )
        };
        let (pages, (direct, (stop, ready), ())) = tokio::try_join!(
            search(&self.measured, &self.fixture, query, start),
            competing
        )?;
        Ok(Trial {
            search: query,
            active_observer: active,
            repetition,
            pages,
            direct,
            stop,
            ready,
        })
    }
}

async fn condition(
    root: &Path,
    daemon: &Daemon,
    name: &str,
    extra: usize,
) -> EvidenceResult<Value> {
    let start = Instant::now();
    let api = check::client(daemon)?;
    let fixture = fixture::seed(&api, name, extra).await?;
    let driver = Driver {
        api,
        fixture,
        observer: check::client(daemon)?,
        measured: Client::new(
            &daemon.endpoint,
            &daemon.token,
            &format!("host:browser-{name}"),
        )?,
    };
    // Establish the measured connection outside the first timing bracket.
    direct(&driver.measured, &driver.fixture, start).await?;
    let setup_us = elapsed(start)?;
    let mut trials = Vec::new();
    for repetition in 0..REPETITIONS {
        for active in [false, true] {
            for controls in [false, true] {
                for query in [Search::None, Search::Early, Search::Nonmatch] {
                    let index = trials.len();
                    let sample = tokio::time::timeout(
                        Duration::from_secs(15),
                        driver.trial(index, query, active, controls, repetition),
                    )
                    .await
                    .map_err(|_| milkdrift_evidence::EvidenceError::from("15 second trial timeout"))
                    .and_then(std::convert::identity);
                    let file = root.join(format!("trial-{name}-{index}.json"));
                    let trial = match sample {
                        Ok(row) => row,
                        Err(error) => {
                            write_private(
                                &file,
                                &serde_json::to_vec(&json!({
                                    "search":query,"active":active,"controls":controls,"repetition":repetition,"error":error.to_string()
                                }))?,
                            )?;
                            return Err(error);
                        }
                    };
                    write_private(&file, &serde_json::to_vec(&trial)?)?;
                    trials.push(trial);
                }
            }
        }
    }
    // A final request gives the capture pipe a barrier after the last sample.
    let barrier = direct(&driver.measured, &driver.fixture, start).await?;
    for _ in 0..100 {
        let rows = delivery::read(root, name)?;
        if rows.contains_key(&barrier.id) {
            return report::summarize(&trials, &rows, setup_us, extra);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    Err("delivery stream did not reach the final read".into())
}

pub(super) async fn run(root: &Path, daemons: &[Daemon]) -> EvidenceResult<Value> {
    let [fresh, populated] = daemons else {
        return Err("pressure needs two stores".into());
    };
    let first = condition(root, fresh, "b", 0).await?;
    let second = condition(root, populated, "c", 16).await?;
    Ok(json!({"fresh":first,"populated":second}))
}
