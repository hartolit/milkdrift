//! A use always has a way out, including when its activation cannot fit.
use super::*;
use milkdrift_persistence::method::{MAX_METHOD_OPERATIONS, MAX_METHOD_WITHDRAWAL_REQUEST_BYTES};

fn withdraw(store: &RedbStore, id: &str, version: u64) -> TestResult<MethodOperation> {
    let request = operation(&format!("withdraw-{id}"), id, version, Some(1))?;
    Ok(store.mutate_method(
        store.method_catalog()?.revision,
        request,
        MethodMutation::Withdraw(id.into()),
    )?)
}

fn no_save_slot(store: &RedbStore, generation: u64) -> TestResult {
    let before = store.method_catalog()?;
    assert!(matches!(
        store.mutate_method(
            before.revision,
            operation("one-too-many", "clock", generation, None)?,
            MethodMutation::Save(source("clock", generation)?),
        ),
        Err(PersistenceError::Bounds {
            location: "method.receipt_entries",
            ..
        })
    ));
    assert_eq!(store.method_catalog()?, before);
    Ok(())
}

#[test]
fn the_last_slot_belongs_to_withdrawal_even_after_a_repair_and_restart() -> TestResult {
    let db = tempfile::tempdir()?;
    let open = || RedbStore::open_with_config(config(db.path()));
    let store = open()?;
    prepare(&store)?;
    let mut entry = selection(&store, "use")?;
    entry.version = 2;
    queue(&store, entry)?;
    let limit = MAX_METHOD_OPERATIONS as u64;
    for generation in 2..=(limit - 4) {
        save(&store, "clock", generation)?;
    }
    drop(store);
    // At exactly the same boundary, successful activation needs the
    // workflow receipt only. Its released method slot can be used once.
    let copy = tempfile::tempdir()?;
    std::fs::copy(
        db.path().join("milkdrift.redb"),
        copy.path().join("milkdrift.redb"),
    )?;
    let activated = RedbStore::open_with_config(config(copy.path()))?;
    activated.commit_workflow(activation(&activated)?)?;
    assert!(activated.workflow_receipt("alice", "use")?.is_some());
    save(&activated, "clock", limit - 3)?;
    no_save_slot(&activated, limit - 2)?;
    drop(activated);
    let reopened = RedbStore::open_with_config(config(copy.path()))?;
    assert!(review_origin(&reopened)?.is_some());
    assert_eq!(reopened.method_catalog()?.revision, limit + 1);
    let store = open()?;
    let prior = store.method_catalog()?;
    assert_eq!(prior.revision, limit - 1);
    no_save_slot(&store, limit - 3)?;
    assert!(withdraw(&store, "use", 1).is_err());
    let mut oversized = operation("withdraw-use", "use", 2, Some(1))?;
    oversized.canonical_request =
        serde_json::to_vec(&"x".repeat(MAX_METHOD_WITHDRAWAL_REQUEST_BYTES))?;
    assert!(matches!(
        store.mutate_method(
            prior.revision,
            oversized,
            MethodMutation::Withdraw("use".into())
        ),
        Err(PersistenceError::Bounds {
            location: "method",
            ..
        })
    ));
    assert_eq!(store.method_catalog()?, prior);
    let receipt = withdraw(&store, "use", 2)?;
    assert_eq!(store.method_catalog()?.revision, limit);
    drop(store);
    let store = open()?;
    assert_eq!(withdraw(&store, "use", 2)?, receipt);
    assert_eq!(save(&store, "clock", 1)?.generation, 1);
    assert!(store.method_catalog()?.queued.is_empty());
    no_save_slot(&store, limit - 3)?;
    Ok(())
}

#[test]
fn a_large_source_snapshot_cannot_spend_another_uses_withdrawal() -> TestResult {
    let db = tempfile::tempdir()?;
    let open = || RedbStore::open_with_config(config(db.path()));
    let store = open()?;
    prepare(&store)?;
    queue(&store, selection(&store, "second")?)?;
    let mut generation = 2;
    let mut width = 512 * 1024;
    loop {
        let mut op = operation(&format!("large-{generation}"), "clock", generation, None)?;
        op.canonical_request = serde_json::to_vec(&"x".repeat(width))?;
        let mut source = source("clock", generation)?;
        source
            .template
            .tasks
            .first_mut()
            .ok_or("missing task")?
            .definition
            .instructions = "x".repeat(milkdrift_blueprint::MAX_TASK_TEXT_BYTES);
        let before = store.method_catalog()?;
        match store.mutate_method(before.revision, op, MethodMutation::Save(source)) {
            Ok(_) => generation += 1,
            Err(PersistenceError::Bounds {
                location: "method.history_bytes",
                ..
            }) => {
                if width == 1 {
                    break;
                }
                width = (width / 2).max(1);
            }
            other => return Err(format!("unexpected save result: {other:?}").into()),
        }
    }
    let before = store.method_catalog()?;
    assert!(before.revision < MAX_METHOD_OPERATIONS as u64);
    let usage = store.workflow_storage_usage()?;
    assert!(matches!(
        store.commit_workflow(activation(&store)?),
        Err(PersistenceError::Bounds {
            location: "method.history_bytes",
            ..
        })
    ));
    assert_eq!(store.workflow_storage_usage()?, usage);
    drop(store);
    let store = open()?;
    assert_eq!(store.method_catalog()?, before);
    assert!(store.workflow_receipt("alice", "use")?.is_none());
    assert!(review_origin(&store)?.is_none());
    let first = withdraw(&store, "use", 1)?;
    let second = withdraw(&store, "second", 1)?;
    drop(store);
    let store = open()?;
    assert_eq!(withdraw(&store, "use", 1)?, first);
    assert_eq!(withdraw(&store, "second", 1)?, second);
    assert!(store.method_catalog()?.queued.is_empty());
    Ok(())
}

