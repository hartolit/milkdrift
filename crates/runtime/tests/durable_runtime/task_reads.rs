//! Partial views must stay separate from execution and preserve discovery checks.
use super::{
    RevocableAuthority, TaskStoreClock, TestResult, context, request, runtime, runtime_and_store,
};
use milkdrift_blueprint::{TaskId, TaskInputValue, WorkflowId};
use milkdrift_persistence::{PersistenceError, TimestampMillis, WorkflowCommit, WorkflowStore};
use milkdrift_redb_store::{RedbStore, RedbStoreConfig};
use milkdrift_runtime::{
    ManualClock, RuntimeError, SequentialIdGenerator, TaskRuntime, TaskSelection,
};
use std::collections::BTreeMap;
use std::sync::{Arc, atomic::AtomicBool};

pub(super) fn next_commit(store: &RedbStore, id: &WorkflowId) -> TestResult<WorkflowCommit> {
    let mut snapshot = store.workflow(id)?.ok_or("workflow absent")?;
    let expected = snapshot.generation;
    snapshot.generation = expected.checked_add(1).ok_or("generation overflow")?;
    snapshot
        .document
        .as_object_mut()
        .ok_or("metadata absent")?
        .insert("generation".into(), snapshot.generation.into());
    snapshot.input_heads.clear();
    Ok(WorkflowCommit {
        input_bindings: Vec::new(),
        task_rows: BTreeMap::new(),
        expected_generation: Some(expected),
        snapshot,
        command: None,
    })
}

#[test]
fn task_windows_do_not_decode_unselected_history_or_feed_partial_state_to_execution() -> TestResult
{
    let root = tempfile::tempdir()?;
    let (runtime, executor, control, store) = runtime_and_store(
        root.path(),
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        Arc::new(ManualClock::new(1000)),
        1,
    )?;
    let mut create = request()?;
    let mut second = create.tasks.first().ok_or("task absent")?.clone();
    second.alias = TaskId::new("second")?;
    create.tasks.push(second);
    let id = control.create(&context()?, "window", create)?.workflow;
    let page = |after| runtime.task_window(&id, TaskSelection::Page { after, limit: 1 });
    let head = page(None)?.ok_or("first page absent")?;
    assert_eq!(head.header.activity.task_count, 2);
    assert_eq!(head.tasks.len(), 1);
    let first = head.next.as_ref().ok_or("missing continuation")?;
    let tail = page(Some(first))?.ok_or("last page absent")?;
    assert_eq!(tail.tasks.len(), 1);
    assert!(tail.next.is_none());
    let last = tail.tasks.keys().next().ok_or("second task absent")?;
    assert!(last > first);
    let selection = TaskSelection::Page {
        after: None,
        limit: 1,
    };
    let rows = runtime
        .task_rows(&id, None, selection)?
        .ok_or("missing first page")?;
    assert_eq!(rows.header, head.header);
    assert_eq!(rows.tasks, head.tasks);
    assert_eq!(rows.next, head.next);
    let expected = rows.header.generation;
    let after_first = TaskSelection::Page {
        after: Some(first),
        limit: 1,
    };
    let last_rows = runtime
        .task_rows(&id, Some(expected), after_first)?
        .ok_or("missing last page")?;
    assert_eq!(last_rows.tasks, tail.tasks);
    assert!(last_rows.next.is_none());

    // Keep the storage envelope valid and damage only the runtime payload of the second task.
    let mut commit = next_commit(&store, &id)?;
    commit
        .task_rows
        .insert(last.clone(), serde_json::json!({"id":last}));
    store.commit_workflow(commit)?;
    for selected in [selection, after_first, TaskSelection::One(first)] {
        assert!(matches!(
            runtime.task_rows(&id, Some(expected), selected),
            Err(RuntimeError::Persistence(PersistenceError::WorkflowGenerationConflict {
                workflow, expected: Some(prior), actual: Some(actual)
            })) if workflow == id && prior == expected && actual == expected + 1
        ));
    }
    let current = runtime
        .task_rows(&id, None, selection)?
        .ok_or("missing selected rows")?;
    assert_eq!(current.tasks, rows.tasks);
    assert_eq!(current.header.generation, expected + 1);
    assert!(runtime.task_rows(&id, None, after_first).is_err());
    assert!(
        runtime
            .task_rows(&id, None, TaskSelection::One(last))
            .is_err()
    );
    assert_eq!(page(None)?.ok_or("first page absent")?.tasks, head.tasks);
    let point = runtime
        .task_window(&id, TaskSelection::One(first))?
        .ok_or("point absent")?;
    assert_eq!(point.tasks, head.tasks);
    assert_eq!(point.header.generation, expected + 1);
    let selected = runtime
        .task_rows(
            &id,
            Some(point.header.generation),
            TaskSelection::One(first),
        )?
        .ok_or("missing selected task")?;
    assert_eq!(selected.header, point.header);
    assert_eq!(selected.tasks, point.tasks);
    assert!(selected.next.is_none());
    assert!(runtime.task_window(&id, TaskSelection::One(last)).is_err());
    assert!(page(Some(first)).is_err());
    assert!(runtime.workflow(&id).is_err());
    assert!(runtime.tick(1).is_err());
    assert_eq!(executor.entry_count(), 0);
    Ok(())
}

