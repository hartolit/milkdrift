//! Every review and commit goes through the shared scoped control service.
//! Permission to edit tasks alone cannot authorize a change in direction.
use milkdrift_authority::{
    ActorRef, ArtifactAuthorityScope, AuthorityBudget, AuthorityGrant, AuthorityGrantBuilder,
    AuthorityOperation, CapabilityAuthorityScope, GrantId, GrantSetEvaluator, PolicyId, Selection,
    WorkflowRunScope,
};
use milkdrift_blueprint::{
    DependencyPredicate, ProtectedCheck, TaskBatch, TaskChange, TaskId, TaskInputBinding,
    TaskInputValue, WorkflowCreate, WorkflowDecision, WorkflowId, WorkflowOperation,
};
use milkdrift_capability::{CapabilityId, CapabilityRequirement, OperationId, SideEffectClass};
use milkdrift_control::{ActorAuthorityContext, AuthorityPreset, ControlError, TaskControlService};
use milkdrift_persistence::{WorkflowCommandReceipt, WorkflowReader};
use milkdrift_redb_store::RedbStore;
use milkdrift_runtime::{
    CommandAuthorityClaim, SequentialIdGenerator, SystemBoundaryClock, TaskRuntime, TaskSelection,
    WorkflowRecord,
};
use milkdrift_workspace::ArtifactSensitivity;
use std::{collections::BTreeMap, sync::Arc};

#[path = "task_authority/steering_evidence.rs"]
mod evidence;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const CAPABILITY: &str = "anthropic-primary";
const TOOL: &str = "auxiliary-process";
const OPERATION: &str = "model.generate";
const OWNER: &str = "human:owner";

fn grant(
    workflow: &WorkflowId,
    key: &str,
    actor: &str,
    policy: AuthorityPreset,
) -> TestResult<AuthorityGrant> {
    let template = policy.template(
        GrantId::new(key)?,
        1,
        ActorRef::new(actor)?,
        WorkflowRunScope::Workflow {
            workflow: workflow.clone(),
        },
        CapabilityAuthorityScope::allow_any(SideEffectClass::None),
        AuthorityBudget {
            invocations: Some(20),
            artifact_bytes: Some(16_777_216),
            concurrency: Some(1),
            ..AuthorityBudget::default()
        },
    );
    let mut resources = template.clone().build()?.resources().clone();
    resources.artifacts =
        ArtifactAuthorityScope::new(Selection::any(), [ArtifactSensitivity::Public].into())?;
    Ok(template.resources(resources).build()?)
}

fn grants(id: &WorkflowId) -> TestResult<Vec<AuthorityGrant>> {
    use AuthorityPreset::{
        CriteriaEditor, EvidenceApprover, Supervisor, WorkflowOwner, WorkflowSteward,
    };
    let mut grants = vec![
        grant(id, "owner", OWNER, WorkflowOwner)?,
        grant(id, "editor", "human:editor", Supervisor)?,
        grant(id, "steward", "human:steward", WorkflowSteward)?,
        grant(id, "alternate", OWNER, WorkflowSteward)?,
        grant(id, "criteria", "human:criteria", CriteriaEditor)?,
        grant(id, "approver", "human:approver", EvidenceApprover)?,
        grant(id, "owner-approval", OWNER, EvidenceApprover)?,
        grant(&WorkflowId::new("other")?, "other", OWNER, WorkflowOwner)?,
    ];
    for (name, missing) in [
        ("no-inspect", AuthorityOperation::InspectRun),
        ("no-cancel", AuthorityOperation::Cancel),
        ("no-content", AuthorityOperation::ReadArtifactContent),
        ("no-metadata", AuthorityOperation::ReadArtifactMetadata),
    ] {
        let all = grant(id, name, OWNER, WorkflowOwner)?;
        let mut operations = all.operations().clone();
        assert!(operations.remove(&missing));
        grants.push(
            AuthorityGrantBuilder::new(all.identity().clone(), 1, all.actor().clone())
                .operations(operations)
                .resources(all.resources().clone())
                .budget(all.budget())
                .build()?,
        );
    }
    Ok(grants)
}

