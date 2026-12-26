//! Exact workflow sets retain ordinary action, digest, and frozen execution checks.
use milkdrift_authority::{
    ActorRef, AuthorityBudget, AuthorityError, AuthorityEvaluator, AuthorityExecutionProvenance,
    AuthorityGrant, AuthorityGrantBuilder, AuthorityOperation, AuthorityRequest,
    BoundaryTimeMillis, DecisionId, DecisionReasonCode, ExecutionAuthorityBasis, GrantId,
    GrantSetEvaluator, MAX_SELECTION_ITEMS, PolicyId, RequestedResourceFacts, WorkflowRunScope,
    WorkflowSet,
};
use milkdrift_blueprint::WorkflowId;
use milkdrift_capability::PeerId;
use milkdrift_workspace::RunId;
use std::collections::{BTreeMap, BTreeSet};
type TestResult = Result<(), Box<dyn std::error::Error>>;

fn scope() -> Result<WorkflowRunScope, Box<dyn std::error::Error>> {
    Ok(WorkflowRunScope::Workflows {
        workflows: WorkflowSet::new([WorkflowId::new("b")?, WorkflowId::new("a")?])?,
    })
}

#[test]
fn even_a_wildcard_owner_must_name_one_task_workflow_and_decide_directly() -> TestResult {
    let decisions = [
        AuthorityOperation::SteerWorkflow,
        AuthorityOperation::ReconcileWorkflowPeer,
        AuthorityOperation::AmendWorkflowCriteria,
        AuthorityOperation::ApproveWorkflowEvidence,
        AuthorityOperation::AssessWorkflow,
    ];
    let actor = ActorRef::new("owner")?;
    let grant = AuthorityGrantBuilder::new(GrantId::new("owner-grant")?, 1, actor.clone())
        .operations(
            decisions
                .into_iter()
                .chain([AuthorityOperation::StartRun])
                .collect(),
        )
        .build()?;
    let workflow = WorkflowId::new("review")?;
    let run = RunId::new("review")?;
    let mut request = AuthorityRequest {
        decision: DecisionId::new("decision:owner")?,
        actor,
        grant: grant.identity().clone(),
        grant_revision: grant.revision(),
        grant_digest: grant.digest()?,
        revocation_generation: grant.revocation_generation(),
        operation: AuthorityOperation::StartRun,
        resources: RequestedResourceFacts {
            workflow: Some(workflow.clone()),
            run: Some(run.clone()),
            ..RequestedResourceFacts::empty()
        },
        budget: AuthorityBudget::default(),
        evaluated_at: BoundaryTimeMillis::new(1),
        provenance: AuthorityExecutionProvenance::default(),
    };
    let evaluator =
        GrantSetEvaluator::new(PolicyId::new("policy:owner")?, 1, [grant], BTreeMap::new())?;
    let basis = ExecutionAuthorityBasis::from_start_decision(
        &evaluator.evaluate(&request)?,
        workflow.clone(),
        run.clone(),
        serde_json::from_str(
            r#""rev_0000000000000000000000000000000000000000000000000000000000000000""#,
        )?,
    )?;
    for operation in decisions {
        request.operation = operation;
        assert!(evaluator.evaluate(&request)?.is_allowed());
        for (workflow, run) in [
            (None, None),
            (None, Some(run.clone())),
            (Some(workflow.clone()), None),
            (Some(workflow.clone()), Some(RunId::new("another")?)),
        ] {
            let mut mixed = request.clone();
            mixed.resources.workflow = workflow;
            mixed.resources.run = run;
            assert_eq!(
                evaluator.evaluate(&mixed)?.reason_codes(),
                &[DecisionReasonCode::WorkflowRunMismatch]
            );
        }
        assert!(matches!(
            basis.request(
                request.decision.clone(),
                operation,
                RequestedResourceFacts::empty(),
                request.budget,
                request.evaluated_at,
                AuthorityExecutionProvenance::default(),
            ),
            Err(AuthorityError::InvalidContract(_))
        ));
        let mut executing = request.clone();
        executing.provenance.attempt = Some("attempt:one".into());
        assert_eq!(
            evaluator.evaluate(&executing)?.reason_codes(),
            &[DecisionReasonCode::OperationMismatch]
        );
        let mut peer = request.clone();
        peer.resources.peer = Some(PeerId::new("peer:one")?);
        assert!(
            evaluator
                .evaluate(&peer)?
                .reason_codes()
                .contains(&DecisionReasonCode::OperationMismatch)
        );
    }
    Ok(())
}