#[test]
fn task_rows_distinguish_missing_workflow_and_task_and_refuse_unknown_headers() -> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, _, control, store) = runtime_and_store(
        root.path(),
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        Arc::new(ManualClock::new(1000)),
        1,
    )?;
    let absent = WorkflowId::new("absent")?;
    let task = TaskId::new("absent")?;
    let point = TaskSelection::One(&task);
    assert!(runtime.task_rows(&absent, None, point)?.is_none());
    assert!(matches!(
        runtime.task_rows(&absent, Some(1), point),
        Err(RuntimeError::Persistence(PersistenceError::WorkflowGenerationConflict {
            workflow, expected: Some(1), actual: None
        })) if workflow == absent
    ));
    let id = control.create(&context()?, "header", request()?)?.workflow;
    let empty = runtime
        .task_rows(&id, None, point)?
        .ok_or("workflow absent")?;
    assert!(empty.tasks.is_empty() && empty.next.is_none());
    assert_eq!(empty.header.activity.task_count, 1);
    for limit in [0, 201] {
        assert!(
            runtime
                .task_rows(&id, None, TaskSelection::Page { after: None, limit })
                .is_err()
        );
    }

    // The compact reader can still select task rows when the full metadata
    // contains an unreadable admission. The richer view must refuse it.
    let mut broken = next_commit(&store, &id)?;
    broken
        .snapshot
        .document
        .as_object_mut()
        .ok_or("metadata absent")?
        .insert("admissions".into(), serde_json::Value::Null);
    store.commit_workflow(broken)?;
    let page = TaskSelection::Page {
        after: None,
        limit: 1,
    };
    let rows = runtime.task_rows(&id, None, page)?.ok_or("rows absent")?;
    assert_eq!(rows.tasks.len(), 1);
    assert!(runtime.task_window(&id, page).is_err());
    for version in [Some(5), Some(7), None] {
        let mut commit = next_commit(&store, &id)?;
        let metadata = commit
            .snapshot
            .document
            .as_object_mut()
            .ok_or("metadata absent")?;
        if let Some(version) = version {
            metadata.insert("schema_version".into(), version.into());
        } else {
            metadata.remove("schema_version");
        }
        store.commit_workflow(commit)?;
        for selected in [page, point] {
            assert!(matches!(
                runtime.task_rows(&id, None, selected),
                Err(RuntimeError::InvalidHistory(_))
            ));
        }
    }
    Ok(())
}

#[test]
fn selected_rows_reject_an_entered_start_without_a_time_account() -> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, executor, control, store) = runtime_and_store(
        root.path(),
        Arc::new(RevocableAuthority(AtomicBool::new(false))),
        Arc::new(ManualClock::new(1000)),
        1,
    )?;
    let mut create = request()?;
    create.inputs.insert(
        "manifest".into(),
        TaskInputValue::Text {
            text: "ready".into(),
        },
    );
    let id = control.create(&context()?, "timing", create)?.workflow;
    let dispatch = runtime.tick(1)?.pop().ok_or("missing start")?;
    let task = TaskId::new(dispatch.node().as_str())?;
    let point = TaskSelection::One(&task);
    let started = runtime.task_rows(&id, None, point)?.ok_or("missing task")?;
    let mut value = serde_json::to_value(started.tasks.get(&task).ok_or("missing start")?)?;
    *value
        .pointer_mut("/frozen/entered")
        .ok_or("missing entry")? = true.into();
    let mut commit = next_commit(&store, &id)?;
    commit.task_rows.insert(task.clone(), value);
    store.commit_workflow(commit)?;
    for selection in [
        point,
        TaskSelection::Page {
            after: None,
            limit: 1,
        },
    ] {
        assert!(matches!(
            runtime.task_rows(&id, None, selection),
            Err(RuntimeError::InvalidHistory(_))
        ));
        assert!(matches!(
            runtime.task_window(&id, selection),
            Err(RuntimeError::InvalidHistory(_))
        ));
    }
    assert_eq!(executor.entry_count(), 0);
    Ok(())
}

#[test]
fn discovery_fields_cannot_contradict_the_authoritative_workflow_document() -> TestResult {
    for field in ["title", "description", "updated_at"] {
        let root = tempfile::tempdir()?;
        let clock = Arc::new(ManualClock::new(1000));
        let authority = Arc::new(RevocableAuthority(AtomicBool::new(false)));
        let (runtime, executor, control) = runtime(root.path(), authority.clone(), clock.clone())?;
        let receipt = control.create(&context()?, "discovery-proof", request()?)?;
        drop(control);
        drop(runtime);
        let store = Arc::new(RedbStore::open_with_config(
            RedbStoreConfig::new(root.path()).with_clock(Arc::new(TaskStoreClock(clock.clone()))),
        )?);
        let mut commit = next_commit(&store, &receipt.workflow)?;
        let snapshot = &mut commit.snapshot;
        match field {
            "title" => snapshot.title = "Different discovery title".into(),
            "description" => snapshot.description = "Different discovery description".into(),
            "updated_at" => snapshot.updated_at = TimestampMillis::new(1001),
            _ => unreachable!(),
        }
        store.commit_workflow(commit)?;
        let runtime = TaskRuntime::new(
            store.clone(),
            executor,
            authority,
            clock,
            Arc::new(SequentialIdGenerator::new("discovery-test", 1)?),
        );
        assert!(
            matches!(
                runtime.workflow(&receipt.workflow),
                Err(RuntimeError::InvalidHistory(_))
            ),
            "discovery field {field} was accepted despite contradiction"
        );
        assert!(matches!(
            runtime.task_window(
                &receipt.workflow,
                TaskSelection::Page {
                    after: None,
                    limit: 1
                }
            ),
            Err(RuntimeError::InvalidHistory(_))
        ));
    }
    Ok(())
}
