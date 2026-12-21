//! Exercise one installation-wide allowance across all three writer paths.
use super::{commit, config, output_request};
use milkdrift_authority::ActorRef;
use milkdrift_capability::PeerId;
use milkdrift_persistence::{
    ArtifactStore, DaemonMetadataStore, PersistenceError, WorkflowCommitOutcome, WorkflowReader,
    WorkflowStorageIncrease, WorkflowStorageLimits, WorkflowStorageManagement, WorkflowStore,
};
use milkdrift_redb_store::RedbStore;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn increase(
    store: &RedbStore,
    delta: WorkflowStorageLimits,
) -> TestResult<WorkflowStorageIncrease> {
    let installation = PeerId::new("office")?;
    store.initialize_daemon_metadata(&installation, &Default::default())?;
    Ok(WorkflowStorageIncrease {
        actor: ActorRef::new("alice")?,
        installation,
        key: "shared".into(),
        expected_generation: 1,
        delta,
        reason: "continue".into(),
        canonical_request: serde_json::to_vec(&serde_json::json!({
            "daemon_id": "office",
            "request_id": "shared",
            "expected_generation": 1,
            "delta": delta,
            "reason": "continue",
        }))?,
    })
}

#[test]
fn ordinary_admission_names_the_binding_limit_then_uses_an_approved_increase() -> TestResult {
    let request = commit("job", 1, Some("shared"))?;
    let measure = tempfile::tempdir()?;
    let reference = RedbStore::open_with_config(config(measure.path()))?;
    reference.commit_workflow(request.clone())?;
    let used = reference.workflow_capacity()?;
    assert_eq!(used.charged_receipt_entries, 3);
    assert_eq!(used.protected_receipt_bytes, 16384);
    let exact = WorkflowStorageLimits {
        history_bytes: used.charged_history_bytes,
        receipt_bytes: used.charged_receipt_bytes,
        receipt_entries: 3,
    };
    for (limits, expected) in [
        (
            WorkflowStorageLimits {
                history_bytes: exact.history_bytes - 1,
                ..exact
            },
            "workflow.storage.history_bytes",
        ),
        (
            WorkflowStorageLimits {
                receipt_bytes: exact.receipt_bytes - 1,
                ..exact
            },
            "workflow.storage.receipt_bytes",
        ),
        (
            WorkflowStorageLimits {
                receipt_entries: 2,
                ..exact
            },
            "workflow.storage.receipt_entries",
        ),
    ] {
        let root = tempfile::tempdir()?;
        let store = RedbStore::open_with_config(config(root.path()).with_workflow_limits(limits))?;
        let before = store.workflow_capacity()?;
        assert!(matches!(
            store.commit_workflow(request.clone()),
            Err(PersistenceError::Bounds { location, .. }) if location == expected
        ));
        assert_eq!(store.workflow_capacity()?, before);
        assert!(store.workflow_receipt("alice", "shared")?.is_none());
        let approval = increase(
            &store,
            WorkflowStorageLimits {
                history_bytes: 1,
                receipt_bytes: 8193,
                receipt_entries: 2,
            },
        )?;
        let original = store.increase_workflow_storage(approval.clone())?;
        assert_eq!(original.previous, limits);
        let charge = store.workflow_capacity()?.usage.receipt_bytes;
        store.commit_workflow(request.clone())?;
        let accepted = store.workflow_capacity()?;
        assert_eq!(
            accepted.usage.receipt_bytes,
            used.usage.receipt_bytes + charge
        );
        assert_eq!(accepted.charged_receipt_entries, 4);
        assert_eq!(accepted.protected_receipt_bytes, 16384);
        assert_eq!(accepted.charged_history_bytes, used.charged_history_bytes);
        drop(store);
        let store = RedbStore::open_with_config(config(root.path()))?;
        assert_eq!(store.workflow_capacity()?, accepted);
        assert_eq!(store.increase_workflow_storage(approval)?, original);
        assert!(matches!(
            store.commit_workflow(request.clone())?,
            WorkflowCommitOutcome::Replay(_)
        ));
        assert_eq!(store.workflow_capacity()?, accepted);
    }
    Ok(())
}

#[test]
fn pending_and_committed_content_draw_on_the_increased_limit_across_restart() -> TestResult {
    let root = tempfile::tempdir()?;
    let limits = WorkflowStorageLimits {
        history_bytes: 8,
        receipt_bytes: 8192,
        receipt_entries: 1,
    };
    let store = RedbStore::open_with_config(config(root.path()).with_workflow_limits(limits))?;
    let first = output_request(&store, "first", "one", b"abcdefgh", None, None)?;
    let second = output_request(&store, "second", "two", b"ijkl", None, None)?;
    let third = output_request(&store, "third", "three", b"m", None, None)?;
    store.begin_publication(&first)?;
    store.write_chunk(first.publication(), 0, b"ab")?;
    assert!(matches!(
        store.begin_publication(&second),
        Err(PersistenceError::Bounds {
            location: "workflow.storage.history_bytes",
            ..
        })
    ));
    let request = increase(
        &store,
        WorkflowStorageLimits {
            history_bytes: 4,
            receipt_bytes: 8192,
            receipt_entries: 1,
        },
    )?;
    let accepted = store.increase_workflow_storage(request.clone())?;
    assert_eq!(accepted.limits.history_bytes, 12);
    assert_eq!(store.workflow_capacity()?.usage.pending_artifact_bytes, 8);
    store.begin_publication(&second)?;
    store.write_chunk(second.publication(), 0, b"ijkl")?;
    store.commit_publication(second.publication())?;
    let prior = store.workflow_capacity()?;
    assert_eq!(prior.usage.artifact_content_bytes, 4);
    assert_eq!(prior.usage.pending_artifact_bytes, 8);
    assert_eq!(prior.charged_history_bytes, 12);
    drop(store);
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert_eq!(store.increase_workflow_storage(request)?, accepted);
    assert_eq!(store.workflow_capacity()?, prior);
    assert!(matches!(
        store.begin_publication(&third),
        Err(PersistenceError::Bounds {
            location: "workflow.storage.history_bytes",
            ..
        })
    ));
    store.abort_publication(first.publication())?;
    store.begin_publication(&third)?;
    let after = store.workflow_capacity()?;
    assert_eq!(after.charged_history_bytes, 5);
    assert_eq!(after.protected_history_bytes, 1);
    assert_eq!(after.usage.receipt_bytes, prior.usage.receipt_bytes);
    Ok(())
}