fn context(grants: &[AuthorityGrant], name: &str) -> TestResult<ActorAuthorityContext> {
    let grant = grants
        .iter()
        .find(|grant| grant.identity().as_str() == name)
        .ok_or("missing grant")?;
    Ok(ActorAuthorityContext::new(
        grant.actor().clone(),
        CommandAuthorityClaim::new(
            grant.identity().clone(),
            grant.revision(),
            grant.digest()?,
            grant.revocation_generation(),
        )?,
    ))
}

fn request() -> TestResult<WorkflowCreate> {
    let mut tasks = Vec::new();
    let capability = CapabilityRequirement::new(OperationId::new(OPERATION)?)
        .exact(CapabilityId::new(CAPABILITY)?);
    for (name, parent) in [
        ("capture", None),
        ("trace", Some("capture")),
        ("verify", Some("trace")),
    ] {
        let mut definition = serde_json::json!({
            "title":name, "instructions":"Report the named evidence", "capability":capability,
            "outputs":{"report":{"required":true,"media_type":"text/plain","max_bytes":512}},
            "inputs":{"source":{"kind":"supplied","name":"brief"}},
        });
        if let Some(parent) = parent {
            let fields = definition.as_object_mut().ok_or("task object absent")?;
            fields.insert("dependencies".into(), serde_json::json!([parent]));
            fields.insert(
                "dependency_predicates".into(),
                serde_json::json!({(parent):"success"}),
            );
            fields.insert("inputs".into(),serde_json::json!({"source":{"kind":"task_output","task":parent,"output":"report"}}));
        }
        tasks.push(serde_json::json!({"alias":name,"definition":definition}));
    }
    Ok(serde_json::from_value(serde_json::json!({
        "title":"Review client traces", "tasks":tasks,
        "inputs":{"brief":{"kind":"text","text":"Measure both clients"}},
        "finish_when_settled":false,
    }))?)
}

struct Case {
    control: TaskControlService,
    runtime: Arc<TaskRuntime>,
    publisher: Arc<evidence::Publisher>,
    store: Arc<RedbStore>,
    grants: Vec<AuthorityGrant>,
    id: WorkflowId,
    capture: TaskId,
    trace: TaskId,
    verify: TaskId,
    root: tempfile::TempDir,
}

impl Case {
    fn new() -> TestResult<Self> {
        let root = tempfile::tempdir()?;
        let id = TaskRuntime::workflow_identity(OWNER, "create")?;
        let grants = grants(&id)?;
        let store = Arc::new(RedbStore::open(root.path())?);
        let evaluator = Arc::new(GrantSetEvaluator::new(
            PolicyId::new("policy:steer")?,
            1,
            grants.clone(),
            BTreeMap::new(),
        )?);
        let executor = Arc::new(evidence::Publisher::new(store.clone())?);
        let clock = Arc::new(SystemBoundaryClock);
        let runtime = Arc::new(TaskRuntime::new(
            store.clone(),
            executor.clone(),
            evaluator.clone(),
            clock.clone(),
            Arc::new(SequentialIdGenerator::new("steering", 1)?),
        ));
        let control = TaskControlService::new(runtime.clone(), evaluator, clock, store.clone());
        let accepted = control.create(&context(&grants, "owner")?, "create", request()?)?;
        assert_eq!(accepted.workflow, id);
        let resolve = |name| -> TestResult<TaskId> {
            Ok(TaskId::new(
                accepted
                    .acceptance
                    .result
                    .get("aliases")
                    .and_then(|v| v.get(name))
                    .and_then(serde_json::Value::as_str)
                    .ok_or("alias absent")?,
            )?)
        };
        let verify = resolve("verify")?;
        executor.set_verifier(verify.clone())?;
        Ok(Self {
            control,
            runtime,
            publisher: executor,
            store,
            grants,
            id,
            capture: resolve("capture")?,
            trace: resolve("trace")?,
            verify,
            root,
        })
    }

