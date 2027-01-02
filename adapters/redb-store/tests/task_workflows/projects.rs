//! Exercise the same project and task transactions used by the daemon.
use super::{
    RedbStore, WorkflowCommitOutcome, WorkflowId, WorkflowReader, WorkflowStore, commit, config,
};
use milkdrift_authority::ActorRef;
use milkdrift_blueprint::{ProjectEnvironment, ProjectSettings};
use milkdrift_persistence::{
    DaemonDisplayName, MAX_PROJECT_OPERATION_BYTES, NativePathRoot, PersistenceError,
    ProjectMutation, ProjectOperation, ProjectRecord, ProjectStore,
};
use std::path::Path;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn project(path: &Path, id: &str) -> TestResult<ProjectRecord> {
    Ok(ProjectRecord {
        id: id.into(),
        name: DaemonDisplayName::new("Source files")?,
        generation: 1,
        folder: NativePathRoot {
            requested: path.into(),
            physical: path.into(),
            identity: format!("directory:{id}"),
            write: false,
        },
        settings: ProjectSettings {
            tool_assistant: None,
            environment: ProjectEnvironment::Host,
            allow_changes: false,
        },
    })
}

fn operation(key: &str, project: &ProjectRecord) -> TestResult<ProjectOperation> {
    Ok(ProjectOperation {
        actor: ActorRef::new("alice")?,
        key: key.into(),
        canonical_request: serde_json::to_vec(&serde_json::json!({"request_id":key}))?,
        project: project.clone(),
        workflow: None,
    })
}

fn attach(store: &RedbStore, project: &ProjectRecord) -> TestResult<ProjectOperation> {
    Ok(store.mutate_project(
        operation(&format!("attach:{}", project.id), project)?,
        ProjectMutation::Attach(project.clone()),
    )?)
}

fn revise(store: &RedbStore, original: &ProjectRecord) -> TestResult<ProjectRecord> {
    let mut next = original.clone();
    next.settings.allow_changes = true;
    next.folder.write = true;
    next.generation = 2;
    next.name = DaemonDisplayName::new("Writable files")?;
    let request = operation("settings", &next)?;
    let result = store.mutate_project(
        request.clone(),
        ProjectMutation::Update {
            project: next.clone(),
            expected_generation: 1,
        },
    )?;
    assert_eq!(request, result);
    Ok(next)
}

fn remove(project: &ProjectRecord) -> ProjectMutation {
    ProjectMutation::Remove {
        id: project.id.clone(),
        expected_generation: project.generation,
    }
}

#[test]
fn removal_preserves_files_and_replays_original_results_without_reviving_the_identity() -> TestResult
{
    let db = tempfile::tempdir()?;
    let folder = tempfile::tempdir()?;
    let brief = folder.path().join("brief.md");
    std::fs::write(&brief, b"user bytes")?;
    let store = RedbStore::open_with_config(config(db.path()))?;
    let original = project(folder.path(), "project:a")?;
    let first = attach(&store, &original)?;
    let revised = revise(&store, &original)?;
    assert_eq!(store.project(&original.id)?, Some(revised.clone()));
    assert!(matches!(
        store.mutate_project(operation("stale", &original)?, remove(&original)),
        Err(PersistenceError::ProjectGenerationConflict {
            expected: 1,
            actual: 2
        })
    ));
    assert!(store.project_operation(&first.actor, "stale")?.is_none());
    let removed = store.mutate_project(operation("remove", &revised)?, remove(&revised))?;
    assert_eq!(removed.project, revised);
    assert_eq!(std::fs::read(&brief)?, b"user bytes");
    drop(store);
    let reopened = RedbStore::open_with_config(config(db.path()))?;
    assert_eq!(
        reopened.mutate_project(removed.clone(), remove(&revised))?,
        removed
    );
    assert_eq!(
        reopened.mutate_project(first.clone(), ProjectMutation::Attach(revised))?,
        first
    );
    assert!(reopened.project(&original.id)?.is_none());
    assert!(reopened.projects(None, 1)?.is_empty());
    assert!(
        reopened
            .project_operation(&ActorRef::new("bob")?, &first.key)?
            .is_none()
    );
    let mut conflict = first;
    conflict.canonical_request = br#"{"different":true}"#.to_vec();
    assert!(matches!(
        reopened.mutate_project(conflict, remove(&original)),
        Err(PersistenceError::ProjectIdempotencyConflict { .. })
    ));
    assert!(
        reopened
            .mutate_project(
                operation("new", &original)?,
                ProjectMutation::Attach(original)
            )
            .is_err()
    );
    let fresh = project(folder.path(), "project:b")?;
    attach(&reopened, &fresh)?;
    assert_eq!(reopened.projects(None, 1)?, vec![fresh]);
    assert_eq!(std::fs::read(brief)?, b"user bytes");
    Ok(())
}

