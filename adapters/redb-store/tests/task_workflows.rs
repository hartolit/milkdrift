//! Fresh task storage refuses stale/conflicting writes and protects settlement capacity.

use milkdrift_blueprint::WorkflowId;
use milkdrift_persistence::{
    PersistenceError, TimestampMillis, WorkflowCommandAcceptance, WorkflowCommit,
    WorkflowCommitOutcome, WorkflowReader, WorkflowSnapshot, WorkflowStorageLimits, WorkflowStore,
};
use milkdrift_redb_store::{RedbStore, RedbStoreConfig};

#[path = "task_workflows/accounting.rs"]
mod accounting;
use accounting::{check_charges, failures};
#[path = "task_workflows/actions.rs"]
mod actions;
#[path = "task_workflows/active.rs"]
mod active;
#[path = "task_workflows/claims.rs"]
mod claims;
#[path = "task_workflows/decisions.rs"]
mod decisions;
#[path = "support/dispatch.rs"]
mod dispatch;
#[path = "task_workflows/facts.rs"]
mod facts;
#[path = "task_workflows/lineages.rs"]
mod lineages;
#[path = "task_workflows/management.rs"]
mod management;
#[path = "task_workflows/methods.rs"]
mod methods;
#[path = "task_workflows/peer.rs"]
mod peer;
#[path = "task_workflows/projects.rs"]
mod projects;
#[path = "task_workflows/proofs.rs"]
mod proofs;
use proofs::{producer, settle};
#[path = "task_workflows/references.rs"]
mod references;
#[path = "task_workflows/retention.rs"]
mod retention;
#[path = "task_workflows/scheduling.rs"]
mod scheduling;
#[path = "task_workflows/settlements.rs"]
mod settlements;
#[path = "task_workflows/wakes.rs"]
mod wakes;

#[cfg(feature = "test-admin")]
#[path = "support/fault.rs"]
mod fault;
#[cfg(feature = "test-admin")]
#[path = "task_workflows/inputs.rs"]
mod inputs;

struct FixedClock;
impl milkdrift_redb_store::StoreClock for FixedClock {
    fn now(&self) -> Result<TimestampMillis, PersistenceError> {
        Ok(TimestampMillis::new(10))
    }
}

fn config(root: &std::path::Path) -> RedbStoreConfig {
    RedbStoreConfig::new(root).with_clock(std::sync::Arc::new(FixedClock))
}

fn commit(
    id: &str,
    generation: u64,
    key: Option<&str>,
) -> Result<WorkflowCommit, Box<dyn std::error::Error>> {
    Ok(WorkflowCommit {
        project_id: None,
        project_guard: None,
        method_activation: None,
        released_pins: Default::default(),
        lineage_changes: Default::default(),
        input_bindings: Vec::new(),
        task_rows: Default::default(),
        expected_generation: if generation == 1 {
            None
        } else {
            generation.checked_sub(1)
        },
        snapshot: WorkflowSnapshot {
            load: None,
            work_index: None,
            input_heads: Default::default(),
            task_bytes: 0,
            workflow: WorkflowId::new(id)?,
            generation,
            title: id.to_owned(),
            description: "Input-dependent task".to_owned(),
            owner_actor: "alice".to_owned(),
            updated_at: TimestampMillis::new(10),
            document: serde_json::json!({"state":"queued"}),
            entered_invocations: Vec::new(),
            managed_executions: Vec::new(),
            activity: Default::default(),
            unentered_output_bytes: 0,
            open_outputs: Default::default(),
            reserved_bytes: 4096,
            reserved_receipts: 1,
        },
        command: key.map(|key| WorkflowCommandAcceptance {
            reserved_action: None,
            actor: "alice".to_owned(),
            key: key.to_owned(),
            canonical_request: br#"{"input":"one"}"#.to_vec(),
            result: serde_json::json!({"workflow":id,"aliases":{"first":"task-1"}}),
        }),
    })
}

