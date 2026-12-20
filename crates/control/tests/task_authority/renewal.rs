//! An editor cannot approve their own request or borrow a reviewer's receipt.
use super::*;
use milkdrift_blueprint::WorkflowRenewal;

#[test]
fn renewal_is_separate_scoped_and_exact_after_reopen() -> TestResult {
    let root = tempfile::tempdir()?;
    let owner = editor_grant()?;
    let author = context(&owner)?;
    let id = TaskRuntime::workflow_identity(author.actor().as_str(), "create")?;
    let role = |actor| {
        AuthorityPreset::WorkflowRenewer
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
            .build()
            .map_err(Box::<dyn std::error::Error>::from)
    };
    let independent = role("reviewer")?;
    let same_actor = role("human:editor")?;
    let reviewer = context(&independent)?;
    let grants = [owner, independent.clone(), same_actor.clone()];
    let renewal = WorkflowRenewal {
        expected_account: 1,
        tasks: 4096,
        model_batches: 0,
        active_execution_ms: 0,
        currency: None,
        reason: "Measure the two clients independently".into(),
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
