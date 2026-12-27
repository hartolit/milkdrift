//! A new grant covers new planners. Earlier responses stay available for manual review.
use super::{
    ActorAuthorityContext, ActorRef, Arc, AtomicBool, AuthorityDecisionSnapshot, AuthorityError,
    AuthorityEvaluator, AuthorityRequest, CommandAuthorityClaim, ExecutorError, Fixture,
    GrantDigest, GrantId, ModelAdmissionStatus, Ordering, Scoped, SystemBoundaryClock, TaskBatch,
    TaskChange, TaskControlService, TaskId, TaskRuntime, TestResult, WorkflowId, actor,
};
use milkdrift_blueprint::{WorkflowGrant, WorkflowRenewal};
use milkdrift_runtime::{RuntimeError, WorkflowRecord};

pub(super) fn new_owner_claim() -> TestResult<ActorAuthorityContext> {
    let owner = actor()?;
    Ok(ActorAuthorityContext::new(
        owner.actor().clone(),
        CommandAuthorityClaim::new(
            owner.authority().grant().clone(),
            2,
            GrantDigest::new(format!("b3_{}", "1".repeat(64)))?,
            1,
        )?,
    ))
}

pub(super) fn bind(
    control: &TaskControlService,
    runtime: &TaskRuntime,
    id: &WorkflowId,
) -> TestResult {
    let reviewer = ActorAuthorityContext::new(
        ActorRef::new("human:reviewer")?,
        CommandAuthorityClaim::new(
            GrantId::new("grant:reviewer")?,
            1,
            GrantDigest::new(format!("b3_{}", "2".repeat(64)))?,
            0,
        )?,
    );
    let owner = new_owner_claim()?;
    let claim = owner.authority();
    let before = runtime.workflow(id)?.ok_or("missing workflow")?;
    control.edit(
        &reviewer,
        "bind-grant",
        id,
        TaskBatch {
            expected_generation: before.generation,
            changes: vec![TaskChange::Renew {
                renewal: WorkflowRenewal {
                    expected_account: before.account.revision,
                    tasks: 0,
                    model_batches: 0,
                    active_execution_ms: 0,
                    currency: before.spending_currency,
                    reason: "Use the new grant for subsequent planners".into(),
                    grant: Some(WorkflowGrant {
                        grant_id: claim.grant().to_string(),
                        grant_revision: claim.grant_revision().to_string(),
                        grant_digest: claim.grant_digest().to_string(),
                        revocation_generation: claim.revocation_generation().to_string(),
                    }),
                },
            }],
        },
    )?;
    Ok(())
}

// Keep both grants valid in the evaluator. Neither artifact access nor a
// feedback edit should even request permission when the binding has changed.
#[derive(Default)]
struct AdmissionAccess(AtomicBool);

impl AuthorityEvaluator for AdmissionAccess {
    fn evaluate(
        &self,
        request: &AuthorityRequest,
    ) -> Result<AuthorityDecisionSnapshot, AuthorityError> {
        self.0.store(true, Ordering::SeqCst);
        Scoped.evaluate(request)
    }
}

fn check_refusal(
    fixture: &Fixture,
    id: &WorkflowId,
    source: &TaskId,
) -> TestResult<WorkflowRecord> {
    let selected = fixture
        .runtime
        .next_model_response(id, None)?
        .ok_or("response absent")?;
    assert!(selected.execution_authority().is_err());
    let access = Arc::new(AdmissionAccess::default());
    let control = TaskControlService::new(
        fixture.runtime.clone(),
        access.clone(),
        Arc::new(SystemBoundaryClock),
        fixture.store.clone(),
    );
    control.process_model_admissions(fixture.store.as_ref())?;
    assert!(!access.0.load(Ordering::SeqCst));
    let held = fixture.runtime.workflow(id)?.ok_or("workflow absent")?;
    let decision = held.admissions.get(source).ok_or("decision absent")?;
    assert_eq!(held.tasks.get(source), Some(&selected.task));
    assert_eq!(held.tasks.len(), 1);
    assert_eq!(held.admitted_model_batches, 0);
    assert_eq!(held.rejected_responses, 1);
    assert_eq!(held.model_admission_wait.as_ref(), Some(source));
    assert_eq!(decision.status, ModelAdmissionStatus::Rejected);
    assert!(!decision.repair_allowed);
    assert!(
        decision
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("grant changed"))
    );
    assert!(decision.response.is_some());
    assert_eq!(decision.response, selected.admission.response);
    assert!(decision.receipt_key.is_none());
    fixture.process()?;
    assert_eq!(fixture.runtime.workflow(id)?.as_ref(), Some(&held));
    fixture.verify_import(id)?;
    Ok(held)
}