#[test]
fn task_output_requires_durable_entry_proof_in_the_same_workflow()
-> Result<(), Box<dyn std::error::Error>> {
    use milkdrift_capability::InvocationId;
    use milkdrift_persistence::{ArtifactPublicationId, ArtifactStore, BeginArtifactPublication};
    use milkdrift_workspace::{
        ArtifactId, ArtifactMetadata, ArtifactProvenance, ArtifactReference, ArtifactRetention,
        ArtifactSensitivity, CausalReference, ContentDigest, MediaType, RunId, WorkspaceBudget,
        WorkspaceUsage,
    };
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let invocation = InvocationId::new("entered-task")?;
    let task = milkdrift_blueprint::TaskId::new("report")?;
    let mut prepared = commit("workflow-provenance", 1, Some("create-proof"))?;
    prepared.snapshot.activity.task_count = 1;
    let row = dispatch::row(
        &prepared.snapshot.workflow,
        &task,
        &invocation,
        1,
        false,
        None,
    );
    prepared.task_rows.insert(task.clone(), row);
    store.commit_workflow(prepared)?;
    let mut other = commit("workflow-other", 1, None)?;
    producer(&mut other, invocation.as_str(), 64)?;
    store.commit_workflow(other)?;
    let bytes = b"task report";
    let reference = ArtifactReference::new(
        ArtifactId::new("task-report")?,
        ContentDigest::for_bytes(bytes),
        MediaType::new("text/plain")?,
        bytes.len() as u64,
    );
    let request = BeginArtifactPublication::new(
        ArtifactPublicationId::new("task-report-publication")?,
        RunId::new("workflow-provenance")?,
        ArtifactMetadata::new(
            reference.clone(),
            ArtifactSensitivity::Public,
            ArtifactRetention::WhileReferenced,
            ArtifactProvenance::new(
                CausalReference::Invocation {
                    invocation: invocation.clone(),
                },
                Vec::new(),
            )?,
        )?,
        WorkspaceBudget::new(64, 64, 64)?,
        WorkspaceUsage::EMPTY,
    )?;
    let bounded = request.clone().with_task_output_limit(64)?;
    let before = store.workflow_storage_usage()?;
    assert!(matches!(
        store.begin_publication(&bounded),
        Err(PersistenceError::NotFound {
            entity: "task_artifact_provenance_invocation",
            ..
        })
    ));
    assert_eq!(store.workflow_storage_usage()?, before);
    assert!(!store.is_committed(&reference)?);
    let mut entry = commit("workflow-provenance", 2, None)?;
    entry.snapshot.activity.task_count = 1;
    entry.snapshot.entered_invocations.push(invocation.clone());
    entry.snapshot.open_outputs.insert(invocation.clone(), 64);
    let row = dispatch::row(&entry.snapshot.workflow, &task, &invocation, 1, true, None);
    entry.task_rows.insert(task, row);
    store.commit_workflow(entry)?;
    let before = store.workflow_storage_usage()?;
    assert!(matches!(
        store.begin_publication(&request),
        Err(PersistenceError::Bounds {
            location: "task_storage",
            ..
        })
    ));
    assert_eq!(store.workflow_storage_usage()?, before);
    assert_eq!(
        store.artifact_usage(request.owner())?,
        WorkspaceUsage::EMPTY
    );
    store.begin_publication(&bounded)?;
    store.write_chunk(bounded.publication(), 0, bytes)?;
    store.commit_publication(bounded.publication())?;
    let charged = store.workflow_storage_usage()?;
    assert_eq!(
        charged.artifact_reserved_bytes,
        before.artifact_reserved_bytes - reference.size_bytes()
    );
    assert!(store.is_committed(&reference)?);
    let mut duplicate = commit("workflow-provenance", 3, None)?;
    duplicate.snapshot.activity.task_count = 1;
    assert!(store.commit_workflow(duplicate.clone()).is_err());
    duplicate
        .snapshot
        .open_outputs
        .insert(invocation.clone(), 64);
    duplicate.snapshot.entered_invocations = vec![invocation.clone(), invocation];
    assert!(store.commit_workflow(duplicate).is_err());
    drop(store);
    let reopened = RedbStore::open_with_config(config(root.path()))?;
    assert!(reopened.is_committed(&reference)?);
    assert!(matches!(
        reopened.begin_publication(&request),
        Err(PersistenceError::ImmutableConflict {
            entity: "artifact_publication",
            ..
        })
    ));
    assert_eq!(
        reopened.begin_publication(&bounded)?.committed_metadata(),
        Some(bounded.metadata())
    );
    assert_eq!(reopened.workflow_storage_usage()?, charged);
    assert_eq!(
        reopened
            .workflow(&WorkflowId::new("workflow-provenance")?)?
            .ok_or("missing task workflow")?
            .entered_invocations
            .len(),
        1
    );
    Ok(())
}

#[test]
fn a_late_first_publication_cannot_raise_or_omit_the_task_ceiling()
-> Result<(), Box<dyn std::error::Error>> {
    use milkdrift_blueprint::MAX_TASK_OUTPUT_BYTES;
    use milkdrift_persistence::ArtifactStore;

    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut work = commit("late-first", 1, None)?;
    producer(&mut work, "closed", MAX_TASK_OUTPUT_BYTES)?;
    store.commit_workflow(work.clone())?;
    settle(&mut work, "closed")?;
    store.commit_workflow(work)?;
    let before = store.workflow_storage_usage()?;
    assert_eq!(before.artifact_reserved_bytes, 0);
    let bytes = b"late result";
    let request = output_request(
        &store,
        "late-report",
        "late-first",
        bytes,
        Some("closed"),
        None,
    )?;
    let excessive = request
        .clone()
        .with_task_output_limit(MAX_TASK_OUTPUT_BYTES + 1)?;
    for invalid in [&request, &excessive] {
        assert!(matches!(
            store.begin_publication(invalid),
            Err(PersistenceError::Bounds {
                location: "task_storage",
                ..
            })
        ));
        assert_eq!(store.workflow_storage_usage()?, before);
    }
    let valid = request.with_task_output_limit(MAX_TASK_OUTPUT_BYTES)?;
    store.begin_publication(&valid)?;
    store.write_chunk(valid.publication(), 0, bytes)?;
    store.commit_publication(valid.publication())?;
    assert!(store.is_committed(valid.metadata().reference())?);
    assert_eq!(store.workflow_storage_usage()?.artifact_reserved_bytes, 0);
    Ok(())
}

