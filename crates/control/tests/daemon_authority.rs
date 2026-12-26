//! Renaming a daemon, raising storage limits and managing expiry have separate grants.
use milkdrift_authority::{
    ActorRef, AuthorityBudget, AuthorityEvaluator, AuthorityExecutionProvenance, AuthorityGrant,
    AuthorityOperation, AuthorityRequest, BoundaryTimeMillis, CapabilityAuthorityScope,
    DaemonAuthorityScope, DecisionId, DecisionReasonCode, GrantId, GrantSetEvaluator, PolicyId,
    RequestedResourceFacts, WorkflowRunScope,
};
use milkdrift_blueprint::WorkflowId;
use milkdrift_control::AuthorityPreset;
use std::collections::{BTreeMap, BTreeSet};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const PRESETS: [AuthorityPreset; 15] = [
    AuthorityPreset::Invoker,
    AuthorityPreset::Observer,
    AuthorityPreset::Advisor,
    AuthorityPreset::Supervisor,
    AuthorityPreset::Controller,
    AuthorityPreset::Autonomous,
    AuthorityPreset::WorkflowRenewer,
    AuthorityPreset::StorageManager,
    AuthorityPreset::RetentionManager,
    AuthorityPreset::WorkflowOwner,
    AuthorityPreset::WorkflowAssessor,
    AuthorityPreset::WorkflowReconciler,
    AuthorityPreset::WorkflowSteward,
    AuthorityPreset::CriteriaEditor,
    AuthorityPreset::EvidenceApprover,
];

fn grant(preset: AuthorityPreset, daemon: DaemonAuthorityScope) -> TestResult<AuthorityGrant> {
    let template = preset.template(
        GrantId::new("grant:configuration")?,
        2,
        ActorRef::new("human:operator")?,
        WorkflowRunScope::Workflow {
            workflow: WorkflowId::new("workflow:one")?,
        },
        CapabilityAuthorityScope::deny_all(),
        AuthorityBudget::default(),
    );
    let mut resources = template.clone().build()?.resources().clone();
    resources.daemon = daemon;
    Ok(template.resources(resources).build()?)
}

fn request(
    grant: &AuthorityGrant,
    operation: AuthorityOperation,
    resources: RequestedResourceFacts,
) -> TestResult<AuthorityRequest> {
    Ok(AuthorityRequest {
        decision: DecisionId::new("decision:configuration")?,
        actor: grant.actor().clone(),
        grant: grant.identity().clone(),
        grant_revision: grant.revision(),
        grant_digest: grant.digest()?,
        revocation_generation: grant.revocation_generation(),
        operation,
        resources,
        budget: AuthorityBudget::default(),
        evaluated_at: BoundaryTimeMillis::new(1),
        provenance: AuthorityExecutionProvenance::default(),
    })
}

#[test]
fn only_controller_preset_offers_rename_and_configuration_scope_is_still_required() -> TestResult {
    for preset in PRESETS {
        for configuration in [false, true] {
            let grant = grant(
                preset,
                DaemonAuthorityScope {
                    configuration,
                    ..DaemonAuthorityScope::default()
                },
            )?;
            assert_eq!(
                grant
                    .operations()
                    .contains(&AuthorityOperation::RenameDaemon),
                preset == AuthorityPreset::Controller
            );
            let request = request(
                &grant,
                AuthorityOperation::RenameDaemon,
                RequestedResourceFacts {
                    daemon_configuration: true,
                    ..RequestedResourceFacts::empty()
                },
            )?;
            let evaluator = GrantSetEvaluator::new(
                PolicyId::new("policy:naming")?,
                1,
                [grant],
                BTreeMap::new(),
            )?;
            let decision = evaluator.evaluate(&request)?;
            assert_eq!(
                decision.is_allowed(),
                preset == AuthorityPreset::Controller && configuration
            );
            if !configuration {
                assert!(
                    decision
                        .reason_codes()
                        .contains(&DecisionReasonCode::DaemonScopeMismatch)
                );
            }
        }
    }
    Ok(())
}

