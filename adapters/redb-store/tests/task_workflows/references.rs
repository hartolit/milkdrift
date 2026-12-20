use super::{check_charges, commit, config, failures};
use milkdrift_blueprint::{MAX_WORKFLOW_INPUT_NAME_BYTES, TaskId, TaskInputValue, WorkflowId};
use milkdrift_capability::{InvocationId, MAX_DURABLE_REFERENCE_BYTES};
use milkdrift_persistence::{
    PersistenceError, TimestampMillis, WorkflowCommit, WorkflowCommitOutcome,
    WorkflowDeadline::{Lease, Settled},
    WorkflowDependency::{Artifact, Input, Task},
    WorkflowInputBinding, WorkflowReader, WorkflowStorageLimits, WorkflowStore,
};
use milkdrift_redb_store::RedbStore;
use redb::{Database, ReadableTable, TableDefinition};
use serde_json::{Value, json};

#[path = "references/reservations.rs"]
mod reservations;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const REFERENCES: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new("milkdrift.v2.tasks.references");

fn request(
    generation: u64,
    count: u32,
    key: Option<&str>,
    rows: impl IntoIterator<Item = Value>,
) -> TestResult<WorkflowCommit> {
    let mut request = commit("brief", generation, key)?;
    request.snapshot.document = json!({"schema_version":6});
    request.snapshot.work_index = Some(json!({}));
    request.snapshot.load = Some(Default::default());
    request.snapshot.activity.task_count = count;
    for row in rows {
        let task = TaskId::new(row.get("id").and_then(Value::as_str).ok_or("missing id")?)?;
        request.task_rows.insert(task, row);
    }
    if let Some(command) = &mut request.command {
        command.canonical_request = serde_json::to_vec(&request.task_rows)?;
    }
    Ok(request)
}

fn with_input(
    mut request: WorkflowCommit,
    name: &str,
    value: TaskInputValue,
) -> TestResult<WorkflowCommit> {
    request.input_bindings.push(WorkflowInputBinding {
        name: name.into(),
        value,
    });
    request.command.as_mut().ok_or("command")?.canonical_request =
        serde_json::to_vec(&json!({"rows":request.task_rows,"inputs":request.input_bindings}))?;
    Ok(request)
}

fn artifact(identity: &str) -> Value {
    json!({"identity":identity, "digest":"a".repeat(64), "media_type":"text/plain", "size_bytes":12})
}

fn queued(id: &str, definition: &Value) -> Value {
    json!({
        "id":id, "version":1, "definition":definition, "previous_definitions":[],
        "state":"queued", "removed":false, "ended_at":null, "adopted_correction":null,
        "frozen":null, "result":null
    })
}

fn start(id: &str, definition: &Value, deadline: u64) -> Value {
    json!({
        "definition":definition, "accepted_generation":1, "entered":false,
        "inputs":{}, "reports":[],
        "dispatch":{"run":"brief", "node":id, "attempt":format!("attempt-{id}"),
            "request":{"invocation":format!("invoke-{id}")},
            "lease_expires_at":deadline, "entry_authorization":{}}
    })
}

fn at(time: u64, id: &str) -> TestResult<(TimestampMillis, TaskId)> {
    Ok((TimestampMillis::new(time), TaskId::new(id)?))
}

// Use the same spelling in all three namespaces. A repeated supplied name
// and an optional output each contribute just one dependent per task.
fn consumer(source: &str) -> Value {
    json!({"dependencies":[source], "inputs":{
        "question":{"kind":"supplied", "name":source},
        "copy":{"kind":"supplied", "name":source, "optional":true},
        "answer":{"kind":"task_output", "task":source, "output":"summary", "optional":true},
        "quote":{"kind":"inline", "value":{"kind":"artifact","reference":artifact(source)}}
    }})
}