#[test]
fn an_absent_or_transplanted_entry_proof_cannot_fund_output()
-> Result<(), Box<dyn std::error::Error>> {
    use milkdrift_persistence::ArtifactStore;

    use redb::ReadableTable;
    for transplant in [false, true] {
        let root = tempfile::tempdir()?;
        let store = RedbStore::open_with_config(config(root.path()))?;
        for run in ["one", "two"] {
            let mut work = commit(run, 1, None)?;
            producer(&mut work, "producer", 1000)?;
            store.commit_workflow(work)?;
        }
        let before = store.workflow_storage_usage()?;
        drop(store);
        let db = redb::Database::open(root.path().join("milkdrift.redb"))?;
        let write = db.begin_write()?;
        {
            let mut table = write.open_table(redb::TableDefinition::<&str, &[u8]>::new(
                "milkdrift.v2.tasks.proofs",
            ))?;
            assert!(table.remove("3:oneproducer")?.is_some());
            if transplant {
                let other = table
                    .get("3:twoproducer")?
                    .ok_or("missing second proof")?
                    .value()
                    .to_vec();
                table.insert("3:oneproducer", other.as_slice())?;
            }
        }
        write.commit()?;
        drop(db);
        let store = RedbStore::open_with_config(config(root.path()))?;
        let report = output_request(
            &store,
            "unsafe",
            "one",
            &[0; 20],
            Some("producer"),
            Some(1000),
        )?;
        assert!(store.begin_publication(&report).is_err());
        assert_eq!(store.workflow_storage_usage()?, before);
        let other = output_request(
            &store,
            "safe",
            "two",
            &[0; 20],
            Some("producer"),
            Some(1000),
        )?;
        store.begin_publication(&other)?;
        store.abort_publication(other.publication())?;
        assert_eq!(store.workflow_storage_usage()?, before);
    }
    Ok(())
}

#[test]
fn task_exact_receipt_cas_and_discovery_survive_reopen() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let request = commit("workflow-a", 1, Some("request-a"))?;
    let first = {
        let store = RedbStore::open_with_config(config(root.path()))?;
        let WorkflowCommitOutcome::Applied(Some(receipt)) =
            store.commit_workflow(request.clone())?
        else {
            return Err("expected acceptance".into());
        };
        receipt
    };
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert_eq!(
        store.commit_workflow(request.clone())?,
        WorkflowCommitOutcome::Replay(first.clone())
    );
    assert_eq!(store.workflow_receipt("alice", "request-a")?, Some(first));
    assert!(store.workflow_receipt("bob", "request-a")?.is_none());
    let mut conflict = request;
    conflict
        .command
        .as_mut()
        .ok_or("missing command")?
        .canonical_request = br#"{"input":"two"}"#.to_vec();
    assert!(matches!(
        store.commit_workflow(conflict),
        Err(PersistenceError::WorkflowIdempotencyConflict { .. })
    ));
    store.commit_workflow(commit("workflow-a", 2, None)?)?;
    assert!(matches!(
        store.commit_workflow(commit("workflow-a", 2, None)?),
        Err(PersistenceError::WorkflowGenerationConflict { .. })
    ));
    store.commit_workflow(commit("workflow-b", 1, Some("request-b"))?)?;
    let page = store.workflows(None, 1)?;
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items.first().ok_or("missing workflow")?.generation, 2);
    let second = store.workflows(page.next.as_deref(), 1)?;
    assert_eq!(
        second
            .items
            .first()
            .ok_or("missing second workflow")?
            .workflow
            .as_str(),
        "workflow-b"
    );
    assert!(second.next.is_none());
    Ok(())
}