    fn actor(&self, name: &str) -> TestResult<ActorAuthorityContext> {
        context(&self.grants, name)
    }

    fn row(&self) -> TestResult<WorkflowRecord> {
        Ok(self
            .control
            .workflow(&self.actor("owner")?, &self.id)?
            .ok_or("workflow absent")?)
    }

    fn check(&self) -> ProtectedCheck {
        ProtectedCheck {
            name: "paired".into(),
            verifier: self.verify.clone(),
            output: "report".into(),
            positive: "pass\n".into(),
            owner_approval: true,
        }
    }

    fn enrollment(&self, checks: Vec<ProtectedCheck>) -> WorkflowDecision {
        WorkflowDecision::Enroll {
            objective: "Confirm which clients agree".into(),
            reason: "Retain evidence for replay".into(),
            operations: vec![WorkflowOperation {
                capability: CAPABILITY.into(),
                operation: OPERATION.into(),
                generation: 3,
                allow_tools: false,
                allow_writes: false,
            }],
            checks,
            carry: vec![
                self.capture.clone(),
                self.trace.clone(),
                self.verify.clone(),
            ],
        }
    }

    fn preview(&self, actor: &str, decision: WorkflowDecision) -> TestResult<TaskBatch> {
        let expected_generation = self.row()?.generation;
        let review = self.control.preview_direction(
            &self.actor(actor)?,
            &self.id,
            expected_generation,
            &decision,
        )?;
        assert_eq!(review.generation, expected_generation);
        Ok(TaskBatch {
            expected_generation,
            changes: vec![TaskChange::Guide {
                decision,
                preview: review.proof,
            }],
        })
    }

    fn submit(
        &self,
        actor: &str,
        key: &str,
        decision: WorkflowDecision,
    ) -> TestResult<WorkflowCommandReceipt> {
        let batch = self.preview(actor, decision)?;
        Ok(self
            .control
            .edit(&self.actor(actor)?, key, &self.id, batch)?)
    }

    fn enroll(&self) -> TestResult {
        self.submit("owner", "enroll", self.enrollment(vec![self.check()]))?;
        Ok(())
    }

    fn reject(&self, actor: &str, changes: Vec<TaskChange>) -> TestResult {
        let actor = self.actor(actor)?;
        let before = self.row()?;
        let result = self.control.edit(
            &actor,
            "refused",
            &self.id,
            TaskBatch {
                expected_generation: before.generation,
                changes,
            },
        );
        assert!(result.is_err(), "unexpected acceptance {result:?}");
        assert_eq!(self.row()?, before);
        assert!(
            self.store
                .workflow_receipt(actor.actor().as_str(), "refused")?
                .is_none()
        );
        Ok(())
    }

    fn denied(&self, actor: &str, decision: &WorkflowDecision) -> TestResult {
        let actor = self.actor(actor)?;
        let before = self.row()?;
        let review = self
            .control
            .preview_direction(&actor, &self.id, before.generation, decision);
        assert!(
            matches!(review, Err(ControlError::AuthorizationDenied { .. })),
            "{} could preview or infer hidden state",
            actor.actor().as_str()
        );
        let result = self.control.edit(
            &actor,
            "denied",
            &self.id,
            TaskBatch {
                expected_generation: before.generation,
                changes: vec![TaskChange::Guide {
                    decision: decision.clone(),
                    preview: "untrusted".into(),
                }],
            },
        );
        assert!(
            matches!(result, Err(ControlError::AuthorizationDenied { .. })),
            "{result:?}"
        );
        assert_eq!(self.row()?, before);
        Ok(())
    }
}

fn redirect() -> WorkflowDecision {
    WorkflowDecision::Redirect {
        objective: "Trace client delay".into(),
        reason: "Server time omits delivery".into(),
        dissent: None,
        carry: Vec::new(),
    }
}

