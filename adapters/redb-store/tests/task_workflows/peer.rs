//! The first terminal and a later authenticated observation have independent
//! histories. Check the release and the receipt in the same writer as both.
use super::{check_charges, commit, config, failures, producer, proofs::refused};
use milkdrift_blueprint::TaskId;
use milkdrift_capability::PeerId;
use milkdrift_peer_protocol::{PeerExecutionId, ServingCaller};
use milkdrift_persistence::{
    ArtifactPublicationId, ArtifactStore, BeginArtifactPublication, TimestampMillis,
    WorkflowCommit, WorkflowCommitOutcome, WorkflowDependency, WorkflowReader,
    WorkflowStorageLimits, WorkflowStore, WorkflowWakeReason::Peer, WorkflowWakeTimes,
    serving_invocation_identity,
};
use milkdrift_redb_store::RedbStore;
use milkdrift_workspace::{
    ArtifactId, ArtifactMetadata, ArtifactProvenance, ArtifactReference, ArtifactRetention,
    ArtifactSensitivity, CausalId, CausalReference, ContentDigest, MediaType, WorkspaceBudget,
    WorkspaceUsage,
};
use serde_json::{Value, json};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn task(work: &mut WorkflowCommit) -> TestResult<&mut Value> {
    work.task_rows
        .get_mut(&TaskId::new("task-one")?)
        .ok_or_else(|| "lost task".into())
}

fn set(work: &mut WorkflowCommit, path: &str, value: Value) -> TestResult {
    *task(work)?.pointer_mut(path).ok_or("lost field")? = value;
    Ok(())
}

fn advance(work: &mut WorkflowCommit, key: Option<&str>) -> TestResult {
    work.expected_generation = Some(work.snapshot.generation);
    work.snapshot.generation += 1;
    work.command = commit("brief", work.snapshot.generation, key)?.command;
    Ok(())
}

fn entered() -> TestResult<WorkflowCommit> {
    let mut work = commit("brief", 1, Some("create"))?;
    producer(&mut work, "one", 1000)?;
    task(&mut work)?
        .pointer_mut("/frozen/dispatch")
        .and_then(Value::as_object_mut)
        .ok_or("lost dispatch")?
        .insert(
            "resolution".into(),
            json!({"peer":"server","descriptor_revision":7}),
        );
    Ok(work)
}

fn bind(work: &mut WorkflowCommit) -> TestResult {
    task(work)?
        .get_mut("frozen")
        .and_then(Value::as_object_mut)
        .ok_or("lost start")?
        .insert(
            "peer".into(),
            json!({
                "binding":{"peer":"server","caller":"client","request":"request:one",
                    "request_digest":format!("b3_{}","a".repeat(64)),"invocation":"one",
                    "deadline_unix_ms":124,"catalog_generation":3,"registration_generation":7},
                "attempts":0,"retry_at":0,"dispute":null,"resolution":null
            }),
        );
    Ok(())
}

fn wake(work: &mut WorkflowCommit, time: Option<u64>) {
    work.snapshot.activity.wakes = Some(WorkflowWakeTimes {
        peer: time.map(TimestampMillis::new),
        ..Default::default()
    });
}

fn uncertain(work: &mut WorkflowCommit, terminal: bool) -> TestResult {
    advance(work, None)?;
    set(work, "/state", json!("uncertain"))?;
    if terminal {
        let report = json!({"status":"uncertain","outputs":[]});
        set(
            work,
            "/frozen/reports",
            json!([{"invocation":"one","sequence":1,"kind":{"type":"terminal","terminal":report}}]),
        )?;
        set(
            work,
            "/result",
            json!({"terminal":report,"outputs":{},"recorded_at":8}),
        )?;
    }
    wake(work, Some(0));
    Ok(())
}

fn resolve(work: &mut WorkflowCommit, result: Value) -> TestResult {
    advance(work, Some("resolve"))?;
    set(
        work,
        "/state",
        if result.is_null() {
            json!("failed")
        } else {
            json!("completed")
        },
    )?;
    set(work, "/ended_at", json!(10))?;
    set(work, "/frozen/peer/retry_at", Value::Null)?;
    set(
        work,
        "/frozen/peer/resolution",
        json!({
            "execution":"execution-one","sequence":4,"archived":true,"proof_digest":"b".repeat(64),
            "status":"success","result":result,"recorded_at":10,
        }),
    )?;
    work.snapshot.open_outputs.clear();
    work.snapshot.entered_invocations.clear();
    wake(work, None);
    Ok(())
}

