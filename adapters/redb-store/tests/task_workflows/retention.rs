//! Sparse task records isolate the writer's checks. Runtime tests supply
//! the execution, work index and spending projection for real tasks.
use super::{check_charges, commit, config, failures, output_request, producer, settle};
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_persistence::{
    ArtifactStore, PersistenceError, StorageFailureClass, TimestampMillis, WorkflowCommit,
    WorkflowCommitOutcome, WorkflowDeadline, WorkflowDependency, WorkflowExpiryCandidate,
    WorkflowExpiryProjection, WorkflowReader, WorkflowSettlement, WorkflowSnapshot, WorkflowStore,
};
use milkdrift_redb_store::{RedbStore, RedbStoreConfig, StoreClock};
use redb::{Database, ReadableTableMetadata, TableDefinition};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
type Table = TableDefinition<'static, &'static str, &'static [u8]>;
const EXPIRED: Table = Table::new("milkdrift.v2.tasks.expired");
const DUE: u64 = 10 + 30 * 24 * 60 * 60 * 1000;

struct At(u64);

impl StoreClock for At {
    fn now(&self) -> Result<TimestampMillis, PersistenceError> {
        Ok(TimestampMillis::new(self.0))
    }
}

pub(super) fn aged(root: &Path) -> RedbStoreConfig {
    config(root).with_clock(Arc::new(At(DUE)))
}

pub(super) fn stopped(id: &str, dependencies: &[&str]) -> Value {
    json!({
        "id":id, "version":2, "previous_definitions":[{"instructions":"old detail ".repeat(512)}],
        "definition":{"dependencies":dependencies, "required":false},
        "created_at":1, "state":"stopped", "ended_at":10,
        "removed":false, "frozen":null, "result":null
    })
}

pub(super) fn create(rows: impl IntoIterator<Item = Value>) -> TestResult<WorkflowCommit> {
    let mut request = commit("brief", 1, Some("original"))?;
    let mut failed = 0;
    for row in rows {
        let task = TaskId::new(row.get("id").and_then(Value::as_str).ok_or("missing id")?)?;
        if row.pointer("/definition/corrective_of").is_none() {
            let count = u32::from(row.get("state").and_then(Value::as_str) == Some("failed"));
            failed += count;
            request.lineage_changes.insert(task.clone(), Some(count));
        }
        request.task_rows.insert(task, row);
    }
    let count = u32::try_from(request.task_rows.len())?;
    request.snapshot.activity.task_count = count;
    request.snapshot.document = json!({"generation":1,"admitted_tasks":count});
    request.snapshot.work_index = Some(json!([{"settled":{
        "count":count, "closed_roots":request.lineage_changes.len(), "closed_failures":failed
    }}]));
    Ok(request)
}

// The storage fixture proposes only the fields needed to compare the
// selected immutable task, generation, retained count and closed accounts.
pub(super) fn project(
    candidate: WorkflowExpiryCandidate,
) -> Result<Option<WorkflowExpiryProjection>, PersistenceError> {
    let WorkflowExpiryCandidate {
        mut snapshot,
        task,
        document,
        cutoff,
        expired_at,
    } = candidate;
    let missing = || PersistenceError::InvalidDocument("missing fixture field".into());
    snapshot.generation += 1;
    snapshot.activity.task_count -= 1;
    snapshot.activity.expired_tasks += 1;
    *snapshot
        .document
        .get_mut("generation")
        .ok_or_else(missing)? = snapshot.generation.into();
    let settled = snapshot
        .work_index
        .as_mut()
        .and_then(|v| v.pointer_mut("/0/settled"))
        .and_then(Value::as_object_mut)
        .ok_or_else(missing)?;
    settled.insert("count".into(), snapshot.activity.task_count.into());
    settled.insert("expired".into(), snapshot.activity.expired_tasks.into());
    let digest = blake3::hash(&serde_json::to_vec(&document)?).to_string();
    let start = document.get("frozen").filter(|v| !v.is_null()).map(|value| json!({
        "attempt":value.pointer("/dispatch/attempt"),
        "invocation":value.pointer("/dispatch/request/invocation"),
        "accepted_generation":value.get("accepted_generation"), "entered":value.get("entered"),
        "started_at":document.get("started_at"), "clock":value.get("execution_duration"),
        "terminal":document.pointer("/result/terminal/status"),
        "charged_ms":value.pointer("/execution_duration/maximum_ms").and_then(Value::as_u64).unwrap_or_default()
    }));
    let compact = json!({
        "id":task, "version":document.get("version"), "created_at":document.get("created_at"),
        "ended_at":document.get("ended_at"), "state":document.get("state"),
        "required":document.pointer("/definition/required"), "removed":document.get("removed"),
        "digest":digest, "start":start, "generation":snapshot.generation,
        "cutoff":cutoff, "expired_at":expired_at, "reason":"retention"
    });
    Ok(Some(WorkflowExpiryProjection { snapshot, compact }))
}

pub(super) fn unexpected(
    _: WorkflowExpiryCandidate,
) -> Result<Option<WorkflowExpiryProjection>, PersistenceError> {
    Err(PersistenceError::InvalidDocument(
        "pinned task reached projection".into(),
    ))
}

