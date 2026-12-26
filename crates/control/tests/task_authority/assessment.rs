//! Both delegation and withdrawal need the same direct, scoped authority.
use super::{
    ActorRef, AuthorityBudget, AuthorityGrant, AuthorityGrantBuilder, AuthorityOperation,
    AuthorityPreset, CapabilityAuthorityScope, ControlError, GrantId, SideEffectClass, TaskBatch,
    TaskChange, TaskId, TaskRuntime, TestResult, WorkflowReader, WorkflowRunScope, WorkflowStore,
    context, open, request,
};
use milkdrift_blueprint::{WorkflowDecision, WorkflowId, WorkflowOperation};
use milkdrift_capability::CapabilityId;
use std::collections::BTreeMap;

const MODEL: &str = "anthropic-primary";

fn grant(
    id: &WorkflowId,
    actor: &str,
    without: Option<AuthorityOperation>,
) -> TestResult<AuthorityGrant> {
    let owner = AuthorityPreset::WorkflowAssessor
        .template(
            GrantId::new(format!(
                "grant:{actor}-{}",
                without.map_or_else(|| "full".into(), |op| format!("{op:?}"))
            ))?,
            1,
            ActorRef::new(actor)?,
            WorkflowRunScope::Workflow {
                workflow: id.clone(),
            },
            CapabilityAuthorityScope::allow_any(SideEffectClass::None),
            AuthorityBudget {
                invocations: Some(12),
                concurrency: Some(1),
                artifact_bytes: Some(16_777_216),
                ..AuthorityBudget::default()
            },
        )
        .build()?;
    let Some(missing) = without else {
        return Ok(owner);
    };
    let mut operations = owner.operations().clone();
    assert!(operations.remove(&missing));
    Ok(
        AuthorityGrantBuilder::new(owner.identity().clone(), 1, owner.actor().clone())
            .operations(operations)
            .resources(owner.resources().clone())
            .budget(owner.budget())
            .build()?,
    )
}

#[test]
fn only_the_scoped_owner_can_delegate_and_disable_review_and_recover_its_receipt() -> TestResult {
    let root = tempfile::tempdir()?;
    let id = TaskRuntime::workflow_identity("author", "create")?;
    let owner = grant(&id, "author", None)?;
    let other = grant(&id, "another", None)?;
    let author = context(&owner)?;
    let restricted = [
        AuthorityOperation::AssessWorkflow,
        AuthorityOperation::Apply,
        AuthorityOperation::SteerWorkflow,
        AuthorityOperation::InspectRun,
    ]
    .into_iter()
    .map(|op| grant(&id, "author", Some(op)))
    .collect::<TestResult<Vec<_>>>()?;
    let all = || {
        [owner.clone(), other.clone()]
            .into_iter()
            .chain(restricted.iter().cloned())
    };
    let (control, store) = open(root.path(), all(), BTreeMap::new())?;
    let mut request = request()?;
    let task = request.tasks.first_mut().ok_or("missing initial task")?;
    task.definition.capability = task
        .definition
        .capability
        .clone()
        .exact(CapabilityId::new(MODEL)?);
    let initial = control.create(&author, "create", request)?;
    let source = TaskId::new(
        initial
            .acceptance
            .result
            .pointer("/aliases/inspect")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing source")?,
    )?;
    let mut generation = initial.generation;
    let mut receipts = Vec::new();
    for (key, decision) in [
        (
            "enroll",
            WorkflowDecision::Enroll {
                objective: "Investigate why a list of labels is incomplete".into(),
                reason: "Allow a read-only review".into(),
                operations: vec![WorkflowOperation {
                    capability: MODEL.into(),
                    operation: "model.generate".into(),
                    generation: 3,
                    allow_tools: false,
                    allow_writes: false,
                }],
                checks: vec![],
                carry: vec![source.clone()],
            },
        ),
        (
            "delegate",
            WorkflowDecision::Assess {
                check: "objective".into(),
                reviewer: MODEL.into(),
                sources: vec![source],
                round_limit: 4,
                stall_limit: 2,
                reason: "Check missing labels after the first response".into(),
            },
        ),
        (
            "withdraw",
            WorkflowDecision::DisableAssessment {
                check: "objective".into(),
                reason: "I will review the results myself".into(),
            },
        ),
    ] {
        let preview = control.preview_direction(&author, &id, generation, &decision)?;
        let batch = TaskBatch {
            expected_generation: generation,
            changes: vec![TaskChange::Guide {
                decision: decision.clone(),
                preview: preview.proof,
            }],
        };
        if key != "enroll" {
            let before = store.workflow(&id)?.ok_or("missing workflow")?;
            let other = context(&other)?;
            assert!(matches!(
                control.preview_direction(&other, &id, generation, &decision),
                Err(ControlError::Runtime(_))
            ));
            assert!(control.edit(&other, key, &id, batch.clone()).is_err());
            assert!(store.workflow_receipt("another", key)?.is_none());
            for grant in &restricted {
                let restricted = context(grant)?;
                assert!(matches!(
                    control.preview_direction(&restricted, &id, generation, &decision),
                    Err(ControlError::AuthorizationDenied { .. })
                ));
                assert!(matches!(
                    control.edit(&restricted, key, &id, batch.clone()),
                    Err(ControlError::AuthorizationDenied { .. })
                ));
                assert!(store.workflow_receipt("author", key)?.is_none());
            }
            assert_eq!(store.workflow(&id)?.as_ref(), Some(&before));
        }
        let receipt = control.edit(&author, key, &id, batch.clone())?;
        generation = receipt.generation;
        receipts.push((key, batch, receipt));
    }
    let before = store.workflow(&id)?.ok_or("missing workflow")?;
    drop((control, store));
    let (control, store) = open(root.path(), all(), BTreeMap::new())?;
    for (key, batch, receipt) in &receipts {
        assert_eq!(&control.edit(&author, key, &id, batch.clone())?, receipt);
        let mut changed = batch.clone();
        changed.expected_generation = generation;
        assert!(control.edit(&author, key, &id, changed).is_err());
    }
    control.process_model_admissions(store.as_ref())?;
    assert_eq!(store.workflow(&id)?.as_ref(), Some(&before));
    drop((control, store));
    let (control, _) = open(
        root.path(),
        all(),
        BTreeMap::from([(owner.identity().clone(), 1)]),
    )?;
    for (key, batch, _) in receipts {
        assert!(matches!(
            control.edit(&author, key, &id, batch),
            Err(ControlError::AuthorizationDenied { .. })
        ));
    }
    Ok(())
}