#[test]
fn peer_handoff_reserves_late_links_and_drives_only_uncertain_wakes() -> TestResult {
    let root = tempfile::tempdir()?;
    let open = || RedbStore::open_with_config(config(root.path()));
    let store = open()?;
    let mut work = entered()?;
    let mut premature = work.clone();
    bind(&mut premature)?;
    refused(&store, premature, "binding before entry")?;
    store.commit_workflow(work.clone())?;
    let prior = store.workflow_storage_usage()?;
    drop(store);
    advance(&mut work, None)?;
    bind(&mut work)?;
    let limited = RedbStore::open_with_config(config(root.path()).with_workflow_limits(
        WorkflowStorageLimits {
            history_bytes: prior.history_bytes
                + prior.reserved_bytes
                + prior.artifact_reserved_bytes,
            ..Default::default()
        },
    ))?;
    refused(&limited, work.clone(), "no room for late proof")?;
    drop(limited);
    let store = open()?;
    store.commit_workflow(work.clone())?;
    assert_eq!(
        store.workflow_storage_usage()?.reserved_bytes,
        prior.reserved_bytes + 65 * 2048
    );
    assert_eq!(store.next_workflow_wake(Peer)?, None);
    uncertain(&mut work, true)?;
    let mut missing = work.clone();
    wake(&mut missing, None);
    refused(&store, missing, "omitted peer lookup")?;
    store.commit_workflow(work.clone())?;
    let page = store.workflow_wakes(Peer, TimestampMillis::new(0), None, 2)?;
    assert_eq!(page.items.len(), 1);
    let due = page.items.first().ok_or("lost peer wake")?;
    assert!(
        store
            .reschedule_workflow_wake(due, Some(TimestampMillis::new(20)))
            .is_err()
    );
    advance(&mut work, None)?;
    set(&mut work, "/frozen/peer/attempts", json!(1))?;
    set(&mut work, "/frozen/peer/retry_at", json!(1010))?;
    wake(&mut work, Some(1010));
    store.commit_workflow(work.clone())?;
    let usage = store.workflow_storage_usage()?;
    drop(store);
    check_charges(root.path(), usage)?;
    let store = open()?;
    assert_eq!(
        store.next_workflow_wake(Peer)?,
        Some(TimestampMillis::new(1010))
    );
    assert!(
        store
            .workflow_wakes(Peer, TimestampMillis::new(1009), None, 1)?
            .items
            .is_empty()
    );
    for (field, value) in [
        (
            "/frozen/peer/binding/request_digest",
            json!(format!("b3_{}", "e".repeat(64))),
        ),
        ("/frozen/peer/attempts", json!(0)),
        ("/frozen/peer", Value::Null),
        ("/result/recorded_at", json!(10)),
    ] {
        let mut bad = work.clone();
        advance(&mut bad, None)?;
        set(&mut bad, field, value)?;
        refused(&store, bad, field)?;
    }
    resolve(&mut work, Value::Null)?;
    let mut bad = work.clone();
    set(&mut bad, "/state", json!("completed"))?;
    refused(&store, bad, "success with unavailable content")?;
    store.commit_workflow(work.clone())?;
    assert_eq!(store.next_workflow_wake(Peer)?, None);
    assert_eq!(store.workflow_storage_usage()?.artifact_reserved_bytes, 0);
    assert!(failures(&store)?.is_empty());
    drop(store);
    let store = open()?;
    let id = work.snapshot.workflow.clone();
    assert!(matches!(
        store.commit_workflow(work.clone())?,
        WorkflowCommitOutcome::Replay(_)
    ));
    let mut bad = work.clone();
    bad.command.as_mut().ok_or("no command")?.canonical_request = br#"{"other":true}"#.to_vec();
    assert!(store.commit_workflow(bad).is_err());
    let pending = store.workflow_settlements(&id, work.snapshot.generation, None, 2)?;
    assert_eq!(pending.len(), 1);
    let release = pending.first().ok_or("no release")?;
    store.acknowledge_workflow_settlement(release)?;
    store.acknowledge_workflow_settlement(release)?;
    advance(&mut work, Some("conflict"))?;
    set(&mut work, "/frozen/peer/dispute", json!("c".repeat(64)))?;
    store.commit_workflow(work.clone())?;
    assert!(
        store
            .workflow_settlements(&id, work.snapshot.generation, None, 2)?
            .is_empty()
    );
    advance(&mut work, None)?;
    let mut altered = work.clone();
    set(
        &mut altered,
        "/frozen/peer/resolution/proof_digest",
        json!("d".repeat(64)),
    )?;
    refused(&store, altered, "competing resolution")?;
    set(&mut work, "/frozen/peer/dispute", Value::Null)?;
    refused(&store, work, "discarded dispute")?;
    let usage = store.workflow_storage_usage()?;
    drop(store);
    check_charges(root.path(), usage)
}

