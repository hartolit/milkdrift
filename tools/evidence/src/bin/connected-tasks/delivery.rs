//! Match public HTTP observations to the daemon's opt-in monotonic intervals.
//! Persist only validated numeric samples and a finite set of route labels.
use milkdrift_control_protocol::{
    MAX_DOCUMENT_BYTES, ProtocolVersion, ResponseEnvelope, decode_json,
};
use milkdrift_evidence::{
    EvidenceResult,
    application::{OwnedChild, ensure, write_private},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const MAX_LOG: u64 = 16 * 1024 * 1024;
const MAX_LINE: u64 = 4096;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Row {
    pub(crate) id: u64,
    pub(crate) operation: String,
    pub(crate) valid: bool,
    pub(crate) enqueued_us: u64,
    pub(crate) dequeued_us: u64,
    pub(crate) completed_us: u64,
    pub(crate) response_us: u64,
    pub(crate) tasks: u64,
    pub(crate) task_bytes: u64,
    pub(crate) artifacts: u64,
    pub(crate) artifact_bytes: u64,
    pub(crate) status: u64,
}

impl Row {
    pub(super) fn check(&self) -> EvidenceResult {
        ensure(
            self.id > 0
                && matches!(
                    self.operation.as_str(),
                    "session"
                        | "list"
                        | "search"
                        | "workflow"
                        | "task"
                        | "result"
                        | "content"
                        | "create"
                        | "stop"
                        | "change"
                        | "stream"
                        | "receipt"
                        | "verify"
                        | "preview"
                        | "upload"
                ),
            "unrecognized delivery sample",
        )?;
        ensure(
            !self.valid
                || (self.enqueued_us <= self.dequeued_us
                    && self.dequeued_us <= self.completed_us
                    && self.completed_us <= self.response_us),
            "delivery timing reversed",
        )
    }
}

#[derive(Deserialize)]
struct Message {
    target: String,
    level: String,
    fields: Row,
}

fn record(input: impl Read, mut output: impl Write) -> EvidenceResult {
    let mut pipe = BufReader::new(input);
    let mut total = 0u64;
    let mut line = Vec::new();
    loop {
        line.clear();
        let size = (&mut pipe).take(MAX_LINE).read_until(b'\n', &mut line)?;
        if size == 0 {
            return ensure(total > 0, "daemon emitted no delivery events");
        }
        ensure(line.ends_with(b"\n"), "oversized or partial daemon event")?;
        let message: Message = serde_json::from_slice(&line)?;
        ensure(
            message.target == "milkdrift_delivery" && message.level == "DEBUG",
            "unexpected diagnostic stream",
        )?;
        message.fields.check()?;
        let mut bytes = serde_json::to_vec(&message.fields)?;
        bytes.push(b'\n');
        total += u64::try_from(bytes.len())?;
        ensure(total <= MAX_LOG, "delivery trace reached its byte limit")?;
        output.write_all(&bytes)?;
    }
}

pub(super) struct Capture {
    file: PathBuf,
    reader: Option<JoinHandle<Result<(), String>>>,
}

// Normally reaping the daemon closes its only writer. A failed kill or
// another open writer must not keep the fixture from reporting failure.
fn join_reader(reader: JoinHandle<Result<(), String>>, deadline: Instant) -> EvidenceResult {
    while !reader.is_finished() {
        let left = deadline.saturating_duration_since(Instant::now());
        ensure(!left.is_zero(), "delivery reader shutdown unconfirmed")?;
        thread::sleep(left.min(Duration::from_millis(5)));
    }
    reader.join().map_err(|_| "delivery reader panicked")??;
    Ok(())
}

impl Capture {
    pub(super) fn new(root: &Path, name: &str) -> EvidenceResult<Self> {
        Ok(Self {
            file: write_private(&root.join(format!("delivery-{name}.jsonl")), b"")?,
            reader: None,
        })
    }

    pub(super) fn spawn(&mut self, command: &mut Command) -> EvidenceResult<OwnedChild> {
        let file = OpenOptions::new().append(true).open(&self.file)?;
        let mut child = OwnedChild::spawn_daemon(
            command
                .env("RUST_LOG", "off,milkdrift_delivery=debug")
                .stdout(Stdio::piped()),
        )?;
        let pipe = child.take_stdout().ok_or("missing delivery pipe")?;
        self.reader = Some(
            thread::Builder::new()
                .name("delivery-events".into())
                .spawn(move || record(pipe, file).map_err(|error| error.to_string()))?,
        );
        Ok(child)
    }

    pub(super) fn finish(mut self) -> EvidenceResult {
        self.drain()
    }

    fn drain(&mut self) -> EvidenceResult {
        let reader = self.reader.take().ok_or("delivery capture did not start")?;
        join_reader(reader, Instant::now() + Duration::from_secs(2))
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if self.reader.is_some()
            && let Err(error) = self.drain()
        {
            #[expect(
                clippy::print_stderr,
                reason = "An early fixture exit cannot return the reader failure to its caller."
            )]
            {
                eprintln!("delivery capture cleanup failed: {error}");
            }
        }
    }
}

pub(crate) fn read(root: &Path, name: &str) -> EvidenceResult<BTreeMap<u64, Row>> {
    let mut bytes = Vec::new();
    File::open(root.join(format!("delivery-{name}.jsonl")))?
        .take(MAX_LOG + 1)
        .read_to_end(&mut bytes)?;
    ensure(
        u64::try_from(bytes.len())? <= MAX_LOG,
        "oversized delivery trace",
    )?;
    let mut rows = BTreeMap::new();
    for line in bytes.split_inclusive(|byte| *byte == b'\n') {
        // A live writer can still be appending the last line.
        if line.ends_with(b"\n") {
            let item: Row = serde_json::from_slice(line)?;
            item.check()?;
            ensure(
                rows.insert(item.id, item).is_none(),
                "duplicate delivery ID",
            )?;
        }
    }
    Ok(rows)
}