fn amend(checks: Vec<ProtectedCheck>) -> WorkflowDecision {
    WorkflowDecision::Amend {
        reason: "Replace the original review criteria".into(),
        checks,
    }
}

fn attest() -> WorkflowDecision {
    WorkflowDecision::Attest {
        check: "paired".into(),
        reason: "Reviewed the exact client pair".into(),
    }
}

fn finish() -> WorkflowDecision {
    WorkflowDecision::Finish {
        reason: "Reviewed every requirement".into(),
    }
}

fn bind() -> TaskChange {
    TaskChange::BindInput {
        name: "brief".into(),
        value: TaskInputValue::Text {
            text: "Use just one client".into(),
        },
    }
}

#[test]
fn current_scope_guards_review_and_commit_even_for_the_original_actor() -> TestResult {
    let case = Case::new()?;
    let enroll = case.enrollment(Vec::new());
    for grant in ["editor", "criteria", "approver", "no-inspect", "other"] {
        case.denied(grant, &enroll)?;
    }
    case.denied("steward", &case.enrollment(vec![case.check()]))?;
    let known = case.preview("owner", enroll.clone())?;
    let other_grant = case.preview("alternate", enroll.clone())?;
    let another_actor = case.preview("steward", enroll)?;
    assert_ne!(known, other_grant);
    assert_ne!(other_grant, another_actor);
    case.reject("alternate", known.changes.clone())?;
    case.reject("steward", other_grant.changes)?;
    let [TaskChange::Guide { preview, .. }] = known.changes.as_slice() else {
        return Err("missing proof".into());
    };
    case.reject(
        "owner",
        vec![TaskChange::Guide {
            preview: preview.clone(),
            decision: case.enrollment(vec![case.check()]),
        }],
    )?;
    let mut mixed = known.changes;
    mixed.push(bind());
    case.reject("owner", mixed)?;
    assert!(case.row()?.steering.is_none());
    let accepted = case.control.edit(
        &case.actor("steward")?,
        "steer",
        &case.id,
        another_actor.clone(),
    )?;
    assert_eq!(accepted.generation, 2);
    case.denied("steward", &amend(vec![case.check()]))?;
    case.denied("criteria", &redirect())?;
    case.denied("criteria", &attest())?;
    case.denied("approver", &finish())?;
    case.denied("steward", &attest())?;
    case.reject("criteria", vec![bind()])?;
    case.submit("criteria", "protect", amend(vec![case.check()]))?;
    let protected = case.row()?;
    assert_eq!(
        protected
            .steering
            .as_ref()
            .ok_or("direction absent")?
            .checks,
        vec![case.check()]
    );
    assert_eq!(
        case.control
            .edit(&case.actor("steward")?, "steer", &case.id, another_actor)?,
        accepted
    );
    assert_eq!(case.row()?, protected);
    let window = case
        .runtime
        .task_window(&case.id, TaskSelection::One(&case.verify))?
        .ok_or("window absent")?;
    for (actor, key, generation) in [
        ("human:steward", "steer", 2),
        ("human:criteria", "protect", 3),
        (OWNER, "create", 1),
    ] {
        assert!(window.recent_acceptances(actor).eq([(key, generation)]));
    }
    let stop = WorkflowDecision::Stop {
        reason: "Withdraw all work".into(),
    };
    case.denied("no-cancel", &stop)?;
    case.submit("steward", "withdraw", stop)?;
    let stopped = case.row()?;
    assert!(
        stopped
            .steering
            .as_ref()
            .ok_or("missing direction")?
            .stopped
    );
    assert!(
        stopped
            .tasks
            .values()
            .all(|task| task.state == milkdrift_runtime::TaskState::Stopped)
    );
    Ok(())
}