fn repair(completed: bool) -> TestResult<Value> {
    let correction = json!({"corrective_of":"source", "outputs":{"summary":{"max_bytes":64}}});
    let mut frozen = start("repair", &correction, 20);
    *frozen.get_mut("entered").ok_or("entry")? = json!(true);
    let result = if completed {
        let output = artifact("corrected");
        let terminal = json!({"status":"success","outputs":[output],"failure":null,
            "usage":null,"side_effect":"none"});
        *frozen.get_mut("reports").ok_or("reports")? = json!([
            {"invocation":"invoke-repair","sequence":1,
                "kind":{"type":"output","name":"summary","reference":output}},
            {"invocation":"invoke-repair","sequence":2,"kind":{"type":"terminal","terminal":terminal}}
        ]);
        json!({"outputs":{"summary":output},"terminal":terminal,"recorded_at":4})
    } else {
        Value::Null
    };
    Ok(json!({
        "id":"repair", "version":1, "definition":correction, "previous_definitions":[],
        "state":if completed {"completed"} else {"running"}, "removed":false,
        "ended_at":completed.then_some(4), "frozen":frozen, "result":result
    }))
}

fn change(generation: u64) -> TestResult<WorkflowCommit> {
    if generation == 2 {
        return request(2, 5, None, [repair(true)?]);
    }
    let original = consumer("source");
    let mut source = queued("source", &json!({"outputs":{"summary":{"max_bytes":64}}}));
    *source.get_mut("state").ok_or("source")? = json!("failed");
    *source.get_mut("ended_at").ok_or("source")? = json!(1);
    let mut withdrawn = queued("draft", &original);
    if generation == 1 {
        let stopped = json!({
            "id":"stopped", "version":1, "previous_definitions":[],
            "definition":{"dependencies":["repair"],
                "inputs":{"optional":{"kind":"supplied","name":"source","optional":true}}},
            "state":"stopped", "removed":false, "stop_requested":true,
            "ended_at":8, "frozen":null, "result":null
        });
        let mut create = request(
            1,
            5,
            Some("create"),
            [
                source,
                repair(false)?,
                stopped,
                withdrawn,
                queued("draft:2", &original),
            ],
        )?;
        let invocation = InvocationId::new("invoke-repair")?;
        create.snapshot.entered_invocations.push(invocation.clone());
        create.snapshot.open_outputs.insert(invocation, 64);
        create.snapshot.load = Some(super::active::occupied(1));
        with_input(
            create,
            "source",
            TaskInputValue::Text {
                text: "question".into(),
            },
        )
    } else {
        *source.get_mut("adopted_correction").ok_or("adoption")? = json!("repair");
        *withdrawn.get_mut("removed").ok_or("removed")? = json!(true);
        *withdrawn.get_mut("state").ok_or("state")? = json!("stopped");
        *withdrawn.get_mut("ended_at").ok_or("end")? = json!(9);
        let revised = json!({
            "id":"draft:2", "version":2, "previous_definitions":[original],
            "definition":consumer("repair"), "state":"queued", "removed":false,
            "ended_at":null, "frozen":null, "result":null
        });
        // Keep two queued tasks so releasing a reservation cannot hide the
        // cost of recording the edit at the storage limit.
        let follow_up = queued(
            "follow-up",
            &json!({"inputs":{"detail":{"kind":"supplied","name":"detail","optional":true}}}),
        );
        request(3, 6, Some("adopt"), [source, withdrawn, revised, follow_up])
    }
}

fn complete_repair(store: &RedbStore) -> TestResult {
    store.commit_workflow(change(1)?)?;
    store.commit_workflow(change(2)?)?;
    Ok(())
}