fn pending(store: &RedbStore) -> TestResult<WorkflowCommit> {
    let mut work = entered()?;
    store.commit_workflow(work.clone())?;
    advance(&mut work, None)?;
    bind(&mut work)?;
    store.commit_workflow(work.clone())?;
    uncertain(&mut work, false)?;
    store.commit_workflow(work.clone())?;
    Ok(work)
}

#[test]
fn retry_can_grow_every_copy_of_its_timestamp_at_exact_capacity() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut work = pending(&store)?;
    advance(&mut work, None)?;
    task(&mut work)?
        .as_object_mut()
        .ok_or("lost task")?
        .insert("stop_requested".into(), false.into());
    work.snapshot.work_index =
        Some(json!([{"live":{"task-one":{"stage":{"frozen":{"peer_due":0}}}}}]));
    store.commit_workflow(work.clone())?;
    let usage = store.workflow_storage_usage()?;
    let exact = usage.history_bytes + usage.reserved_bytes + usage.artifact_reserved_bytes;
    drop(store);
    let store = RedbStore::open_with_config(config(root.path()).with_workflow_limits(
        WorkflowStorageLimits {
            history_bytes: exact,
            ..Default::default()
        },
    ))?;
    advance(&mut work, None)?;
    set(&mut work, "/frozen/peer/attempts", json!(1))?;
    set(&mut work, "/frozen/peer/retry_at", json!(u64::MAX))?;
    wake(&mut work, Some(u64::MAX));
    work.snapshot.work_index =
        Some(json!([{"live":{"task-one":{"stage":{"frozen":{"peer_due":u64::MAX}}}}}]));
    // Runtime pays for the 19 extra digits in its own frozen request.
    // The store protects the index, header and snapshot separately.
    work.snapshot.reserved_bytes -= 19;
    store.commit_workflow(work)?;
    let usage = store.workflow_storage_usage()?;
    assert_eq!(
        usage.history_bytes + usage.reserved_bytes + usage.artifact_reserved_bytes,
        exact
    );
    assert_eq!(
        store.next_workflow_wake(Peer)?,
        Some(TimestampMillis::new(u64::MAX))
    );
    drop(store);
    check_charges(root.path(), usage)
}

#[test]
fn exhausted_peer_keeps_its_hold_and_first_dispute_blocks_resolution() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut work = pending(&store)?;
    for (attempt, due) in [(1, Some(1000)), (2, Some(6000)), (3, None)] {
        advance(&mut work, None)?;
        set(&mut work, "/frozen/peer/attempts", json!(attempt))?;
        set(&mut work, "/frozen/peer/retry_at", json!(due))?;
        wake(&mut work, due);
        store.commit_workflow(work.clone())?;
        assert_eq!(
            store.next_workflow_wake(Peer)?,
            due.map(TimestampMillis::new)
        );
    }
    advance(&mut work, Some("dispute"))?;
    set(&mut work, "/frozen/peer/dispute", json!("d".repeat(64)))?;
    store.commit_workflow(work.clone())?;
    assert_eq!(
        store.workflow_storage_usage()?.artifact_reserved_bytes,
        1000
    );
    assert!(
        store
            .workflow_settlements(&work.snapshot.workflow, work.snapshot.generation, None, 2)?
            .is_empty()
    );
    resolve(&mut work, Value::Null)?;
    refused(&store, work, "resolution after dispute")?;
    assert!(failures(&store)?.is_empty());
    Ok(())
}

