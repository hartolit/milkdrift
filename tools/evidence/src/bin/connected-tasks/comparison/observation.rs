//! Two independent HTTP sessions, connections and event decoders share one
//! monotonic origin. The daemon sends periodic invalidations without a
//! generation. Only a fresh workflow read and receipt can identify an edit.
use super::{CALIBRATE, client, completed, definition, micros};
use milkdrift_control_client::ControlClient;
use milkdrift_control_protocol::{
    ProtocolVersion,
    tasks::{
        ChangeWorkflowRequest, CreateWorkflowRequest, TaskChangeDto, WorkflowReadDto,
        WorkflowReceipt,
    },
};
use milkdrift_evidence::{
    EvidenceResult,
    application::{ensure, required_text},
};
use serde_json::{Value, json};
use std::{
    io::Write,
    time::{Duration, Instant},
};

pub(super) const POPULATION: usize = 16;
const MAX_STREAM_BYTES: usize = 16_384;

struct Observer {
    api: ControlClient,
    stream: reqwest::Response,
    pending: Vec<u8>,
    label: &'static str,
}

impl Observer {
    async fn connect(
        browser: &Value,
        name: &str,
        actor: &str,
        label: &'static str,
    ) -> EvidenceResult<Self> {
        let api = client(browser, name)?;
        let session = api.task_session().await?;
        ensure(
            session.actor_id == actor
                && session.daemon_id == required_text(browser, &[name, "identity"])?,
            "observer session does not match the installation and actor",
        )?;
        let version = ProtocolVersion::CURRENT;
        let stream = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(12))
            .build()?
            .get(format!(
                "{}/v1/workflows/stream",
                required_text(browser, &[name, "url"])?
            ))
            .header("accept", "text/event-stream")
            .header("x-milkdrift-daemon", &session.daemon_id)
            .header(
                "x-milkdrift-protocol",
                format!("{}.{}", version.major, version.minor),
            )
            .bearer_auth(required_text(browser, &[name, "token"])?)
            .send()
            .await?
            .error_for_status()?;
        let mut observer = Self {
            api,
            stream,
            pending: Vec::new(),
            label,
        };
        observer.invalidation().await?;
        Ok(observer)
    }

    async fn invalidation(&mut self) -> EvidenceResult {
        loop {
            if let Some(size) = frame_length(&self.pending) {
                let frame = self.pending.drain(..size).collect::<Vec<_>>();
                require_update(std::str::from_utf8(&frame)?)?;
                return Ok(());
            }
            let chunk = self
                .stream
                .chunk()
                .await?
                .ok_or("invalidation stream closed")?;
            ensure(
                self.pending.len().saturating_add(chunk.len()) <= MAX_STREAM_BYTES,
                "invalidation frame exceeds bound",
            )?;
            self.pending.extend_from_slice(&chunk);
        }
    }

    async fn observe(
        mut self,
        origin: Instant,
        workflow: &str,
        key: &str,
    ) -> EvidenceResult<Display> {
        self.invalidation().await?;
        let invalidation = micros(origin)?;
        let refresh_started = micros(origin)?;
        tokio::task::yield_now().await;
        let read_started = micros(origin)?;
        let page = self.api.workflow(workflow).await?;
        let receipt = self.api.workflow_receipt(key).await?;
        let read_finished = micros(origin)?;
        let refresh_finished = micros(origin)?;
        let pause = page.pause.ok_or("selected workflow was not paused")?;
        ensure(
            receipt.request_id == key
                && receipt.workflow_id == workflow
                && page.id == workflow
                && page.generation == receipt.generation
                && pause.generation == receipt.generation
                && pause.question == question(key),
            "observer failed to select the accepted edit",
        )?;
        let selected = micros(origin)?;
        {
            let mut out = std::io::stdout().lock();
            writeln!(
                out,
                "{} · {} · {} · {} · generation {} · {}",
                self.label, page.title, page.id, key, page.generation, pause.question
            )?;
            out.flush()?;
        }
        let rendered = micros(origin)?;
        Ok(Display {
            receipt,
            observed_generation: page.generation,
            invalidation,
            refresh_started,
            queue: read_started
                .checked_sub(refresh_started)
                .ok_or("refresh moved backwards")?,
            read: read_finished
                .checked_sub(read_started)
                .ok_or("read moved backwards")?,
            refresh_finished,
            selected,
            rendered,
        })
    }
}

fn frame_length(bytes: &[u8]) -> Option<usize> {
    bytes.iter().enumerate().find_map(|(index, byte)| {
        if *byte != b'\n' {
            return None;
        }
        let end = index.checked_add(1)?;
        let line = bytes.get(..end)?;
        (line.ends_with(b"\n\n") || line.ends_with(b"\r\n\r\n")).then_some(end)
    })
}