#[test]
fn competing_withdrawal_and_activation_publish_just_one_outcome() -> TestResult {
    for automatic in [false, true] {
        let db = tempfile::tempdir()?;
        let open = || RedbStore::open_with_config(config(db.path()));
        let store = open()?;
        prepare(&store)?;
        let mut entry = selection(&store, "use")?;
        entry.version = 2;
        entry.automatic = automatic;
        queue(&store, entry)?;
        let launch = activation(&store)?;
        let request = operation("withdraw", "use", 2, Some(1))?;
        let start = std::sync::Barrier::new(2);
        let (activated, withdrawn) = std::thread::scope(|scope| {
            let attempt = scope.spawn(|| {
                start.wait();
                store.commit_workflow(launch)
            });
            start.wait();
            let change =
                store.mutate_method(4, request.clone(), MethodMutation::Withdraw("use".into()));
            (attempt.join(), change)
        });
        let winner = match (activated.map_err(|_| "worker failed")?, withdrawn) {
            (
                Ok(WorkflowCommitOutcome::Applied(Some(_))),
                Err(PersistenceError::MethodConflict),
            ) => true,
            (Err(PersistenceError::MethodConflict), Ok(receipt)) if receipt == request => false,
            other => return Err(format!("expected one decision: {other:?}").into()),
        };
        drop(store);
        let store = open()?;
        let catalog = store.method_catalog()?;
        assert_eq!(catalog.revision, 5);
        assert!(catalog.queued.is_empty());
        assert_eq!(
            store
                .method_operation(&request.actor, &request.key)?
                .is_some(),
            !winner
        );
        assert_eq!(store.workflow_receipt("alice", "use")?.is_some(), winner);
        assert_eq!(review_origin(&store)?.is_some(), winner);
        assert_eq!(
            store
                .workflow(&WorkflowId::new("brief")?)?
                .ok_or("workflow")?
                .activity
                .task_count,
            if winner { 2 } else { 0 }
        );
    }
    Ok(())
}

#[cfg(feature = "test-admin")]
#[test]
fn interrupted_withdrawal_releases_only_the_last_pin_after_commit() -> TestResult {
    use milkdrift_redb_store::FaultPoint;
    for point in [
        FaultPoint::BeforeCommandCommit,
        FaultPoint::AfterCommandCommit,
    ] {
        let db = tempfile::tempdir()?;
        let open = || RedbStore::open_with_config(retention::aged(db.path()));
        let store = open()?;
        store.commit_workflow(retention::create([retention::stopped("evidence", &[])])?)?;
        save(&store, "clock", 1)?;
        save(&store, "compare", 1)?;
        let mut entry = selection(&store, "first")?;
        entry
            .prerequisites
            .insert(TaskId::new("evidence")?, DependencyPredicate::Settled);
        queue(&store, entry.clone())?;
        entry.id = "last".into();
        queue(&store, entry)?;
        assert!(store.collect_due_workflow_task(&[], retention::unexpected)?);
        withdraw(&store, "first", 1)?;
        assert!(store.next_workflow_expiry()?.is_none());
        drop(store);
        let interrupted =
            RedbStore::open_with_config(retention::aged(db.path()).with_fault_injector(
                std::sync::Arc::new(super::super::fault::FailOnce::new(point)),
            ))?;
        assert!(withdraw(&interrupted, "last", 1).is_err());
        drop(interrupted);
        let store = open()?;
        let committed = point == FaultPoint::AfterCommandCommit;
        assert_eq!(store.next_workflow_expiry()?.is_some(), committed);
        assert_eq!(store.method_catalog()?.queued.is_empty(), committed);
        assert_eq!(
            store
                .method_operation(&ActorRef::new("alice")?, "withdraw-last")?
                .is_some(),
            committed
        );
        let receipt = withdraw(&store, "last", 1)?;
        assert_eq!(receipt, withdraw(&store, "last", 1)?);
        assert!(store.collect_due_workflow_task(&[], retention::project)?);
        assert_eq!(
            store
                .workflow(&WorkflowId::new("brief")?)?
                .ok_or("workflow")?
                .activity
                .expired_tasks,
            1
        );
    }
    Ok(())
}