#[test]
fn receipt_exhaustion_still_allows_reserved_stop_and_settlement()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()).with_workflow_limits(
        WorkflowStorageLimits {
            history_bytes: 8192,
            receipt_bytes: 24576,
            receipt_entries: 3,
        },
    ))?;
    store.commit_workflow(commit("workflow-a", 1, Some("request-a"))?)?;
    assert!(matches!(
        store.commit_workflow(commit("workflow-b", 1, Some("request-b"))?),
        Err(PersistenceError::Bounds { .. })
    ));
    let ordinary = commit("workflow-a", 2, Some("another-ordinary"))?;
    assert!(store.commit_workflow(ordinary).is_err());
    let mut stop = commit("workflow-a", 2, Some("stop:workflow-a:task-a"))?;
    stop.command
        .as_mut()
        .ok_or("stop missing receipt")?
        .reserved_action = Some("stop:workflow-a:task-a".into());
    stop.snapshot.reserved_receipts = 0;
    stop.snapshot.document = serde_json::json!({"state":"stop_requested"});
    store.commit_workflow(stop)?;
    let mut settled = commit("workflow-a", 3, None)?;
    settled.snapshot.reserved_bytes = 0;
    settled.snapshot.reserved_receipts = 0;
    settled.snapshot.document =
        serde_json::json!({"state":"stopped","evidence":"process wait returned"});
    store.commit_workflow(settled)?;
    assert!(store.workflow_receipt("alice", "request-a")?.is_some());
    Ok(())
}

#[test]
fn old_schema_refusal_preserves_database_bytes_and_modification_time()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("milkdrift.redb");
    let database = redb::Database::create(&path)?;
    let write = database.begin_write()?;
    {
        let mut metadata = write.open_table(redb::TableDefinition::<&str, u64>::new(
            "milkdrift.v1.metadata",
        ))?;
        metadata.insert("storage_schema_version", 17)?;
        metadata.insert("internal_document_format_version", 20)?;
    }
    write.commit()?;
    drop(database);
    let before = std::fs::read(&path)?;
    let modified = std::fs::metadata(&path)?.modified()?;
    assert!(matches!(
        RedbStore::open(root.path()),
        Err(PersistenceError::UnsupportedVersion {
            document: "storage",
            found: 17,
            supported: 48
        })
    ));
    assert_eq!(std::fs::read(&path)?, before);
    assert_eq!(std::fs::metadata(&path)?.modified()?, modified);
    assert!(!root.path().join("artifacts").exists());
    Ok(())
}

#[cfg(feature = "test-admin")]
#[test]
fn lost_commit_response_recovers_the_exact_acceptance_without_another_transition()
-> Result<(), Box<dyn std::error::Error>> {
    use milkdrift_redb_store::FaultPoint;
    for point in [
        FaultPoint::BeforeCommandCommit,
        FaultPoint::AfterCommandCommit,
    ] {
        let root = tempfile::tempdir()?;
        let request = commit("accepted-work", 1, Some("lost-response"))?;
        let store = RedbStore::open_with_config(
            config(root.path())
                .with_fault_injector(std::sync::Arc::new(fault::FailOnce::new(point))),
        )?;
        assert!(store.commit_workflow(request.clone()).is_err());
        drop(store);
        let reopened = RedbStore::open_with_config(config(root.path()))?;
        let accepted = reopened.workflow_receipt("alice", "lost-response")?;
        assert_eq!(accepted.is_some(), point == FaultPoint::AfterCommandCommit);
        let headers = reopened.workflow_headers(None, 1)?;
        assert_eq!(headers.items.len(), usize::from(accepted.is_some()));
        match (point, reopened.commit_workflow(request)?) {
            (FaultPoint::BeforeCommandCommit, WorkflowCommitOutcome::Applied(Some(_)))
            | (FaultPoint::AfterCommandCommit, WorkflowCommitOutcome::Replay(_)) => {}
            _ => return Err("fault boundary changed acceptance/replay disposition".into()),
        }
        assert_eq!(
            reopened
                .workflow(&WorkflowId::new("accepted-work")?)?
                .ok_or("accepted workflow missing")?
                .generation,
            1
        );
    }
    Ok(())
}

fn output_request(
    store: &RedbStore,
    identity: &str,
    owner: &str,
    bytes: &[u8],
    invocation: Option<&str>,
    output_limit: Option<u64>,
) -> Result<milkdrift_persistence::BeginArtifactPublication, Box<dyn std::error::Error>> {
    use milkdrift_persistence::ArtifactStore;
    use milkdrift_workspace::*;
    let run = RunId::new(owner)?;
    let producer = match invocation {
        Some(invocation) => CausalReference::Invocation {
            invocation: milkdrift_capability::InvocationId::new(invocation)?,
        },
        None => CausalReference::External {
            source: CausalId::new("test-input")?,
        },
    };
    let metadata = ArtifactMetadata::new(
        ArtifactReference::new(
            ArtifactId::new(identity)?,
            ContentDigest::for_bytes(bytes),
            MediaType::new("text/plain")?,
            bytes.len() as u64,
        ),
        ArtifactSensitivity::Public,
        ArtifactRetention::WhileReferenced,
        ArtifactProvenance::new(producer, Vec::new())?,
    )?;
    let request = milkdrift_persistence::BeginArtifactPublication::new(
        milkdrift_persistence::ArtifactPublicationId::new(format!("publication-{identity}"))?,
        run.clone(),
        metadata,
        // Two producers can each publish up to 64 records.
        WorkspaceBudget::new(128, 60_000, 60_000)?,
        store.artifact_usage(&ArtifactOwner::from(&run))?,
    )?;
    Ok(match output_limit {
        Some(limit) => request.with_task_output_limit(limit)?,
        None => request,
    })
}

