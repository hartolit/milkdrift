//! Publish through the invocation's own redb output allowance. An artifact
//! reference alone cannot establish that its bytes are available to review.
use super::{Case, TestResult, amend, attest, finish, redirect};
use milkdrift_authority::{GrantId, GrantSetEvaluator, PolicyId};
use milkdrift_blueprint::{TaskId, WorkflowDecision};
use milkdrift_capability::{
    ArtifactReference, CancellationAcknowledgement, CancellationRequest,
    CapabilityDescriptorDocument, CapabilityRequirement, InvocationAdmissionEnvelope,
    InvocationEvent, InvocationEventKind, InvocationTerminal, SideEffectClass, TerminalStatus,
};
use milkdrift_control::{ControlError, TaskControlService};
use milkdrift_persistence::{
    ArtifactPublicationId, ArtifactStore, BeginArtifactPublication, WorkflowReader,
};
use milkdrift_redb_store::RedbStore;
use milkdrift_runtime::{
    DeterministicExecutor, ExecutionDispatch, ExecutorError, PreparedExecution, ResolvedCapability,
    SystemBoundaryClock, TaskExecutor, TaskState,
};
use milkdrift_workspace::{
    ArtifactId, ArtifactMetadata, ArtifactOwner, ArtifactProvenance, ArtifactRetention,
    ArtifactSensitivity, CausalReference, ContentDigest, MediaType,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Barrier, OnceLock},
};

pub(super) struct Publisher {
    inner: DeterministicExecutor,
    process: DeterministicExecutor,
    store: Arc<RedbStore>,
    verifier: OnceLock<TaskId>,
    interrupt_after_output: OnceLock<TaskId>,
}

impl Publisher {
    pub(super) fn new(store: Arc<RedbStore>) -> TestResult<Self> {
        let bytes = include_bytes!("../../../capability/tests/fixtures/descriptor-v1.json");
        let descriptor = CapabilityDescriptorDocument::from_json(bytes)?;
        let mut fixture: serde_json::Value = serde_json::from_slice(bytes)?;
        *fixture
            .pointer_mut("/descriptor/category")
            .ok_or("category absent")? = serde_json::json!({"type":"process"});
        *fixture
            .pointer_mut("/descriptor/identity")
            .ok_or("identity absent")? = serde_json::json!(super::TOOL);
        let process = CapabilityDescriptorDocument::from_json(&serde_json::to_vec(&fixture)?)?;
        Ok(Self {
            inner: DeterministicExecutor::new(descriptor.body().clone()),
            process: DeterministicExecutor::new(process.body().clone()),
            store,
            verifier: OnceLock::new(),
            interrupt_after_output: OnceLock::new(),
        })
    }

    pub(super) fn set_verifier(&self, id: TaskId) -> TestResult {
        self.verifier
            .set(id)
            .map_err(|_| "duplicate fixture verifier".into())
    }

    fn publish(&self, dispatch: &ExecutionDispatch) -> TestResult<ArtifactReference> {
        let name = dispatch.node().as_str();
        let bytes = if self.verifier.get().is_some_and(|id| id.as_str() == name) {
            b"pass\n".as_slice()
        } else {
            name.as_bytes()
        };
        let digest = ContentDigest::for_bytes(bytes);
        let size = u64::try_from(bytes.len())?;
        let metadata = ArtifactMetadata::new(
            milkdrift_workspace::ArtifactReference::new(
                ArtifactId::new(name)?,
                digest,
                MediaType::new("text/plain")?,
                size,
            ),
            ArtifactSensitivity::Public,
            ArtifactRetention::WhileReferenced,
            ArtifactProvenance::new(
                CausalReference::Invocation {
                    invocation: dispatch.request().invocation().clone(),
                },
                Vec::new(),
            )?,
        )?;
        let begin = BeginArtifactPublication::new(
            ArtifactPublicationId::new(format!("publish-{name}"))?,
            dispatch.run().clone(),
            metadata,
            dispatch
                .task_artifact_budget()
                .ok_or("missing budget")?
                .clone(),
            self.store
                .artifact_usage(&ArtifactOwner::from(dispatch.run()))?,
        )?
        .with_task_output_limit(
            dispatch
                .task_output_bytes()
                .ok_or("missing output credit")?,
        )?;
        self.store.begin_publication(&begin)?;
        self.store.write_chunk(begin.publication(), 0, bytes)?;
        self.store.commit_publication(begin.publication())?;
        Ok(ArtifactReference::new(
            name,
            digest.to_hex(),
            Some("text/plain".into()),
            Some(size),
        )?)
    }
}

