use super::{commit, config};
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_capability::InvocationId;
use milkdrift_persistence::{
    IntegrityScanRequest, PageSize, PersistenceError, StorageAdmin, WorkflowCommit,
    WorkflowCommitOutcome, WorkflowReader, WorkflowStore,
};
use milkdrift_redb_store::RedbStore;
use redb::{Database, ReadableTable, TableDefinition};
use serde_json::{Value, json};
use std::path::Path;

#[path = "facts/steps.rs"]
mod steps;

const FACTS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new("milkdrift.v2.tasks.facts");
const ROWS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new("milkdrift.v2.tasks.rows");
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn definition(instructions: &str) -> Value {
    json!({
        "title":"Compare clocks", "instructions":instructions,
        "capability":{"exact_capability":"clock", "operation":"compare",
            "categories":[{"type":"tool"}], "maximum_side_effect":"none",
            "required_features":[], "trust_zones":[], "cancellation_required":false},
        "inputs":{"zone":{"kind":"inline","value":{"kind":"text","text":"UTC"}}}
    })
}

fn authorization(at: u64) -> Value {
    json!({"policy":"local", "policy_version":1, "outcome":"allow",
        "request":{"operation":"invoke_capability", "grant":"clock-reader",
            "grant_revision":1, "evaluated_at":at}})
}

fn start() -> Value {
    json!({
        "accepted_generation":4, "inputs":{"zone":{"kind":"text","text":"UTC"}},
        "dispatch":{"run":"brief", "node":"task-1", "attempt":"try-1",
            "request":{"invocation":"compare-1","operation":"compare"}}
    })
}

fn progress(sequence: u64, message: &str) -> Value {
    json!({"invocation":"compare-1", "sequence":sequence,
        "kind":{"type":"progress","message":message,"completed_units":sequence,"total_units":2}})
}

// Keep the runtime-owned dispatch abbreviated. At the store boundary its
// selected bytes must survive both the final authority check and later reports.
fn task(generation: u64) -> Value {
    let first = definition("Read clocks");
    let second = definition("Read both clocks");
    let (previous, current) = match generation {
        1 => (vec![], first),
        2 => (vec![first], second),
        _ => (vec![first, second], definition("Compare both clocks")),
    };
    let entered = generation >= 5;
    let mut reports = Vec::new();
    if generation >= 6 {
        reports.push(progress(1, "Read first"));
    }
    // Generation seven advances only the execution clock.
    if generation >= 8 {
        reports.push(progress(2, "Read second"));
    }
    let result = (generation >= 9).then(|| {
        let terminal = json!({"status":"success","outputs":[],"failure":null,
            "usage":null,"side_effect":"none"});
        reports.push(json!({"invocation":"compare-1","sequence":3,
            "kind":{"type":"terminal","terminal":terminal}}));
        json!({"terminal":terminal,"outputs":{},"recorded_at":9})
    });
    let duration = entered.then(|| {
        json!({
            "started_at":5,"accounted_at":generation,"maximum_ms":100
        })
    });
    let frozen = (generation >= 4).then(|| json!({
        "accepted_generation":4, "inputs":{"zone":{"kind":"text","text":"UTC"}},
        "dispatch":{"run":"brief", "node":"task-1", "attempt":"try-1",
            "request":{"invocation":"compare-1","operation":"compare"},
            "entry_authorization":authorization(if entered {5} else {4})},
        "definition":current, "entered":entered, "execution_duration":duration, "reports":reports
    }));
    let state = match generation {
        1..=3 => "queued",
        4..=8 => "running",
        _ => "completed",
    };
    json!({
        "id":"task-1", "version":previous.len()+1, "previous_definitions":previous,
        "definition":current, "state":state, "created_at":1, "reason":null,
        "started_at":frozen.is_some().then_some(4), "ended_at":result.is_some().then_some(9),
        "removed":false, "stop_requested":false, "cancellation_sent":false,
        "frozen":frozen, "result":result, "adopted_correction":null
    })
}

