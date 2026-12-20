use super::{TestResult, artifact, at, check_charges, config, failures, request, start};
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_capability::{InvocationId, InvocationRequest};
use milkdrift_persistence::{
    PersistenceError, WorkflowCommit,
    WorkflowDeadline::{Lease, Settled},
    WorkflowDependency::Artifact,
    WorkflowStorageLimits, WorkflowStore,
};
use milkdrift_redb_store::RedbStore;
use serde_json::{Value, json};

enum Stage {
    Entered,
    Published,
    Completed,
    Uncertain,
}

fn producer(id: &str, stage: Stage) -> TestResult<Value> {
    let mut frozen = start(id, &json!({}), 30);
    *frozen.get_mut("entered").ok_or("entry")? = json!(true);
    let invocation = format!("invoke-{id}");
    let named = artifact(&format!("excerpt-{id}"));
    let mut reports = Vec::new();
    if !matches!(stage, Stage::Entered) {
        reports.push(json!({"invocation":invocation,"sequence":1,
            "kind":{"type":"output","name":"excerpt","reference":named}}));
    }
    let (state, result) = match stage {
        Stage::Entered | Stage::Published => ("running", Value::Null),
        Stage::Completed | Stage::Uncertain => {
            let completed = matches!(stage, Stage::Completed);
            let outputs = if completed {
                (0..InvocationRequest::MAX_INPUTS)
                    .map(|n| artifact(&format!("terminal-{n}")))
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            let terminal = json!({
                "status":if completed {"success"} else {"uncertain"}, "outputs":outputs,
                "failure":(!completed).then(||json!({
                    "class":"transport","retryable":false,"code":"lost","message":"lost contact"
                })),
                "usage":null,"side_effect":"none"
            });
            reports.push(json!({"invocation":invocation,"sequence":2,
                "kind":{"type":"terminal","terminal":terminal}}));
            let result = json!({"terminal":terminal,"outputs":{"excerpt":named},"recorded_at":10});
            (if completed { "completed" } else { "uncertain" }, result)
        }
    };
    *frozen.get_mut("reports").ok_or("reports")? = json!(reports);
    Ok(json!({
        "id":id, "version":1, "definition":{}, "previous_definitions":[],
        "state":state, "ended_at":matches!(stage,Stage::Completed).then_some(10),
        "frozen":frozen,"result":result
    }))
}

fn transition(generation: u64) -> TestResult<WorkflowCommit> {
    let rows = match generation {
        1 => vec![
            producer("first", Stage::Entered)?,
            producer("second", Stage::Entered)?,
        ],
        2 => vec![producer("first", Stage::Published)?],
        3 => vec![producer("first", Stage::Completed)?],
        4 => vec![producer("second", Stage::Uncertain)?],
        _ => return Err("unexpected generation".into()),
    };
    let mut change = request(generation, 2, None, rows)?;
    if generation < 3 {
        change
            .snapshot
            .open_outputs
            .insert(InvocationId::new("invoke-first")?, 4096);
    }
    change
        .snapshot
        .open_outputs
        .insert(InvocationId::new("invoke-second")?, 4096);
    change.snapshot.entered_invocations = change.snapshot.open_outputs.keys().cloned().collect();
    change.snapshot.load = Some(super::super::active::occupied(if generation < 3 {
        2
    } else {
        1
    }));
    Ok(change)
}

#[test]
fn each_open_dispatch_can_publish_at_capacity_without_spending_anothers_reserve() -> TestResult {
    // Keep the runtime's promised bytes fixed. Only the storage owner's
    // remaining link allowance can pay for these reports and their indexes.
    let first = transition(1)?;
    let runtime = first.snapshot.reserved_bytes;
    let pair = 2048_u64;
    let per_dispatch = (64 + InvocationRequest::MAX_INPUTS as u64 + 1) * pair;
    let root = tempfile::tempdir()?;
    let workflow = WorkflowId::new("brief")?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    store.commit_workflow(first)?;
    let initial = store.workflow_storage_usage()?;
    assert_eq!(initial.reserved_bytes, runtime + 2 * per_dispatch);
    assert_eq!(initial.artifact_reserved_bytes, 8192);
    drop(store);

    let exact = initial.history_bytes + initial.reserved_bytes + initial.artifact_reserved_bytes;
    let settings = || {
        config(root.path()).with_workflow_limits(WorkflowStorageLimits {
            history_bytes: exact,
            ..WorkflowStorageLimits::default()
        })
    };
    let store = RedbStore::open_with_config(settings())?;
    let mut excess = transition(2)?;
    excess.task_rows.clear();
    excess.snapshot.description.push('x');
    assert!(matches!(
        store.commit_workflow(excess),
        Err(PersistenceError::Bounds { .. })
    ));
    assert_eq!(store.workflow_storage_usage()?, initial);

    store.commit_workflow(transition(2)?)?;
    let published = store.workflow_storage_usage()?;
    assert_eq!(published.reserved_bytes + pair, initial.reserved_bytes);
    assert!(published.history_bytes > initial.history_bytes);
    assert_eq!(published.artifact_reserved_bytes, 8192);
    assert!(
        published.history_bytes + published.reserved_bytes + published.artifact_reserved_bytes
            <= exact
    );
    assert_eq!(
        store.workflow_dependents(&workflow, 2, Artifact("excerpt-first"), None, 1)?,
        [TaskId::new("first")?]
    );
    assert!(failures(&store)?.is_empty());
    drop(store);
    check_charges(root.path(), published)?;

    let store = RedbStore::open_with_config(settings())?;
    store.commit_workflow(transition(3)?)?;
    let settled = store.workflow_storage_usage()?;
    assert_eq!(settled.reserved_bytes, runtime + per_dispatch);
    assert_eq!(settled.artifact_reserved_bytes, 4096);
    assert!(settled.history_bytes > published.history_bytes);
    for n in 0..InvocationRequest::MAX_INPUTS {
        let target = format!("terminal-{n}");
        assert_eq!(
            store.workflow_dependents(&workflow, 3, Artifact(&target), None, 1)?,
            [TaskId::new("first")?]
        );
    }
    let releases = store.workflow_settlements(&workflow, 3, None, 2)?;
    assert_eq!(releases.len(), 1);
    store.acknowledge_workflow_settlement(releases.first().ok_or("missing release")?)?;
    assert_eq!(
        store.workflow_storage_usage()?.reserved_bytes,
        settled.reserved_bytes
    );

    store.commit_workflow(transition(4)?)?;
    let uncertain = store.workflow_storage_usage()?;
    assert_eq!(uncertain.reserved_bytes, runtime + pair);
    assert_eq!(uncertain.artifact_reserved_bytes, 4096);
    assert_eq!(
        store.workflow_deadlines(&workflow, 4, Lease, None, 2)?,
        [at(30, "second")?]
    );
    assert_eq!(
        store.workflow_deadlines(&workflow, 4, Settled, None, 2)?,
        [at(10, "first")?]
    );
    assert_eq!(
        store.workflow_dependents(&workflow, 4, Artifact("excerpt-second"), None, 1)?,
        [TaskId::new("second")?]
    );
    drop(store);
    check_charges(root.path(), uncertain)?;
    let store = RedbStore::open_with_config(settings())?;
    assert_eq!(store.workflow_storage_usage()?, uncertain);
    Ok(())
}