fn management_facts() -> RequestedResourceFacts {
    RequestedResourceFacts {
        daemon_configuration: true,
        daemon_detailed_health: true,
        ..RequestedResourceFacts::empty()
    }
}

#[test]
fn only_storage_manager_can_increase_limits_and_both_scopes_are_required() -> TestResult {
    check_manager_scopes(
        AuthorityPreset::StorageManager,
        AuthorityOperation::IncreaseWorkflowStorage,
    )
}

#[test]
fn only_retention_manager_can_manage_expiry_and_both_scopes_are_required() -> TestResult {
    check_manager_scopes(
        AuthorityPreset::RetentionManager,
        AuthorityOperation::ManageWorkflowRetention,
    )
}

fn check_manager_scopes(required: AuthorityPreset, operation: AuthorityOperation) -> TestResult {
    for preset in PRESETS {
        for (configuration, detailed_health) in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            let grant = grant(
                preset,
                DaemonAuthorityScope {
                    configuration,
                    detailed_health,
                    ..DaemonAuthorityScope::default()
                },
            )?;
            let request = request(&grant, operation, management_facts())?;
            let evaluator = GrantSetEvaluator::new(
                PolicyId::new("policy:management")?,
                1,
                [grant],
                BTreeMap::new(),
            )?;
            let decision = evaluator.evaluate(&request)?;
            let manager = preset == required;
            assert_eq!(
                decision.is_allowed(),
                manager && configuration && detailed_health,
                "{preset:?}"
            );
            assert_eq!(
                decision
                    .reason_codes()
                    .contains(&DecisionReasonCode::OperationMismatch),
                !manager
            );
            assert_eq!(
                decision
                    .reason_codes()
                    .contains(&DecisionReasonCode::DaemonScopeMismatch),
                !configuration || !detailed_health
            );
        }
    }
    Ok(())
}

#[test]
fn storage_management_requires_a_current_grant_and_complete_daemon_facts() -> TestResult {
    check_manager_grant(
        AuthorityPreset::StorageManager,
        AuthorityOperation::IncreaseWorkflowStorage,
    )
}

#[test]
fn retention_management_requires_a_current_grant_and_complete_daemon_facts() -> TestResult {
    check_manager_grant(
        AuthorityPreset::RetentionManager,
        AuthorityOperation::ManageWorkflowRetention,
    )
}

fn check_manager_grant(preset: AuthorityPreset, operation: AuthorityOperation) -> TestResult {
    let manager = grant(preset, DaemonAuthorityScope::dangerous_all())?;
    let reopened = AuthorityGrant::from_json(&manager.to_canonical_json()?)?;
    assert_eq!(
        reopened.operations(),
        &BTreeSet::from([
            AuthorityOperation::NegotiateControlProtocol,
            AuthorityOperation::ReadReadiness,
            AuthorityOperation::InspectDaemonHealth,
            AuthorityOperation::InspectOwnAuthority,
            operation,
        ])
    );
    let request = request(&manager, operation, management_facts())?;
    let policy = PolicyId::new("policy:management")?;
    let evaluator = GrantSetEvaluator::new(policy.clone(), 1, [reopened], BTreeMap::new())?;
    assert!(evaluator.evaluate(&request)?.is_allowed());
    for (configuration, health) in [(false, false), (false, true), (true, false)] {
        let mut incomplete = request.clone();
        incomplete.resources.daemon_configuration = configuration;
        incomplete.resources.daemon_detailed_health = health;
        assert_eq!(
            evaluator.evaluate(&incomplete)?.reason_codes(),
            &[DecisionReasonCode::DaemonScopeMismatch]
        );
    }
    let revoked = GrantSetEvaluator::new(
        policy,
        1,
        [manager],
        BTreeMap::from([(request.grant.clone(), 1)]),
    )?;
    assert_eq!(
        revoked.evaluate(&request)?.reason_codes(),
        &[DecisionReasonCode::Revoked]
    );
    Ok(())
}