fn change(generation: u64, value: Value, key: Option<&str>) -> TestResult<WorkflowCommit> {
    let mut request = commit("brief", generation, key)?;
    request.snapshot.document = json!({"schema_version":6});
    request.snapshot.work_index = Some(work_index(generation));
    request.snapshot.load = Some(super::active::occupied(u64::from(
        (5..9).contains(&generation),
    )));
    request.snapshot.activity.task_count = 1;
    if (5..9).contains(&generation) {
        let invocation = InvocationId::new("compare-1")?;
        request
            .snapshot
            .entered_invocations
            .push(invocation.clone());
        request.snapshot.open_outputs.insert(invocation, 1000);
    }
    if let Some(command) = &mut request.command {
        command.canonical_request = serde_json::to_vec(&value)?;
    }
    request.task_rows.insert(TaskId::new("task-1")?, value);
    Ok(request)
}

fn work_index(generation: u64) -> Value {
    let task = "task-1";
    let ready = (generation < 4).then_some(task);
    let open = (4..9).contains(&generation).then_some(task);
    json!({"ready": ready, "open": open, "generation":generation})
}

fn check_reads(store: &RedbStore, generation: u64) -> TestResult {
    check_task(store, generation, task(generation))
}

fn through(root: &Path, last: u64) -> TestResult<RedbStore> {
    let store = RedbStore::open_with_config(config(root))?;
    for generation in 1..=last {
        store.commit_workflow(change(generation, task(generation), None)?)?;
    }
    Ok(store)
}

fn check_task(store: &RedbStore, generation: u64, expected: Value) -> TestResult {
    let id = WorkflowId::new("brief")?;
    let task_id = TaskId::new("task-1")?;
    let snapshot = store.workflow(&id)?.ok_or("missing work index")?;
    assert_eq!(snapshot.generation, generation);
    assert_eq!(snapshot.work_index, Some(work_index(generation)));
    let open = (5..9).contains(&generation);
    let invocation = InvocationId::new("compare-1")?;
    if open {
        assert_eq!(
            snapshot.entered_invocations,
            std::slice::from_ref(&invocation)
        );
        assert_eq!(
            snapshot.open_outputs,
            std::collections::BTreeMap::from([(invocation, 1000)])
        );
    } else {
        assert!(snapshot.entered_invocations.is_empty());
        assert!(snapshot.open_outputs.is_empty());
    }
    assert_eq!(
        store.workflow_storage_usage()?.artifact_reserved_bytes,
        if open { 1000 } else { 0 }
    );
    let pending = store.workflow_settlements(&id, generation, None, 2)?;
    if generation < 9 {
        assert!(pending.is_empty());
    } else {
        assert_eq!(pending.len(), 1);
        let release = pending.first().ok_or("lost terminal release")?;
        assert_eq!(release.task, task_id);
        assert_eq!(release.attempt.as_str(), "try-1");
        assert_eq!(release.invocation.as_str(), "compare-1");
    }
    assert_eq!(
        store.workflow_task(&id, generation, &task_id)?,
        Some(expected.clone())
    );
    let page = store.workflow_tasks(&id, generation, None, 1)?;
    assert_eq!(page.items, vec![(task_id, expected)]);
    assert!(page.next.is_none());
    Ok(())
}

#[test]
fn missing_over_capacity_and_stale_indexes_cannot_replace_the_accepted_generation() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    for missing in [None, Some(Value::Null)] {
        let mut create = change(1, task(1), Some("create"))?;
        create.snapshot.work_index = missing;
        assert!(matches!(
            store.commit_workflow(create),
            Err(PersistenceError::InvalidDocument(_))
        ));
        assert!(store.workflow_receipt("alice", "create")?.is_none());
    }
    store.commit_workflow(change(1, task(1), Some("create"))?)?;
    let usage = store.workflow_storage_usage()?;
    let mut stale = change(1, task(1), Some("stale"))?;
    stale.snapshot.work_index = Some(json!({}));
    assert!(matches!(
        store.commit_workflow(stale),
        Err(PersistenceError::WorkflowGenerationConflict { .. })
    ));
    let mut removed = change(2, task(2), Some("clear"))?;
    removed.snapshot.document = json!({});
    removed.snapshot.work_index = None;
    assert!(matches!(
        store.commit_workflow(removed),
        Err(PersistenceError::InvalidDocument(_))
    ));
    let mut large = change(2, task(2), Some("large"))?;
    large.snapshot.reserved_bytes = (milkdrift_persistence::MAX_WORKFLOW_DOCUMENT_BYTES as u64)
        .checked_sub(4096)
        .ok_or("small document limit")?;
    large.snapshot.work_index = Some(json!({"oversized": "x".repeat(4096)}));
    assert!(matches!(
        store.commit_workflow(large.clone()),
        Err(PersistenceError::Bounds { .. })
    ));
    for key in ["clear", "stale", "large"] {
        assert!(store.workflow_receipt("alice", key)?.is_none());
    }
    assert_eq!(store.workflow_storage_usage()?, usage);
    check_reads(&store, 1)?;
    large.snapshot.work_index = Some(work_index(2));
    store.commit_workflow(large)?;
    check_reads(&store, 2)
}