#[test]
fn named_scope_has_one_bounded_canonical_form_and_refuses_ambiguous_input() -> TestResult {
    assert_eq!(
        serde_json::to_string(&scope()?)?,
        r#"{"type":"workflows","workflows":["a","b"]}"#
    );
    assert_eq!(
        serde_json::from_str::<WorkflowRunScope>(r#"{"type":"workflows","workflows":["b","a"]}"#)?,
        scope()?
    );
    for invalid in [
        r#"{"type":"workflows","workflows":[]}"#,
        r#"{"type":"workflows","workflows":["a","a"]}"#,
        r#"{"type":"workflows","workflows":[""]}"#,
        r#"{"type":"workflows","workflows":["a"],"workflow":"b"}"#,
        r#"{"type":"any","workflows":["a"]}"#,
        r#"{"type":"workflows","workflows":{"type":"any"}}"#,
        r#"{"type":"workflows"}"#,
    ] {
        assert!(
            serde_json::from_str::<WorkflowRunScope>(invalid).is_err(),
            "{invalid}"
        );
    }
    assert!(WorkflowSet::new([]).is_err());
    assert!(WorkflowSet::new([WorkflowId::new("a")?, WorkflowId::new("a")?]).is_err());
    let ids = (0..=MAX_SELECTION_ITEMS)
        .map(|n| WorkflowId::new(format!("workflow-{n}")))
        .collect::<Result<Vec<_>, _>>()?;
    assert!(WorkflowSet::new(ids.clone()).is_err());
    assert!(serde_json::from_value::<WorkflowSet>(serde_json::to_value(&ids)?).is_err());
    let accepted = WorkflowSet::new(ids.into_iter().take(MAX_SELECTION_ITEMS))?;
    assert_eq!(accepted.values().len(), MAX_SELECTION_ITEMS);
    // Previously supported shapes keep exactly their previous canonical bytes.
    for old in [
        r#"{"type":"any"}"#,
        r#"{"type":"workflow","workflow":"a"}"#,
        r#"{"type":"run","run":"run-a","workflow":"a"}"#,
    ] {
        assert_eq!(
            serde_json::to_string(&serde_json::from_str::<WorkflowRunScope>(old)?)?,
            old
        );
    }
    Ok(())
}

#[test]
fn actions_workflow_facts_digests_and_frozen_basis_cannot_expand_the_set() -> TestResult {
    let actor = ActorRef::new("human:named")?;
    let identity = GrantId::new("grant:named")?;
    let mut resources = AuthorityGrantBuilder::new(identity.clone(), 1, actor.clone())
        .operations(BTreeSet::from([AuthorityOperation::InspectRun]))
        .build()?
        .resources()
        .clone();
    resources.workflow_run = scope()?;
    let grant = AuthorityGrantBuilder::new(identity, 1, actor.clone())
        .operations(BTreeSet::from([
            AuthorityOperation::InspectRun,
            AuthorityOperation::StartRun,
        ]))
        .resources(resources)
        .build()?;
    let reopened = AuthorityGrant::from_json(&grant.to_canonical_json()?)?;
    assert_eq!(reopened, grant);
    assert_eq!(reopened.digest()?, grant.digest()?);
    let evaluator = GrantSetEvaluator::new(
        PolicyId::new("policy:named")?,
        1,
        [reopened],
        BTreeMap::new(),
    )?;
    let mut request = AuthorityRequest {
        decision: DecisionId::new("decision:named")?,
        actor,
        grant: grant.identity().clone(),
        grant_revision: 1,
        grant_digest: grant.digest()?,
        revocation_generation: 0,
        operation: AuthorityOperation::InspectRun,
        resources: RequestedResourceFacts::empty(),
        budget: AuthorityBudget::default(),
        evaluated_at: BoundaryTimeMillis::new(1),
        provenance: AuthorityExecutionProvenance::default(),
    };
    for (workflow, allowed) in [
        (None, false),
        (Some("a"), true),
        (Some("b"), true),
        (Some("c"), false),
    ] {
        request.resources.workflow = workflow.map(WorkflowId::new).transpose()?;
        assert_eq!(evaluator.evaluate(&request)?.is_allowed(), allowed);
    }
    request.resources.workflow = Some(WorkflowId::new("a")?);
    request.operation = AuthorityOperation::CreateRun;
    assert!(
        !evaluator.evaluate(&request)?.is_allowed(),
        "selection must not add an action"
    );
    request.operation = AuthorityOperation::StartRun;
    request.resources.run = Some(RunId::new("run-a")?);
    let accepted = evaluator.evaluate(&request)?;
    let revision = serde_json::from_str(
        r#""rev_0000000000000000000000000000000000000000000000000000000000000000""#,
    )?;
    let basis = ExecutionAuthorityBasis::from_start_decision(
        &accepted,
        WorkflowId::new("a")?,
        RunId::new("run-a")?,
        revision,
    )?;
    let basis: ExecutionAuthorityBasis = serde_json::from_slice(&serde_json::to_vec(&basis)?)?;
    request.resources.workflow = Some(WorkflowId::new("c")?);
    request.resources.run = Some(RunId::new("run-c")?);
    let child = basis.request(
        DecisionId::new("decision:child")?,
        AuthorityOperation::InspectRun,
        request.resources.clone(),
        AuthorityBudget::default(),
        BoundaryTimeMillis::new(2),
        AuthorityExecutionProvenance::default(),
    )?;
    assert_eq!(child.resources.workflow, Some(WorkflowId::new("a")?));
    assert_eq!(child.resources.run, Some(RunId::new("run-a")?));
    assert!(evaluator.evaluate(&child)?.is_allowed());
    let mut changed: serde_json::Value = serde_json::from_slice(&grant.to_canonical_json()?)?;
    *changed
        .pointer_mut("/resources/workflow_run")
        .ok_or("scope absent")? = serde_json::json!({"type":"workflows","workflows":["a","b","c"]});
    let expanded = AuthorityGrant::from_json(&serde_json::to_vec(&changed)?)?;
    assert_ne!(expanded.digest()?, grant.digest()?);
    request.grant_digest = expanded.digest()?;
    assert!(!evaluator.evaluate(&request)?.is_allowed());
    assert!(
        GrantSetEvaluator::new(
            PolicyId::new("policy:conflicting")?,
            1,
            [grant.clone(), expanded],
            BTreeMap::new()
        )
        .is_err()
    );
    let revoked = GrantSetEvaluator::new(
        PolicyId::new("policy:revoked")?,
        1,
        [grant.clone()],
        BTreeMap::from([(grant.identity().clone(), 1)]),
    )?;
    assert!(!revoked.evaluate(&child)?.is_allowed());
    // Workflow creation permission alone must not supply source inspection.
    let mut write_only: serde_json::Value = serde_json::from_slice(&grant.to_canonical_json()?)?;
    *write_only
        .get_mut("operations")
        .ok_or("operations absent")? = serde_json::json!(["create_run"]);
    let write_only = AuthorityGrant::from_json(&serde_json::to_vec(&write_only)?)?;
    let writer = GrantSetEvaluator::new(
        PolicyId::new("policy:writer")?,
        1,
        [write_only.clone()],
        BTreeMap::new(),
    )?;
    let mut read = child;
    read.grant_digest = write_only.digest()?;
    assert!(!writer.evaluate(&read)?.is_allowed());
    Ok(())
}