#[test]
fn current_review_pins_park_settlements_and_releasing_the_last_reference_restores_expiry()
-> TestResult {
    use super::decisions::steering;
    use std::sync::atomic::{AtomicU8, Ordering};
    static VISITED: AtomicU8 = AtomicU8::new(0);
    let root = tempfile::tempdir()?;
    let open = || RedbStore::open_with_config(aged(root.path()));
    let store = open()?;
    let mut request = create([
        stopped("selected", &[]),
        stopped("observed", &[]),
        stopped("review", &[]),
    ])?;
    let workflow = request.snapshot.workflow.clone();
    request.snapshot.load = Some(Default::default());
    let original = json!({"actor":"alice","key":"original","generation":1});
    request.snapshot.document = json!({
        "generation":1, "schema_version":8, "admitted_tasks":3,
        "recent_acceptances":[original]
    });
    store.commit_workflow(request)?;
    let mut enroll = commit("brief", 2, Some("enroll"))?;
    enroll.snapshot = store.workflow(&workflow)?.ok_or("workflow")?;
    enroll.snapshot.generation = 2;
    let mut direction = steering(2, 2);
    *direction.get_mut("survivors").ok_or("survivors")? =
        json!({"selected":2,"observed":2,"review":2});
    enroll.snapshot.document = json!({
        "generation":2, "schema_version":8, "admitted_tasks":3, "steering":direction,
        "recent_acceptances":[original,{"actor":"alice","key":"enroll","generation":2}],
        "assessment":{"objective":{"reviewer":"model","grant":{"id":"g"},"round_limit":4,"stall_limit":2,
            "enabled":true, "sources":["selected"],"observed":{"observed":{}},"source":"review","decisions":[]}}
    });
    store.commit_workflow(enroll)?;
    for _ in 0..3 {
        assert!(store.collect_due_workflow_task(&[], |candidate| {
            let pin = match candidate.task.as_str() {
                "selected" => 1,
                "observed" => 2,
                "review" => 4,
                _ => return unexpected(candidate),
            };
            assert_eq!(VISITED.fetch_or(pin, Ordering::Relaxed) & pin, 0);
            Ok(None)
        })?);
    }
    assert_eq!(VISITED.load(Ordering::Relaxed), 7);
    assert_eq!(store.next_workflow_expiry()?, None);
    assert!(failures(&store)?.is_empty());
    drop(store);
    let store = open()?;
    let mut decision = commit("brief", 3, Some("redirect"))?;
    decision.released_pins = [
        TaskId::new("selected")?,
        TaskId::new("observed")?,
        TaskId::new("review")?,
    ]
    .into();
    decision.snapshot = store.workflow(&workflow)?.ok_or("workflow")?;
    decision.snapshot.generation = 3;
    let document = &mut decision.snapshot.document;
    *document.get_mut("generation").ok_or("generation")? = 3.into();
    *document.get_mut("steering").ok_or("direction")? = steering(2, 3);
    document
        .get_mut("recent_acceptances")
        .and_then(Value::as_array_mut)
        .ok_or("receipts")?
        .push(json!({"actor":"alice","key":"redirect","generation":3}));
    let check = document
        .pointer_mut("/assessment/objective")
        .and_then(Value::as_object_mut)
        .ok_or("policy")?;
    check.insert("sources".into(), json!([]));
    check.insert("observed".into(), json!({}));
    check.insert("source".into(), Value::Null);
    check.insert("decisions".into(),json!([{"generation":3,"reason":"old direction","source":"review","disposition":"conflict","tasks":[]}]));
    store.commit_workflow(decision)?;
    for _ in 0..3 {
        assert_eq!(
            store.next_workflow_expiry()?,
            Some(TimestampMillis::new(DUE))
        );
        assert!(store.collect_due_workflow_task(&[], project)?);
    }
    let saved = store.workflow(&workflow)?.ok_or("workflow")?;
    assert_eq!(saved.activity.expired_tasks, 3);
    assert!(failures(&store)?.is_empty());
    let mut reuse = commit("brief", 7, Some("reuse"))?;
    reuse.snapshot = saved;
    reuse.snapshot.generation = 7;
    *reuse
        .snapshot
        .document
        .get_mut("generation")
        .ok_or("generation")? = 7.into();
    *reuse
        .snapshot
        .document
        .pointer_mut("/assessment/objective/sources")
        .ok_or("sources")? = json!(["selected"]);
    assert!(store.commit_workflow(reuse).is_err());
    assert!(store.workflow_receipt("alice", "reuse")?.is_none());
    Ok(())
}