#[test]
fn live_changes_preserve_each_accepted_fact_and_charge_its_bytes_once() -> TestResult {
    let root = tempfile::tempdir()?;
    let id = WorkflowId::new("brief")?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    for generation in 1..=9 {
        let key = match generation {
            1 => Some("create"),
            2 => Some("revise"),
            3 => Some("final-edit"),
            _ => None,
        };
        store.commit_workflow(change(generation, task(generation), key)?)?;
        check_reads(&store, generation)?;
    }
    let usage = store.workflow_storage_usage()?;
    let snapshot = store.workflow(&id)?.ok_or("missing workflow")?;
    drop(store);
    {
        let db = Database::open(root.path().join("milkdrift.redb"))?;
        let read = db.begin_read()?;
        let rows = read.open_table(ROWS)?;
        let live = rows.get("5:brieftask-1")?.ok_or("missing live row")?;
        let envelope: Value = serde_json::from_slice(live.value())?;
        let mut expected = task(9);
        let fields = expected.as_object_mut().ok_or("missing task")?;
        fields.remove("previous_definitions");
        fields.remove("definition");
        let result = fields
            .insert("result".into(), json!(true))
            .ok_or("missing result")?;
        let frozen = fields
            .insert(
                "frozen".into(),
                json!({"entered":true,"reports":3,
            "execution_duration":{"started_at":5,"accounted_at":9,"maximum_ms":100}}),
            )
            .ok_or("missing start")?;
        assert_eq!(envelope.pointer("/payload/document"), Some(&expected));

        let mut bytes = live.value().len() as u64;
        let table = read.open_table(FACTS)?;
        let mut facts = table.iter()?;
        for (suffix, value) in [
            ("d001", definition("Read clocks")),
            ("d002", definition("Read both clocks")),
            ("d003", definition("Compare both clocks")),
            ("e", authorization(5)),
            ("p", authorization(4)),
            ("r001", progress(1, "Read first")),
            ("r002", progress(2, "Read second")),
            (
                "r003",
                frozen
                    .pointer("/reports/2")
                    .ok_or("missing report")?
                    .clone(),
            ),
            ("s", start()),
            ("t", result),
        ] {
            let (key, saved) = facts.next().ok_or("missing fact")??;
            assert_eq!(key.value(), format!("5:brief6:task-1{suffix}"));
            assert_eq!(saved.value(), serde_json::to_vec(&value)?);
            bytes += saved.value().len() as u64;
        }
        assert!(facts.next().is_none());
        assert_eq!(snapshot.task_bytes, bytes);
        for table in [
            "milkdrift.v1.tasks.workflows",
            "milkdrift.v2.tasks.headers",
            "milkdrift.v2.tasks.settlements",
            "milkdrift.v2.tasks.proofs",
        ] {
            for row in read
                .open_table(TableDefinition::<&str, &[u8]>::new(table))?
                .iter()?
            {
                bytes += row?.1.value().len() as u64;
            }
        }
        bytes += super::accounting::reference_bytes(&read)?;
        assert_eq!(usage.history_bytes, bytes);
    }
    let store = RedbStore::open_with_config(config(root.path()))?;
    check_reads(&store, 9)?;
    let receipt = store
        .workflow_receipt("alice", "revise")?
        .ok_or("missing edit")?;
    assert_eq!(
        store.commit_workflow(change(2, task(2), Some("revise"))?)?,
        WorkflowCommitOutcome::Replay(receipt)
    );
    assert!(matches!(
        store.commit_workflow(change(2, task(3), Some("revise"))?),
        Err(PersistenceError::WorkflowIdempotencyConflict { .. })
    ));
    assert_eq!(store.workflow_storage_usage()?, usage);
    check_reads(&store, 9)
}