#[test]
fn a_duplicate_spelling_identity_or_replacement_cannot_change_the_selected_folder() -> TestResult {
    let db = tempfile::tempdir()?;
    let folder = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(db.path()))?;
    let original = project(folder.path(), "alpha")?;
    let second = project(&folder.path().join("other"), "beta")?;
    attach(&store, &original)?;
    for field in ["requested", "physical", "identity"] {
        let mut alias = second.clone();
        let mut modified = original.clone();
        modified.generation = 2;
        match field {
            "requested" => {
                alias
                    .folder
                    .requested
                    .clone_from(&original.folder.requested);
                modified
                    .folder
                    .requested
                    .clone_from(&second.folder.requested);
            }
            "physical" => {
                alias.folder.physical.clone_from(&original.folder.physical);
                modified.folder.physical.clone_from(&second.folder.physical);
            }
            _ => {
                alias.folder.identity.clone_from(&original.folder.identity);
                modified.folder.identity.clone_from(&second.folder.identity);
            }
        }
        assert!(attach(&store, &alias).is_err());
        assert!(
            store
                .mutate_project(
                    operation("update", &modified)?,
                    ProjectMutation::Update {
                        project: modified,
                        expected_generation: 1
                    }
                )
                .is_err()
        );
        assert_eq!(store.project(&original.id)?, Some(original.clone()));
    }
    attach(&store, &second)?;
    assert_eq!(store.projects(None, 1)?, vec![original.clone()]);
    assert_eq!(store.projects(Some(&original.id), 1)?, vec![second]);
    assert!(store.projects(None, 0).is_err());
    assert!(store.projects(None, 201).is_err());
    Ok(())
}

#[test]
fn grouping_preserves_earlier_work_and_cannot_reassign_or_remove_a_used_project() -> TestResult {
    let db = tempfile::tempdir()?;
    let folder = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(db.path()))?;
    let original = project(folder.path(), "alpha")?;
    let other = project(&folder.path().join("other"), "beta")?;
    attach(&store, &original)?;
    attach(&store, &other)?;
    let create = commit("earlier", 1, Some("create"))?;
    let id = create.snapshot.workflow.clone();
    let mut request = operation("associate", &original)?;
    request.workflow = Some(id.clone());
    let group = |p: &ProjectRecord| ProjectMutation::Associate {
        id: p.id.clone(),
        expected_generation: p.generation,
        workflow: id.clone(),
    };
    assert!(matches!(
        store.mutate_project(request.clone(), group(&original)),
        Err(PersistenceError::NotFound {
            entity: "workflow",
            ..
        })
    ));
    store.commit_workflow(create.clone())?;
    let snapshot = store.workflow(&id)?.ok_or("workflow missing")?;
    let receipt = store
        .workflow_receipt("alice", "create")?
        .ok_or("workflow receipt missing")?;
    let usage = store.workflow_storage_usage()?;
    assert!(store.project_for_workflow(&id)?.is_none());
    let wrong = operation("wrong", &original)?;
    assert!(store.mutate_project(wrong, group(&original)).is_err());
    assert!(store.project_for_workflow(&id)?.is_none());
    assert_eq!(
        store.mutate_project(request.clone(), group(&original))?,
        request
    );
    drop(store);
    let store = RedbStore::open_with_config(config(db.path()))?;
    let revised = revise(&store, &original)?;
    assert_eq!(
        store.mutate_project(request.clone(), group(&original))?,
        request
    );
    assert_eq!(store.project_for_workflow(&id)?, Some(revised.clone()));
    let mut move_request = operation("move", &other)?;
    move_request.workflow = Some(id.clone());
    assert!(store.mutate_project(move_request, group(&other)).is_err());
    assert!(
        store
            .mutate_project(operation("remove", &revised)?, remove(&revised))
            .is_err()
    );
    assert_eq!(store.workflow(&id)?, Some(snapshot));
    assert_eq!(
        store.commit_workflow(create)?,
        WorkflowCommitOutcome::Replay(receipt)
    );
    assert_eq!(store.workflow_storage_usage()?, usage);
    Ok(())
}