#[test]
fn leaf_collection_preserves_replay_failure_charges_and_identity_across_restart() -> TestResult {
    let root = tempfile::tempdir()?;
    let mut first = stopped("r", &[]);
    *first.get_mut("state").ok_or("state")? = json!("failed");
    let request = create([first, stopped("r:1", &["r"]), stopped("tail", &["r:1"])])?;
    let id = &request.snapshot.workflow;
    let source = TaskId::new("r")?;
    let middle = TaskId::new("r:1")?;
    let leaf = TaskId::new("tail")?;
    let store = RedbStore::open_with_config(config(root.path()).with_clock(Arc::new(At(DUE - 1))))?;
    store.commit_workflow(request.clone())?;
    let before = store.workflow_storage_usage()?;
    let original = store
        .workflow_receipt("alice", "original")?
        .ok_or("receipt")?;
    assert!(!store.collect_workflow_task(id, 1, &leaf, unexpected)?);
    drop(store);

    let open = || RedbStore::open_with_config(aged(root.path()));
    let store = open()?;
    assert!(!store.collect_workflow_task(id, 1, &source, unexpected)?);
    assert!(!store.collect_workflow_task(id, 1, &middle, unexpected)?);
    assert!(store.collect_workflow_task(id, 1, &leaf, project)?);
    assert!(matches!(
        store.workflow_task(id, 1, &leaf),
        Err(PersistenceError::WorkflowGenerationConflict { .. })
    ));
    assert!(matches!(
        store.collect_workflow_task(id, 1, &middle, project),
        Err(PersistenceError::WorkflowGenerationConflict { .. })
    ));
    assert!(!store.collect_workflow_task(id, 2, &leaf, unexpected)?);
    assert!(
        store
            .workflow_dependents(id, 2, WorkflowDependency::Task(&middle), None, 1)?
            .is_empty()
    );
    let partial = store.workflow_storage_usage()?;
    assert!(partial.history_bytes < before.history_bytes);
    drop(store);
    check_charges(root.path(), partial)?;

    let store = open()?;
    assert!(!store.collect_workflow_task(id, 2, &source, unexpected)?);
    assert!(store.collect_workflow_task(id, 2, &middle, project)?);
    assert!(store.collect_workflow_task(id, 3, &source, project)?);
    let saved = store.workflow(id)?.ok_or("missing workflow")?;
    assert_eq!(saved.generation, 4);
    assert_eq!(saved.updated_at, request.snapshot.updated_at);
    assert_eq!(saved.activity.expired_tasks, 3);
    assert_eq!((saved.activity.task_count, saved.task_bytes), (0, 0));
    assert!(store.workflow_tasks(id, 4, None, 1)?.items.is_empty());
    assert!(
        store
            .workflow_deadlines(id, 4, WorkflowDeadline::Settled, None, 1)?
            .is_empty()
    );
    assert_eq!(store.workflow_closed_lineage(id, 4, &source)?, 1);
    assert_eq!(store.workflow_closed_lineage(id, 4, &middle)?, 0);
    assert!(store.workflow_expired_task(id, 3, &leaf).is_err());
    assert!(store.workflow_expired_tasks(id, 4, None, 201).is_err());
    let mut after = None;
    for task in [&source, &middle, &leaf] {
        let page = store.workflow_expired_tasks(id, 4, after.as_ref(), 1)?;
        let compact = store
            .workflow_expired_task(id, 4, task)?
            .ok_or("missing compact task")?;
        assert_eq!(compact.get("cutoff"), Some(&json!(10)));
        assert!(compact.get("definition").is_none());
        assert_eq!(page.items, [(task.clone(), compact)]);
        assert_eq!(page.next.as_ref(), (task != &leaf).then_some(task));
        after = page.next;
    }
    let usage = store.workflow_storage_usage()?;
    assert!(usage.history_bytes < partial.history_bytes);
    assert_eq!(usage.receipt_bytes, before.receipt_bytes);
    assert_eq!(usage.receipt_entries, before.receipt_entries);
    assert_eq!(
        store.commit_workflow(request.clone())?,
        WorkflowCommitOutcome::Replay(original)
    );
    let mut conflict = request.clone();
    conflict
        .command
        .as_mut()
        .ok_or("command")?
        .canonical_request = br#"{"input":"changed"}"#.to_vec();
    assert!(matches!(
        store.commit_workflow(conflict),
        Err(PersistenceError::WorkflowIdempotencyConflict { .. })
    ));
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert!(failures(&store)?.is_empty());
    drop(store);
    check_charges(root.path(), usage)?;
    let db = Database::open(root.path().join("milkdrift.redb"))?;
    for name in ["milkdrift.v2.tasks.rows", "milkdrift.v2.tasks.facts"] {
        assert!(db.begin_read()?.open_table(Table::new(name))?.is_empty()?);
    }
    Ok(())
}

fn append_second_task(
    mut snapshot: WorkflowSnapshot,
    name: &str,
    dependencies: &[&str],
) -> TestResult<WorkflowCommit> {
    snapshot.generation += 1;
    snapshot.activity.task_count += 1;
    snapshot.document = json!({"generation":snapshot.generation,"admitted_tasks":2});
    snapshot.work_index = Some(json!([{"settled":{
        "count":snapshot.activity.task_count,"expired":snapshot.activity.expired_tasks,"closed_roots":2
    }}]));
    let mut edit = commit(
        snapshot.workflow.as_str(),
        snapshot.generation,
        Some("append"),
    )?;
    edit.snapshot = snapshot;
    edit.lineage_changes.insert(TaskId::new(name)?, Some(0));
    edit.task_rows
        .insert(TaskId::new(name)?, stopped(name, dependencies));
    Ok(edit)
}