impl TaskExecutor for Publisher {
    fn resolve(
        &self,
        requirement: &CapabilityRequirement,
        now: u64,
    ) -> Result<ResolvedCapability, ExecutorError> {
        if requirement
            .exact_capability()
            .is_some_and(|id| id.as_str() == super::TOOL)
        {
            return self.process.resolve(requirement, now);
        }
        self.inner.resolve(requirement, now)
    }

    fn prepare_exact_entry<'a>(
        &'a self,
        dispatch: &ExecutionDispatch,
    ) -> Result<PreparedExecution<'a>, ExecutorError> {
        Ok(PreparedExecution::new(
            dispatch,
            InvocationAdmissionEnvelope::not_applicable(),
            move |dispatch, reporter| {
                let reference = self
                    .publish(dispatch)
                    .map_err(|error| ExecutorError::BoundaryAfterEntry(error.to_string()))?;
                let invocation = dispatch.request().invocation();
                reporter.invocation(InvocationEvent::new(
                    invocation.clone(),
                    1,
                    InvocationEventKind::Output {
                        name: "report".into(),
                        reference: reference.clone(),
                    },
                )?)?;
                if self
                    .interrupt_after_output
                    .get()
                    .is_some_and(|id| id.as_str() == dispatch.node().as_str())
                {
                    return Err(ExecutorError::BoundaryAfterEntry("terminal lost".into()));
                }
                reporter.invocation(InvocationEvent::new(
                    invocation.clone(),
                    2,
                    InvocationEventKind::Terminal {
                        terminal: InvocationTerminal::new(
                            TerminalStatus::Success,
                            vec![reference],
                            None,
                            None,
                            SideEffectClass::None,
                        )?,
                    },
                )?)?;
                Ok(())
            },
        ))
    }

    fn cancel(
        &self,
        request: &CancellationRequest,
    ) -> Result<CancellationAcknowledgement, ExecutorError> {
        self.inner.cancel(request)
    }
}

#[test]
fn queued_frozen_and_uncertain_verifiers_cannot_authorize_an_approval() -> TestResult {
    let case = Case::new()?;
    case.enroll()?;
    case.publisher
        .interrupt_after_output
        .set(case.verify.clone())
        .map_err(|_| "duplicate interruption")?;
    let verify_open = |state, entered| -> TestResult {
        let before = case.row()?;
        let verifier = before.tasks.get(&case.verify).ok_or("lost verifier")?;
        assert_eq!(verifier.state, state);
        assert_eq!(verifier.frozen.as_ref().map(|start| start.entered), entered);
        let Err(refusal) = case.preview("owner", attest()) else {
            return Err("unexpected approval".into());
        };
        assert!(
            refusal
                .to_string()
                .contains("wait for a successful verifier")
        );
        case.reject(
            "owner",
            vec![milkdrift_blueprint::TaskChange::Guide {
                decision: attest(),
                preview: "no successful verifier".into(),
            }],
        )
    };
    verify_open(TaskState::Queued, None)?;
    for source in [&case.capture, &case.trace] {
        let start = case.runtime.tick(1)?.pop().ok_or("missing source")?;
        assert_eq!(start.node().as_str(), source.as_str());
        case.runtime.execute(start)?;
    }
    let start = case.runtime.tick(1)?.pop().ok_or("missing verifier")?;
    verify_open(TaskState::Running, Some(false))?;
    case.runtime.execute(start)?;
    verify_open(TaskState::Uncertain, Some(true))
}

