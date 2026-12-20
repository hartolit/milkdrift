//! An editor cannot approve their own request or borrow a reviewer's receipt.
use super::*;
use milkdrift_blueprint::{WorkflowGrant, WorkflowId, WorkflowRenewal};
use milkdrift_runtime::{TaskState, WorkflowRecord};

fn review_grant(id: &WorkflowId, actor: &str) -> TestResult<AuthorityGrant> {
    Ok(AuthorityPreset::WorkflowRenewer
        .template(
            GrantId::new(format!("grant:{actor}"))?,
            1,
            ActorRef::new(actor)?,
            WorkflowRunScope::Workflow {
                workflow: id.clone(),
            },
            CapabilityAuthorityScope::deny_all(),
            AuthorityBudget::default(),
        )
        .build()?)
}

#[test]
fn renewal_is_separate_scoped_and_exact_after_reopen() -> TestResult {
    let root = tempfile::tempdir()?;
    let owner = editor_grant()?;
    let author = context(&owner)?;
    let id = TaskRuntime::workflow_identity(author.actor().as_str(), "create")?;
    let independent = review_grant(&id, "reviewer")?;
    let same_actor = review_grant(&id, author.actor().as_str())?;
    let reviewer = context(&independent)?;
    let grants = [owner, independent.clone(), same_actor.clone()];
    let renewal = WorkflowRenewal {
        expected_account: 1,
        tasks: 4096,
        model_batches: 0,
        active_execution_ms: 0,
        currency: None,
        reason: "Measure the two clients independently".into(),
        grant: None,
    };
    let request_batch = |increase| TaskBatch {
        expected_generation: 1,
        changes: vec![TaskChange::Renew { renewal: increase }],
    };
    let batch = request_batch(renewal.clone());
    let receipt;
    {
        let (control, store) = open(root.path(), grants.clone(), BTreeMap::new())?;
        let initial = control.create(&author, "create", request()?)?;
        assert_eq!(initial.workflow, id);
        let before = store.workflow(&id)?.ok_or("missing workflow")?;
        assert!(matches!(
            control.edit(&author, "increase", &id, batch.clone()),
            Err(ControlError::AuthorizationDenied { .. })
        ));
        assert!(
            control
                .edit(&context(&same_actor)?, "self", &id, batch.clone())
                .is_err()
        );
        let mut more = request()?.limits;
        more.tasks = 257;
        let ordinary = TaskBatch {
            expected_generation: 1,
            changes: vec![TaskChange::SetLimits { limits: more }],
        };
        assert!(control.edit(&author, "edit", &id, ordinary).is_err());
        let mut mixed = batch.clone();
        mixed.changes.push(TaskChange::Continue);
        assert!(control.edit(&reviewer, "mixed", &id, mixed).is_err());
        assert_eq!(store.workflow(&id)?.as_ref(), Some(&before));
        receipt = control.edit(&reviewer, "increase", &id, batch.clone())?;
        assert_eq!(
            receipt.acceptance.result.pointer("/renewal/before/tasks"),
            Some(&256.into())
        );
        assert_eq!(
            receipt.acceptance.result.pointer("/renewal/after/tasks"),
            Some(&4352.into())
        );
        assert_eq!(
            receipt.acceptance.result.pointer("/renewal/actor"),
            Some(&"reviewer".into())
        );
        assert!(
            store
                .workflow_receipt(author.actor().as_str(), "increase")?
                .is_none()
        );
    }
    {
        let (control, store) = open(root.path(), grants.clone(), BTreeMap::new())?;
        assert_eq!(
            control.edit(&reviewer, "increase", &id, batch.clone())?,
            receipt
        );
        let changed = request_batch(WorkflowRenewal {
            reason: "Different intent".into(),
            ..renewal
        });
        assert!(control.edit(&reviewer, "increase", &id, changed).is_err());
        let current = control.workflow(&reviewer, &id)?.ok_or("missing account")?;
        assert_eq!(
            (
                current.account.revision,
                current.limits.tasks,
                current.admitted_tasks
            ),
            (2, 4352, 1)
        );
        assert_eq!(current.allowance.invocations, Some(1));
        assert_eq!(
            store.workflow(&id)?.ok_or("lost workflow")?.generation,
            receipt.generation
        );
    }
    let (control, _) = open(
        root.path(),
        grants,
        BTreeMap::from([(independent.identity().clone(), 1)]),
    )?;
    assert!(matches!(
        control.edit(&reviewer, "increase", &id, batch),
        Err(ControlError::AuthorizationDenied { .. })
    ));
    Ok(())
}

