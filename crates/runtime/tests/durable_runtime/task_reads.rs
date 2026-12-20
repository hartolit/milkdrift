//! Partial views must stay separate from execution and preserve discovery checks.
use super::{
    RevocableAuthority, TaskStoreClock, TestResult, context, request, runtime, runtime_and_store,
};
use milkdrift_blueprint::TaskId;
use milkdrift_redb_store::{RedbStore, RedbStoreConfig};
use milkdrift_runtime::{ManualClock, SequentialIdGenerator, TaskRuntime};
use std::collections::BTreeMap;
use std::sync::{Arc, atomic::AtomicBool};

#[test]
fn task_windows_do_not_decode_unselected_history_or_feed_partial_state_to_execution() -> TestResult
{
    use milkdrift_persistence::{WorkflowCommit, WorkflowStore};
    use milkdrift_runtime::TaskSelection;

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

    // Keep the storage envelope valid and damage only the runtime payload of the second task.
    let mut snapshot = store.workflow(&id)?.ok_or("workflow absent")?;
    let expected = snapshot.generation;
    snapshot.generation = expected.checked_add(1).ok_or("generation overflow")?;
    snapshot
        .document
        .as_object_mut()
        .ok_or("metadata absent")?
        .insert("generation".into(), serde_json::json!(snapshot.generation));
    store.commit_workflow(WorkflowCommit {
        input_bindings: Vec::new(),
        task_rows: BTreeMap::from([(last.clone(), serde_json::json!({"id":last}))]),
        expected_generation: Some(expected),
        snapshot,
        command: None,
    })?;
    assert_eq!(page(None)?.ok_or("first page absent")?.tasks, head.tasks);
    let point = runtime
        .task_window(&id, TaskSelection::One(first))?
        .ok_or("point absent")?;
    assert_eq!(point.tasks, head.tasks);
    assert_eq!(point.header.generation, expected + 1);
    assert!(runtime.task_window(&id, TaskSelection::One(last)).is_err());
    assert!(page(Some(first)).is_err());
    assert!(runtime.workflow(&id).is_err());
    assert!(runtime.tick(1).is_err());
    assert_eq!(executor.entry_count(), 0);
    Ok(())
}

#[test]
fn discovery_fields_cannot_contradict_the_authoritative_workflow_document() -> TestResult {
    use milkdrift_persistence::{TimestampMillis, WorkflowCommit, WorkflowStore};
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
        let mut snapshot = store
            .workflow(&receipt.workflow)?
            .ok_or("snapshot absent")?;
        let expected = snapshot.generation;
        snapshot.generation = snapshot
            .generation
            .checked_add(1)
            .ok_or("generation overflow")?;
        snapshot
            .document
            .as_object_mut()
            .ok_or("workflow document is not an object")?
            .insert("generation".into(), serde_json::json!(snapshot.generation));
        match field {
            "title" => snapshot.title = "Different discovery title".into(),
            "description" => snapshot.description = "Different discovery description".into(),
            "updated_at" => snapshot.updated_at = TimestampMillis::new(1001),
            _ => unreachable!(),
        }
        store.commit_workflow(WorkflowCommit {
            input_bindings: Vec::new(),
            task_rows: Default::default(),
            expected_generation: Some(expected),
            snapshot,
            command: None,
        })?;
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
                Err(milkdrift_runtime::RuntimeError::InvalidHistory(_))
            ),
            "discovery field {field} was accepted despite contradiction"
        );
        assert!(matches!(
            runtime.task_window(
                &receipt.workflow,
                milkdrift_runtime::TaskSelection::Page {
                    after: None,
                    limit: 1
                }
            ),
            Err(milkdrift_runtime::RuntimeError::InvalidHistory(_))
        ));
    }
    Ok(())
}
