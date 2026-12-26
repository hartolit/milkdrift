//! Read only the numeric cost events from the measured daemon. Each restart
//! drains its own pipe before the next process can report a turn. Never save
//! the original log lines, spans or request fields.
use milkdrift_evidence::{
    EvidenceResult,
    application::{OwnedChild, ensure, write_private},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read},
    path::Path,
    process::{Command, Stdio},
    sync::{Arc, Mutex, MutexGuard},
    thread::{self, JoinHandle},
};

const MAX_EVENTS: usize = 262_144;
const MAX_LINE: u64 = 4096;

#[derive(Deserialize)]
struct Message {
    target: String,
    level: String,
    fields: Event,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Event {
    Wake {
        reason: Reason,
    },
    Turn,
    Selection {
        deadline: bool,
        rows: u64,
        bytes: u64,
        max_rows: u64,
        max_bytes: u64,
    },
    Commit {
        generation: u64,
        read_bytes: u64,
        written_bytes: u64,
        task_rows: u64,
        task_bytes: u64,
        expired: bool,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Reason {
    Pulse,
    Timeout,
    Disconnect,
}

#[derive(Default)]
struct Events(Mutex<Vec<Event>>);
impl Events {
    fn lock(&self) -> EvidenceResult<MutexGuard<'_, Vec<Event>>> {
        self.0
            .lock()
            .map_err(|_| "measurement reader lock failed".into())
    }

    fn read(&self, pipe: impl Read) -> EvidenceResult {
        let mut reader = BufReader::new(pipe);
        let mut line = Vec::new();
        loop {
            line.clear();
            if reader
                .by_ref()
                .take(MAX_LINE)
                .read_until(b'\n', &mut line)?
                == 0
            {
                return Ok(());
            }
            ensure(
                line.last() == Some(&b'\n'),
                "cost record truncated or oversized",
            )?;
            let frame: Message = serde_json::from_slice(&line)?;
            ensure(
                frame.target == "milkdrift::workflow_cost" && frame.level == "DEBUG",
                "unexpected diagnostic in cost stream",
            )?;
            if let Event::Selection {
                rows,
                bytes,
                max_rows,
                max_bytes,
                ..
            } = &frame.fields
            {
                ensure(
                    *max_rows > 0 && *max_bytes > 0 && rows <= max_rows && bytes <= max_bytes,
                    "selection exceeded its declared turn allowance",
                )?;
            }
            let mut events = self.lock()?;
            ensure(
                events.len() < MAX_EVENTS,
                "growth cost trace exceeded its bound",
            )?;
            events.push(frame.fields);
        }
    }
}

#[derive(Default)]
pub(crate) struct Capture {
    events: Arc<Events>,
    reader: Option<JoinHandle<Result<(), String>>>,
    starts: Vec<usize>,
    prior: usize,
}

impl Capture {
    pub(crate) fn spawn(&mut self, command: &mut Command) -> EvidenceResult<OwnedChild> {
        self.drain()?;
        ensure(self.starts.len() < 256, "too many measured daemon restarts")?;
        self.starts.push(self.position()?);
        let mut child = OwnedChild::spawn_daemon(
            command
                .env("RUST_LOG", "off,milkdrift::workflow_cost=debug")
                .stdout(Stdio::piped()),
        )?;
        let pipe = child.take_stdout().ok_or("missing measurement pipe")?;
        let events = Arc::clone(&self.events);
        self.reader = Some(
            thread::Builder::new()
                .name("growth-events".into())
                .spawn(move || events.read(pipe).map_err(|error| error.to_string()))?,
        );
        Ok(child)
    }

    fn drain(&mut self) -> EvidenceResult {
        if let Some(reader) = self.reader.take() {
            reader.join().map_err(|_| "cost reader panicked")??;
            let count = self.position()?;
            ensure(
                self.starts.last().is_some_and(|start| *start < count),
                "daemon emitted no cost records",
            )?;
        }
        Ok(())
    }

    pub(super) fn position(&self) -> EvidenceResult<usize> {
        Ok(self.events.lock()?.len())
    }

    pub(super) fn idle(&self, prior: usize) -> EvidenceResult<Value> {
        let events = self.events.lock()?;
        let batch = events.get(prior..).ok_or("lost start of idle interval")?;
        let idle = Summary::new(batch);
        // Host health maintenance still has its own timer. A safety turn
        // can fall in the interval, but cannot continuously select work.
        ensure(
            idle.commits == 0 && idle.turns <= 2 && idle.selections <= 2,
            "a parked workflow kept making progress or polling",
        )?;
        Ok(serde_json::to_value(idle)?)
    }

    pub(super) fn checkpoint(&mut self, expected_expirations: u64) -> EvidenceResult<Value> {
        self.drain()?;
        let events = self.events.lock()?;
        let batch = events.get(self.prior..).ok_or("lost cost checkpoint")?;
        let summary = Summary::new(batch);
        ensure(
            u64::try_from(summary.expirations)? == expected_expirations
                && (expected_expirations == 0 || summary.commits == summary.expirations),
            "expiry events and durable workflow changes disagree",
        )?;
        ensure(
            summary.commits > 0 && summary.turns > 0 && summary.written_bytes_max > 0,
            "missing workflow transitions or traffic in measured interval",
        )?;
        let result = json!({"first":self.prior,"end":events.len(),"summary":summary});
        self.prior = events.len();
        Ok(result)
    }

    pub(crate) fn save(mut self, root: &Path) -> EvidenceResult {
        self.drain()?;
        let events = self.events.lock()?;
        let totals = Summary::new(&events);
        ensure(
            totals.selections > 0
                && totals.rows_max > 0
                && totals.commits > 0
                && totals.wakeups > 0,
            "incomplete cost sample",
        )?;
        #[derive(Serialize)]
        struct Report<'a> {
            starts: &'a [usize],
            totals: Summary,
            events: &'a [Event],
        }
        let report = Report {
            starts: &self.starts,
            totals,
            events: &events,
        };
        write_private(
            &root.join("workflow-cost.json"),
            &serde_json::to_vec(&report)?,
        )?;
        Ok(())
    }
}

#[derive(Default, Serialize)]
struct Summary {
    wakeups: usize,
    timeouts: usize,
    turns: usize,
    selections: usize,
    rows_max: u64,
    selection_bytes_max: u64,
    commits: usize,
    changed_rows_max: u64,
    read_bytes_max: u64,
    written_bytes_max: u64,
    expirations: usize,
}

impl Summary {
    fn new(batch: &[Event]) -> Self {
        let mut cost = Self::default();
        for event in batch {
            match event {
                Event::Wake { reason } => {
                    cost.wakeups += 1;
                    cost.timeouts += usize::from(matches!(reason, Reason::Timeout));
                }
                Event::Turn => cost.turns += 1,
                Event::Selection { rows, bytes, .. } => {
                    cost.selections += 1;
                    cost.rows_max = cost.rows_max.max(*rows);
                    cost.selection_bytes_max = cost.selection_bytes_max.max(*bytes);
                }
                Event::Commit {
                    task_rows,
                    read_bytes,
                    written_bytes,
                    expired,
                    ..
                } => {
                    cost.commits += 1;
                    cost.changed_rows_max = cost.changed_rows_max.max(*task_rows);
                    cost.read_bytes_max = cost.read_bytes_max.max(*read_bytes);
                    cost.written_bytes_max = cost.written_bytes_max.max(*written_bytes);
                    cost.expirations += usize::from(*expired);
                }
            }
        }
        cost
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trace_requires_complete_records_within_the_original_budget() -> EvidenceResult {
        let frame = concat!(
            r#"{"target":"milkdrift::workflow_cost","level":"DEBUG","fields":{"kind":"selection","deadline":false,"rows":5,"max_rows":5,"bytes":42,"max_bytes":42}}"#,
            "\n"
        );
        let trace = Events::default();
        trace.read(frame.as_bytes())?;
        for bad in [
            frame.trim_end().to_owned(),
            frame.replace("max_rows\":5", "max_rows\":4"),
            frame.replace("max_bytes\":42", "max_bytes\":41"),
            frame.replace("selection", "commit_overflow"),
            "x".repeat(4096),
        ] {
            assert!(trace.read(bad.as_bytes()).is_err());
        }
        let cost = Summary::new(trace.lock()?.as_slice());
        assert_eq!(
            (cost.selections, cost.rows_max, cost.selection_bytes_max),
            (1, 5, 42)
        );
        Ok(())
    }
}