fn require_update(frame: &str) -> EvidenceResult {
    let mut event = None;
    let mut cursor = None;
    let mut data = None;
    for line in frame.lines().filter(|line| !line.is_empty()) {
        let (key, value) = line.split_once(':').ok_or("invalid workflow event line")?;
        let field = match key {
            "event" => &mut event,
            "id" => &mut cursor,
            "data" => &mut data,
            _ => return Err("unexpected workflow stream field".into()),
        };
        ensure(
            field.replace(value.trim_start()).is_none(),
            "repeated workflow event field",
        )?;
    }
    ensure(
        event == Some("workflow_changed")
            && cursor.is_some_and(|id| !id.is_empty())
            && data == Some("{}"),
        "workflow stream refused or required resynchronization",
    )
}

struct Display {
    receipt: WorkflowReceipt,
    observed_generation: u64,
    invalidation: u64,
    refresh_started: u64,
    queue: u64,
    read: u64,
    refresh_finished: u64,
    selected: u64,
    rendered: u64,
}

struct Edit {
    receipt: WorkflowReceipt,
    sent: u64,
    returned: u64,
    direct_read: u64,
}

pub(super) fn question(key: &str) -> String {
    format!("Was this edit visible on both clients? {key}")
}

pub(super) fn pause_request(generation: u64, key: &str) -> ChangeWorkflowRequest {
    ChangeWorkflowRequest {
        request_id: key.into(),
        expected_generation: generation,
        changes: vec![TaskChangeDto::Wait {
            question: question(key),
        }],
    }
}

pub(super) fn check_pause(
    target: &WorkflowReadDto,
    request: &ChangeWorkflowRequest,
    receipt: &WorkflowReceipt,
    direct: &WorkflowReadDto,
) -> EvidenceResult {
    ensure(
        receipt.request_id == request.request_id
            && receipt.workflow_id == target.id
            && target.generation.checked_add(1) == Some(receipt.generation)
            && direct.id == target.id
            && direct.generation == receipt.generation
            && direct.pause.as_ref().is_some_and(|pause| {
                pause.generation == receipt.generation
                    && pause.question == question(&request.request_id)
            }),
        "control read lost the accepted edit",
    )
}

async fn pause(
    owner: &ControlClient,
    target: &WorkflowReadDto,
    key: &str,
    origin: Instant,
) -> EvidenceResult<Edit> {
    let request = pause_request(target.generation, key);
    let sent = micros(origin)?;
    let receipt = owner.change_workflow(&target.id, &request).await?;
    let returned = micros(origin)?;
    let begin = Instant::now();
    let direct = owner.workflow(&target.id).await?;
    let direct_read = micros(begin)?;
    check_pause(target, &request, &receipt, &direct)?;
    Ok(Edit {
        receipt,
        sent,
        returned,
        direct_read,
    })
}

impl Edit {
    fn elapsed(&self) -> EvidenceResult<u64> {
        self.returned
            .checked_sub(self.sent)
            .ok_or_else(|| "reply precedes submission".into())
    }

    fn observation(
        &self,
        installation: &str,
        actor: &str,
        fixture: &str,
        display: Display,
    ) -> EvidenceResult<Value> {
        ensure(
            self.receipt == display.receipt,
            "observers did not retrieve the same receipt",
        )?;
        // Only the request and its reply bracket acceptance. Both clients
        // record the midpoint and round the uncertainty outwards by 1 µs.
        let half = self.elapsed()? / 2;
        let midpoint = self
            .sent
            .checked_add(half)
            .ok_or("acceptance time overflow")?;
        ensure(
            midpoint <= display.invalidation,
            "invalidation arrived before the acceptance estimate",
        )?;
        Ok(json!({
            "installation":installation,"fixture":fixture,"workflow":self.receipt.workflow_id,"actor":actor,
            "request_id":self.receipt.request_id,"generation":self.receipt.generation,
            "observed_generation":display.observed_generation,"clock":"monotonic_us",
            "setup_us":self.sent,"submit_to_acceptance_us":half,"accepted_us":midpoint,
            "alignment_error_us":half.checked_add(1).ok_or("alignment bound overflow")?,
            "direct_read_us":self.direct_read,"invalidation_us":display.invalidation,
            "refresh_started_us":display.refresh_started,"queue_us":display.queue,"read_us":display.read,
            "refresh_finished_us":display.refresh_finished,"selected_us":display.selected,"rendered_us":display.rendered
        }))
    }
}