#[test]
fn revisions_starts_reports_and_results_cannot_be_replaced_or_retracted() -> TestResult {
    let root = tempfile::tempdir()?;
    let mut store = RedbStore::open_with_config(config(root.path()))?;
    for generation in 1..=9 {
        store.commit_workflow(change(generation, task(generation), None)?)?;
        if generation == 5 || generation == 9 {
            drop(store);
            store = RedbStore::open_with_config(config(root.path()))?;
        }
        let before = store.workflow_storage_usage()?;
        let refuse = |attempt: Value, reason: &str| -> TestResult {
            let request = change(generation + 1, attempt, Some("refused"))?;
            assert!(store.commit_workflow(request).is_err(), "accepted {reason}");
            assert!(store.workflow_receipt("alice", "refused")?.is_none());
            assert_eq!(store.workflow_storage_usage()?, before);
            check_reads(&store, generation)
        };
        if generation == 3 {
            refuse(task(2), "shorter definition history")?;
        }
        if generation == 4 {
            refuse(task(3), "missing start")?;
        }
        if generation == 5 {
            refuse(task(4), "withdrawn entry")?;
        }
        for (at, path, replacement) in [
            (1, "/definition/instructions", json!("Overwritten")),
            (2, "/previous_definitions/0", definition("New history")),
            (3, "/version", json!(4)),
            (4, "/frozen/inputs/zone/text", json!("EST")),
            (4, "/frozen/dispatch/entry_authorization", authorization(3)),
            (5, "/frozen/dispatch/entry_authorization", authorization(6)),
            (5, "/frozen/dispatch/attempt", json!("try-2")),
            (5, "/frozen/reports", json!([progress(2, "Skipped first")])),
            (6, "/frozen/reports", json!([])),
            (6, "/frozen/reports/0/kind/message", json!("Rewritten")),
            (
                8,
                "/frozen/reports",
                json!([progress(2, "Read second"), progress(1, "Read first")]),
            ),
            (9, "/result", Value::Null),
            (9, "/result/recorded_at", json!(10)),
        ] {
            if generation == at {
                let mut altered = task(generation);
                *altered.pointer_mut(path).ok_or("missing fixture field")? = replacement;
                refuse(altered, path)?;
            }
        }
    }
    drop(store);
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert!(store.workflow_receipt("alice", "refused")?.is_none());
    check_reads(&store, 9)
}

#[test]
#[cfg(feature = "test-admin")]
fn interrupted_appends_reopen_with_the_entire_previous_or_next_sequence() -> TestResult {
    for generation in [2, 4, 5, 6, 9] {
        let key = (generation == 2).then_some("revise");
        interrupted_append(generation, key, through, |at| Ok(task(at)))?;
    }
    Ok(())
}

