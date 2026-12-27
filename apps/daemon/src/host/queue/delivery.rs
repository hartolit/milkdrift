//! Correlate an HTTP response with its one owner turn. Keep a single fixed-size
//! sample until the waiter and operation finish, even if the client disconnects.
//! Only the daemon's own sequence crosses the diagnostic boundary.

use milkdrift_runtime::WorkflowTasks;
use std::{
    cell::Cell,
    io::{self, Write},
    sync::{
        Arc, LazyLock, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Instant,
};

static START: LazyLock<Instant> = LazyLock::new(Instant::now);
static NEXT: AtomicU64 = AtomicU64::new(1);
static OPTED_IN: LazyLock<bool> =
    LazyLock::new(|| std::env::var("RUST_LOG").is_ok_and(|filter| requested(&filter)));

// A general debug filter must not start disclosing a cross-request counter.
fn requested(filter: &str) -> bool {
    filter
        .split(',')
        .any(|entry| entry.trim() == "milkdrift_delivery=debug")
}

fn micros() -> u64 {
    u64::try_from(START.elapsed().as_micros()).unwrap_or(u64::MAX)
}

#[derive(Clone, Copy, Default)]
struct Counts {
    tasks: u64,
    task_bytes: u64,
    artifacts: u64,
    artifact_bytes: u64,
    invalid: bool,
}

#[derive(Clone, Copy, Default)]
struct Turn {
    enqueued_us: u64,
    dequeued_us: u64,
    completed_us: u64,
    counts: Counts,
}

pub(crate) struct Observation {
    id: u64,
    turn: OnceLock<Turn>,
    multiple: AtomicBool,
}

tokio::task_local! {
    static REQUEST: Arc<Observation>;
    static READS: Cell<Counts>;
}

pub(crate) async fn measure<T>(work: impl Future<Output = T>) -> (T, Option<Arc<Observation>>) {
    if !tracing::enabled!(target: "milkdrift_delivery", tracing::Level::DEBUG) || !*OPTED_IN {
        return (work.await, None);
    }
    observed(work).await
}

async fn observed<T>(work: impl Future<Output = T>) -> (T, Option<Arc<Observation>>) {
    if let Ok(id) = NEXT.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
    {
        let trace = Arc::new(Observation {
            id,
            turn: OnceLock::new(),
            multiple: AtomicBool::new(false),
        });
        return (REQUEST.scope(trace.clone(), work).await, Some(trace));
    }
    (work.await, None)
}

impl Observation {
    pub(crate) fn report(&self, operation: &'static str, status: u16) -> u64 {
        let response_us = micros();
        let turn = self.turn.get().copied().unwrap_or_default();
        let valid = self.turn.get().is_some()
            && !self.multiple.load(Ordering::Relaxed)
            && !turn.counts.invalid
            && response_us < u64::MAX
            && turn.enqueued_us <= turn.dequeued_us
            && turn.dequeued_us <= turn.completed_us
            && turn.completed_us <= response_us;
        tracing::debug!(target: "milkdrift_delivery",
            id = self.id, operation, status, valid, response_us,
            enqueued_us = turn.enqueued_us, dequeued_us = turn.dequeued_us,
            completed_us = turn.completed_us, tasks = turn.counts.tasks,
            task_bytes = turn.counts.task_bytes, artifacts = turn.counts.artifacts,
            artifact_bytes = turn.counts.artifact_bytes,
        );
        self.id
    }
}

pub(super) struct Queued {
    trace: Arc<Observation>,
    enqueued_us: u64,
}

pub(super) fn queued() -> Option<Queued> {
    REQUEST
        .try_with(|trace| Queued {
            trace: trace.clone(),
            enqueued_us: micros(),
        })
        .ok()
}

pub(super) fn serve<T>(observation: Option<Queued>, work: impl FnOnce() -> T) -> T {
    let Some(Queued { trace, enqueued_us }) = observation else {
        return work();
    };
    let dequeued_us = micros();
    let (result, counts) = READS.sync_scope(Cell::new(Counts::default()), || {
        (work(), READS.with(Cell::get))
    });
    let turn = Turn {
        enqueued_us,
        dequeued_us,
        completed_us: micros(),
        counts,
    };
    // Peer reconciliation can use more than one dispatch for a single call.
    // Never present a partial sample as the cost of the whole call.
    if trace.turn.set(turn).is_err() {
        trace.multiple.store(true, Ordering::Relaxed);
    }
    result
}

// Count the compact JSON size of each decoded task. No row bytes or
// identifiers leave the owner, and counting needs no extra row buffer.
impl Write for Counts {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.task_bytes = self
            .task_bytes
            .checked_add(u64::try_from(bytes.len()).map_err(io::Error::other)?)
            .ok_or_else(|| io::Error::other("task measure overflow"))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(in crate::host) fn tasks(rows: &WorkflowTasks) {
    if let Ok(mut counts) = READS.try_with(Cell::get) {
        for task in rows.values() {
            counts.tasks += 1;
            if serde_json::to_writer(&mut counts, task).is_err() {
                counts.invalid = true;
            }
        }
        READS.with(|cell| cell.set(counts));
    }
}

// Include only bytes read by the text loader, excluding permission probes
// and any separators inserted between publications.
pub(in crate::host) fn artifact_chunk(first: bool, bytes: usize) {
    if let Ok(mut counts) = READS.try_with(Cell::get) {
        counts.artifacts += u64::from(first);
        match u64::try_from(bytes)
            .ok()
            .and_then(|n| counts.artifact_bytes.checked_add(n))
        {
            Some(total) => counts.artifact_bytes = total,
            None => counts.invalid = true,
        }
        READS.with(|cell| cell.set(counts));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::io::{Read, Seek};

    #[test]
    fn delivery_requires_an_explicit_target_even_under_general_debug_logging() {
        for filter in [
            "debug",
            "trace",
            "not_milkdrift_delivery=debug",
            "milkdrift_delivery=info",
            "debug,milkdrift_delivery_extra=debug",
        ] {
            assert!(!requested(filter));
        }
        assert!(requested("off,milkdrift_delivery=debug"));
    }

    #[test]
    fn a_sample_follows_the_owner_turn_without_recording_its_payload()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut file = tempfile::tempfile()?;
        let subscriber = tracing_subscriber::fmt()
            .with_env_filter("off,milkdrift_delivery=debug")
            .with_writer(file.try_clone()?)
            .json()
            .finish();
        let runtime = tokio::runtime::Builder::new_current_thread().build()?;
        let ids = tracing::subscriber::with_default(subscriber, || {
            runtime.block_on(async {
                let mut ids = Vec::new();
                for turns in 0..=2 {
                    let (result, trace) = observed(async {
                        for _ in 0..turns {
                            let observation = queued();
                            std::thread::spawn(move || {
                                serve(observation, || {
                                    artifact_chunk(true, 4096);
                                    artifact_chunk(false, 70);
                                });
                                artifact_chunk(true, 33);
                            })
                            .join()
                            .map_err(|_| "owner failed")?;
                        }
                        Ok::<_, &'static str>("secret payload")
                    })
                    .await;
                    assert_eq!(result?, "secret payload");
                    ids.push(trace.ok_or("no trace")?.report("search", 200));
                }
                Ok::<_, &'static str>(ids)
            })
        })?;
        assert!(ids.windows(2).all(|pair| pair.first() < pair.last()));
        file.rewind()?;
        let mut log = String::new();
        file.read_to_string(&mut log)?;
        assert!(!log.contains("secret payload"));
        assert_eq!(log.lines().count(), 3);
        for (index, (line, id)) in log.lines().zip(ids).enumerate() {
            let event: Value = serde_json::from_str(line)?;
            assert_eq!(
                event.get("target").and_then(Value::as_str),
                Some("milkdrift_delivery")
            );
            let fields = event.get("fields").ok_or("missing fields")?;
            assert_eq!(fields.get("id").and_then(Value::as_u64), Some(id));
            assert_eq!(
                fields.get("valid").and_then(Value::as_bool),
                Some(index == 1)
            );
            if index == 1 {
                assert_eq!(fields.get("artifacts").and_then(Value::as_u64), Some(1));
                assert_eq!(
                    fields.get("artifact_bytes").and_then(Value::as_u64),
                    Some(4166)
                );
            }
        }
        Ok(())
    }
}
