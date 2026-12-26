//! A configured process may hold a writer claim on the same directory as a
//! read-only file tool. Both must remain intact while the task is uncertain.
use super::{RedbStore, WorkflowStore, commit, config, producer, settle};
use milkdrift_blueprint::TaskId;
use milkdrift_persistence::{
    NativePathClaim, NativePathClaimStore, NativePathRoot, WorkflowCommit,
};
use serde_json::{Value, json};
use std::path::Path;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn root(path: &Path, write: bool) -> NativePathRoot {
    NativePathRoot {
        requested: path.into(),
        physical: path.into(),
        identity: "fixture".into(),
        write,
    }
}

fn project_scope(path: &Path) -> Value {
    let folder = json!({"requested":path,"physical":path,"identity":"fixture"});
    json!({
        "paths":[{"path":path,"write":false}], "scopes":[folder], "folder":folder,
        "project_id":"project", "generation":1, "access":"read", "tools":[{"type":"read_file"}],
        "settings":{"environment":{"kind":"host"},"allow_changes":false}
    })
}

fn entry(path: &Path, file_tool: bool) -> TestResult<WorkflowCommit> {
    let mut create = commit("brief", 1, None)?;
    producer(&mut create, "one", 1000)?;
    let dispatch = create
        .task_rows
        .get_mut(&TaskId::new("task-one")?)
        .and_then(|row| row.pointer_mut("/frozen/dispatch"))
        .and_then(Value::as_object_mut)
        .ok_or("missing dispatch")?;
    if file_tool {
        dispatch.insert(
            "native_path_claims".into(),
            json!([{"path":path,"write":false}]),
        );
        dispatch.insert("resolution".into(), json!({"category":{"type":"model"}}));
        dispatch.insert(
            "task_tools".into(),
            json!([{"type":"read_file"},{"type":"process"}]),
        );
    } else {
        dispatch.insert("resolution".into(), json!({"category":{"type":"process"}}));
    }
    Ok(create)
}

#[test]
fn configured_writer_survives_uncertainty_and_reopen_even_without_file_tools() -> TestResult {
    for file_tool in [false, true] {
        let directory = tempfile::tempdir()?;
        let path = directory.path();
        let store = RedbStore::open_with_config(config(path))?;
        let mut change = entry(path, file_tool)?;
        let workflow = change.snapshot.workflow.clone();
        let task = TaskId::new("task-one")?;
        let mut claim = NativePathClaim {
            owner: "attempt-task-one".into(),
            roots: vec![root(path, true)],
        };
        if file_tool {
            claim.roots.insert(0, root(path, false));
        }
        store.claim_native_paths(&claim)?;
        store.commit_workflow(change.clone())?;
        change.expected_generation = Some(1);
        change.snapshot.generation = 2;
        *change
            .task_rows
            .get_mut(&task)
            .and_then(|row| row.get_mut("state"))
            .ok_or("missing state")? = json!("uncertain");
        store.commit_workflow(change.clone())?;
        drop(store);

        let store = RedbStore::open_with_config(config(path))?;
        assert_eq!(
            store.workflow_task(&workflow, 2, &task)?.as_ref(),
            change.task_rows.get(&task)
        );
        store.release_native_paths(&claim.owner)?;
        assert!(store.workflow_task(&workflow, 2, &task).is_err());
        let mut replaced = claim.clone();
        replaced.roots.last_mut().ok_or("missing writer")?.identity = "replacement".into();
        store.claim_native_paths(&replaced)?;
        assert!(store.workflow_task(&workflow, 2, &task).is_err());
        store.release_native_paths(&claim.owner)?;
        store.claim_native_paths(&claim)?;
        settle(&mut change, "one")?;
        store.commit_workflow(change)?;
        store.release_native_paths(&claim.owner)?;
        assert!(store.workflow_task(&workflow, 3, &task)?.is_some());
    }
    Ok(())
}

#[test]
fn process_holds_cannot_substitute_or_extend_an_unrelated_file_claim() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path();
    let store = RedbStore::open_with_config(config(path))?;
    let read = root(path, false);
    let write = root(path, true);
    let entry = entry(path, true)?;
    let mut other = root(&path.join("sub"), true);
    other.identity = "other".into();
    for roots in [
        vec![write.clone()],
        vec![read.clone(), read.clone()],
        vec![read.clone(), write.clone(), other],
    ] {
        let claim = NativePathClaim {
            owner: "attempt-task-one".into(),
            roots,
        };
        store.claim_native_paths(&claim)?;
        super::proofs::refused(
            &store,
            entry.clone(),
            "changed declared or configured roots",
        )?;
        store.release_native_paths(&claim.owner)?;
    }
    store.claim_native_paths(&NativePathClaim {
        owner: "attempt-task-one".into(),
        roots: vec![read, write],
    })?;
    for (field, value) in [
        ("task_tools", json!([{"type":"read_file"}])),
        (
            "resolution",
            json!({"category":{"type":"model"},"peer":"remote"}),
        ),
        ("project_binding", project_scope(path)),
    ] {
        let mut changed = entry.clone();
        changed
            .task_rows
            .get_mut(&TaskId::new("task-one")?)
            .and_then(|row| row.pointer_mut("/frozen/dispatch"))
            .and_then(Value::as_object_mut)
            .ok_or("missing dispatch")?
            .insert(field.into(), value);
        super::proofs::refused(&store, changed, field)?;
    }
    Ok(())
}

#[test]
fn matching_project_path_spelling_does_not_allow_a_different_physical_directory() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path();
    let store = RedbStore::open_with_config(config(path))?;
    let mut create = entry(path, true)?;
    let task = TaskId::new("task-one")?;
    let workflow = create.snapshot.workflow.clone();
    let dispatch = create
        .task_rows
        .get_mut(&task)
        .and_then(|row| row.pointer_mut("/frozen/dispatch"))
        .and_then(Value::as_object_mut)
        .ok_or("missing dispatch")?;
    dispatch.insert("task_tools".into(), json!([{"type":"read_file"}]));
    dispatch.insert("project_binding".into(), project_scope(path));
    let owner = "attempt-task-one";
    let mut replacement = root(path, false);
    replacement.identity = "replacement".into();
    let mut moved = root(path, false);
    moved.physical = path.join("changed");
    for changed in [replacement, moved] {
        store.claim_native_paths(&NativePathClaim {
            owner: owner.into(),
            roots: vec![changed],
        })?;
        super::proofs::refused(&store, create.clone(), "changed project root")?;
        store.release_native_paths(owner)?;
    }
    store.claim_native_paths(&NativePathClaim {
        owner: owner.into(),
        roots: vec![root(path, false)],
    })?;
    store.commit_workflow(create)?;
    assert!(store.workflow_task(&workflow, 1, &task)?.is_some());
    Ok(())
}