fn completed() -> TestResult<Case> {
    let case = Case::new()?;
    case.enroll()?;
    for id in [&case.capture, &case.trace, &case.verify] {
        let start = case.runtime.tick(1)?.pop().ok_or("missing dispatch")?;
        assert_eq!(start.node().as_str(), id.as_str());
        case.runtime.execute(start)?;
        let row = case.row()?;
        let task = row.tasks.get(id).ok_or("task disappeared")?;
        assert_eq!(task.state, TaskState::Completed, "{task:?}");
    }
    Ok(case)
}

fn revoked(case: &Case, key: &str) -> TestResult<TaskControlService> {
    let evaluator = GrantSetEvaluator::new(
        PolicyId::new("policy:steer")?,
        2,
        case.grants.clone(),
        BTreeMap::from([(GrantId::new(key)?, 1)]),
    )?;
    Ok(TaskControlService::new(
        case.runtime.clone(),
        Arc::new(evaluator),
        Arc::new(SystemBoundaryClock),
        case.store.clone(),
    ))
}

#[test]
fn owner_only_approval_binds_the_exact_verdict_and_is_rechecked_before_finish() -> TestResult {
    let case = completed()?;
    assert!(case.preview("steward", finish()).is_err());
    assert!(case.preview("approver", attest()).is_err());
    for denied in ["no-content", "no-metadata"] {
        case.denied(denied, &attest())?;
    }
    let approver = case.actor("owner-approval")?;
    let review =
        case.control
            .preview_direction(&approver, &case.id, case.row()?.generation, &attest())?;
    assert_eq!(review.evidence.len(), 3);
    for id in [&case.capture, &case.trace, &case.verify] {
        assert!(
            review
                .evidence
                .iter()
                .any(|(task, name, artifact)| task == id
                    && name == "report"
                    && artifact.identity() == id.as_str())
        );
    }
    let batch = case.preview("owner-approval", attest())?;
    let denied = revoked(&case, "owner-approval")?;
    assert!(matches!(
        denied.edit(&approver, "commit", &case.id, batch.clone()),
        Err(ControlError::AuthorizationDenied { .. })
    ));
    assert!(
        case.store
            .workflow_receipt(approver.actor().as_str(), "commit")?
            .is_none()
    );
    let receipt = case
        .control
        .edit(&approver, "commit", &case.id, batch.clone())?;
    let accepted = case.row()?;
    let direction = accepted.steering.as_ref().ok_or("direction missing")?;
    let approval = direction.approvals.get("paired").ok_or("approval absent")?;
    assert_eq!(approval.generation, receipt.generation);
    assert_eq!(approval.actor, approver.actor().as_str());
    assert_eq!(approval.authority.as_ref(), Some(approver.authority()));
    assert!(!approval.evidence.is_empty());
    let steward = case.actor("steward")?;
    let finish_batch = case.preview("steward", finish())?;
    assert!(matches!(
        denied.edit(&steward, "finish", &case.id, finish_batch.clone()),
        Err(ControlError::AuthorizationDenied { .. })
    ));
    for denied in ["no-content", "no-metadata"] {
        case.denied(denied, &finish())?;
    }
    assert_eq!(case.row()?, accepted);
    case.control
        .edit(&steward, "finish", &case.id, finish_batch)?;
    let closed = case.row()?;
    assert!(closed.finish_when_settled);
    assert_eq!(closed.tasks, accepted.tasks);
    assert_eq!(
        case.control.edit(&approver, "commit", &case.id, batch)?,
        receipt
    );
    assert_eq!(case.row()?, closed);
    Ok(())
}