#[test]
fn input_replacement_races_enrollment_without_changing_reviewed_bytes() -> TestResult {
    for enrollment_first in [true, false] {
        let case = Case::new()?;
        let decision = case.enrollment(vec![case.check()]);
        let reviewed = case.preview("owner", decision.clone())?;
        let edit = TaskBatch {
            expected_generation: reviewed.expected_generation,
            changes: vec![bind()],
        };
        let owner = case.actor("owner")?;
        let editor = case.actor("editor")?;
        let enroll = || {
            case.control
                .edit(&owner, "enroll", &case.id, reviewed.clone())
        };
        let replace = || {
            case.control
                .edit(&editor, "replace", &case.id, edit.clone())
        };
        if enrollment_first {
            enroll()?;
            assert!(replace().is_err());
            case.reject("editor", vec![bind()])?;
            assert_eq!(case.row()?.inputs, request()?.inputs);
        } else {
            replace()?;
            assert!(enroll().is_err());
            assert!(case.row()?.steering.is_none());
            let current = case.preview("owner", decision)?;
            assert_ne!(current.changes, reviewed.changes);
            // Updating only the generation cannot turn an old review into consent.
            case.reject("owner", reviewed.changes)?;
            case.control.edit(&owner, "fresh", &case.id, current)?;
            let supplied = TaskInputValue::Text {
                text: "Use just one client".into(),
            };
            assert_eq!(case.row()?.inputs.get("brief"), Some(&supplied));
        }
    }
    Ok(())
}

#[test]
fn redirect_and_revision_cannot_both_claim_the_same_carried_definition() -> TestResult {
    let case = Case::new()?;
    case.submit("steward", "initial", case.enrollment(Vec::new()))?;
    let steward = case.actor("steward")?;
    let owner = case.actor("owner")?;
    let mut next = redirect();
    if let WorkflowDecision::Redirect { carry, .. } = &mut next {
        carry.push(case.capture.clone());
    }
    let review = case.preview("steward", next.clone())?;
    let original = case.row()?;
    let capture = original.tasks.get(&case.capture).ok_or("missing capture")?;
    let mut definition = capture.definition.clone();
    definition.instructions = "Record device timestamps".into();
    let revision = TaskBatch {
        expected_generation: review.expected_generation,
        changes: vec![TaskChange::Revise {
            task: case.capture.clone(),
            expected_version: capture.version,
            definition: definition.clone(),
        }],
    };
    let start = std::sync::Barrier::new(2);
    let (redirected, revised) = std::thread::scope(|scope| {
        let contender = scope.spawn(|| {
            start.wait();
            case.control
                .edit(&steward, "redirect", &case.id, review.clone())
        });
        start.wait();
        let edited = case
            .control
            .edit(&owner, "revise", &case.id, revision.clone());
        (contender.join(), edited)
    });
    let redirected = redirected.map_err(|_| "redirect worker panicked")?;
    assert_ne!(
        redirected.is_ok(),
        revised.is_ok(),
        "{redirected:?} {revised:?}"
    );
    let winner = case.row()?;
    assert_eq!(winner.generation, original.generation + 1);
    let updated = winner.tasks.get(&case.capture).ok_or("lost capture")?;
    if redirected.is_ok() {
        assert_eq!(updated.definition, capture.definition);
        // Even a fresh generation cannot silently revise a carried task.
        case.reject("owner", revision.changes)?;
    } else {
        assert_eq!(updated.definition, definition);
        // A fresh generation cannot substitute the revised definition into the old review.
        case.reject("steward", review.changes)?;
        case.submit("steward", "fresh", next)?;
    }
    assert_eq!(
        case.store
            .workflow_receipt(steward.actor().as_str(), "redirect")?,
        redirected.ok()
    );
    assert_eq!(
        case.store
            .workflow_receipt(owner.actor().as_str(), "revise")?,
        revised.ok()
    );
    Ok(())
}