fn check_change(store: &RedbStore, generation: u64) -> TestResult {
    let workflow = WorkflowId::new("brief")?;
    let source = TaskId::new("source")?;
    let correction = TaskId::new("repair")?;
    let dependents = |target| -> TestResult<Vec<String>> {
        Ok(store
            .workflow_dependents(&workflow, generation, target, None, 200)?
            .into_iter()
            .map(|id| id.to_string())
            .collect())
    };
    let mut settled = vec![at(1, "source")?, at(4, "repair")?, at(8, "stopped")?];
    if generation == 2 {
        assert_eq!(
            dependents(Input("source"))?,
            ["draft", "draft:2", "stopped"]
        );
        assert_eq!(dependents(Task(&source))?, ["draft", "draft:2", "repair"]);
        assert_eq!(dependents(Artifact("source"))?, ["draft", "draft:2"]);
        assert!(dependents(Input("repair"))?.is_empty());
        assert!(dependents(Input("detail"))?.is_empty());
        assert_eq!(dependents(Task(&correction))?, ["stopped"]);
        assert!(dependents(Artifact("repair"))?.is_empty());
    } else {
        assert_eq!(dependents(Input("source"))?, ["stopped"]);
        assert_eq!(dependents(Task(&source))?, ["repair"]);
        // Withdrawal keeps the current definition's artifact. The revised
        // task's earlier definition remains in history only.
        assert_eq!(dependents(Artifact("source"))?, ["draft"]);
        assert_eq!(dependents(Input("repair"))?, ["draft:2"]);
        assert_eq!(dependents(Input("detail"))?, ["follow-up"]);
        assert_eq!(
            dependents(Task(&correction))?,
            ["draft:2", "source", "stopped"]
        );
        assert_eq!(dependents(Artifact("repair"))?, ["draft:2"]);
        settled.push(at(9, "draft")?);
    }
    assert_eq!(dependents(Artifact("corrected"))?, ["repair"]);
    assert_eq!(
        store.workflow_deadlines(&workflow, generation, Settled, None, 200)?,
        settled
    );
    assert!(
        store
            .workflow_deadlines(&workflow, generation, Lease, None, 200)?
            .is_empty()
    );
    Ok(())
}

#[test]
fn adoption_and_removal_replace_only_the_current_links_with_the_receipt() -> TestResult {
    let root = tempfile::tempdir()?;
    let workflow = WorkflowId::new("brief")?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    complete_repair(&store)?;
    check_change(&store, 2)?;
    store.commit_workflow(change(3)?)?;
    let usage = store.workflow_storage_usage()?;
    drop(store);
    check_charges(root.path(), usage)?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let receipt = store
        .workflow_receipt("alice", "create")?
        .ok_or("missing receipt")?;
    assert_eq!(
        store.commit_workflow(change(1)?)?,
        WorkflowCommitOutcome::Replay(receipt)
    );
    let mut stale = change(3)?;
    stale.command.as_mut().ok_or("command")?.key = "retry".into();
    assert!(matches!(
        store.commit_workflow(stale),
        Err(PersistenceError::WorkflowGenerationConflict { .. })
    ));
    assert!(store.workflow_receipt("alice", "retry")?.is_none());
    let mut conflict = change(3)?;
    conflict
        .command
        .as_mut()
        .ok_or("command")?
        .canonical_request = br#"{"different":true}"#.to_vec();
    assert!(matches!(
        store.commit_workflow(conflict),
        Err(PersistenceError::WorkflowIdempotencyConflict { .. })
    ));
    assert!(matches!(
        store.workflow_dependents(
            &workflow,
            1,
            Input("source"),
            Some(&TaskId::new("draft")?),
            1
        ),
        Err(PersistenceError::WorkflowGenerationConflict { .. })
    ));
    assert!(matches!(
        store.workflow_deadlines(&workflow, 1, Settled, Some(&at(4, "repair")?), 1),
        Err(PersistenceError::WorkflowGenerationConflict { .. })
    ));
    assert_eq!(store.workflow_storage_usage()?, usage);
    check_change(&store, 3)
}