#[test]
fn artifact_uploads_share_capacity_with_protected_work_and_pending_writes_survive_reopen()
-> Result<(), Box<dyn std::error::Error>> {
    use milkdrift_persistence::ArtifactStore;
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut accepted = commit("capacity-workflow", 1, Some("capacity-create"))?;
    accepted.snapshot.unentered_output_bytes = 8_000;
    producer(&mut accepted, "capacity-invocation", 22_000)?;
    store.commit_workflow(accepted.clone())?;
    let reserve = store.workflow_storage_usage()?;
    assert_eq!(reserve.artifact_reserved_bytes, 30_000);
    drop(store);
    // Include the task's reference reservations and leave room for one
    // pending input. The output must then use its own reserved capacity.
    let settings = || {
        config(root.path()).with_workflow_limits(WorkflowStorageLimits {
            history_bytes: reserve.history_bytes
                + reserve.reserved_bytes
                + reserve.artifact_reserved_bytes
                + 20_000,
            receipt_bytes: 50_000,
            receipt_entries: 8,
        })
    };
    let store = RedbStore::open_with_config(settings())?;
    let excessive = output_request(
        &store,
        "excess-input",
        "input-owner",
        &vec![b'x'; 30_000],
        None,
        None,
    )?;
    assert!(matches!(
        store.begin_publication(&excessive),
        Err(PersistenceError::Bounds { .. })
    ));
    assert_eq!(store.workflow_storage_usage()?, reserve);
    let input = output_request(
        &store,
        "pending-input",
        "input-owner",
        &vec![b'i'; 20_000],
        None,
        None,
    )?;
    store.begin_publication(&input)?;
    store.write_chunk(input.publication(), 0, b"prefix")?;
    assert_eq!(
        store.workflow_storage_usage()?.pending_artifact_bytes,
        20_000
    );
    drop(store);
    let store = RedbStore::open_with_config(settings())?;
    assert_eq!(
        store.workflow_storage_usage()?.pending_artifact_bytes,
        20_000
    );
    let report_bytes = vec![b'r'; 16_000];
    let report = output_request(
        &store,
        "bounded-report",
        "capacity-workflow",
        &report_bytes,
        Some("capacity-invocation"),
        Some(22_000),
    )?;
    store.begin_publication(&report)?;
    assert_eq!(
        store.workflow_storage_usage()?.artifact_reserved_bytes,
        14_000
    );
    store.abort_publication(report.publication())?;
    assert_eq!(
        store.workflow_storage_usage()?.artifact_reserved_bytes,
        30_000
    );
    let report = output_request(
        &store,
        "bounded-report-retry",
        "capacity-workflow",
        &report_bytes,
        Some("capacity-invocation"),
        Some(22_000),
    )?;
    store.begin_publication(&report)?;
    store.write_chunk(report.publication(), 0, &report_bytes)?;
    store.commit_publication(report.publication())?;
    let after_output = store.workflow_storage_usage()?;
    assert_eq!(after_output.artifact_content_bytes, 16_000);
    assert_eq!(after_output.pending_artifact_bytes, 20_000);
    assert_eq!(after_output.artifact_reserved_bytes, 14_000);
    let too_much = output_request(
        &store,
        "second-output",
        "capacity-workflow",
        &vec![b's'; 10_000],
        Some("capacity-invocation"),
        Some(22_000),
    )?;
    assert!(matches!(
        store.begin_publication(&too_much),
        Err(PersistenceError::Bounds { .. })
    ));
    store.abort_publication(input.publication())?;
    assert_eq!(store.workflow_storage_usage()?.pending_artifact_bytes, 0);
    let mut settled = accepted;
    settle(&mut settled, "capacity-invocation")?;
    settled.snapshot.unentered_output_bytes = 0;
    settled.snapshot.reserved_bytes = 0;
    settled.snapshot.reserved_receipts = 0;
    store.commit_workflow(settled)?;
    let final_usage = store.workflow_storage_usage()?;
    assert_eq!(final_usage.artifact_reserved_bytes, 0);
    assert_eq!(final_usage.artifact_content_bytes, 16_000);
    assert!(store.is_committed(report.metadata().reference())?);
    drop(store);
    assert_eq!(
        RedbStore::open_with_config(settings())?.workflow_storage_usage()?,
        final_usage
    );
    Ok(())
}