// The product client deliberately hides diagnostic headers. Use the same
// protocol, exact identity and bounded JSON reader on these measured requests.
pub(crate) struct Client {
    http: reqwest::Client,
    endpoint: url::Url,
    credential: String,
    identity: String,
}

impl Client {
    pub(crate) fn new(endpoint: &str, credential: &str, identity: &str) -> EvidenceResult<Self> {
        let endpoint = url::Url::parse(endpoint)?;
        ensure(
            endpoint.host_str() == Some("127.0.0.1")
                && endpoint.scheme() == "http"
                && endpoint.username().is_empty()
                && endpoint.password().is_none(),
            "delivery measurements require the private loopback fixture",
        )?;
        Ok(Self {
            http: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(10))
                .build()?,
            endpoint,
            credential: credential.to_owned(),
            identity: identity.to_owned(),
        })
    }

    fn url(&self, path: &str) -> EvidenceResult<url::Url> {
        let url = self.endpoint.join(path)?;
        ensure(
            url.origin() == self.endpoint.origin() && url.path().starts_with("/v1/"),
            "invalid delivery observation route",
        )?;
        Ok(url)
    }

    pub(crate) async fn get<T: DeserializeOwned>(&self, path: &str) -> EvidenceResult<(u64, T)> {
        self.send(self.http.get(self.url(path)?)).await
    }

    pub(crate) async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        body: &impl Serialize,
    ) -> EvidenceResult<(u64, T)> {
        self.send(self.http.post(self.url(path)?).json(body)).await
    }

    async fn send<T: DeserializeOwned>(
        &self,
        request: reqwest::RequestBuilder,
    ) -> EvidenceResult<(u64, T)> {
        let protocol = ProtocolVersion::CURRENT;
        let mut response = request
            .bearer_auth(&self.credential)
            .header("accept", "application/json")
            .header(
                "x-milkdrift-protocol",
                format!("{}.{}", protocol.major, protocol.minor),
            )
            .header("x-milkdrift-daemon", &self.identity)
            .send()
            .await
            .map_err(reqwest::Error::without_url)?;
        let id = response
            .headers()
            .get("x-milkdrift-delivery")
            .ok_or("missing daemon delivery ID")?
            .to_str()?
            .parse::<u64>()?;
        ensure(id > 0, "invalid daemon delivery ID")?;
        if !response.status().is_success() {
            return Err(format!("delivery {id} returned {}", response.status()).into());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(reqwest::Error::without_url)?
        {
            ensure(
                bytes.len().saturating_add(chunk.len()) <= MAX_DOCUMENT_BYTES,
                "oversized control response",
            )?;
            bytes.extend_from_slice(&chunk);
        }
        let reply: ResponseEnvelope<T> = decode_json(&bytes)?;
        reply.protocol.negotiate()?;
        Ok((id, reply.value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn delivery_shutdown_reports_a_pipe_that_stays_open() -> EvidenceResult {
        let (input, writer) = std::io::pipe()?;
        let (done, completion) = std::sync::mpsc::sync_channel(1);
        let (release, held) = std::sync::mpsc::sync_channel(1);
        let holder = thread::spawn(move || {
            let result = held.recv_timeout(Duration::from_secs(2));
            drop(writer);
            result
        });
        let reader = thread::spawn(move || {
            let result = record(input, std::io::sink()).map_err(|error| error.to_string());
            done.send(result.clone())
                .map_err(|error| error.to_string())?;
            result
        });
        let result = join_reader(reader, Instant::now() + Duration::from_millis(25));
        let released = release.send(());
        holder.join().map_err(|_| "pipe holder panicked")??;
        released?;
        let ended = completion.recv_timeout(Duration::from_secs(2))?;
        assert!(matches!(result, Err(error) if error.to_string().contains("shutdown unconfirmed")));
        assert!(matches!(ended, Err(error) if error.contains("no delivery events")));
        Ok(())
    }

    #[test]
    fn only_bounded_correlated_events_can_reach_the_report() -> EvidenceResult {
        let mut fields = json!({"operation":"search","id":1,"valid":true,"enqueued_us":10,
            "dequeued_us":12,"completed_us":14,"response_us":16,"tasks":2,"task_bytes":72,
            "artifacts":1,"artifact_bytes":64,"status":200});
        let encode = |value: &serde_json::Value| {
            format!(
                "{}\n",
                json!({
                    "target":"milkdrift_delivery","level":"DEBUG","fields":value,"span":"omit"
                })
            )
        };
        let mut clean = Vec::new();
        record(encode(&fields).as_bytes(), &mut clean)?;
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&clean)?, fields);
        let root = tempfile::tempdir()?;
        let path = root.path().join("delivery-b.jsonl");
        std::fs::write(&path, clean.repeat(2))?;
        assert!(read(root.path(), "b").is_err());
        for (key, value) in [
            ("id", json!(0)),
            ("operation", json!("private content")),
            ("dequeued_us", json!(8)),
            ("secret", json!("omit")),
        ] {
            let old = fields.clone();
            *fields
                .as_object_mut()
                .ok_or("fields")?
                .entry(key)
                .or_insert(json!(null)) = value;
            let mut out = Vec::new();
            assert!(record(encode(&fields).as_bytes(), &mut out).is_err());
            assert!(out.is_empty());
            fields = old;
        }
        Ok(())
    }
}