#[test]
fn a_frozen_capture_stays_linked_to_the_upload_selected_before_replacement() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let workflow = WorkflowId::new("brief")?;
    let reader = TaskId::new("reader")?;
    let file = |upload: &str| TaskInputValue::TextFile {
        name: "note.txt".into(),
        text: "same bytes".into(),
        digest: format!("b3_{}", blake3::hash(b"same bytes")),
        source_artifact: Some(upload.into()),
    };
    let definition = json!({"inputs":{"note":{"kind":"supplied","name":"file"}}});
    let mut row = queued("reader", &definition);
    let create = request(1, 1, Some("create"), [row.clone()])?;
    store.commit_workflow(with_input(create, "file", file("upload:1"))?)?;
    assert_eq!(
        store.workflow_dependents(&workflow, 1, Input("file"), None, 1)?,
        std::slice::from_ref(&reader)
    );
    assert!(
        store
            .workflow_dependents(&workflow, 1, Artifact("upload:1"), None, 1)?
            .is_empty()
    );

    let mut frozen = start("reader", &definition, 30);
    *frozen.get_mut("accepted_generation").ok_or("generation")? = json!(2);
    *frozen.get_mut("inputs").ok_or("inputs")? = json!({"note":file("upload:1")});
    *row.get_mut("frozen").ok_or("start")? = frozen;
    *row.get_mut("state").ok_or("state")? = json!("running");
    store.commit_workflow(request(2, 1, None, [row])?)?;
    for generation in 2..=3 {
        if generation == 3 {
            let edit = request(3, 1, Some("replace"), [])?;
            store.commit_workflow(with_input(edit, "file", file("upload:2"))?)?;
        }
        assert!(
            store
                .workflow_dependents(&workflow, generation, Input("file"), None, 1)?
                .is_empty()
        );
        assert_eq!(
            store.workflow_dependents(&workflow, generation, Artifact("upload:1"), None, 1)?,
            std::slice::from_ref(&reader)
        );
        assert!(
            store
                .workflow_dependents(&workflow, generation, Artifact("upload:2"), None, 1)?
                .is_empty()
        );
    }
    assert_eq!(
        store.workflow_inputs(&workflow, 3)?.get("file"),
        Some(&file("upload:2"))
    );
    assert!(failures(&store)?.is_empty());
    let usage = store.workflow_storage_usage()?;
    drop(store);
    check_charges(root.path(), usage)
}

fn dispatches(generation: u64) -> TestResult<WorkflowCommit> {
    let definition = json!({
        "dependencies":["prior"],
        "inputs":{
            "file":{"kind":"supplied","name":"upload"},
            "text":{"kind":"supplied","name":"text"},
            "context":{"kind":"settled_outcome","task":"prior"}
        }
    });
    let mut frozen = start("open", &definition, 9);
    *frozen.get_mut("entered").ok_or("entry")? = json!(true);
    *frozen.get_mut("inputs").ok_or("inputs")? = json!({
        "file":{"kind":"text_file","name":"notes.txt","text":"abc",
            "digest":format!("b3_{}",blake3::hash(b"abc")), "source_artifact":"upload"},
        "text":{"kind":"artifact","reference":artifact("quoted")},
        "context":{"kind":"json","value":{"kind":"artifact","reference":artifact("untyped")}}
    });
    let output = artifact("partial");
    let mut reports = vec![json!({
        "invocation":"invoke-open","sequence":1,
        "kind":{"type":"output","name":"excerpt","reference":output}
    })];
    let terminal = json!({
        "status":"uncertain", "outputs":[artifact("terminal-only")],
        "failure":{"class":"transport","retryable":false,"code":"lost","message":"lost contact"},
        "usage":null, "side_effect":"none"
    });
    let result = (generation == 2).then(|| {
        reports.push(json!({"invocation":"invoke-open","sequence":2,
            "kind":{"type":"terminal","terminal":terminal}}));
        json!({"outputs":{"excerpt":output},"terminal":terminal,"recorded_at":8})
    });
    *frozen.get_mut("reports").ok_or("reports")? = json!(reports);
    let open = json!({
        "id":"open", "version":1, "definition":definition, "previous_definitions":[],
        "state":if result.is_some() {"uncertain"} else {"running"},
        "ended_at":null, "frozen":frozen, "result":result
    });
    let stopped = generation == 2;
    let closing = json!({
        "id":"close","version":1, "definition":{}, "previous_definitions":[],
        "state":if stopped {"stopped"} else {"running"}, "stop_requested":stopped,
        "ended_at":stopped.then_some(10), "frozen":start("close",&json!({}),12), "result":null
    });
    let mut rows = vec![open, closing];
    if generation == 1 {
        rows.push(json!({
            "id":"prior","version":1, "definition":{}, "previous_definitions":[],
            "state":"failed", "ended_at":2, "frozen":null, "result":null
        }));
        rows.push(json!({
            "id":"deferred","version":1, "definition":{}, "previous_definitions":[],
            "state":"queued", "ended_at":null, "frozen":start("deferred",&json!({}),12),
            "result":null
        }));
    }
    let mut request = request(generation, 4, None, rows)?;
    let invocation = InvocationId::new("invoke-open")?;
    request
        .snapshot
        .entered_invocations
        .push(invocation.clone());
    request.snapshot.open_outputs.insert(invocation, 64);
    request.snapshot.load = Some(super::active::occupied(1));
    Ok(request)
}

