//! Fill each independent account in one transaction so the admission
//! checks can run against an actual full store without thousands of syncs.
use super::*;
use milkdrift_blueprint::ProjectSettings;
use milkdrift_persistence::{DaemonDisplayName, NativePathRoot};
use std::path::Path;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn request(root: &Path, id: u64, generation: u64) -> TestResult<ProjectOperation> {
    let path = root.join(id.to_string());
    Ok(ProjectOperation {
        actor: ActorRef::new("alice")?,
        key: format!("register:{id}:{generation}"),
        canonical_request: serde_json::to_vec(&(id, generation))?,
        project: ProjectRecord {
            id: format!("project:{id}"),
            name: DaemonDisplayName::new("Source files")?,
            generation,
            folder: NativePathRoot {
                requested: path.clone(),
                physical: path,
                identity: format!("directory:{id}"),
                write: false,
            },
            settings: ProjectSettings {
                tool_assistant: None,
                environment: ProjectEnvironment::Host,
                allow_changes: false,
            },
        },
        workflow: None,
    })
}

#[test]
fn podman_project_requires_a_specific_workspace_worker_and_generation() -> TestResult {
    let dir = tempfile::tempdir()?;
    let store = RedbStore::open(dir.path())?;
    let mut op = request(dir.path(), 1, 1)?;
    for (capability, operation, generation) in [
        ("managed.build.worker", "workspace.execute", 0),
        ("managed.build.worker", "managed.remove", 1),
        ("managed.build", "workspace.execute", 1),
        ("process.build", "workspace.execute", 1),
    ] {
        op.project.settings.environment = ProjectEnvironment::Podman {
            capability: capability.into(),
            operation: operation.into(),
            generation,
        };
        assert!(
            store
                .mutate_project(op.clone(), ProjectMutation::Attach(op.project.clone()))
                .is_err()
        );
        assert!(store.project_operation(&op.actor, &op.key)?.is_none());
    }
    op.project.settings.environment = ProjectEnvironment::Podman {
        capability: "managed.build.worker".into(),
        operation: "workspace.execute".into(),
        generation: 1,
    };
    store.mutate_project(op.clone(), ProjectMutation::Attach(op.project.clone()))?;
    drop(store);
    let store = RedbStore::open(dir.path())?;
    assert_eq!(
        store.project_operation(&op.actor, &op.key)?,
        Some(op.clone())
    );
    assert_eq!(store.project(&op.project.id)?, Some(op.project));
    Ok(())
}

fn seed(root: &Path, entries: impl Iterator<Item = (u64, u64)>) -> TestResult {
    let store = RedbStore::open(root)?;
    let write = store.database().begin_write()?;
    let mut receipts = write.open_table(PROJECT_OPERATIONS)?;
    let mut heads = write.open_table(PROJECTS)?;
    for (id, generation) in entries {
        let op = request(root, id, generation)?;
        let receipt = receipt_key(&op.actor, &op.key)?;
        receipts.insert(
            receipt.as_str(),
            json::encode(&op, "project operation")?.as_slice(),
        )?;
        Head {
            id: op.project.id,
            receipt,
            removed: false,
            workflows: 0,
        }
        .save(&mut heads)?;
    }
    drop(heads);
    drop(receipts);
    write.commit()?;
    Ok(())
}

fn full(store: &RedbStore, next: &ProjectOperation) -> TestResult {
    assert!(matches!(
        store.mutate_project(next.clone(), ProjectMutation::Attach(next.project.clone())),
        Err(PersistenceError::Storage {
            class: StorageFailureClass::ResourceExhausted,
            ..
        })
    ));
    assert!(store.project_operation(&next.actor, &next.key)?.is_none());
    assert!(store.project(&next.project.id)?.is_none());
    Ok(())
}

#[test]
fn removing_an_unused_project_returns_a_slot_and_preserves_its_receipts() -> TestResult {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    seed(root, (1..=MAX_PROJECTS).map(|id| (id, 1)))?;
    let store = RedbStore::open(root)?;
    let next = request(root, 0, 1)?;
    full(&store, &next)?;
    let original = request(root, 1, 1)?;
    let mut remove = original.clone();
    remove.key = "remove".into();
    remove.canonical_request = br#"{"remove":1}"#.to_vec();
    store.mutate_project(
        remove,
        ProjectMutation::Remove {
            id: original.project.id.clone(),
            expected_generation: 1,
        },
    )?;
    store.mutate_project(next.clone(), ProjectMutation::Attach(next.project))?;
    assert_eq!(
        store.project_operation(&original.actor, &original.key)?,
        Some(original)
    );
    Ok(())
}

#[test]
fn full_receipt_history_still_replays_and_a_missing_earlier_result_refuses_open() -> TestResult {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    seed(
        root,
        (1..=MAX_PROJECT_OPERATIONS).map(|generation| (1, generation)),
    )?;
    let store = RedbStore::open(root)?;
    full(&store, &request(root, 0, 1)?)?;
    let first = request(root, 1, 1)?;
    let key = receipt_key(&first.actor, &first.key)?;
    let accepted = store.mutate_project(
        first.clone(),
        ProjectMutation::Attach(first.project.clone()),
    )?;
    assert_eq!(accepted, first);
    let write = store.database().begin_write()?;
    write.open_table(PROJECT_OPERATIONS)?.remove(key.as_str())?;
    write.commit()?;
    drop(store);
    assert!(matches!(
        RedbStore::open(root),
        Err(PersistenceError::Storage {
            class: StorageFailureClass::Corruption,
            ..
        })
    ));
    Ok(())
}