#[test]
fn settling_one_producer_never_consumes_or_replenishes_anothers_output()
-> Result<(), Box<dyn std::error::Error>> {
    use milkdrift_persistence::ArtifactStore;

    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let workflow = "parallel-outputs";
    let mut work = commit(workflow, 1, Some("both"))?;
    producer(&mut work, "one", 1000)?;
    producer(&mut work, "two", 2000)?;
    let mut missing = work.clone();
    missing.snapshot.entered_invocations.clear();
    assert!(store.commit_workflow(missing).is_err());
    store.commit_workflow(work.clone())?;
    let wrong = output_request(
        &store,
        "wrong-limit",
        workflow,
        &[1; 100],
        Some("one"),
        Some(1200),
    )?;
    assert!(store.begin_publication(&wrong).is_err());
    let saved = output_request(
        &store,
        "saved",
        workflow,
        &[2; 600],
        Some("one"),
        Some(1000),
    )?;
    store.begin_publication(&saved)?;
    store.write_chunk(saved.publication(), 0, &[2; 600])?;
    store.commit_publication(saved.publication())?;
    let pending = output_request(
        &store,
        "pending",
        workflow,
        &[3; 300],
        Some("one"),
        Some(1000),
    )?;
    store.begin_publication(&pending)?;
    assert_eq!(
        store.workflow_storage_usage()?.artifact_reserved_bytes,
        2100
    );
    settle(&mut work, "one")?;
    work.task_rows
        .remove(&milkdrift_blueprint::TaskId::new("task-two")?);
    store.commit_workflow(work.clone())?;
    drop(store);

    let store = RedbStore::open_with_config(config(root.path()))?;
    let usage = store.workflow_storage_usage()?;
    assert_eq!(usage.artifact_reserved_bytes, 2000);
    assert_eq!(usage.artifact_content_bytes, 600);
    assert_eq!(usage.pending_artifact_bytes, 300);
    store.abort_publication(pending.publication())?;
    assert_eq!(
        store.workflow_storage_usage()?.artifact_reserved_bytes,
        2000
    );
    let next = output_request(&store, "next", workflow, &[4; 750], Some("two"), Some(2000))?;
    store.begin_publication(&next)?;
    work.expected_generation = Some(2);
    work.snapshot.generation = 3;
    work.task_rows.clear();
    store.commit_workflow(work)?;
    assert_eq!(
        store.workflow_storage_usage()?.artifact_reserved_bytes,
        1250
    );
    store.abort_publication(next.publication())?;
    assert_eq!(
        store.workflow_storage_usage()?.artifact_reserved_bytes,
        2000
    );
    Ok(())
}

#[test]
fn pending_outputs_remain_charged_after_workflow_releases_its_reservation()
-> Result<(), Box<dyn std::error::Error>> {
    use milkdrift_persistence::ArtifactStore;
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut accepted = commit("pending-workflow", 1, None)?;
    producer(&mut accepted, "pending-invocation", 1000)?;
    store.commit_workflow(accepted.clone())?;
    let report = output_request(
        &store,
        "pending-report",
        "pending-workflow",
        &[b'p'; 500],
        Some("pending-invocation"),
        Some(1000),
    )?;
    store.begin_publication(&report)?;
    settle(&mut accepted, "pending-invocation")?;
    store.commit_workflow(accepted)?;
    let pending = store.workflow_storage_usage()?;
    assert_eq!(pending.artifact_reserved_bytes, 0);
    assert_eq!(pending.pending_artifact_bytes, 500);
    store.abort_publication(report.publication())?;
    let released = store.workflow_storage_usage()?;
    assert_eq!(released.artifact_reserved_bytes, 0);
    assert_eq!(released.pending_artifact_bytes, 0);
    Ok(())
}

#[test]
fn deleted_task_accounting_refuses_reopen_before_a_new_admission()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    store.commit_workflow(commit("accounted", 1, Some("accounted-create"))?)?;
    drop(store);
    let database = redb::Database::open(root.path().join("milkdrift.redb"))?;
    let write = database.begin_write()?;
    write
        .open_table(redb::TableDefinition::<&str, &[u8]>::new(
            "milkdrift.v1.tasks.accounting",
        ))?
        .remove("global")?;
    write.commit()?;
    drop(database);
    assert!(RedbStore::open_with_config(config(root.path())).is_err());
    Ok(())
}