#[cfg(feature = "test-admin")]
#[test]
fn rolling_collection_gives_a_racing_reader_complete_detail_then_a_generation_conflict()
-> TestResult {
    use milkdrift_redb_store::{FaultInjector, FaultPoint, injected_failure};
    use std::{sync::mpsc, time::Duration};

    const TIMEOUT: Duration = Duration::from_secs(10);
    struct PauseBeforeCommit(mpsc::SyncSender<mpsc::SyncSender<()>>);

    impl FaultInjector for PauseBeforeCommit {
        fn check(&self, point: FaultPoint) -> Result<(), PersistenceError> {
            if point == FaultPoint::BeforeCommandCommit {
                let (resume, wait) = mpsc::sync_channel(1);
                self.0
                    .try_send(resume)
                    .map_err(|_| injected_failure(point))?;
                wait.recv_timeout(TIMEOUT)
                    .map_err(|_| injected_failure(point))?;
            }
            Ok(())
        }
    }

    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(aged(root.path()))?;
    let request = create([stopped("old", &[])])?;
    let id = &request.snapshot.workflow;
    let task = TaskId::new("old")?;
    let WorkflowCommitOutcome::Applied(Some(original)) = store.commit_workflow(request.clone())?
    else {
        return Err("missing original receipt".into());
    };
    drop(store);

    let (notify, staged) = mpsc::sync_channel(1);
    let store = RedbStore::open_with_config(
        aged(root.path()).with_fault_injector(Arc::new(PauseBeforeCommit(notify))),
    )?;
    let (detail, stale) = std::thread::scope(|scope| -> TestResult<_> {
        let collector = scope.spawn(|| store.collect_due_workflow_task(&[], project));
        let resume = staged.recv_timeout(TIMEOUT)?;
        // The writer has staged the deletion of both the task and its definition history.
        let snapshot = store.workflow(id)?.ok_or("workflow")?;
        assert_eq!(snapshot.generation, 1);
        let detail = store
            .workflow_task(id, 1, &task)?
            .ok_or("missing old detail")?;
        assert_eq!(Some(&detail), request.task_rows.get(&task));
        assert!(store.workflow_expired_task(id, 1, &task)?.is_none());
        let stale = append_second_task(snapshot, "consumer", &[task.as_str()])?;
        resume.send(())?;
        assert!(collector.join().map_err(|_| "collector panicked")??);
        Ok((detail, stale))
    })?;

    let usage = store.workflow_storage_usage()?;
    for result in [
        store.workflow_task(id, 1, &task),
        store.workflow_expired_task(id, 1, &task),
    ] {
        assert!(matches!(
            result,
            Err(PersistenceError::WorkflowGenerationConflict {
                expected: Some(1),
                actual: Some(2),
                ..
            })
        ));
    }
    assert!(matches!(
        store.commit_workflow(stale),
        Err(PersistenceError::WorkflowGenerationConflict {
            expected: Some(1),
            actual: Some(2),
            ..
        })
    ));
    assert!(store.workflow_receipt("alice", "append")?.is_none());
    let fresh = store.workflow_header(id)?.ok_or("missing header")?;
    assert_eq!(fresh.generation, 2);
    assert_eq!(fresh.activity.expired_tasks, 1);
    assert!(
        store
            .workflow_dependents(
                id,
                fresh.generation,
                WorkflowDependency::Task(&task),
                None,
                1
            )?
            .is_empty()
    );
    assert!(
        store
            .workflow_tasks(id, fresh.generation, None, 1)?
            .items
            .is_empty()
    );
    let proof = store
        .workflow_expired_task(id, fresh.generation, &task)?
        .ok_or("missing proof")?;
    let digest = blake3::hash(&serde_json::to_vec(&detail)?).to_string();
    assert_eq!(proof.get("digest"), Some(&json!(digest)));
    assert_eq!(proof.get("cutoff"), Some(&json!(10)));
    assert_eq!(store.next_workflow_expiry()?, None);
    assert_eq!(
        store.commit_workflow(request)?,
        WorkflowCommitOutcome::Replay(original)
    );
    assert_eq!(store.workflow_storage_usage()?, usage);
    Ok(())
}

#[test]
fn expired_id_cannot_be_reintroduced_as_a_task_or_a_dependency() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(aged(root.path()))?;
    let req = create([stopped("old", &[])])?;
    let id = req.snapshot.workflow.clone();
    store.commit_workflow(req)?;
    assert!(store.collect_workflow_task(&id, 1, &TaskId::new("old")?, project)?);
    drop(store);
    let store = RedbStore::open_with_config(aged(root.path()))?;
    let usage = store.workflow_storage_usage()?;
    for (name, dependencies) in [("old", vec![]), ("old:2", vec!["old"]), ("old:2", vec![])] {
        let edit =
            append_second_task(store.workflow(&id)?.ok_or("workflow")?, name, &dependencies)?;
        if name == "old" || !dependencies.is_empty() {
            assert!(
                matches!(store.commit_workflow(edit), Err(PersistenceError::Bounds { reason, .. }) if reason.contains("retained history"))
            );
            assert_eq!(store.workflow_storage_usage()?, usage);
            assert!(store.workflow_receipt("alice", "append")?.is_none());
        } else {
            store.commit_workflow(edit)?;
        }
    }
    assert!(
        store
            .workflow_expired_task(&id, 3, &TaskId::new("old")?)?
            .is_some()
    );
    assert!(
        store
            .workflow_task(&id, 3, &TaskId::new("old:2")?)?
            .is_some()
    );
    assert!(failures(&store)?.is_empty());
    drop(store);
    Ok(())
}