#[test]
fn protected_closure_resists_fresh_edits_predicate_changes_and_substitution() -> TestResult {
    let case = Case::new()?;
    case.enroll()?;
    let row = case.row()?;
    let direction = row.steering.as_ref().ok_or("not enrolled")?;
    for id in [&case.capture, &case.trace, &case.verify] {
        assert!(direction.protects(id));
        let current = row.tasks.get(id).ok_or("missing task")?;
        let remove = TaskChange::Remove {
            task: id.clone(),
            expected_version: current.version,
        };
        case.reject("owner", vec![remove.clone(), TaskChange::Finish])?;
        case.reject("editor", vec![remove])?;
        let mut changed = current.definition.clone();
        changed.instructions = "Use the local estimate".into();
        case.reject(
            "editor",
            vec![TaskChange::Revise {
                task: id.clone(),
                expected_version: current.version,
                definition: changed,
            }],
        )?;
    }
    case.reject("editor", vec![bind()])?;
    case.reject("owner", vec![TaskChange::Finish])?;
    let verifier = row.tasks.get(&case.verify).ok_or("verifier absent")?;
    let replace = |definition| TaskChange::Revise {
        task: case.verify.clone(),
        expected_version: verifier.version,
        definition,
    };
    let mut weaker = verifier.definition.clone();
    weaker
        .dependency_predicates
        .insert(case.trace.clone(), DependencyPredicate::Settled);
    case.reject("owner", vec![replace(weaker)])?;
    let mut alternate = verifier.definition.clone();
    alternate.inputs.insert(
        "source".into(),
        TaskInputBinding::TaskOutput {
            task: case.capture.clone(),
            output: "report".into(),
            optional: false,
        },
    );
    alternate.dependencies = [case.capture.clone()].into();
    alternate.dependency_predicates = [(case.capture.clone(), DependencyPredicate::Success)].into();
    case.reject("owner", vec![replace(alternate)])?;
    assert!(case.preview("owner", finish()).is_err());
    let before = case.row()?;
    case.submit("criteria", "amend", amend(Vec::new()))?;
    let opened = case.row()?;
    assert_eq!(before.tasks, opened.tasks);
    assert!(
        opened
            .steering
            .as_ref()
            .ok_or("missing direction")?
            .checks
            .is_empty()
    );
    case.control.edit(
        &case.actor("editor")?,
        "replace",
        &case.id,
        TaskBatch {
            expected_generation: opened.generation,
            changes: vec![bind()],
        },
    )?;
    assert_ne!(before.inputs, case.row()?.inputs);
    Ok(())
}

#[test]
fn successful_correction_cannot_redirect_a_protected_verifier_until_amendment() -> TestResult {
    let case = Case::new()?;
    case.enroll()?;
    let actor = case.actor("owner")?;
    let capture = case.runtime.tick(1)?.pop().ok_or("missing capture")?;
    case.runtime.execute(capture)?;
    let before = case.row()?;
    let mut definition = before
        .tasks
        .get(&case.trace)
        .ok_or("trace absent")?
        .definition
        .clone();
    definition.corrective_of = Some(case.trace.clone());
    case.control.edit(
        &actor,
        "repair",
        &case.id,
        TaskBatch {
            expected_generation: before.generation,
            changes: vec![
                TaskChange::Stop {
                    task: case.trace.clone(),
                },
                TaskChange::Add {
                    alias: TaskId::new("repair")?,
                    definition,
                },
            ],
        },
    )?;
    let repair = case.runtime.tick(1)?.pop().ok_or("repair absent")?;
    let replacement = TaskId::new(repair.node().as_str())?;
    case.runtime.execute(repair)?;
    let current = case.row()?;
    assert_eq!(
        current
            .tasks
            .get(&replacement)
            .ok_or("repair absent")?
            .state,
        milkdrift_runtime::TaskState::Completed
    );
    let adoption = TaskChange::AdoptCorrection {
        task: case.trace.clone(),
        correction: replacement.clone(),
        redirects: vec![milkdrift_blueprint::TaskBindingRedirect {
            consumer: case.verify.clone(),
            expected_version: current
                .tasks
                .get(&case.verify)
                .ok_or("verifier absent")?
                .version,
            input: "source".into(),
        }],
    };
    case.reject("owner", vec![adoption.clone()])?;
    let opened = case.submit("criteria", "withdraw-check", amend(Vec::new()))?;
    case.control.edit(
        &actor,
        "adopt",
        &case.id,
        TaskBatch {
            expected_generation: opened.generation,
            changes: vec![adoption],
        },
    )?;
    let updated = case.row()?;
    let producer = updated.tasks.get(&case.trace).ok_or("trace absent")?;
    assert_eq!(producer.adopted_correction.as_ref(), Some(&replacement));
    let consumer = &updated
        .tasks
        .get(&case.verify)
        .ok_or("verifier absent")?
        .definition;
    assert_eq!(
        consumer.dependency_predicates.get(&replacement),
        Some(&DependencyPredicate::Success)
    );
    assert!(!consumer.dependencies.contains(&case.trace));
    Ok(())
}

