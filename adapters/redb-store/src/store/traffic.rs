//! Count successful redb file transfers between workflow commits. Each
//! interval includes selection, concurrent reads and other store activity.
//! Cache hits, file resizing, sync calls and separate artifacts contribute
//! no bytes. The operating system may cache these transfers too.

use milkdrift_persistence::WorkflowSnapshot;
use redb::{Database, DatabaseError, StorageBackend, backends::FileBackend};
use std::{
    fs::OpenOptions,
    io,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

const TARGET: &str = "milkdrift::workflow_cost";

pub(super) fn create(path: &Path) -> Result<(Database, Option<Arc<Traffic>>), DatabaseError> {
    if !tracing::event_enabled!(target: TARGET, tracing::Level::DEBUG) {
        return Ok((Database::create(path)?, None));
    }

    let traffic = Arc::new(Traffic::default());
    let backend = MeasuredFile::open(path, Arc::clone(&traffic))?;
    let database = Database::builder().create_with_backend(backend)?;
    Ok((database, Some(traffic)))
}

#[derive(Debug)]
struct MeasuredFile {
    file: FileBackend,
    traffic: Arc<Traffic>,
}

impl MeasuredFile {
    fn open(path: &Path, traffic: Arc<Traffic>) -> Result<Self, DatabaseError> {
        // Match redb's Builder::create and leave the exclusive lock to FileBackend.
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        Ok(Self {
            file: FileBackend::new(file)?,
            traffic,
        })
    }
}

impl StorageBackend for MeasuredFile {
    fn len(&self) -> io::Result<u64> {
        self.file.len()
    }

    fn read(&self, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        let data = self.file.read(offset, len)?;
        self.traffic.record(data.len() as u64, 0);
        Ok(data)
    }

    fn write(&self, offset: u64, data: &[u8]) -> io::Result<()> {
        self.file.write(offset, data)?;
        self.traffic.record(0, data.len() as u64);
        Ok(())
    }

    fn set_len(&self, len: u64) -> io::Result<()> {
        self.file.set_len(len)
    }

    fn sync_data(&self, eventual: bool) -> io::Result<()> {
        self.file.sync_data(eventual)
    }
}

#[derive(Debug, Default)]
pub(crate) struct Traffic {
    // Discard transfers during open. An overflow invalidates the entire
    // interval and suppresses further counting until the next sample.
    pending: Mutex<Option<(u64, u64, u64)>>,
    publication: Mutex<()>,
}

impl Traffic {
    pub(super) fn start(&self) {
        *self.pending.lock().unwrap_or_else(PoisonError::into_inner) = Some((0, 0, 0));
    }

    fn record(&self, read: u64, written: u64) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        *pending =
            pending.and_then(|(r, w, n)| Some((r.checked_add(read)?, w.checked_add(written)?, n)));
    }

    // Include online point and page reads even when they hit the cache.
    // Scheduling has a separate bounded selection trace.
    pub(crate) fn tasks(&self, count: usize) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        *pending =
            pending.and_then(|(r, w, n)| Some((r, w, n.checked_add(u64::try_from(count).ok()?)?)));
    }

    pub(crate) fn begin_commit(&self) -> Sample<'_> {
        // redb releases the writer before commit returns. Prevent a second
        // publisher from finishing and draining the first one's bytes.
        Sample {
            traffic: self,
            guard: self
                .publication
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        }
    }
}

pub(crate) struct Sample<'a> {
    traffic: &'a Traffic,
    guard: MutexGuard<'a, ()>,
}