fn replacement_grant(
    owner: &AuthorityGrant,
    id: &str,
    revision: u64,
) -> TestResult<AuthorityGrant> {
    Ok(
        AuthorityGrantBuilder::new(GrantId::new(id)?, revision, owner.actor().clone())
            .operations(owner.operations().clone())
            .resources(owner.resources().clone())
            .budget(AuthorityBudget {
                invocations: Some(2),
                ..owner.budget()
            })
            .revocation_generation(3)
            .build()?,
    )
}

fn coordinates(grant: &AuthorityGrant) -> TestResult<WorkflowGrant> {
    Ok(WorkflowGrant {
        grant_id: grant.identity().as_str().into(),
        grant_revision: grant.revision().to_string(),
        grant_digest: grant.digest()?.as_str().into(),
        revocation_generation: grant.revocation_generation().to_string(),
    })
}

fn rotate(generation: u64, expected_account: u64, grant: WorkflowGrant) -> TaskBatch {
    TaskBatch {
        expected_generation: generation,
        changes: vec![TaskChange::Renew {
            renewal: WorkflowRenewal {
                expected_account,
                tasks: 1,
                model_batches: 0,
                active_execution_ms: 0,
                currency: None,
                reason: "Authorize a second measurement".into(),
                grant: Some(grant),
            },
        }],
    }
}