#[test]
fn verifier_policy_rejects_weaker_predicates_optional_bindings_and_hidden_tools() -> TestResult {
    let case = Case::new()?;
    let mut bad = case.check();
    bad.output = "other".into();
    assert!(case.preview("owner", case.enrollment(vec![bad])).is_err());
    let mut generation = case.row()?.generation;
    let original = case
        .row()?
        .tasks
        .get(&case.verify)
        .ok_or("verifier absent")?
        .definition
        .clone();
    for mode in ["predicate", "optional", "tools", "media", "optional-output"] {
        let mut definition = original.clone();
        match mode {
            "predicate" => {
                definition
                    .dependency_predicates
                    .insert(case.trace.clone(), DependencyPredicate::Settled);
            }
            "optional" => {
                definition.inputs.insert(
                    "source".into(),
                    TaskInputBinding::TaskOutput {
                        task: case.trace.clone(),
                        output: "report".into(),
                        optional: true,
                    },
                );
            }
            "tools" => {
                definition.tools = vec![milkdrift_blueprint::TaskTool::Process {
                    capability: definition
                        .capability
                        .clone()
                        .exact(CapabilityId::new(TOOL)?),
                }];
            }
            "media" => {
                definition
                    .outputs
                    .get_mut("report")
                    .ok_or("declaration")?
                    .media_type = Some("text/csv".into())
            }
            "optional-output" => {
                definition
                    .outputs
                    .get_mut("report")
                    .ok_or("declaration")?
                    .required = false
            }
            _ => return Err("unexpected fixture".into()),
        }
        let revision = case
            .row()?
            .tasks
            .get(&case.verify)
            .ok_or("verifier absent")?
            .version;
        generation = case
            .control
            .edit(
                &case.actor("owner")?,
                mode,
                &case.id,
                TaskBatch {
                    expected_generation: generation,
                    changes: vec![TaskChange::Revise {
                        task: case.verify.clone(),
                        expected_version: revision,
                        definition,
                    }],
                },
            )?
            .generation;
        let mut decision = case.enrollment(vec![case.check()]);
        if mode == "tools"
            && let WorkflowDecision::Enroll { operations, .. } = &mut decision
        {
            let op = operations.first_mut().ok_or("missing operation")?;
            op.allow_tools = true;
            op.allow_writes = true;
            operations.push(WorkflowOperation {
                capability: TOOL.into(),
                operation: OPERATION.into(),
                generation: 3,
                allow_tools: false,
                allow_writes: true,
            });
        }
        // Establish that the same tasks are valid for ordinary enrollment.
        // Any refusal below must come from protecting the verifier.
        let mut ordinary = decision.clone();
        if let WorkflowDecision::Enroll { checks, .. } = &mut ordinary {
            checks.clear();
        }
        case.preview("owner", ordinary)?;
        assert!(
            case.preview("owner", decision).is_err(),
            "accepted {mode} verifier"
        );
        assert!(case.row()?.steering.is_none());
    }
    Ok(())
}
