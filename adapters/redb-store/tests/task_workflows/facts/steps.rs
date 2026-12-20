use super::{TestResult, change, check_task, config, task};
use milkdrift_blueprint::TaskTool;
use milkdrift_capability::{
    AdmissionBound, InvocationAdmissionEnvelope as Envelope, InvocationCounts,
};
use milkdrift_persistence::{
    NativePathClaim, NativePathClaimStore, NativePathRoot, PersistenceError, WorkflowReader,
    WorkflowStore,
};
use milkdrift_redb_store::RedbStore;
use serde_json::{Value, json};
use std::path::Path;

fn step(kind: &str, input: &[u8], charge: Envelope) -> Value {
    json!({
        "kind":kind, "capability":"clock", "revision":1, "selection_digest":"clock-selection",
        "input_digest":blake3::hash(input).as_bytes(), "charge":charge
    })
}

fn provider(input: &[u8]) -> Value {
    step(
        "provider",
        input,
        Envelope::not_applicable().with_execution_duration_ms(AdmissionBound::Bounded(40)),
    )
}

fn account(generation: u64) -> Value {
    let reservation = Envelope::not_applicable()
        .with_execution_duration_ms(AdmissionBound::Bounded(100))
        .with_nested_invocations(InvocationCounts::new(0, 1));
    let mut entries = Vec::new();
    if generation >= 6 {
        entries.push(provider(b"compare clocks"));
    }
    if generation >= 7 {
        entries.push(step(
            "read_file",
            b"second-clock",
            Envelope::not_applicable(),
        ));
    }
    json!({"reservation":reservation, "entries":entries})
}

// The last queued edit selects a model with one file tool. The dispatch
// freezes at four, before the executor supplies its reservation at five.
fn model(generation: u64) -> TestResult<Value> {
    let mut row = task(generation);
    if generation < 3 {
        return Ok(row);
    }
    let tools = [TaskTool::ReadFile];
    let paths = json!([{"path":std::env::temp_dir(), "write":false}]);
    *row.pointer_mut("/definition/capability/categories")
        .ok_or("missing category")? = json!([{"type":"model"}]);
    let definition = row
        .get_mut("definition")
        .and_then(Value::as_object_mut)
        .ok_or("missing definition")?;
    definition.insert("tools".into(), json!(tools));
    definition.insert("paths".into(), paths.clone());
    let definition = Value::Object(definition.clone());
    if let Some(start) = row.get_mut("frozen").and_then(Value::as_object_mut) {
        start.insert("definition".into(), definition);
        let dispatch = start
            .get_mut("dispatch")
            .and_then(Value::as_object_mut)
            .ok_or("missing dispatch")?;
        dispatch.insert("task_tools".into(), json!(tools));
        dispatch.insert("maximum_tool_calls".into(), json!(1));
        dispatch.insert("native_path_claims".into(), paths);
        dispatch.insert(
            "resolution".into(),
            json!({"capability":"clock", "descriptor_revision":1, "digest":"clock-selection"}),
        );
        if generation >= 5 {
            start.insert("steps".into(), account(generation));
        }
    }
    Ok(row)
}

fn claim() -> NativePathClaim {
    let path = std::env::temp_dir();
    NativePathClaim {
        owner: "try-1".into(),
        roots: vec![NativePathRoot {
            requested: path.clone(),
            physical: path,
            identity: "clock-inputs".into(),
            write: false,
        }],
    }
}

fn through(root: &Path, last: u64) -> TestResult<RedbStore> {
    let store = RedbStore::open_with_config(config(root))?;
    let claim = claim();
    for generation in 1..=last {
        let key = (generation == 1).then_some("create");
        if generation == 5 {
            store.claim_native_paths(&claim)?;
        }
        store.commit_workflow(change(generation, model(generation)?, key)?)?;
        if generation == 9 {
            store.release_native_paths(&claim.owner)?;
        }
        check_task(&store, generation, model(generation)?)?;
    }
    Ok(store)
}