#[test]
fn mandatory_stop_reservation_has_one_durable_actor_owner() -> Result<(), Box<dyn std::error::Error>>
{
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut first = commit("workflow-stops", 1, Some("create-stops"))?;
    first.snapshot.reserved_receipts = 2;
    store.commit_workflow(first)?;
    let mut stop = commit("workflow-stops", 2, Some("stop:workflow-stops:first"))?;
    stop.command
        .as_mut()
        .ok_or("receipt missing")?
        .reserved_action = Some("stop:workflow-stops:first".into());
    let accepted = store.commit_workflow(stop.clone())?;
    assert!(matches!(accepted, WorkflowCommitOutcome::Applied(Some(_))));
    drop(store);
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert!(matches!(
        store.commit_workflow(stop.clone())?,
        WorkflowCommitOutcome::Replay(_)
    ));
    let before = store.workflow_storage_usage()?;
    let mut duplicate = stop;
    duplicate.expected_generation = Some(2);
    duplicate.snapshot.generation = 3;
    duplicate.snapshot.reserved_receipts = 0;
    duplicate.command.as_mut().ok_or("receipt missing")?.actor = "bob".into();
    assert!(store.commit_workflow(duplicate.clone()).is_err());
    assert_eq!(store.workflow_storage_usage()?, before);
    // The second actor may retain an ordinary receipt, but cannot consume the other task's slot.
    duplicate.snapshot.reserved_receipts = 1;
    duplicate
        .command
        .as_mut()
        .ok_or("receipt missing")?
        .reserved_action = None;
    store.commit_workflow(duplicate)?;
    assert_eq!(store.workflow_storage_usage()?.reserved_receipts, 2);
    assert!(
        store
            .workflow_receipt("bob", "stop:workflow-stops:first")?
            .is_some()
    );
    Ok(())
}

#[test]
fn another_version_cannot_replace_the_definition_of_a_frozen_start()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(dir.path()))?;
    let id = milkdrift_blueprint::TaskId::new("one")?;
    let mut creation = commit("frozen", 1, Some("start"))?;
    creation.snapshot.activity.task_count = 1;
    let start = serde_json::json!({
        "id": id, "version": 1, "definition": {"title":"original"},
        "previous_definitions": [], "result":null,
        "frozen":{"accepted_generation":1,"definition":{"title":"original"},
            "inputs":{},"entered":false,"reports":[],
            "dispatch":{"request":{"invocation":"first"},"entry_authorization":{"decision":"first"}}}
    });
    creation.task_rows.insert(id.clone(), start.clone());
    store.commit_workflow(creation)?;
    let mut replacement = commit("frozen", 2, Some("replace"))?;
    replacement.snapshot.activity.task_count = 1;
    let mut next = start;
    *next.get_mut("version").ok_or("version")? = 2.into();
    *next.get_mut("previous_definitions").ok_or("prior")? =
        serde_json::json!([{"title":"original"}]);
    // Even repeating the identical definition would invent a post-start version.
    replacement.task_rows.insert(id, next);
    assert!(store.commit_workflow(replacement).is_err());
    assert!(store.workflow_receipt("alice", "replace")?.is_none());
    Ok(())
}

#[test]
fn task_rows_change_independently_and_cursors_never_cross_generations()
-> Result<(), Box<dyn std::error::Error>> {
    use milkdrift_blueprint::TaskId;
    let dir = tempfile::tempdir()?;
    let id = WorkflowId::new("one")?;
    let a = TaskId::new("task-a")?;
    let b = TaskId::new("task-b")?;
    let read_a = || -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let db = redb::Database::open(dir.path().join("milkdrift.redb"))?;
        let read = db.begin_read()?;
        let table = read.open_table(redb::TableDefinition::<&str, &[u8]>::new(
            "milkdrift.v2.tasks.rows",
        ))?;
        Ok(table
            .get("3:onetask-a")?
            .ok_or("row absent")?
            .value()
            .to_vec())
    };
    let store = RedbStore::open_with_config(config(dir.path()))?;
    let mut created = commit("one", 1, Some("both-tasks"))?;
    created.snapshot.activity.task_count = 2;
    created.task_rows = [
        (
            a.clone(),
            serde_json::json!({"id":"task-a","text":"untouched"}),
        ),
        (
            b.clone(),
            serde_json::json!({"id":"task-b","text":"before"}),
        ),
    ]
    .into();
    store.commit_workflow(created.clone())?;
    let first = store.workflow_tasks(&id, 1, None, 1)?;
    assert_eq!(first.next.as_ref(), Some(&a));
    assert_eq!(first.items.len(), 1);
    assert!(store.workflow_tasks(&id, 1, None, 201).is_err());
    let usage = store.workflow_storage_usage()?;
    drop(store);
    let bytes = read_a()?;
    let store = RedbStore::open_with_config(config(dir.path()))?;
    let mut update = commit("one", 2, Some("edit"))?;
    update.snapshot.activity.task_count = 2;
    update
        .task_rows
        .insert(b.clone(), serde_json::json!({"id":"task-a","text":"wrong"}));
    assert!(store.commit_workflow(update.clone()).is_err());
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert!(store.workflow_receipt("alice", "edit")?.is_none());
    update
        .task_rows
        .insert(b.clone(), serde_json::json!({"id":"task-b","text":"after"}));
    store.commit_workflow(update)?;
    assert!(matches!(
        store.workflow_tasks(&id, 1, first.next.as_ref(), 1),
        Err(PersistenceError::WorkflowGenerationConflict { .. })
    ));
    assert!(matches!(
        store.commit_workflow(created)?,
        WorkflowCommitOutcome::Replay(_)
    ));
    assert!(matches!(
        store.workflow_task(&id, 1, &b),
        Err(PersistenceError::WorkflowGenerationConflict { .. })
    ));
    assert_eq!(
        store.workflow_task(&id, 2, &b)?,
        Some(serde_json::json!({"id":"task-b","text":"after"}))
    );
    let absent = milkdrift_blueprint::TaskId::new("missing")?;
    assert_eq!(store.workflow_task(&id, 2, &absent)?, None);
    let second = store.workflow_tasks(&id, 2, first.next.as_ref(), 1)?;
    assert_eq!(
        second.items,
        vec![(b, serde_json::json!({"id":"task-b","text":"after"}))]
    );
    assert!(second.next.is_none());
    let mut remove = commit("one", 3, None)?;
    remove.snapshot.activity.task_count = 1;
    assert!(store.commit_workflow(remove).is_err());
    drop(store);
    assert_eq!(read_a()?, bytes);
    Ok(())
}

