//! A task edit, redirect, requirement change and attestation are separate decisions.
use milkdrift_authority::{
    ActorRef, AuthorityBudget, AuthorityDecisionSnapshot, AuthorityEvaluator,
    AuthorityExecutionProvenance, AuthorityGrant, AuthorityOperation, AuthorityRequest,
    BoundaryTimeMillis, CapabilityAuthorityScope, DecisionId, DecisionReasonCode, GrantId,
    GrantSetEvaluator, PolicyId, RequestedResourceFacts, WorkflowRunScope,
};
use milkdrift_blueprint::WorkflowId;
use milkdrift_control::AuthorityPreset;
use milkdrift_workspace::RunId;
use std::collections::{BTreeMap, BTreeSet};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const DECISIONS: [AuthorityOperation; 5] = [
    AuthorityOperation::SteerWorkflow,
    AuthorityOperation::ReconcileWorkflowPeer,
    AuthorityOperation::AmendWorkflowCriteria,
    AuthorityOperation::ApproveWorkflowEvidence,
    AuthorityOperation::AssessWorkflow,
];

fn grant(preset: AuthorityPreset) -> TestResult<AuthorityGrant> {
    let grant = preset
        .template(
            GrantId::new("grant:review")?,
            3,
            ActorRef::new("reviewer")?,
            WorkflowRunScope::Workflow {
                workflow: WorkflowId::new("review")?,
            },
            CapabilityAuthorityScope::deny_all(),
            AuthorityBudget::default(),
        )
        .revocation_generation(5)
        .build()?;
    let reopened = AuthorityGrant::from_json(&grant.to_canonical_json()?)?;
    assert_eq!(reopened, grant);
    assert_eq!(reopened.digest()?, grant.digest()?);
    Ok(reopened)
}

fn request(
    grant: &AuthorityGrant,
    operation: AuthorityOperation,
    target: &str,
) -> TestResult<AuthorityRequest> {
    Ok(AuthorityRequest {
        decision: DecisionId::new("decision:review")?,
        actor: grant.actor().clone(),
        grant: grant.identity().clone(),
        grant_revision: grant.revision(),
        grant_digest: grant.digest()?,
        revocation_generation: grant.revocation_generation(),
        operation,
        resources: RequestedResourceFacts {
            workflow: Some(WorkflowId::new(target)?),
            run: Some(RunId::new(target)?),
            ..RequestedResourceFacts::empty()
        },
        budget: AuthorityBudget::default(),
        evaluated_at: BoundaryTimeMillis::new(1),
        provenance: AuthorityExecutionProvenance::default(),
    })
}

#[test]
fn earlier_presets_do_not_gain_any_manual_decision() -> TestResult {
    use AuthorityPreset::{
        Advisor, Autonomous, Controller, Invoker, Observer, RetentionManager, StorageManager,
        Supervisor, WorkflowRenewer,
    };
    for preset in [
        Invoker,
        Observer,
        Advisor,
        Supervisor,
        Controller,
        Autonomous,
        WorkflowRenewer,
        StorageManager,
        RetentionManager,
    ] {
        let current = grant(preset)?;
        let evaluator = GrantSetEvaluator::new(
            PolicyId::new("policy:review")?,
            1,
            [current.clone()],
            BTreeMap::new(),
        )?;
        for operation in DECISIONS {
            let decision = evaluator.evaluate(&request(&current, operation, "review")?)?;
            assert_eq!(
                decision.reason_codes(),
                &[DecisionReasonCode::OperationMismatch],
                "{preset:?} {operation:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn each_role_adds_only_its_own_decisions_with_current_workflow_scope() -> TestResult {
    use AuthorityOperation::{AmendWorkflowCriteria, ApproveWorkflowEvidence, SteerWorkflow};
    use AuthorityPreset::{
        Autonomous, CriteriaEditor, EvidenceApprover, Observer, Supervisor, WorkflowOwner,
        WorkflowSteward,
    };
    for (preset, base, extra) in [
        (
            AuthorityPreset::WorkflowAssessor,
            WorkflowOwner,
            BTreeSet::from([AuthorityOperation::AssessWorkflow]),
        ),
        (
            WorkflowOwner,
            Autonomous,
            BTreeSet::from([
                SteerWorkflow,
                AmendWorkflowCriteria,
                ApproveWorkflowEvidence,
            ]),
        ),
        (
            AuthorityPreset::WorkflowReconciler,
            Observer,
            BTreeSet::from([AuthorityOperation::ReconcileWorkflowPeer]),
        ),
        (WorkflowSteward, Supervisor, BTreeSet::from([SteerWorkflow])),
        (
            CriteriaEditor,
            Observer,
            BTreeSet::from([AmendWorkflowCriteria]),
        ),
        (
            EvidenceApprover,
            Observer,
            BTreeSet::from([ApproveWorkflowEvidence]),
        ),
    ] {
        let current = grant(preset)?;
        let base = grant(base)?;
        assert_eq!(current.operations(), &(base.operations() | &extra));
        assert_ne!(current.digest()?, base.digest()?);
        let policy = PolicyId::new("policy:review")?;
        let evaluator =
            GrantSetEvaluator::new(policy.clone(), 1, [current.clone()], BTreeMap::new())?;
        let revoked = GrantSetEvaluator::new(
            policy,
            1,
            [current.clone()],
            BTreeMap::from([(current.identity().clone(), 6)]),
        )?;
        for operation in DECISIONS {
            let direct = request(&current, operation, "review")?;
            let decision = evaluator.evaluate(&direct)?;
            if !extra.contains(&operation) && !base.operations().contains(&operation) {
                assert_eq!(
                    decision.reason_codes(),
                    &[DecisionReasonCode::OperationMismatch]
                );
                continue;
            }
            assert!(decision.is_allowed());
            let saved: AuthorityDecisionSnapshot =
                serde_json::from_slice(&decision.to_canonical_json()?)?;
            assert_eq!(saved, decision);
            assert_eq!(
                revoked.evaluate(&direct)?.reason_codes(),
                &[DecisionReasonCode::Revoked]
            );
            let other = request(&current, operation, "elsewhere")?;
            assert_eq!(
                evaluator.evaluate(&other)?.reason_codes(),
                &[DecisionReasonCode::WorkflowRunMismatch]
            );
        }
    }
    Ok(())
}