#[test]
fn uncertainty_keeps_publications_and_the_lease_but_settlement_closes_it() -> TestResult {
    let root = tempfile::tempdir()?;
    let workflow = WorkflowId::new("brief")?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let open = TaskId::new("open")?;
    let prior = TaskId::new("prior")?;
    for generation in 1..=2 {
        store.commit_workflow(dispatches(generation)?)?;
        for target in [
            Task(&prior),
            Artifact("partial"),
            Artifact("upload"),
            Artifact("quoted"),
        ] {
            assert_eq!(
                store.workflow_dependents(&workflow, generation, target, None, 1)?,
                std::slice::from_ref(&open)
            );
        }
        for target in [Input("upload"), Input("text"), Artifact("untyped")] {
            assert!(
                store
                    .workflow_dependents(&workflow, generation, target, None, 1)?
                    .is_empty()
            );
        }
        let terminal =
            store.workflow_dependents(&workflow, generation, Artifact("terminal-only"), None, 1)?;
        if generation == 1 {
            assert!(terminal.is_empty());
            let first = store.workflow_deadlines(&workflow, 1, Lease, None, 2)?;
            assert_eq!(first, [at(9, "open")?, at(12, "close")?]);
            assert_eq!(
                store.workflow_deadlines(&workflow, 1, Lease, first.last(), 1)?,
                [at(12, "deferred")?]
            );
            assert_eq!(
                store.workflow_deadlines(&workflow, 1, Settled, None, 200)?,
                [at(2, "prior")?]
            );
        } else {
            assert_eq!(terminal, std::slice::from_ref(&open));
            let pending = store.workflow_settlements(&workflow, 2, None, 1)?;
            store.acknowledge_workflow_settlement(pending.first().ok_or("missing release")?)?;
        }
    }
    let usage = store.workflow_storage_usage()?;
    drop(store);
    check_charges(root.path(), usage)?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert!(
        store
            .workflow_settlements(&workflow, 2, None, 1)?
            .is_empty()
    );
    assert_eq!(
        store.workflow_deadlines(&workflow, 2, Lease, None, 200)?,
        [at(9, "open")?, at(12, "deferred")?]
    );
    assert_eq!(
        store.workflow_deadlines(&workflow, 2, Settled, None, 200)?,
        [at(2, "prior")?, at(10, "close")?]
    );
    assert_eq!(
        store.workflow_dependents(&workflow, 2, Artifact("partial"), None, 1)?,
        [open]
    );
    Ok(())
}

#[test]
fn full_pages_continue_through_equal_times_and_stop_at_the_workflow_boundary() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let workflow = WorkflowId::new("brief")?;
    let name = "n".repeat(MAX_WORKFLOW_INPUT_NAME_BYTES);
    let target = Input(&name);
    let row = |id: &str| {
        json!({
            "id":id, "version":1, "previous_definitions":[],
            "definition":{"inputs":{"required":{"kind":"supplied","name":name}}},
            "state":"stopped", "stop_requested":true, "removed":false,
            "ended_at":10, "frozen":null, "result":null
        })
    };
    let rows = (0..=200).map(|i| row(&format!("task-{i:03}")));
    store.commit_workflow(request(1, 201, None, rows)?)?;
    let mut other = request(1, 1, None, [row("other")])?;
    other.snapshot.workflow = WorkflowId::new("brief:2")?;
    store.commit_workflow(other)?;

    for limit in [0, 201] {
        assert!(matches!(
            store.workflow_dependents(&workflow, 1, target, None, limit),
            Err(PersistenceError::Bounds { .. })
        ));
        assert!(matches!(
            store.workflow_deadlines(&workflow, 1, Settled, None, limit),
            Err(PersistenceError::Bounds { .. })
        ));
    }
    let first = store.workflow_dependents(&workflow, 1, target, None, 200)?;
    let times = store.workflow_deadlines(&workflow, 1, Settled, None, 200)?;
    assert_eq!(first.len(), 200);
    assert_eq!(times.len(), 200);
    for (index, (task, deadline)) in first.iter().zip(&times).enumerate() {
        let expected = format!("task-{index:03}");
        assert_eq!(task.as_str(), expected);
        assert_eq!(deadline, &at(10, &expected)?);
    }
    let last = store.workflow_dependents(&workflow, 1, target, first.last(), 200)?;
    let tail = store.workflow_deadlines(&workflow, 1, Settled, times.last(), 200)?;
    assert_eq!(last, [TaskId::new("task-200")?]);
    assert_eq!(tail, [at(10, "task-200")?]);
    assert!(
        store
            .workflow_dependents(&workflow, 1, target, last.last(), 1)?
            .is_empty()
    );
    assert!(
        store
            .workflow_deadlines(&workflow, 1, Settled, tail.last(), 1)?
            .is_empty()
    );
    Ok(())
}