#[test]
fn new_work_requires_the_reviewed_generation_and_its_own_workflow_association() -> TestResult {
    let db = tempfile::tempdir()?;
    let folder = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(db.path()))?;
    let original = project(folder.path(), "alpha")?;
    let other = project(&folder.path().join("other"), "beta")?;
    attach(&store, &original)?;
    attach(&store, &other)?;
    let mut create = commit("new", 1, Some("create"))?;
    let workflow = create.snapshot.workflow.clone();
    create.project_id = Some(original.id.clone());
    assert!(store.commit_workflow(create.clone()).is_err());
    create.project_guard = Some((other.id.clone(), 1));
    assert!(store.commit_workflow(create.clone()).is_err());
    create.project_guard = Some((original.id.clone(), 1));
    revise(&store, &original)?;
    let usage = store.workflow_storage_usage()?;
    assert!(matches!(
        store.commit_workflow(create.clone()),
        Err(PersistenceError::ProjectGenerationConflict {
            expected: 1,
            actual: 2
        })
    ));
    assert!(store.workflow(&workflow)?.is_none());
    assert!(store.workflow_receipt("alice", "create")?.is_none());
    assert!(store.project_for_workflow(&workflow)?.is_none());
    assert_eq!(store.workflow_storage_usage()?, usage);
    create.project_guard = Some((original.id.clone(), 2));
    let WorkflowCommitOutcome::Applied(Some(receipt)) = store.commit_workflow(create.clone())?
    else {
        return Err("missing creation receipt".into());
    };
    let mut edit = commit("new", 2, Some("edit"))?;
    edit.project_guard = Some((other.id, 1));
    assert!(store.commit_workflow(edit.clone()).is_err());
    edit.project_guard = Some((original.id.clone(), 1));
    assert!(matches!(
        store.commit_workflow(edit.clone()),
        Err(PersistenceError::ProjectGenerationConflict { .. })
    ));
    assert!(store.workflow_receipt("alice", "edit")?.is_none());
    edit.project_guard = Some((original.id, 2));
    store.commit_workflow(edit)?;
    store.commit_workflow(commit("new", 3, None)?)?;
    drop(store);
    let store = RedbStore::open_with_config(config(db.path()))?;
    let current = store
        .project_for_workflow(&workflow)?
        .ok_or("missing project")?;
    assert_eq!(current.generation, 2);
    let mut next = current;
    next.generation = 3;
    store.mutate_project(
        operation("rename", &next)?,
        ProjectMutation::Update {
            project: next,
            expected_generation: 2,
        },
    )?;
    assert_eq!(
        store.commit_workflow(create)?,
        WorkflowCommitOutcome::Replay(receipt)
    );
    assert_eq!(
        store
            .workflow(&workflow)?
            .ok_or("lost workflow")?
            .generation,
        3
    );
    Ok(())
}

#[test]
fn malformed_or_oversized_requests_leave_no_registration_or_receipt() -> TestResult {
    let db = tempfile::tempdir()?;
    let folder = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(db.path()))?;
    let original = project(folder.path(), "alpha")?;
    let mut request = operation("guarded", &original)?;
    for canonical in [
        br#"{ "a":1 }"#.to_vec(),
        serde_json::to_vec(&"x".repeat(MAX_PROJECT_OPERATION_BYTES))?,
    ] {
        request.canonical_request = canonical;
        assert!(matches!(
            store.mutate_project(request.clone(), ProjectMutation::Attach(original.clone())),
            Err(PersistenceError::Bounds { .. })
        ));
    }
    assert!(store.project(&original.id)?.is_none());
    assert!(
        store
            .project_operation(&request.actor, &request.key)?
            .is_none()
    );
    assert!(store.project_operation(&request.actor, "..").is_err());
    Ok(())
}

#[cfg(feature = "test-admin")]
#[test]
fn losing_a_reply_never_separates_a_registration_or_initial_association_from_its_receipt()
-> TestResult {
    use milkdrift_redb_store::FaultPoint;
    for point in [
        FaultPoint::BeforeCommandCommit,
        FaultPoint::AfterCommandCommit,
    ] {
        let db = tempfile::tempdir()?;
        let folder = tempfile::tempdir()?;
        let interrupted = || {
            RedbStore::open_with_config(
                config(db.path())
                    .with_fault_injector(std::sync::Arc::new(super::fault::FailOnce::new(point))),
            )
        };
        let original = project(folder.path(), "alpha")?;
        let request = operation("attach", &original)?;
        let register = |store: &RedbStore| {
            store.mutate_project(request.clone(), ProjectMutation::Attach(original.clone()))
        };
        let committed = point == FaultPoint::AfterCommandCommit;
        assert!(register(&interrupted()?).is_err());
        let store = RedbStore::open_with_config(config(db.path()))?;
        assert_eq!(store.project(&original.id)?.is_some(), committed);
        assert_eq!(
            store
                .project_operation(&request.actor, &request.key)?
                .is_some(),
            committed
        );
        assert_eq!(register(&store)?, request);
        drop(store);
        let mut create = commit("workflow", 1, Some("create"))?;
        create.project_id = Some(original.id.clone());
        create.project_guard = Some((original.id.clone(), 1));
        assert!(interrupted()?.commit_workflow(create.clone()).is_err());
        let store = RedbStore::open_with_config(config(db.path()))?;
        let workflow = WorkflowId::new("workflow")?;
        assert_eq!(
            store.workflow_receipt("alice", "create")?.is_some(),
            committed
        );
        assert_eq!(store.project_for_workflow(&workflow)?.is_some(), committed);
        assert_eq!(store.workflow(&workflow)?.is_some(), committed);
        let outcome = store.commit_workflow(create)?;
        assert_eq!(
            matches!(outcome, WorkflowCommitOutcome::Replay(_)),
            committed
        );
        assert_eq!(store.project_for_workflow(&workflow)?, Some(original));
    }
    Ok(())
}
