use crate::{
    RedbStore, json,
    schema::{WORKSPACE_BUDGETS, WORKSPACE_USAGE},
};
use milkdrift_blueprint::WorkflowId;
use milkdrift_persistence::{
    ArtifactPublicationId, ArtifactStore, BeginArtifactPublication, PersistenceError,
    StorageFailureClass, TimestampMillis, WorkflowCommit, WorkflowSnapshot, WorkflowStore,
};
use milkdrift_workspace::{
    ArtifactId, ArtifactMetadata, ArtifactProvenance, ArtifactReference, ArtifactRetention,
    ArtifactSensitivity, CausalId, CausalReference, ContentDigest, MediaType, RunId,
    WorkspaceBudget, WorkspaceUsage,
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn commit(store: &RedbStore, workflow: &WorkflowId, generation: u64) -> TestResult {
    store.commit_workflow(WorkflowCommit {
        project_id: None,
        project_guard: None,
        method_activation: None,
        released_pins: Default::default(),
        lineage_changes: Default::default(),
        expected_generation: generation.checked_sub(1).filter(|n| *n != 0),
        snapshot: WorkflowSnapshot {
            workflow: workflow.clone(),
            generation,
            title: "Budget".into(),
            description: String::new(),
            owner_actor: "actor".into(),
            updated_at: TimestampMillis::new(generation),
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
        task_rows: Default::default(),
        input_bindings: Vec::new(),
        command: None,
    })?;
    Ok(())
}

#[test]
fn workflow_budget_follows_the_first_publication_across_generations_and_reopen() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open(root.path())?;
    let workflow = WorkflowId::new("author")?;
    let other = WorkflowId::new("reviewer")?;
    assert!(matches!(
        store.workflow_artifact_budget(&workflow, 1),
        Err(PersistenceError::WorkflowGenerationConflict { actual: None, .. })
    ));
    commit(&store, &workflow, 1)?;
    commit(&store, &other, 1)?;
    assert_eq!(store.workflow_artifact_budget(&workflow, 1)?, None);
    let request = BeginArtifactPublication::new(
        ArtifactPublicationId::new("draft")?,
        RunId::new(workflow.as_str())?,
        ArtifactMetadata::new(
            ArtifactReference::new(
                ArtifactId::new("draft")?,
                ContentDigest::for_bytes(b"draft"),
                MediaType::new("text/plain")?,
                5,
            ),
            ArtifactSensitivity::Public,
            ArtifactRetention::WhileReferenced,
            ArtifactProvenance::new(
                CausalReference::External {
                    source: CausalId::new("input")?,
                },
                Vec::new(),
            )?,
        )?,
        WorkspaceBudget::new(3, 5, 15)?,
        WorkspaceUsage::EMPTY,
    )?;
    store.begin_publication(&request)?;
    assert_eq!(
        store.artifact_usage(request.owner())?,
        WorkspaceUsage::EMPTY
    );
    assert_eq!(
        store.workflow_artifact_budget(&workflow, 1)?.as_ref(),
        Some(request.budget())
    );
    assert_eq!(store.workflow_artifact_budget(&other, 1)?, None);
    store.write_chunk(request.publication(), 0, b"draft")?;
    store.commit_publication(request.publication())?;
    commit(&store, &workflow, 2)?;
    drop(store);

    let store = RedbStore::open(root.path())?;
    assert!(matches!(
        store.workflow_artifact_budget(&workflow, 1),
        Err(PersistenceError::WorkflowGenerationConflict {
            expected: Some(1),
            actual: Some(2),
            ..
        })
    ));
    assert_eq!(
        store.artifact_usage(request.owner())?,
        WorkspaceUsage::new(1, 5)
    );
    assert_eq!(
        store.workflow_artifact_budget(&workflow, 2)?.as_ref(),
        Some(request.budget())
    );
    Ok(())
}

#[test]
fn workflow_budget_refuses_incomplete_or_excessive_usage() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open(root.path())?;
    let budget = json::encode(&WorkspaceBudget::new(2, 5, 8)?, "workspace budget")?;
    for (name, has_budget, usage) in [
        ("usage-only", false, Some(WorkspaceUsage::EMPTY)),
        ("budget-only", true, None),
        ("count", true, Some(WorkspaceUsage::new(3, 6))),
        ("bytes", true, Some(WorkspaceUsage::new(2, 9))),
    ] {
        let workflow = WorkflowId::new(name)?;
        commit(&store, &workflow, 1)?;
        let write = store.database().begin_write()?;
        if has_budget {
            write
                .open_table(WORKSPACE_BUDGETS)?
                .insert(name, budget.as_slice())?;
        }
        if let Some(usage) = usage {
            let bytes = json::encode(&usage, "workspace usage")?;
            write
                .open_table(WORKSPACE_USAGE)?
                .insert(name, bytes.as_slice())?;
        }
        write.commit()?;
        assert!(
            matches!(
                store.workflow_artifact_budget(&workflow, 1),
                Err(PersistenceError::Storage {
                    class: StorageFailureClass::Corruption,
                    ..
                })
            ),
            "{name}"
        );
    }
    Ok(())
}