#[cfg(feature = "test-admin")]
fn interrupted_append(
    generation: u64,
    key: Option<&str>,
    seed: impl Fn(&Path, u64) -> TestResult<RedbStore>,
    row: impl Fn(u64) -> TestResult<Value>,
) -> TestResult {
    use milkdrift_redb_store::FaultPoint;
    for point in [
        FaultPoint::BeforeCommandCommit,
        FaultPoint::AfterCommandCommit,
    ] {
        let root = tempfile::tempdir()?;
        let store = seed(root.path(), generation - 1)?;
        let before = store.workflow_storage_usage()?;
        drop(store);
        let request = change(generation, row(generation)?, key)?;
        let store = RedbStore::open_with_config(
            config(root.path())
                .with_fault_injector(std::sync::Arc::new(super::fault::FailOnce::new(point))),
        )?;
        assert!(store.commit_workflow(request.clone()).is_err());
        drop(store);
        let store = RedbStore::open_with_config(config(root.path()))?;
        let applied = point == FaultPoint::AfterCommandCommit;
        let current = if applied { generation } else { generation - 1 };
        check_task(&store, current, row(current)?)?;
        let receipt = store.workflow_receipt("alice", key.unwrap_or("revise"))?;
        assert_eq!(receipt.is_some(), applied && key.is_some());
        if let Some(saved) = &receipt {
            assert_eq!(saved.generation, generation);
            assert_eq!(Some(&saved.acceptance), request.command.as_ref());
        }
        let observed = store.workflow_storage_usage()?;
        if !applied {
            assert_eq!(observed, before);
            assert!(matches!(
                store.commit_workflow(request)?,
                WorkflowCommitOutcome::Applied(_)
            ));
        } else {
            let retry = store.commit_workflow(request);
            if let Some(saved) = receipt {
                assert_eq!(retry?, WorkflowCommitOutcome::Replay(saved));
            } else {
                assert!(matches!(
                    retry,
                    Err(PersistenceError::WorkflowGenerationConflict { .. })
                ));
            }
            assert_eq!(store.workflow_storage_usage()?, observed);
        }
        check_task(&store, generation, row(generation)?)?;
    }
    Ok(())
}

#[test]
fn integrity_resumes_among_facts_and_rejects_an_unowned_address() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = through(root.path(), 9)?;
    let scan = |store: &RedbStore| -> TestResult<usize> {
        let mut cursor = None;
        let mut failures = 0;
        let mut reached = false;
        for _ in 0..64 {
            let page = store.scan_integrity(IntegrityScanRequest {
                limit: PageSize::new(1)?,
                verify_artifact_content: false,
                cursor,
            })?;
            failures += page.failures.len();
            cursor = page.next_cursor;
            reached |= cursor
                .as_ref()
                .is_some_and(|position| position.after_key().ends_with(b"5:brief6:task-1r001"));
            if cursor.is_none() {
                assert!(reached);
                return Ok(failures);
            }
        }
        Err("task fact scan did not finish".into())
    };
    assert_eq!(scan(&store)?, 0);
    drop(store);
    let db = Database::open(root.path().join("milkdrift.redb"))?;
    let write = db.begin_write()?;
    write
        .open_table(FACTS)?
        .insert("5:brief6:task-2d001", b"{}".as_slice())?;
    write.commit()?;
    drop(db);
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert_eq!(scan(&store)?, 1);
    Ok(())
}

#[test]
fn same_size_valid_json_damage_refuses_reads_integrity_and_replacement() -> TestResult {
    let root = tempfile::tempdir()?;
    let id = WorkflowId::new("brief")?;
    let store = through(root.path(), 6)?;
    let before = store.workflow_storage_usage()?;
    let scan = || -> TestResult<IntegrityScanRequest> {
        Ok(IntegrityScanRequest {
            limit: PageSize::new(1)?,
            verify_artifact_content: false,
            cursor: None,
        })
    };
    assert!(store.scan_integrity(scan()?)?.failures.is_empty());
    drop(store);
    let db = Database::open(root.path().join("milkdrift.redb"))?;
    let write = db.begin_write()?;
    {
        let altered = serde_json::to_vec(&progress(1, "Read other"))?;
        let mut facts = write.open_table(FACTS)?;
        let original = facts
            .insert("5:brief6:task-1r001", altered.as_slice())?
            .ok_or("missing report")?;
        assert_ne!(original.value(), altered);
        assert_eq!(original.value().len(), altered.len());
    }
    write.commit()?;
    drop(db);
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert!(
        store
            .workflow_task(&id, 6, &TaskId::new("task-1")?)
            .is_err()
    );
    assert!(store.workflow_tasks(&id, 6, None, 1).is_err());
    assert!(!store.scan_integrity(scan()?)?.failures.is_empty());
    assert!(
        store
            .commit_workflow(change(7, task(7), Some("repair"))?)
            .is_err()
    );
    assert!(store.workflow_receipt("alice", "repair")?.is_none());
    assert_eq!(store.workflow_storage_usage()?, before);
    Ok(())
}