#[test]
fn invalid_targets_and_malformed_references_cannot_be_mistaken_for_absence() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let workflow = WorkflowId::new("brief")?;
    let largest = "é".repeat(MAX_DURABLE_REFERENCE_BYTES / 2);
    let upload = |id: &str| {
        queued(
            "view",
            &json!({
                "inputs":{"doc":{"kind":"inline","value":{"kind":"artifact","reference":artifact(id)}}}
            }),
        )
    };
    let long_input = "x".repeat(MAX_WORKFLOW_INPUT_NAME_BYTES + 1);
    let long_artifact = format!("{largest}x");
    for row in [
        upload(""),
        upload(&long_artifact),
        queued(
            "view",
            &json!({"inputs":{"bad":{"kind":"supplied","name":long_input}}}),
        ),
        queued("view", &json!({"dependencies":["invalid id"]})),
        queued("view", &json!({"corrective_of":42})),
    ] {
        assert!(
            store
                .commit_workflow(request(1, 1, Some("create"), [row])?)
                .is_err()
        );
        assert!(store.workflow_receipt("alice", "create")?.is_none());
        assert!(store.workflow(&workflow)?.is_none());
    }
    store.commit_workflow(request(1, 1, Some("create"), [upload(&largest)])?)?;
    for target in [
        Input(""),
        Input(&long_input),
        Artifact(""),
        Artifact(&long_artifact),
    ] {
        assert!(
            store
                .workflow_dependents(&workflow, 1, target, None, 1)
                .is_err()
        );
    }
    assert_eq!(
        store.workflow_dependents(&workflow, 1, Artifact(&largest), None, 1)?,
        [TaskId::new("view")?]
    );
    assert!(
        store
            .workflow_dependents(&workflow, 1, Artifact("é"), None, 1)?
            .is_empty()
    );
    Ok(())
}

#[test]
fn one_byte_short_of_a_revision_preserves_the_prior_links_and_charges() -> TestResult {
    let reference = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(reference.path()))?;
    complete_repair(&store)?;
    let before = store.workflow_storage_usage()?;
    store.commit_workflow(change(3)?)?;
    let after = store.workflow_storage_usage()?;
    assert_eq!(before.reserved_bytes, after.reserved_bytes);
    assert!(after.history_bytes > before.history_bytes);
    drop(store);
    check_charges(reference.path(), after)?;

    let root = tempfile::tempdir()?;
    let settings = |history_bytes| {
        config(root.path()).with_workflow_limits(WorkflowStorageLimits {
            history_bytes,
            ..WorkflowStorageLimits::default()
        })
    };
    let exact = after.history_bytes + after.reserved_bytes;
    // Close the producer before measuring the boundary for the adoption.
    let store = RedbStore::open_with_config(config(root.path()))?;
    complete_repair(&store)?;
    drop(store);
    let store = RedbStore::open_with_config(settings(exact - 1))?;
    assert!(matches!(
        store.commit_workflow(change(3)?),
        Err(PersistenceError::Bounds { .. })
    ));
    assert_eq!(store.workflow_storage_usage()?, before);
    assert!(store.workflow_receipt("alice", "adopt")?.is_none());
    drop(store);
    check_charges(root.path(), before)?;
    let store = RedbStore::open_with_config(settings(exact))?;
    check_change(&store, 2)?;
    store.commit_workflow(change(3)?)?;
    assert_eq!(store.workflow_storage_usage()?, after);
    check_change(&store, 3)
}