pub(super) async fn prepare(
    browser: &Value,
    name: &str,
    condition: &str,
    count: usize,
) -> EvidenceResult<(ControlClient, String, WorkflowReadDto)> {
    let owner = client(browser, name)?;
    let session = owner.task_session().await?;
    ensure(
        owner.workflows("", None, 1).await?.items.is_empty(),
        "comparison store already in use",
    )?;
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| "missing fixture entropy")?;
    let fixture = format!("{condition}-{}", u128::from_le_bytes(random));
    let calibration = definition(&session, CALIBRATE, "Reference clock", json!({}), &[])?;
    let create = |index: usize| -> EvidenceResult<CreateWorkflowRequest> {
        Ok(serde_json::from_value(json!({
            "request_id":format!("{fixture}-create-{index}"),"title":format!("Delivery probe {index}"),
            "description":"One local reference clock and one guarded pause.",
            "tasks":[{"alias":"reference","definition":calibration}],"inputs":{},
            "finish_when_settled":false,"limits":null
        }))?)
    };
    for index in 0..count {
        let receipt = owner.create_workflow(&create(index)?).await?;
        completed(&owner, &receipt, 1).await?;
    }
    let page = owner.workflows("", None, 100).await?;
    ensure(
        page.items.len() == count && page.next_cursor.is_none(),
        "unexpected comparison population",
    )?;
    let receipt = owner.create_workflow(&create(count)?).await?;
    let target = completed(&owner, &receipt, 1).await?;
    Ok((owner, fixture, target))
}

pub(crate) async fn run(
    browser: &Value,
    name: &str,
    condition: &str,
    count: usize,
) -> EvidenceResult<[Value; 2]> {
    let (owner, fixture, target) = prepare(browser, name, condition, count).await?;
    let session = owner.task_session().await?;
    let key = format!("{fixture}-pause");
    let origin = Instant::now();
    let actor = &session.actor_id;
    let (a, b) = tokio::try_join!(
        Observer::connect(browser, name, actor, "first"),
        Observer::connect(browser, name, actor, "second")
    )?;
    let (edit, first, second) = tokio::try_join!(
        pause(&owner, &target, &key, origin),
        a.observe(origin, &target.id, &key),
        b.observe(origin, &target.id, &key)
    )?;
    let row = |display| edit.observation(&session.daemon_id, actor, &fixture, display);
    Ok([row(first)?, row(second)?])
}

pub(super) async fn capture(browser: &Value) -> EvidenceResult<[Value; 2]> {
    let [a, b] = run(browser, "b", "fresh", 0).await?;
    let [c, d] = run(browser, "c", "populated", POPULATION).await?;
    Ok([
        json!({"client_id":"rust-terminal-first","fresh":a,"populated":c}),
        json!({"client_id":"rust-terminal-second","fresh":b,"populated":d}),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acceptance_interval_covers_the_request_and_refuses_a_same_generation_different_edit()
    -> EvidenceResult {
        let edit = Edit {
            receipt: WorkflowReceipt {
                renewal: None,
                request_id: "pause".into(),
                workflow_id: "probe".into(),
                generation: 4,
                aliases: Default::default(),
            },
            sent: 100,
            returned: 111,
            direct_read: 2,
        };
        let display = || Display {
            receipt: edit.receipt.clone(),
            observed_generation: 4,
            invalidation: 200,
            refresh_started: 203,
            queue: 1,
            read: 7,
            refresh_finished: 212,
            selected: 216,
            rendered: 220,
        };
        let row = |display| edit.observation("host:probe", "reader", "fresh-sample", display);
        let result = row(display())?;
        assert_eq!(result.get("accepted_us"), Some(&json!(105)));
        assert_eq!(result.get("alignment_error_us"), Some(&json!(6)));
        let mut mixed = display();
        mixed.receipt.request_id = "other".into();
        assert!(row(mixed).is_err());
        let mut stale = display();
        stale.invalidation = 98;
        assert!(row(stale).is_err());
        Ok(())
    }

    #[test]
    fn stream_requires_a_complete_update_and_refuses_gaps_and_revocation() -> EvidenceResult {
        let event = "event: workflow_changed\nid: cursor\ndata: {}\n\n";
        assert_eq!(frame_length(event.trim_end().as_bytes()), None);
        assert_eq!(frame_length(event.repeat(2).as_bytes()), Some(event.len()));
        for frame in [event.to_owned(), event.replace('\n', "\r\n")] {
            assert_eq!(frame_length(frame.as_bytes()), Some(frame.len()));
            require_update(&frame)?;
        }
        for kind in ["resync_required", "forbidden", "", "unknown"] {
            assert!(require_update(&event.replace("workflow_changed", kind)).is_err());
        }
        assert!(require_update(&event.replace("id: cursor\n", "")).is_err());
        assert!(require_update(&event.replace("data: {}", "data: {}\ndata: {}")).is_err());
        Ok(())
    }
}