// Storage fixtures use the same dispatch, publication and cleanup owners as
// a worker. The task has a terminal report but no artifact in that report.
fn stopped_producer(store: &RedbStore) -> TestResult<WorkflowSettlement> {
    let task = TaskId::new("task-call")?;
    let mut entry = commit("brief", 1, Some("start"))?;
    producer(&mut entry, "call", 64)?;
    let workflow = entry.snapshot.workflow.clone();
    entry.snapshot.document = json!({"generation":1, "admitted_tasks":1});
    entry.snapshot.work_index = Some(json!([{"settled":{}}]));
    let row = entry.task_rows.get_mut(&task).ok_or("missing producer")?;
    let fields = row.as_object_mut().ok_or("missing task")?;
    fields.insert("created_at".into(), 1.into());
    fields.insert("started_at".into(), 2.into());
    fields.insert("removed".into(), false.into());
    for path in ["/definition", "/frozen/definition"] {
        *row.pointer_mut(path).ok_or("definition")? = json!({"required":false});
    }
    let clock = json!({"started_at":3,"accounted_at":10,"maximum_ms":20});
    row.get_mut("frozen")
        .and_then(Value::as_object_mut)
        .ok_or("frozen")?
        .insert("execution_duration".into(), clock);
    store.commit_workflow(entry.clone())?;
    settle(&mut entry, "call")?;
    let row = entry.task_rows.get_mut(&task).ok_or("missing producer")?;
    let terminal = json!({"status":"cancelled","outputs":[]});
    *row.get_mut("result").ok_or("result")? =
        json!({"terminal":terminal,"outputs":{},"recorded_at":10});
    *row.pointer_mut("/frozen/reports").ok_or("reports")? = json!([
        {"invocation":"call","sequence":1,"kind":{"type":"terminal","terminal":terminal}}
    ]);
    entry.snapshot.document = json!({"generation":2, "admitted_tasks":1});
    entry.snapshot.work_index = Some(json!([{"settled":{"count":1,"closed_roots":1}}]));
    entry.lineage_changes.insert(task.clone(), Some(0));
    store.commit_workflow(entry)?;
    let release = store
        .workflow_settlements(&workflow, 2, None, 1)?
        .pop()
        .ok_or("cleanup")?;
    assert_eq!(release.task, task);
    Ok(release)
}

fn remove_key(root: &Path, table: Table, key: &str) -> TestResult {
    let db = Database::open(root.join("milkdrift.redb"))?;
    let write = db.begin_write()?;
    assert!(write.open_table(table)?.remove(key)?.is_some(), "{key}");
    write.commit()?;
    Ok(())
}

fn corruption<T>(result: Result<T, PersistenceError>) -> bool {
    matches!(
        result,
        Err(PersistenceError::Storage {
            class: StorageFailureClass::Corruption,
            ..
        })
    )
}

#[test]
fn losing_the_expiry_record_or_its_task_link_never_makes_the_id_available() -> TestResult {
    let id = WorkflowId::new("brief")?;
    let task = TaskId::new("one")?;
    for key in ["5:briefg00000000000000000002", "5:briefltone"] {
        let root = tempfile::tempdir()?;
        let open = || RedbStore::open_with_config(aged(root.path()));
        let store = open()?;
        store.commit_workflow(create([stopped("one", &[])])?)?;
        assert!(store.collect_workflow_task(&id, 1, &task, project)?);
        let before = store.workflow_storage_usage()?;
        drop(store);
        remove_key(root.path(), EXPIRED, key)?;
        let store = open()?;
        assert!(corruption(store.workflow_expired_task(&id, 2, &task)));
        assert!(corruption(store.workflow_expired_tasks(&id, 2, None, 1)));
        let mut edit = commit("brief", 3, Some("reuse"))?;
        edit.snapshot = store.workflow(&id)?.ok_or("workflow")?;
        edit.snapshot.generation = 3;
        edit.snapshot.activity.task_count = 1;
        edit.snapshot.document = json!({"generation":3,"admitted_tasks":2});
        edit.task_rows.insert(task.clone(), stopped("one", &[]));
        assert!(store.commit_workflow(edit).is_err());
        assert!(store.workflow_receipt("alice", "reuse")?.is_none());
        assert_eq!(store.workflow_storage_usage()?, before);
        assert!(!failures(&store)?.is_empty());
    }
    Ok(())
}