#[cfg(feature = "test-admin")]
#[test]
fn interrupted_replacement_recovers_exactly_one_set_of_links_and_charges() -> TestResult {
    use milkdrift_redb_store::FaultPoint::{AfterCommandCommit, BeforeCommandCommit};
    for point in [BeforeCommandCommit, AfterCommandCommit] {
        let root = tempfile::tempdir()?;
        let store = RedbStore::open_with_config(config(root.path()))?;
        complete_repair(&store)?;
        let before = store.workflow_storage_usage()?;
        drop(store);
        let store = RedbStore::open_with_config(
            config(root.path())
                .with_fault_injector(std::sync::Arc::new(super::fault::FailOnce::new(point))),
        )?;
        assert!(matches!(
            store.commit_workflow(change(3)?),
            Err(PersistenceError::Storage { .. })
        ));
        drop(store);

        let store = RedbStore::open_with_config(config(root.path()))?;
        let observed = store.workflow_storage_usage()?;
        let receipt = store.workflow_receipt("alice", "adopt")?;
        if point == BeforeCommandCommit {
            assert_eq!(observed, before);
            assert!(receipt.is_none());
            check_change(&store, 2)?;
            assert!(matches!(
                store.commit_workflow(change(3)?)?,
                WorkflowCommitOutcome::Applied(Some(_))
            ));
        } else {
            check_change(&store, 3)?;
            let receipt = receipt.ok_or("lost adoption receipt")?;
            assert_eq!(
                store.commit_workflow(change(3)?)?,
                WorkflowCommitOutcome::Replay(receipt)
            );
            assert_eq!(store.workflow_storage_usage()?, observed);
        }
        check_change(&store, 3)?;
        let after = store.workflow_storage_usage()?;
        assert_eq!(after.receipt_entries, 2);
        drop(store);
        check_charges(root.path(), after)?;
    }
    Ok(())
}

#[test]
fn removing_the_last_link_leaves_checked_evidence_of_the_new_empty_generation() -> TestResult {
    let root = tempfile::tempdir()?;
    let workflow = WorkflowId::new("brief")?;
    let path = root.path().join("milkdrift.redb");
    let store = RedbStore::open_with_config(config(root.path()))?;
    store.commit_workflow(request(1, 1, None, [queued("first", &json!({}))])?)?;
    let target = Input("question");
    assert!(
        store
            .workflow_dependents(&workflow, 1, target, None, 1)?
            .is_empty()
    );
    drop(store);
    let old = {
        let db = Database::open(&path)?;
        let table = db.begin_read()?.open_table(REFERENCES)?;
        table
            .get("5:brief")?
            .ok_or("missing empty range")?
            .value()
            .to_vec()
    };
    let store = RedbStore::open_with_config(config(root.path()))?;
    let definition = json!({"inputs":{"slot":{"kind":"supplied","name":"question"}}});
    let mut row = queued("first", &definition);
    *row.get_mut("version").ok_or("version")? = json!(2);
    *row.get_mut("previous_definitions").ok_or("history")? = json!([{}]);
    store.commit_workflow(request(2, 1, None, [row])?)?;
    assert_eq!(
        store.workflow_dependents(&workflow, 2, target, None, 1)?,
        [TaskId::new("first")?]
    );
    let mut row = queued("first", &json!({}));
    *row.get_mut("version").ok_or("version")? = json!(3);
    *row.get_mut("previous_definitions").ok_or("history")? = json!([{}, definition]);
    store.commit_workflow(request(3, 1, None, [row])?)?;
    assert!(
        store
            .workflow_dependents(&workflow, 3, target, None, 1)?
            .is_empty()
    );
    assert!(failures(&store)?.is_empty());
    let usage = store.workflow_storage_usage()?;
    drop(store);
    check_charges(root.path(), usage)?;
    let db = Database::open(&path)?;
    let write = db.begin_write()?;
    write
        .open_table(REFERENCES)?
        .insert("5:brief", old.as_slice())?;
    write.commit()?;
    drop(db);

    let store = RedbStore::open_with_config(config(root.path()))?;
    assert!(
        store
            .workflow_dependents(&workflow, 3, target, None, 1)
            .is_err()
    );
    assert!(
        store
            .workflow_deadlines(&workflow, 3, Lease, None, 1)
            .is_err()
    );
    assert!(store.commit_workflow(request(4, 1, None, [])?).is_err());
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert!(!failures(&store)?.is_empty());
    Ok(())
}