fn transfer(store: &RedbStore, artifact: &str, execution: &str) -> TestResult<Value> {
    let peer = PeerId::new("server")?;
    let invocation = serving_invocation_identity(
        &peer,
        &ServingCaller::peer(&peer, &PeerId::new("client")?),
        &PeerExecutionId::new(execution)?,
    )?;
    let bytes = b"evidence";
    let reference = ArtifactReference::new(
        ArtifactId::new(artifact)?,
        ContentDigest::for_bytes(bytes),
        MediaType::new("text/plain")?,
        bytes.len() as u64,
    );
    let request = BeginArtifactPublication::for_transfer(
        ArtifactPublicationId::new(artifact)?,
        peer.clone(),
        CausalId::new(artifact)?,
        ArtifactMetadata::new(
            reference.clone(),
            ArtifactSensitivity::Public,
            ArtifactRetention::WhileReferenced,
            ArtifactProvenance::new(
                CausalReference::PeerClaim {
                    peer: peer.clone(),
                    reference: Box::new(CausalReference::HostInvocation {
                        host: peer,
                        invocation,
                    }),
                },
                Vec::new(),
            )?,
        )?,
        WorkspaceBudget::new(1, 1000, 1000)?,
        WorkspaceUsage::EMPTY,
    )?;
    store.begin_publication(&request)?;
    store.write_chunk(request.publication(), 0, bytes)?;
    store.commit_publication(request.publication())?;
    assert!(store.is_committed(&reference)?);
    Ok(
        json!({"identity":artifact,"digest":reference.digest().to_hex(),"media_type":"text/plain","size_bytes":bytes.len()}),
    )
}

#[test]
fn ordinary_terminal_consumes_no_peer_lookup_and_retains_transfer_references() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut work = entered()?;
    store.commit_workflow(work.clone())?;
    advance(&mut work, None)?;
    bind(&mut work)?;
    store.commit_workflow(work.clone())?;
    let reference = transfer(&store, "direct", "execution-one")?;
    let terminal = json!({"status":"success","outputs":[reference]});
    advance(&mut work, None)?;
    set(&mut work, "/state", json!("completed"))?;
    set(&mut work, "/ended_at", json!(10))?;
    set(
        &mut work,
        "/frozen/reports",
        json!([
            {"invocation":"one","sequence":1,"kind":{"type":"output","name":"proof","reference":reference}},
            {"invocation":"one","sequence":2,"kind":{"type":"terminal","terminal":terminal}},
        ]),
    )?;
    set(
        &mut work,
        "/result",
        json!({"terminal":terminal,"outputs":{"proof":reference},"recorded_at":10}),
    )?;
    work.snapshot.open_outputs.clear();
    work.snapshot.entered_invocations.clear();
    let id = work.snapshot.workflow.clone();
    let generation = work.snapshot.generation;
    store.commit_workflow(work)?;
    assert_eq!(store.next_workflow_wake(Peer)?, None);
    assert_eq!(store.workflow_storage_usage()?.artifact_reserved_bytes, 0);
    assert_eq!(
        store.workflow_dependents(
            &id,
            generation,
            WorkflowDependency::Artifact("direct"),
            None,
            1
        )?,
        [TaskId::new("task-one")?]
    );
    assert!(failures(&store)?.is_empty());
    Ok(())
}

#[test]
fn late_output_requires_the_committed_transfer_for_the_exact_serving_invocation() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let work = pending(&store)?;
    let foreign = transfer(&store, "foreign", "other-execution")?;
    let reference = transfer(&store, "proof", "execution-one")?;
    let observation = |output: &Value| -> TestResult<WorkflowCommit> {
        let mut update = work.clone();
        resolve(
            &mut update,
            json!({"terminal":{"status":"success","outputs":[output]},
            "outputs":{"proof":output},"recorded_at":10}),
        )?;
        Ok(update)
    };
    refused(&store, observation(&foreign)?, "another serving invocation")?;
    for (field, value) in [
        ("identity", json!("missing")),
        ("media_type", json!("image/png")),
        ("digest", json!("a".repeat(64))),
        ("size_bytes", json!(20)),
    ] {
        let mut forged = reference.clone();
        *forged.get_mut(field).ok_or("missing field")? = value;
        refused(&store, observation(&forged)?, field)?;
    }
    let mut settled = observation(&reference)?;
    let id = settled.snapshot.workflow.clone();
    let generation = settled.snapshot.generation;
    let expected = task(&mut settled)?.clone();
    store.commit_workflow(settled)?;
    drop(store);
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert_eq!(
        store.workflow_dependents(
            &id,
            generation,
            WorkflowDependency::Artifact("proof"),
            None,
            1
        )?,
        [TaskId::new("task-one")?]
    );
    let page = store.workflow_tasks(&id, generation, None, 1)?;
    assert_eq!(page.items.first().map(|(_, row)| row), Some(&expected));
    assert!(failures(&store)?.is_empty());
    let usage = store.workflow_storage_usage()?;
    drop(store);
    check_charges(root.path(), usage)
}