fn refuse(
    store: &RedbStore,
    generation: u64,
    previous: &Value,
    proposal: Value,
    reason: &str,
) -> TestResult {
    let before = store.workflow_storage_usage()?;
    let original = store
        .workflow_receipt("alice", "create")?
        .ok_or("lost creation")?;
    let request = change(generation + 1, proposal, Some("refused"))?;
    let outcome = store.commit_workflow(request);
    assert!(
        matches!(outcome, Err(PersistenceError::Bounds { .. })),
        "expected the store to refuse {reason}"
    );
    assert!(store.workflow_receipt("alice", "refused")?.is_none());
    assert_eq!(store.workflow_receipt("alice", "create")?, Some(original));
    assert_eq!(store.workflow_storage_usage()?, before);
    check_task(store, generation, previous.clone())
}

#[test]
fn each_step_and_its_reservation_survive_later_writes() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = through(root.path(), 7)?;
    let prior = model(7)?;
    for (path, replacement) in [
        ("/frozen/steps", account(6)),
        ("/frozen/steps/entries/0", provider(b"other request")),
        (
            "/frozen/steps/entries/0/charge/execution_duration_ms/maximum",
            json!(30),
        ),
        (
            "/frozen/steps/reservation/nested_invocations/model",
            json!(2),
        ),
    ] {
        let mut altered = prior.clone();
        *altered.pointer_mut(path).ok_or("missing field")? = replacement;
        refuse(&store, 7, &prior, altered, path)?;
    }
    let mut removed = prior.clone();
    removed
        .get_mut("frozen")
        .and_then(Value::as_object_mut)
        .ok_or("missing start")?
        .remove("steps")
        .ok_or("missing steps")?;
    refuse(&store, 7, &prior, removed, "withdrawn account")
}

#[test]
fn an_account_cannot_be_added_before_or_after_entry() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = through(root.path(), 3)?;
    let mut early = model(4)?;
    early
        .get_mut("frozen")
        .and_then(Value::as_object_mut)
        .ok_or("missing start")?
        .insert("steps".into(), account(5));
    refuse(&store, 3, &model(3)?, early, "unentered account")?;
    store.commit_workflow(change(4, model(4)?, None)?)?;
    store.claim_native_paths(&claim())?;
    let mut legacy = model(5)?;
    legacy
        .get_mut("frozen")
        .and_then(Value::as_object_mut)
        .ok_or("missing start")?
        .remove("steps")
        .ok_or("missing steps")?;
    store.commit_workflow(change(5, legacy.clone(), None)?)?;
    refuse(&store, 5, &legacy, model(5)?, "invented reservation")
}

#[test]
fn stop_or_uncertainty_prevents_a_later_step() -> TestResult {
    for (field, value) in [
        ("stop_requested", json!(true)),
        ("state", json!("uncertain")),
    ] {
        let root = tempfile::tempdir()?;
        let store = through(root.path(), 6)?;
        let mut prior = model(6)?;
        *prior.get_mut(field).ok_or("missing field")? = value;
        store.commit_workflow(change(7, prior.clone(), None)?)?;
        refuse(&store, 7, &prior, model(7)?, field)?;
    }
    Ok(())
}

#[test]
fn settlement_keeps_the_prefix_but_closes_the_step_sequence() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = through(root.path(), 9)?;
    let usage = store.workflow_storage_usage()?;
    drop(store);
    crate::check_charges(root.path(), usage)?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let settled = model(9)?;
    let mut late = settled.clone();
    late.pointer_mut("/frozen/steps/entries")
        .and_then(Value::as_array_mut)
        .ok_or("missing steps")?
        .push(provider(b"read reply"));
    refuse(&store, 9, &settled, late, "step after settlement")?;
    store.commit_workflow(change(10, settled.clone(), None)?)?;
    check_task(&store, 10, settled)
}

#[test]
#[cfg(feature = "test-admin")]
fn interrupted_tool_entry_keeps_the_provider_prefix_and_exact_receipt() -> TestResult {
    super::interrupted_append(7, Some("tool"), through, model)
}