#[test]
fn headers_are_charged_and_compared_with_the_previous_acceptance()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(dir.path()))?;
    store.commit_workflow(commit("one", 1, None)?)?;
    let before = store.workflow_storage_usage()?;
    let mut revision = commit("one", 2, None)?;
    revision.snapshot.description.push_str("more");
    store.commit_workflow(revision)?;
    let after = store.workflow_storage_usage()?;
    assert_eq!(after.history_bytes, before.history_bytes + 8);
    let point = store
        .workflow_header(&WorkflowId::new("one")?)?
        .ok_or("missing header")?;
    assert_eq!(point.generation, 2);
    assert_eq!(store.workflow_headers(None, 1)?.items, vec![point]);
    assert!(
        store
            .workflow_header(&WorkflowId::new("absent")?)?
            .is_none()
    );
    drop(store);
    let db = redb::Database::open(dir.path().join("milkdrift.redb"))?;
    let write = db.begin_write()?;
    let headers = redb::TableDefinition::<&str, &[u8]>::new("milkdrift.v2.tasks.headers");
    write
        .open_table(headers)?
        .insert("one", b"invalid".as_slice())?;
    write.commit()?;
    drop(db);
    let store = RedbStore::open_with_config(config(dir.path()))?;
    assert!(store.workflow_headers(None, 1).is_err());
    assert!(store.commit_workflow(commit("one", 3, None)?).is_err());
    assert_eq!(store.workflow_storage_usage()?, after);
    drop(store);
    let db = redb::Database::open(dir.path().join("milkdrift.redb"))?;
    let write = db.begin_write()?;
    write.open_table(headers)?.remove("one")?;
    write.commit()?;
    drop(db);
    assert!(RedbStore::open_with_config(config(dir.path())).is_err());
    Ok(())
}

#[test]
fn workflow_discovery_bounds_page_bytes_without_losing_large_records()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    for (id, size) in [
        ("page-a", 2 * 1024 * 1024),
        ("page-b", 2 * 1024 * 1024),
        ("page-c", 5 * 1024 * 1024),
    ] {
        let mut value = commit(id, 1, None)?;
        value.snapshot.document = serde_json::json!({"large_retained_document": "x".repeat(size)});
        store.commit_workflow(value)?;
    }
    let headers = store.workflow_headers(None, 200)?;
    assert_eq!(headers.items.len(), 3);
    assert_eq!(headers.next, None);
    assert!(store.workflow_headers(None, 0).is_err());
    assert!(store.workflow_headers(None, 201).is_err());
    let partial = store.workflow_headers(None, 2)?;
    assert_eq!(partial.items.len(), 2);
    assert_eq!(partial.next.as_deref(), Some("page-b"));
    let tail = store.workflow_headers(partial.next.as_deref(), 2)?;
    assert_eq!(tail.items.first(), headers.items.last());
    assert_eq!(tail.next, None);
    let first = store.workflows(None, 200)?;
    assert_eq!(first.items.len(), 1);
    assert_eq!(
        first
            .items
            .first()
            .ok_or("first row missing")?
            .workflow
            .as_str(),
        "page-a"
    );
    assert_eq!(first.next.as_deref(), Some("page-a"));
    let second = store.workflows(first.next.as_deref(), 200)?;
    assert_eq!(second.items.len(), 1);
    assert_eq!(
        second
            .items
            .first()
            .ok_or("second row missing")?
            .workflow
            .as_str(),
        "page-b"
    );
    let last = store.workflows(second.next.as_deref(), 200)?;
    assert_eq!(last.items.len(), 1);
    assert_eq!(
        last.items
            .first()
            .ok_or("last row missing")?
            .workflow
            .as_str(),
        "page-c"
    );
    assert!(last.next.is_none());
    Ok(())
}