#[test]
fn late_proposal_waits_for_review_and_a_new_planner_can_proceed() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let (id, source, dispatch, definition) = fixture.start(true)?;
    let control = fixture.control.clone();
    let runtime = fixture.runtime.clone();
    let workflow = id.clone();
    let replace = move || {
        bind(&control, &runtime, &workflow)
            .map_err(|error| ExecutorError::BoundaryAfterEntry(error.to_string()))
    };
    *fixture
        .executor
        .after_entry
        .lock()
        .map_err(|_| "fixture lock poisoned")? = Some(Box::new(replace));
    let proposal = |expected_generation| TaskBatch {
        expected_generation,
        changes: vec![TaskChange::Wait {
            question: "Approve findings?".into(),
        }],
    };
    let batch = proposal(fixture.generation(&id, &source)?);
    fixture.respond(dispatch, "review", Some(serde_json::to_value(batch)?))?;
    drop(fixture);

    let fixture = Fixture::open(root.path())?;
    fixture.runtime.recover()?;
    let held = check_refusal(&fixture, &id, &source)?;
    assert!(held.pause.is_none());
    let review = TaskBatch {
        expected_generation: held.generation,
        changes: vec![
            TaskChange::DismissAdmission {
                task: source.clone(),
            },
            TaskChange::Add {
                alias: TaskId::new("reconsider")?,
                definition,
            },
        ],
    };
    fixture
        .control
        .edit(&new_owner_claim()?, "review", &id, review)?;
    let fresh = fixture.runtime.tick(1)?.pop().ok_or("new planner absent")?;
    assert_eq!(fresh.execution_authority(), &held.execution_authority);
    let fresh_id = TaskId::new(fresh.node().as_str())?;
    let batch = proposal(fixture.generation(&id, &fresh_id)?);
    fixture.respond(fresh, "review", Some(serde_json::to_value(batch)?))?;
    fixture.process()?;
    let accepted = fixture.runtime.workflow(&id)?.ok_or("workflow absent")?;
    assert_eq!(
        accepted.pause.as_ref().map(|pause| pause.question.as_str()),
        Some("Approve findings?")
    );
    assert_eq!(accepted.admitted_model_batches, 1);
    assert_eq!(
        accepted
            .admissions
            .get(&fresh_id)
            .ok_or("new proposal absent")?
            .status,
        ModelAdmissionStatus::Accepted
    );
    assert_eq!(
        accepted
            .admissions
            .get(&source)
            .ok_or("old proposal absent")?
            .status,
        ModelAdmissionStatus::Dismissed
    );
    fixture.verify_import(&id)
}

#[test]
fn binding_after_selection_fences_admission_rejection_and_pending_feedback() -> TestResult {
    for repair in [false, true] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let (id, source, dispatch, definition) = fixture.start(true)?;
        fixture.respond(dispatch, "invalid response", None)?;
        if repair {
            fixture.process()?;
        }
        let selected = fixture
            .runtime
            .next_model_response(&id, None)?
            .ok_or("response absent")?;
        let basis = selected.execution_authority()?;
        assert_eq!(selected.admission.repair_allowed, repair);
        bind(&fixture.control, &fixture.runtime, &id)?;
        let bound = fixture.runtime.workflow(&id)?.ok_or("workflow absent")?;
        assert_ne!(basis, &bound.execution_authority);
        // Even a freshly assembled feedback batch naming the current
        // generation must retain the original planner's authority.
        let batch = TaskBatch {
            expected_generation: if repair {
                bound.generation
            } else {
                selected.admission.expected_generation
            },
            changes: vec![TaskChange::Add {
                alias: TaskId::new("followup")?,
                definition,
            }],
        };
        assert!(matches!(
            fixture.runtime.admit_model_batch(basis.actor().as_str(), &id, &source, batch, repair),
            Err(RuntimeError::InvalidTransition(reason)) if reason.contains("grant changed")
        ));
        assert_eq!(fixture.runtime.workflow(&id)?.as_ref(), Some(&bound));
        if repair {
            drop(fixture);
            let fixture = Fixture::open(root.path())?;
            fixture.runtime.recover()?;
            check_refusal(&fixture, &id, &source)?;
        } else {
            fixture
                .runtime
                .reject_model_batch(&id, &source, "invalid response", true)?;
            let rejected = fixture.runtime.workflow(&id)?.ok_or("workflow absent")?;
            let decision = rejected.admissions.get(&source).ok_or("decision absent")?;
            assert_eq!(decision.status, ModelAdmissionStatus::Rejected);
            assert!(!decision.repair_allowed);
            assert!(
                decision
                    .reason
                    .as_deref()
                    .is_some_and(|reason| reason.contains("grant changed"))
            );
            assert!(fixture.runtime.next_model_response(&id, None)?.is_none());
        }
    }
    Ok(())
}