#[test]
fn cleanup_pins_the_start_then_compact_evidence_blocks_late_publication_and_reuse() -> TestResult {
    let root = tempfile::tempdir()?;
    let open = || RedbStore::open_with_config(aged(root.path()));
    let store = open()?;
    let release = stopped_producer(&store)?;
    let id = &release.workflow;
    let task = &release.task;
    let before = store
        .workflow_task(id, 2, task)?
        .ok_or("missing producer")?;
    let usage = store.workflow_storage_usage()?;
    assert!(!store.collect_workflow_task(id, 2, task, unexpected)?);
    assert_eq!(store.workflow_storage_usage()?, usage);
    drop(store);

    let store = open()?;
    assert_eq!(store.workflow_task(id, 2, task)?.as_ref(), Some(&before));
    assert!(!store.collect_workflow_task(id, 2, task, unexpected)?);
    store.acknowledge_workflow_settlement(&release)?;
    let clean = store.workflow_storage_usage()?;
    assert!(clean.active.reservations < usage.active.reservations);
    // Keep the correct digest but shorten the elapsed clock in the summary.
    // A refusal after staging the deletion must restore every original fact.
    assert!(corruption(store.collect_workflow_task(
        id,
        2,
        task,
        |candidate| {
            let mut projection = project(candidate)?
                .ok_or_else(|| PersistenceError::InvalidDocument("projection".into()))?;
            *projection
                .compact
                .pointer_mut("/start/clock/accounted_at")
                .ok_or_else(|| PersistenceError::InvalidDocument("clock".into()))? = 9.into();
            Ok(Some(projection))
        }
    )));
    assert_eq!(store.workflow_storage_usage()?, clean);
    assert_eq!(store.workflow_task(id, 2, task)?.as_ref(), Some(&before));
    assert!(store.collect_workflow_task(id, 2, task, project)?);
    let collected = store.workflow_storage_usage()?;
    assert_eq!(collected.active, clean.active);
    assert_eq!(collected.receipt_bytes, clean.receipt_bytes);
    drop(store);
    check_charges(root.path(), collected)?;

    let store = open()?;
    let compact = store
        .workflow_expired_task(id, 3, task)?
        .ok_or("missing expiry")?;
    let start = compact.get("start").ok_or("missing start")?;
    assert_eq!(
        start.get("clock"),
        before.pointer("/frozen/execution_duration")
    );
    assert_eq!(start.get("charged_ms"), Some(&json!(20)));
    assert_eq!(start.get("terminal"), Some(&json!("cancelled")));
    assert_eq!(start.get("invocation"), Some(&json!(release.invocation)));
    assert_eq!(start.get("attempt"), Some(&json!(release.attempt)));
    assert_eq!(start.get("accepted_generation"), Some(&json!(1)));
    assert_eq!(start.get("entered"), Some(&json!(true)));
    store.acknowledge_workflow_settlement(&release)?;
    let mut wrong = release.clone();
    wrong.attempt = milkdrift_persistence::AttemptId::new("wrong")?;
    assert!(store.acknowledge_workflow_settlement(&wrong).is_err());
    let late = output_request(&store, "late", "brief", b"answer", Some("call"), Some(64))?;
    assert!(matches!(store.begin_publication(&late),
        Err(PersistenceError::Bounds { reason, .. }) if reason.contains("expired")));
    let alias = TaskId::new("new-task")?;
    let mut edit = commit("brief", 4, Some("reuse"))?;
    edit.snapshot = store.workflow(id)?.ok_or("workflow")?;
    edit.snapshot.generation = 4;
    edit.snapshot.activity.task_count = 1;
    edit.snapshot.document = json!({"generation":4, "admitted_tasks":2});
    let fresh = milkdrift_capability::InvocationId::new("other")?;
    for (invocation, attempt) in [
        (&release.invocation, &wrong.attempt),
        (&fresh, &release.attempt),
    ] {
        let mut row = super::dispatch::row(id, &alias, invocation, 4, false, None);
        *row.pointer_mut("/frozen/dispatch/attempt")
            .ok_or("attempt")? = json!(attempt);
        edit.task_rows.insert(alias.clone(), row);
        assert!(matches!(store.commit_workflow(edit.clone()),
            Err(PersistenceError::Bounds { reason, .. }) if reason.contains("invocation")));
    }
    assert!(store.workflow_receipt("alice", "reuse")?.is_none());
    assert_eq!(store.workflow_storage_usage()?, collected);
    assert!(failures(&store)?.is_empty());
    drop(store);

    // Missing invocation membership must not turn a closed proof into
    // permission for the first output. The compact read also checks it.
    remove_key(root.path(), EXPIRED, "5:brieflicall")?;
    let store = open()?;
    assert!(corruption(store.begin_publication(&late)));
    assert!(store.workflow_expired_task(id, 3, task).is_err());
    assert!(!failures(&store)?.is_empty());
    assert_eq!(store.workflow_storage_usage()?, collected);
    Ok(())
}

#[test]
fn an_unreported_publication_pins_the_task_across_restart_and_commit() -> TestResult {
    let root = tempfile::tempdir()?;
    let open = || RedbStore::open_with_config(aged(root.path()));
    let store = open()?;
    let release = stopped_producer(&store)?;
    let id = &release.workflow;
    let task = &release.task;
    store.acknowledge_workflow_settlement(&release)?;
    let bytes = b"answer";
    let output = output_request(&store, "out", "brief", bytes, Some("call"), Some(64))?;
    store.begin_publication(&output)?;
    let pending = store.workflow_storage_usage()?;
    assert_eq!(pending.pending_artifact_bytes, bytes.len() as u64);
    assert!(!store.collect_workflow_task(id, 2, task, unexpected)?);
    assert_eq!(store.workflow_storage_usage()?, pending);
    drop(store);

    let store = open()?;
    assert!(!store.collect_workflow_task(id, 2, task, unexpected)?);
    store.write_chunk(output.publication(), 0, bytes)?;
    store.commit_publication(output.publication())?;
    assert!(store.is_committed(output.metadata().reference())?);
    let committed = store.workflow_storage_usage()?;
    assert_eq!(committed.pending_artifact_bytes, 0);
    assert!(!store.collect_workflow_task(id, 2, task, unexpected)?);
    assert_eq!(store.workflow_storage_usage()?, committed);
    assert!(failures(&store)?.is_empty());
    drop(store);
    check_charges(root.path(), committed)?;
    remove_key(
        root.path(),
        Table::new("milkdrift.v1.tasks.output_usage"),
        "5:briefcall",
    )?;
    assert!(corruption(open()));
    Ok(())
}