#[test]
fn prospective_amendment_keeps_prior_approval_and_needs_exact_positive_bytes() -> TestResult {
    let case = completed()?;
    case.submit("owner-approval", "approve", attest())?;
    let accepted = case.row()?;
    let earlier = accepted
        .steering
        .as_ref()
        .ok_or("direction absent")?
        .approvals
        .clone();
    let mut replacement = case.check();
    replacement.owner_approval = false;
    replacement.positive = "pass".into();
    let prior_finish = case.preview("owner", finish())?;
    case.submit("criteria", "replace", amend(vec![replacement.clone()]))?;
    let amended = case.row()?;
    let next = amended.steering.as_ref().ok_or("lost direction")?;
    assert_eq!(amended.tasks, accepted.tasks);
    assert!(next.approvals.is_empty());
    assert_eq!(next.changes.back().ok_or("no change")?.superseded, earlier);
    case.reject("owner", prior_finish.changes)?;
    assert!(case.preview("approver", attest()).is_err());
    assert!(case.preview("owner", finish()).is_err());
    replacement.positive = "pass\n".into();
    case.submit("criteria", "require-newline", amend(vec![replacement]))?;
    case.submit("approver", "new-approval", attest())?;
    let final_row = case.row()?;
    let current = final_row.steering.as_ref().ok_or("direction absent")?;
    let latest = current.approvals.get("paired").ok_or("no approval")?;
    assert_eq!(latest.actor, "human:approver");
    assert_ne!(
        latest.evidence,
        earlier.get("paired").ok_or("no prior approval")?.evidence
    );
    case.submit("steward", "finish", finish())?;
    Ok(())
}

#[test]
fn redirect_and_approval_contend_for_one_generation_and_leave_one_receipt() -> TestResult {
    let case = completed()?;
    let actor = case.actor("owner-approval")?;
    let steward = case.actor("steward")?;
    let approval = case.preview("owner-approval", attest())?;
    let change = case.preview("steward", redirect())?;
    let generation = approval.expected_generation;
    assert_eq!(generation, change.expected_generation);
    let start = Barrier::new(2);
    let (approved, redirected) = std::thread::scope(|scope| {
        let contender = scope.spawn(|| {
            start.wait();
            case.control.edit(&actor, "approve", &case.id, approval)
        });
        start.wait();
        let changed = case.control.edit(&steward, "redirect", &case.id, change);
        (contender.join(), changed)
    });
    let approved = approved.map_err(|_| "approval worker panicked")?;
    assert_ne!(
        approved.is_ok(),
        redirected.is_ok(),
        "{approved:?} {redirected:?}"
    );
    let winner = case.row()?;
    assert_eq!(winner.generation, generation + 1);
    assert_eq!(
        case.store
            .workflow_receipt(actor.actor().as_str(), "approve")?,
        approved.ok()
    );
    assert_eq!(
        case.store
            .workflow_receipt(steward.actor().as_str(), "redirect")?,
        redirected.ok()
    );
    let direction = winner.steering.as_ref().ok_or("missing direction")?;
    if direction.approvals.is_empty() {
        assert!(!direction.permits(winner.tasks.get(&case.verify).ok_or("missing verifier")?));
        assert!(case.preview("owner-approval", attest()).is_err());
    } else {
        case.submit("steward", "fresh-redirect", redirect())?;
        let row = case.row()?;
        let next = row.steering.as_ref().ok_or("missing direction")?;
        assert!(next.approvals.is_empty());
        assert_eq!(
            next.changes.back().ok_or("lost redirect")?.superseded,
            direction.approvals
        );
    }
    assert!(case.preview("steward", finish()).is_err());
    Ok(())
}

#[test]
fn unreadable_publication_after_preview_refuses_both_approval_and_finish() -> TestResult {
    for decision in [attest(), finish()] {
        let case = completed()?;
        if matches!(decision, WorkflowDecision::Finish { .. }) {
            case.submit("owner-approval", "approve", attest())?;
        }
        let reviewed = case.preview("owner", decision)?;
        let before = case.row()?;
        // Change just the disposable artifact bytes, preserving immutable
        // metadata, the frozen reference and the approved workflow version.
        let digest = ContentDigest::for_bytes(b"pass\n").to_hex();
        let (shard, name) = digest.split_at(2);
        let content = case.root.path().join("artifacts").join(shard).join(name);
        assert_eq!(std::fs::read(&content)?, b"pass\n");
        std::fs::write(&content, b"fail\n")?;
        assert!(
            case.control
                .edit(&case.actor("owner")?, "stale-bytes", &case.id, reviewed)
                .is_err()
        );
        assert!(
            case.store
                .workflow_receipt(super::OWNER, "stale-bytes")?
                .is_none()
        );
        assert_eq!(case.row()?, before);
    }
    Ok(())
}