#[test]
fn only_an_independent_reviewer_can_bind_the_exact_current_owner_grant() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = Arc::new(RedbStore::open(root.path())?);
    let owner = editor_grant()?;
    let author = context(&owner)?;
    let id = TaskRuntime::workflow_identity(author.actor().as_str(), "create")?;
    let issued = replacement_grant(&owner, owner.identity().as_str(), 2)?;
    let independent = review_grant(&id, "reviewer")?;
    let reviewer = context(&independent)?;
    let same_actor = review_grant(&id, author.actor().as_str())?;
    let outsider = AuthorityGrantBuilder::new(
        GrantId::new("grant:another-owner")?,
        2,
        ActorRef::new("another-owner")?,
    )
    .operations(issued.operations().clone())
    .resources(issued.resources().clone())
    .budget(issued.budget())
    .build()?;
    let (control, runtime) = service(
        store.clone(),
        [
            owner.clone(),
            independent.clone(),
            same_actor.clone(),
            issued.clone(),
            outsider.clone(),
        ],
        BTreeMap::new(),
    )?;
    let initial = control.create(&author, "create", request()?)?;
    control.edit(
        &author,
        "rebind",
        &id,
        TaskBatch {
            expected_generation: initial.generation,
            changes: vec![bind("new brief")],
        },
    )?;
    let before = runtime.workflow(&id)?.ok_or("missing workflow")?;
    let usage = store.workflow_storage_usage()?;
    let offered = coordinates(&issued)?;
    let batch = rotate(before.generation, before.account.revision, offered.clone());
    let refuse = |edit| -> TestResult<RuntimeError> {
        let Err(ControlError::Runtime(error)) = control.edit(&reviewer, "rotate", &id, edit) else {
            return Err("expected the runtime to refuse the binding".into());
        };
        assert!(store.workflow_receipt("reviewer", "rotate")?.is_none());
        Ok(error)
    };
    for (wrong, expected) in [
        (
            WorkflowGrant {
                grant_id: "grant:missing".into(),
                ..offered.clone()
            },
            DecisionReasonCode::GrantNotFound,
        ),
        (
            WorkflowGrant {
                grant_revision: "3".into(),
                ..offered.clone()
            },
            DecisionReasonCode::GrantRevisionMismatch,
        ),
        (
            WorkflowGrant {
                grant_digest: owner.digest()?.as_str().into(),
                ..offered.clone()
            },
            DecisionReasonCode::GrantDigestMismatch,
        ),
        (
            WorkflowGrant {
                revocation_generation: "4".into(),
                ..offered.clone()
            },
            DecisionReasonCode::Revoked,
        ),
        (coordinates(&outsider)?, DecisionReasonCode::WrongActor),
        (
            coordinates(&same_actor)?,
            DecisionReasonCode::OperationMismatch,
        ),
    ] {
        assert!(matches!(
            refuse(rotate(before.generation, before.account.revision, wrong))?,
            RuntimeError::AuthorizationDenied { reasons, .. } if reasons.contains(&expected)
        ));
    }
    for wrong in [
        WorkflowGrant {
            grant_revision: "02".into(),
            ..offered.clone()
        },
        WorkflowGrant {
            revocation_generation: "03".into(),
            ..offered.clone()
        },
        coordinates(&owner)?,
    ] {
        assert!(matches!(
            refuse(rotate(before.generation, before.account.revision, wrong))?,
            RuntimeError::InvalidCommand(_)
        ));
    }
    assert!(matches!(
        refuse(rotate(before.generation, 2, offered.clone()))?,
        RuntimeError::InvalidCommand(_)
    ));
    assert!(matches!(
        refuse(rotate(initial.generation, before.account.revision, offered))?,
        RuntimeError::InvalidTransition(_)
    ));
    assert!(matches!(
        control.edit(&context(&same_actor)?, "self", &id, batch.clone()),
        Err(ControlError::Runtime(RuntimeError::InvalidCommand(reason))) if reason.contains("independent actor")
    ));
    let source = &before.tasks.values().next().ok_or("missing task")?.id;
    for repair in [false, true] {
        assert!(matches!(
            runtime.admit_model_batch("reviewer", &id, source, batch.clone(), repair),
            Err(RuntimeError::InvalidCommand(reason)) if reason.contains("cannot come from a model")
        ));
    }
    let (revoked, _) = service(
        store.clone(),
        [independent.clone(), issued.clone()],
        BTreeMap::from([(issued.identity().clone(), 4)]),
    )?;
    assert!(matches!(
        revoked.edit(&reviewer, "rotate", &id, batch.clone()),
        Err(ControlError::Runtime(RuntimeError::AuthorizationDenied { reasons, .. }))
            if reasons.contains(&DecisionReasonCode::Revoked)
    ));
    // Changing the digest without advancing the revision cannot authorize a replacement.
    let reused = replacement_grant(&owner, owner.identity().as_str(), 1)?;
    let (reissued, _) = service(
        store.clone(),
        [independent, reused.clone()],
        BTreeMap::new(),
    )?;
    let changed = rotate(
        before.generation,
        before.account.revision,
        coordinates(&reused)?,
    );
    assert!(matches!(
        reissued.edit(&reviewer, "rotate", &id, changed),
        Err(ControlError::Runtime(RuntimeError::InvalidCommand(_)))
    ));
    assert_eq!(runtime.workflow(&id)?.as_ref(), Some(&before));
    assert_eq!(store.workflow_storage_usage()?, usage);
    control.edit(&reviewer, "rotate", &id, batch)?;
    let bound = runtime.workflow(&id)?.ok_or("lost workflow")?;
    assert_eq!(bound.execution_authority.grant_digest(), &issued.digest()?);
    assert_eq!(bound.allowance, issued.budget());
    assert_eq!(bound.account.revision, 2);
    assert_eq!(bound.limits.tasks, 257);
    // Both revisions still exist in the evaluator. A valid older grant
    // cannot reverse the binding, even under fresh generation guards.
    let rollback = rotate(
        bound.generation,
        bound.account.revision,
        coordinates(&owner)?,
    );
    assert!(matches!(
        control.edit(&reviewer, "rollback", &id, rollback),
        Err(ControlError::Runtime(RuntimeError::InvalidCommand(_)))
    ));
    assert_eq!(runtime.workflow(&id)?.as_ref(), Some(&bound));
    Ok(())
}