#[test]
fn withdrawn_corrections_and_earlier_inline_artifacts_protect_detail() -> TestResult {
    let root = tempfile::tempdir()?;
    let open = || RedbStore::open_with_config(aged(root.path()));
    let id = WorkflowId::new("brief")?;
    let source = TaskId::new("old")?;
    let child = TaskId::new("draft")?;
    let mut withdrawn = stopped(child.as_str(), &[]);
    *withdrawn.get_mut("removed").ok_or("removed")? = true.into();
    *withdrawn.get_mut("definition").ok_or("definition")? =
        json!({"required":false,"corrective_of":source});
    let mut historical = stopped("inline", &[]);
    *historical
        .pointer_mut("/previous_definitions/0")
        .ok_or("definition")? = json!({
        "inputs":{"notes":{"kind":"inline","value":{"kind":"artifact","reference":{
            "identity":"file","digest":"a".repeat(64),"media_type":"text/plain","size_bytes":12
        }}}}
    });
    let mut removed = stopped("old:1", &[]);
    *removed.get_mut("removed").ok_or("removed")? = true.into();
    let store = open()?;
    store.commit_workflow(create([
        stopped(source.as_str(), &[]),
        withdrawn,
        historical,
        removed,
    ])?)?;
    assert!(
        store
            .workflow_dependents(&id, 1, WorkflowDependency::Task(&source), None, 1)?
            .is_empty()
    );
    assert!(store.collect_workflow_task(&id, 1, &TaskId::new("old:1")?, project)?);
    let before = store.workflow_storage_usage()?;
    drop(store);
    check_charges(root.path(), before)?;
    let store = open()?;
    for pinned in [&source, &child, &TaskId::new("inline")?] {
        assert!(!store.collect_workflow_task(&id, 2, pinned, unexpected)?);
        assert!(store.workflow_task(&id, 2, pinned)?.is_some());
    }
    let mut edit = commit("brief", 3, Some("undo"))?;
    edit.snapshot = store.workflow(&id)?.ok_or("workflow")?;
    edit.snapshot.generation = 3;
    let mut restored = store.workflow_task(&id, 2, &child)?.ok_or("draft")?;
    *restored.get_mut("removed").ok_or("removed")? = false.into();
    edit.task_rows.insert(child, restored);
    assert!(matches!(store.commit_workflow(edit),
        Err(PersistenceError::Bounds { reason, .. }) if reason.contains("withdrawn")));
    assert!(store.workflow_receipt("alice", "undo")?.is_none());
    assert_eq!(store.workflow_storage_usage()?, before);
    assert!(failures(&store)?.is_empty());
    drop(store);

    remove_key(root.path(), EXPIRED, "5:brieflw3:olddraft")?;
    let store = open()?;
    assert!(corruption(
        store.collect_workflow_task(&id, 2, &source, project)
    ));
    assert!(!failures(&store)?.is_empty());
    assert_eq!(store.workflow_storage_usage()?, before);
    Ok(())
}

#[test]
fn a_missing_reverse_link_cannot_erase_a_producer_or_release_a_partial_charge() -> TestResult {
    let root = tempfile::tempdir()?;
    let open = || RedbStore::open_with_config(aged(root.path()));
    let store = open()?;
    let id = WorkflowId::new("brief")?;
    let source = TaskId::new("a")?;
    let consumer = TaskId::new("b")?;
    store.commit_workflow(create([stopped("a", &[]), stopped("b", &["a"])])?)?;
    let before = store.workflow_storage_usage()?;
    let original = store.workflow(&id)?;
    drop(store);
    remove_key(
        root.path(),
        Table::new("milkdrift.v2.tasks.references"),
        "5:briefrt1:ab",
    )?;
    let store = open()?;
    // Both endpoints must refuse. Releasing the consumer can get as far
    // as staging the compact row before it discovers the missing edge.
    for task in [&source, &consumer] {
        assert!(corruption(
            store.collect_workflow_task(&id, 1, task, project)
        ));
        assert!(store.workflow_task(&id, 1, task)?.is_some());
        assert!(store.workflow_expired_task(&id, 1, task)?.is_none());
        assert_eq!(store.workflow(&id)?, original);
        assert_eq!(store.workflow_storage_usage()?, before);
    }
    assert!(!failures(&store)?.is_empty());
    Ok(())
}

#[test]
fn closed_decision_protects_the_planner_and_its_child_even_after_restart() -> TestResult {
    let root = tempfile::tempdir()?;
    let open = || RedbStore::open_with_config(aged(root.path()));
    let store = open()?;
    let id = WorkflowId::new("brief")?;
    let planner = TaskId::new("source")?;
    let child = TaskId::new("child")?;
    let mut first = create([stopped("source", &[])])?;
    first.snapshot.document = json!({"generation":1,"admitted_tasks":1,"admissions":{
        "source":{"status":"pending","receipt_key":null,"aliases":{},"expected_generation":1}
    }});
    store.commit_workflow(first)?;
    assert!(!store.collect_workflow_task(&id, 1, &planner, unexpected)?);
    let mut accept = commit("brief", 2, Some("accept"))?;
    let aliases = json!({"draft":"child"});
    accept.snapshot.activity.task_count = 2;
    accept.snapshot.document = json!({"generation":2,"admitted_tasks":2,"admissions":{
        "source":{"status":"accepted","receipt_key":"accept","aliases":aliases,"expected_generation":1}
    }});
    accept.command.as_mut().ok_or("command")?.result =
        json!({"workflow_id":id,"generation":2,"aliases":aliases});
    accept.snapshot.work_index = Some(json!([{"settled":{"count":2,"closed_roots":2}}]));
    accept.lineage_changes.insert(child.clone(), Some(0));
    accept
        .task_rows
        .insert(child.clone(), stopped("child", &[]));
    store.commit_workflow(accept)?;
    let before = store.workflow_storage_usage()?;
    drop(store);
    check_charges(root.path(), before)?;
    let store = open()?;
    for task in [&planner, &child] {
        assert!(!store.collect_workflow_task(&id, 2, task, unexpected)?);
    }
    assert_eq!(store.workflow_storage_usage()?, before);
    assert!(failures(&store)?.is_empty());
    drop(store);
    remove_key(
        root.path(),
        Table::new("milkdrift.v2.tasks.admissions"),
        "5:briefcchild",
    )?;
    assert!(corruption(open()));
    Ok(())
}