#[test]
fn missing_or_damaged_links_refuse_empty_pages_and_cannot_be_replaced_silently() -> TestResult {
    enum Damage {
        Alter,
        DeleteLinks,
        DeleteRange,
    }
    let workflow = WorkflowId::new("brief")?;
    for damage in [Damage::Alter, Damage::DeleteLinks, Damage::DeleteRange] {
        let root = tempfile::tempdir()?;
        let store = RedbStore::open_with_config(config(root.path()))?;
        complete_repair(&store)?;
        let before = store.workflow_storage_usage()?;
        assert!(failures(&store)?.is_empty());
        drop(store);
        let db = Database::open(root.path().join("milkdrift.redb"))?;
        let write = db.begin_write()?;
        {
            let mut rows = write.open_table(REFERENCES)?;
            let mut links = Vec::new();
            for entry in rows.iter()? {
                let (key, value) = entry?;
                if key.value() != "5:brief" || matches!(damage, Damage::DeleteRange) {
                    links.push((key.value().to_owned(), value.value().to_vec()));
                }
            }
            assert!(!links.is_empty());
            for (key, mut value) in links {
                match damage {
                    Damage::Alter => {
                        *value.first_mut().ok_or("empty link")? ^= 1;
                        rows.insert(key.as_str(), value.as_slice())?;
                    }
                    Damage::DeleteLinks | Damage::DeleteRange => {
                        rows.remove(key.as_str())?;
                    }
                }
            }
        }
        write.commit()?;
        drop(db);
        let store = RedbStore::open_with_config(config(root.path()))?;
        assert!(!failures(&store)?.is_empty());
        assert!(
            store
                .workflow_dependents(&workflow, 2, Input("source"), None, 1)
                .is_err()
        );
        assert!(
            store
                .workflow_deadlines(&workflow, 2, Settled, None, 1)
                .is_err()
        );
        assert!(store.commit_workflow(change(3)?).is_err());
        assert!(store.workflow_receipt("alice", "adopt")?.is_none());
        assert_eq!(store.workflow_storage_usage()?, before);
    }
    Ok(())
}

#[test]
fn a_gap_just_after_the_cursor_cannot_skip_a_consumer() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let workflow = WorkflowId::new("brief")?;
    complete_repair(&store)?;
    let first = store.workflow_dependents(&workflow, 2, Input("source"), None, 1)?;
    assert_eq!(first, [TaskId::new("draft")?]);
    drop(store);
    let db = Database::open(root.path().join("milkdrift.redb"))?;
    let write = db.begin_write()?;
    write
        .open_table(REFERENCES)?
        .remove("5:briefri6:sourcedraft:2")?
        .ok_or("missing consumer")?;
    write.commit()?;
    drop(db);
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert!(
        store
            .workflow_dependents(&workflow, 2, Input("source"), first.last(), 1)
            .is_err()
    );
    assert_eq!(
        store.workflow_deadlines(&workflow, 2, Settled, None, 1)?,
        [at(1, "source")?]
    );
    assert!(!failures(&store)?.is_empty());
    Ok(())
}

#[test]
fn integrity_pages_find_unowned_links_while_the_original_workflow_remains_readable() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    complete_repair(&store)?;
    drop(store);
    let db = Database::open(root.path().join("milkdrift.redb"))?;
    let write = db.begin_write()?;
    {
        let mut rows = write.open_table(REFERENCES)?;
        let value = rows
            .get("5:brief")?
            .ok_or("missing first link")?
            .value()
            .to_vec();
        rows.insert("5:other", value.as_slice())?;
    }
    write.commit()?;
    drop(db);
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert_eq!(failures(&store)?, ["task_references"]);
    check_change(&store, 2)
}