impl Sample<'_> {
    fn take(self) -> Option<(u64, u64, u64)> {
        let bytes = self
            .traffic
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace((0, 0, 0));
        drop(self.guard);
        bytes
    }

    pub(crate) fn finish(
        self,
        snapshot: &WorkflowSnapshot,
        task_rows: u64,
        decision_bytes: u64,
        expired: bool,
    ) {
        let generation = snapshot.generation;
        // Only the opt-in measurement path encodes the two projections
        // individually. Never log the contents or identifiers.
        if let (Some((read_bytes, written_bytes, task_reads)), Ok(document), Ok(index)) = (
            self.take(),
            serde_json::to_vec(&snapshot.document),
            serde_json::to_vec(&snapshot.work_index),
        ) {
            tracing::debug!(
                target: TARGET,
                parent: None,
                kind = "commit",
                generation,
                read_bytes,
                written_bytes,
                task_rows,
                task_reads,
                task_bytes = snapshot.task_bytes,
                document_bytes = document.len() as u64,
                index_bytes = index.len() as u64,
                decision_bytes,
                expired,
            );
        } else {
            tracing::debug!(target: TARGET, parent: None, kind = "commit_overflow", generation);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RedbStore;
    use milkdrift_blueprint::{TaskId, WorkflowId};
    use milkdrift_persistence::{TimestampMillis, WorkflowCommit, WorkflowStore};
    use std::{collections::BTreeMap, fmt};
    use tracing::{Event, Metadata, Subscriber, field::Field, span};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn file_transfers_share_one_interval_and_keep_the_exclusive_lock() -> TestResult {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("measured.redb");
        let traffic = Arc::new(Traffic::default());
        let backend = MeasuredFile::open(&path, Arc::clone(&traffic))?;
        assert!(matches!(
            Database::create(&path),
            Err(DatabaseError::DatabaseAlreadyOpen)
        ));
        backend.write(0, b"before")?;
        traffic.start();
        backend.set_len(64)?;
        backend.write(2, b"four")?;
        backend.sync_data(false)?;
        let sample = traffic.begin_commit();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    assert_eq!(
                        backend.read(0, 6).ok().as_deref(),
                        Some(b"befour".as_slice())
                    )
                });
            }
        });
        assert_eq!(sample.take(), Some((24, 4, 0)));
        drop(backend);
        let readonly = MeasuredFile {
            file: FileBackend::new(std::fs::File::open(&path)?)?,
            traffic: Arc::clone(&traffic),
        };
        assert!(readonly.write(0, b"failed").is_err());
        assert_eq!(readonly.read(2, 4)?, b"four");
        assert_eq!(traffic.begin_commit().take(), Some((4, 0, 0)));
        Ok(())
    }

    type Fields = BTreeMap<&'static str, String>;

    #[derive(Default)]
    struct Events(Mutex<Vec<Fields>>);

    impl Subscriber for Events {
        fn enabled(&self, meta: &Metadata<'_>) -> bool {
            meta.target() == TARGET && *meta.level() == tracing::Level::DEBUG && meta.is_event()
        }

        fn event(&self, event: &Event<'_>) {
            assert!(event.is_root());
            let mut fields = Fields::new();
            event.record(&mut |field: &Field, value: &dyn fmt::Debug| {
                fields.insert(field.name(), format!("{value:?}"));
            });
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(fields);
        }

        fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
            span::Id::from_u64(1)
        }
        fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
        fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
        fn enter(&self, _: &span::Id) {}
        fn exit(&self, _: &span::Id) {}
    }

    #[test]
    fn successful_publications_count_changed_rows_and_flag_overflow() -> TestResult {
        let dir = tempfile::tempdir()?;
        let events = Arc::new(Events::default());
        // Other tests open stores without a subscriber. Register both dispatches so
        // tracing cannot cache the first opening thread's interest for every thread.
        let _quiet = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
        let _subscriber = tracing::subscriber::set_default(Arc::clone(&events));
        let store = RedbStore::open(dir.path())?;
        let traffic = store
            .traffic
            .as_ref()
            .ok_or("missing traffic measurement")?;
        let id = WorkflowId::new("private-workflow")?;
        let mut commit = WorkflowCommit {
            project_id: None,
            project_guard: None,
            method_activation: None,
            released_pins: Default::default(),
            lineage_changes: Default::default(),
            input_bindings: Vec::new(),
            task_rows: [(
                TaskId::new("private-task")?,
                serde_json::json!({"id":"private-task"}),
            )]
            .into(),
            expected_generation: None,
            snapshot: WorkflowSnapshot {
                workflow: id.clone(),
                generation: 1,
                title: "Private title".into(),
                description: String::new(),
                owner_actor: "private-actor".into(),
                updated_at: TimestampMillis::new(1),
                document: serde_json::json!({}),
                activity: Default::default(),
                load: None,
                work_index: None,
                input_heads: Default::default(),
                entered_invocations: Vec::new(),
                managed_executions: Vec::new(),
                open_outputs: Default::default(),
                unentered_output_bytes: 0,
                task_bytes: 0,
                reserved_bytes: 0,
                reserved_receipts: 0,
            },
            command: None,
        };
        commit.snapshot.activity.task_count = 1;
        store.commit_workflow(commit.clone())?;
        let task_bytes = store.workflow(&id)?.ok_or("missing workflow")?.task_bytes;
        store
            .workflow_task(&id, 1, &TaskId::new("private-task")?)?
            .ok_or("missing task")?;
        assert!(task_bytes > 0);
        assert!(store.commit_workflow(commit.clone()).is_err());
        // The second publication repeats the same addressed row, so it
        // changes the workflow generation without rewriting the task.
        commit.expected_generation = Some(1);
        commit.snapshot.generation = 2;
        store.commit_workflow(commit.clone())?;
        traffic.record(0, u64::MAX);
        commit.expected_generation = Some(2);
        commit.snapshot.generation = 3;
        store.commit_workflow(commit)?;
        assert_eq!(traffic.begin_commit().take(), Some((0, 0, 0)));
        let log = events.0.lock().unwrap_or_else(PoisonError::into_inner);
        let [first, second, overflow] = log.as_slice() else {
            return Err("expected exactly one event per durable publication".into());
        };
        for (fields, generation, rows) in [(first, "1", "1"), (second, "2", "0")] {
            assert_eq!(fields.len(), 11);
            assert_eq!(
                fields.get("task_reads").map(String::as_str),
                Some(if generation == "1" { "0" } else { "1" })
            );
            assert_eq!(fields.get("document_bytes").map(String::as_str), Some("2"));
            assert_eq!(fields.get("index_bytes").map(String::as_str), Some("4"));
            assert_eq!(fields.get("decision_bytes").map(String::as_str), Some("0"));
            assert_eq!(fields.get("kind").map(String::as_str), Some("\"commit\""));
            assert_eq!(
                fields.get("generation").map(String::as_str),
                Some(generation)
            );
            assert_eq!(fields.get("expired").map(String::as_str), Some("false"));
            assert_eq!(fields.get("task_rows").map(String::as_str), Some(rows));
            assert_eq!(fields.get("task_bytes"), Some(&task_bytes.to_string()));
            fields
                .get("read_bytes")
                .ok_or("no read count")?
                .parse::<u64>()?;
            assert!(
                fields
                    .get("written_bytes")
                    .ok_or("no write count")?
                    .parse::<u64>()?
                    > 0
            );
        }
        assert_eq!(
            overflow,
            &Fields::from([
                ("kind", "\"commit_overflow\"".into()),
                ("generation", "3".into())
            ])
        );
        Ok(())
    }
}
