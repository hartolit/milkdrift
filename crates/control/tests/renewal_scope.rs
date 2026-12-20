//! A workflow allowance can be renewed independently of the grants frozen at task start.
use milkdrift_authority::{
    ActorRef, AuthorityBudget, AuthorityEvaluator, AuthorityExecutionProvenance, AuthorityGrant,
    AuthorityOperation, AuthorityRequest, BoundaryTimeMillis, CapabilityAuthorityScope, DecisionId,
    DecisionReasonCode, GrantId, GrantSetEvaluator, PolicyId, RequestedResourceFacts,
    WorkflowRunScope,
};
use milkdrift_blueprint::WorkflowId;
use milkdrift_control::AuthorityPreset;
use milkdrift_workspace::RunId;
use std::collections::{BTreeMap, BTreeSet};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn grant(preset: AuthorityPreset) -> TestResult<AuthorityGrant> {
    Ok(preset
        .template(
            GrantId::new("grant:review")?,
            1,
            ActorRef::new("human:review")?,
            WorkflowRunScope::Workflow {
                workflow: WorkflowId::new("workflow:one")?,
            },
            CapabilityAuthorityScope::deny_all(),
            AuthorityBudget::default(),
        )
        .build()?)
}

#[test]
fn existing_presets_keep_their_grant_digests_and_cannot_renew() -> TestResult {
    // Frozen starts retain these digests even when a daemon installs a new preset.
    let read_only = "b3_716ce4a359e1e307cb070d8f5b5665d4b8b512d7bbab19fca5ecb5abea5d9f70";
    for (preset, digest) in [
        (
            AuthorityPreset::Invoker,
            "b3_279fbfda135f08bf32c917a7cc50a90083c8efe135ca2ac310374a40c6e4770f",
        ),
        (AuthorityPreset::Observer, read_only),
        (AuthorityPreset::Advisor, read_only),
        (
            AuthorityPreset::Supervisor,
            "b3_85cdeb9e34cbe108eef57702e60ad9e6a1cccb58b709811d3cabf383dfc70de8",
        ),
        (
            AuthorityPreset::Controller,
            "b3_358725db1a5a60d0faf16ccedb27358407264446b07612580208a4c4c780efb9",
        ),
        (
            AuthorityPreset::Autonomous,
            "b3_afbb5fc057338ca12c44bbacbfab039011e45f6423676cfac80a14059e436400",
        ),
    ] {
        let grant = grant(preset)?;
        assert_eq!(grant.digest()?.as_str(), digest, "{preset:?}");
        assert!(
            !grant
                .operations()
                .contains(&AuthorityOperation::RenewWorkflow)
        );
    }
    Ok(())
}

#[test]
fn renewal_requires_the_selected_workflow_and_a_current_grant() -> TestResult {
    let grant = grant(AuthorityPreset::WorkflowRenewer)?;
    let reopened = AuthorityGrant::from_json(&grant.to_canonical_json()?)?;
    assert_eq!(
        reopened.operations(),
        &BTreeSet::from([
            AuthorityOperation::InspectRun,
            AuthorityOperation::NegotiateControlProtocol,
            AuthorityOperation::ReadReadiness,
            AuthorityOperation::InspectDaemonHealth,
            AuthorityOperation::InspectOwnAuthority,
            AuthorityOperation::RenewWorkflow,
        ])
    );
    let policy = PolicyId::new("policy:review")?;
    let evaluator = GrantSetEvaluator::new(policy.clone(), 1, [reopened], BTreeMap::new())?;
    let request = AuthorityRequest {
        decision: DecisionId::new("decision:renew")?,
        actor: grant.actor().clone(),
        grant: grant.identity().clone(),
        grant_revision: grant.revision(),
        grant_digest: grant.digest()?,
        revocation_generation: grant.revocation_generation(),
        operation: AuthorityOperation::RenewWorkflow,
        resources: RequestedResourceFacts {
            workflow: Some(WorkflowId::new("workflow:one")?),
            run: Some(RunId::new("workflow:one")?),
            ..RequestedResourceFacts::empty()
        },
        budget: AuthorityBudget::default(),
        evaluated_at: BoundaryTimeMillis::new(1),
        provenance: AuthorityExecutionProvenance::default(),
    };
    assert!(evaluator.evaluate(&request)?.is_allowed());
    let mut other = request.clone();
    other.resources.workflow = Some(WorkflowId::new("workflow:two")?);
    other.resources.run = Some(RunId::new("workflow:two")?);
    assert_eq!(
        evaluator.evaluate(&other)?.reason_codes(),
        &[DecisionReasonCode::WorkflowRunMismatch]
    );
    let mut edit = request.clone();
    edit.operation = AuthorityOperation::Apply;
    assert_eq!(
        evaluator.evaluate(&edit)?.reason_codes(),
        &[DecisionReasonCode::OperationMismatch]
    );
    let revoked = GrantSetEvaluator::new(
        policy,
        1,
        [grant],
        BTreeMap::from([(request.grant.clone(), 1)]),
    )?;
    assert_eq!(
        revoked.evaluate(&request)?.reason_codes(),
        &[DecisionReasonCode::Revoked]
    );
    Ok(())
}