#[cfg(feature = "test-admin")]
#[test]
fn an_interrupted_collection_reopens_with_one_complete_inventory() -> TestResult {
    use milkdrift_redb_store::FaultPoint;
    for point in [
        FaultPoint::BeforeCommandCommit,
        FaultPoint::AfterCommandCommit,
    ] {
        let root = tempfile::tempdir()?;
        let id = WorkflowId::new("brief")?;
        let task = TaskId::new("one")?;
        let store = RedbStore::open_with_config(aged(root.path()))?;
        store.commit_workflow(create([stopped("one", &[])])?)?;
        let before = store.workflow_storage_usage()?;
        drop(store);
        let fault = Arc::new(super::fault::FailOnce::new(point));
        let store = RedbStore::open_with_config(aged(root.path()).with_fault_injector(fault))?;
        assert!(store.collect_workflow_task(&id, 1, &task, project).is_err());
        drop(store);
        let store = RedbStore::open_with_config(aged(root.path()))?;
        let applied = point == FaultPoint::AfterCommandCommit;
        let generation = if applied { 2 } else { 1 };
        assert_eq!(
            store.workflow_task(&id, generation, &task)?.is_none(),
            applied
        );
        assert_eq!(
            store
                .workflow_expired_task(&id, generation, &task)?
                .is_some(),
            applied
        );
        if !applied {
            assert_eq!(store.workflow_storage_usage()?, before);
            assert!(store.collect_workflow_task(&id, 1, &task, project)?);
        }
        let usage = store.workflow_storage_usage()?;
        assert!(!store.collect_workflow_task(&id, 2, &task, unexpected)?);
        assert_eq!(store.workflow_storage_usage()?, usage);
        assert_eq!(usage.receipt_entries, before.receipt_entries);
        assert!(failures(&store)?.is_empty());
        drop(store);
        check_charges(root.path(), usage)?;
    }
    Ok(())
}

#[test]
fn refused_projection_cannot_change_spending_or_shorten_the_period() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(aged(root.path()))?;
    let request = create([stopped("leaf", &[])])?;
    let id = &request.snapshot.workflow;
    let task = TaskId::new("leaf")?;
    store.commit_workflow(request.clone())?;
    let before = store.workflow(id)?;
    let charges = store.workflow_storage_usage()?;
    assert!(matches!(
        store.collect_workflow_task(id, 1, &task, |candidate| {
            let mut next = project(candidate)?
                .ok_or_else(|| PersistenceError::InvalidDocument("missing projection".into()))?;
            *next
                .snapshot
                .document
                .get_mut("admitted_tasks")
                .ok_or_else(|| PersistenceError::InvalidDocument("missing counter".into()))? =
                json!(0);
            Ok(Some(next))
        }),
        Err(PersistenceError::InvalidDocument(_))
    ));
    assert!(matches!(
        store.collect_workflow_task(id, 1, &task, |candidate| {
            let mut next = project(candidate)?
                .ok_or_else(|| PersistenceError::InvalidDocument("missing projection".into()))?;
            *next
                .compact
                .get_mut("cutoff")
                .ok_or_else(|| PersistenceError::InvalidDocument("missing cutoff".into()))? =
                json!(11);
            Ok(Some(next))
        }),
        Err(PersistenceError::InvalidDocument(_))
    ));
    assert_eq!(store.workflow_storage_usage()?, charges);
    assert_eq!(store.workflow(id)?, before);
    assert!(store.workflow_task(id, 1, &task)?.is_some());
    assert!(store.collect_workflow_task(id, 1, &task, project)?);
    Ok(())
}

#[test]
fn missing_or_duplicate_policy_never_falls_back_to_the_fresh_period() -> TestResult {
    let policy = Table::new("milkdrift.v2.tasks.retention");
    for duplicate in [false, true] {
        let root = tempfile::tempdir()?;
        drop(RedbStore::open_with_config(aged(root.path()))?);
        let db = Database::open(root.path().join("milkdrift.redb"))?;
        let write = db.begin_write()?;
        {
            let mut rows = write.open_table(policy)?;
            let previous = rows
                .remove("policy")?
                .ok_or("missing policy")?
                .value()
                .to_vec();
            if duplicate {
                rows.insert("policy", previous.as_slice())?;
                rows.insert("extra", previous.as_slice())?;
            }
        }
        write.commit()?;
        drop(db);
        assert!(matches!(
            RedbStore::open_with_config(aged(root.path())),
            Err(PersistenceError::Storage {
                class: milkdrift_persistence::StorageFailureClass::Corruption,
                ..
            })
        ));
    }
    Ok(())
}