#[test]
fn interrupted_grant_binding_cannot_replace_the_dispatch_already_waiting_for_entry() -> TestResult {
    let owner = editor_grant()?;
    let author = context(&owner)?;
    let id = TaskRuntime::workflow_identity(author.actor().as_str(), "create")?;
    let issued = replacement_grant(&owner, "grant:second", 1)?;
    let independent = review_grant(&id, "reviewer")?;
    let reviewer = context(&independent)?;
    let grants = [independent, issued.clone()];

    for point in [
        FaultPoint::BeforeCommandCommit,
        FaultPoint::AfterCommandCommit,
    ] {
        let root = tempfile::tempdir()?;
        let (old_dispatch, paused, usage) = {
            let store = Arc::new(RedbStore::open(root.path())?);
            let (control, runtime) = service(store.clone(), [owner.clone()], BTreeMap::new())?;
            control.create(&author, "create", request()?)?;
            let dispatch = runtime.tick(1)?.pop().ok_or("missing dispatch")?;
            control.edit(
                &author,
                "hold",
                &id,
                TaskBatch {
                    expected_generation: runtime.workflow(&id)?.ok_or("missing start")?.generation,
                    changes: vec![TaskChange::Wait {
                        question: "Approve another sample?".into(),
                    }],
                },
            )?;
            let paused = runtime.workflow(&id)?.ok_or("missing pause")?;
            (dispatch, paused, store.workflow_storage_usage()?)
        };
        let batch = rotate(
            paused.generation,
            paused.account.revision,
            coordinates(&issued)?,
        );
        {
            let config = RedbStoreConfig::new(root.path())
                .with_fault_injector(Arc::new(InterruptEdit(point)));
            let store = Arc::new(RedbStore::open_with_config(config)?);
            let (control, _) = service(store, grants.clone(), BTreeMap::new())?;
            assert!(matches!(
                control.edit(&reviewer, "rotate", &id, batch.clone()),
                Err(ControlError::Runtime(RuntimeError::Persistence(
                    PersistenceError::Storage {
                        class: StorageFailureClass::Unavailable,
                        ..
                    }
                )))
            ));
        }

        let store = Arc::new(RedbStore::open(root.path())?);
        let (control, runtime) = service(store.clone(), grants.clone(), BTreeMap::new())?;
        let recovered = store.workflow_receipt("reviewer", "rotate")?;
        let reopened = store.workflow_storage_usage()?;
        assert_eq!(recovered.is_some(), point == FaultPoint::AfterCommandCommit);
        if recovered.is_none() {
            assert_eq!(runtime.workflow(&id)?.as_ref(), Some(&paused));
            assert_eq!(reopened, usage);
        }
        let receipt = control.edit(&reviewer, "rotate", &id, batch)?;
        if let Some(recovered) = recovered {
            assert_eq!(receipt, recovered);
            assert_eq!(store.workflow_storage_usage()?, reopened);
        }
        let bound = runtime.workflow(&id)?.ok_or("lost workflow")?;
        assert_eq!(bound.account.revision, 2);
        assert_eq!(bound.account.tasks, 257);
        assert_eq!(bound.execution_authority.grant(), issued.identity());
        assert_eq!(bound.allowance, issued.budget());
        assert_eq!(bound.tasks, paused.tasks);
        assert_eq!(bound.pause, paused.pause);
        runtime.recover()?;
        assert!(runtime.tick(1)?.is_empty());
        let waiting = runtime
            .workflow(&id)?
            .ok_or("missing workflow after recovery")?;
        control.edit(
            &context(&issued)?,
            "resume",
            &id,
            TaskBatch {
                expected_generation: waiting.generation,
                changes: vec![TaskChange::Resume {
                    pause_generation: paused.generation,
                }],
            },
        )?;
        // Only the new grant is configured. Even an unentered dispatch must
        // use the one it selected before the pause.
        assert!(runtime.tick(1)?.is_empty());
        let after = runtime
            .workflow(&id)?
            .ok_or("missing workflow after resume")?;
        let task = after.tasks.values().next().ok_or("missing task")?;
        assert_eq!(task.state, TaskState::Failed);
        let frozen = task.frozen.as_ref().ok_or("lost frozen selection")?;
        assert_eq!(frozen.dispatch, old_dispatch);
        assert!(!frozen.entered);
        assert_eq!(after.committed_allowance, AuthorityBudget::default());
        WorkflowRecord::verify_import(
            store.as_ref(),
            store.workflow(&id)?.ok_or("lost workflow")?,
        )?;
    }
    Ok(())
}
