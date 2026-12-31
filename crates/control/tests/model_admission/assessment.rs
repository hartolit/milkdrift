//! Control selects the immutable review response and admits its disposition.
//! The fixture controls provider replies, authorization and storage faults.
#[path = "assessment/grants.rs"]
mod grants;
#[path = "assessment/history.rs"]
mod history;
#[path = "assessment/methods.rs"]
mod methods;
#[path = "assessment/operations.rs"]
mod operations;
#[path = "assessment/outcomes.rs"]
mod outcomes;
#[path = "assessment/revisions.rs"]
mod revisions;
#[path = "assessment/scope.rs"]
mod scope;
use super::{
    Arc, AuthorityDecisionSnapshot, AuthorityError, AuthorityEvaluator, AuthorityOperation,
    AuthorityRequest, CapabilityRequirement, DecisionReasonCode, ExecutionDispatch, ExecutorError,
    FaultPoint, Fixture, OperationId, PolicyId, RedbStoreConfig, Scoped, SideEffectClass,
    SystemBoundaryClock, TaskBatch, TaskChange, TaskControlService, TaskDefinition, TaskId,
    TestResult, WorkflowId, actor,
};
use milkdrift_blueprint::{
    DependencyPredicate, TaskBindingRedirect, TaskInputBinding, TaskInputValue, WorkflowDecision,
    WorkflowOperation,
};
use milkdrift_capability::CapabilityId;
use milkdrift_persistence::WorkflowReader;
use milkdrift_runtime::{Assessment, TaskState, WorkflowRecord};
use serde_json::{Value, json};
use std::path::Path;

const MODEL: &str = "anthropic-primary";

fn task(title: &str, instructions: &str) -> TestResult<TaskDefinition> {
    let capability = CapabilityRequirement::new(OperationId::new("model.generate")?)
        .exact(CapabilityId::new(MODEL)?);
    Ok(serde_json::from_value(json!({
        "title":title, "instructions":instructions, "capability":capability,
    }))?)
}

fn guide(
    control: &TaskControlService,
    workflow: &WorkflowId,
    key: &str,
    decision: WorkflowDecision,
) -> TestResult {
    let owner = actor()?;
    let generation = control
        .workflow(&owner, workflow)?
        .ok_or("missing workflow")?
        .generation;
    let preview = control.preview_direction(&owner, workflow, generation, &decision)?;
    control.edit(
        &owner,
        key,
        workflow,
        TaskBatch {
            expected_generation: generation,
            changes: vec![TaskChange::Guide {
                decision,
                preview: preview.proof,
            }],
        },
    )?;
    Ok(())
}

struct Review {
    id: WorkflowId,
    evidence: TaskId,
}

#[test]
fn withdrawing_a_grant_distinguishes_permission_from_stopping_the_reviewer() -> TestResult {
    for (frozen, entered) in [(false, false), (true, false), (true, true)] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::prepare(&fixture, 5, 4)?;
        fixture.process()?;
        let dispatch = frozen.then(|| check.launch(&fixture)).transpose()?;
        let id = check
            .policy(&fixture)?
            .source
            .ok_or("no outstanding review")?;
        let control = fixture.control.clone();
        let workflow = check.id.clone();
        let withdraw = move || -> TestResult {
            let owner = actor()?;
            let read = || control.workflow(&owner, &workflow);
            let generation = read()?.ok_or("missing workflow")?.generation;
            let decision = WorkflowDecision::DisableAssessment {
                check: "objective".into(),
                reason: "Wait for the owner".into(),
            };
            let preview = control.preview_direction(&owner, &workflow, generation, &decision)?;
            let effect = preview
                .tasks
                .iter()
                .find(|t| t.task == id)
                .ok_or("missing effect")?;
            assert!(effect.currently_permitted && effect.permitted);
            assert_eq!((effect.frozen, effect.entered), (frozen, entered));
            assert_eq!(effect.requests_stop, !entered);
            control.edit(
                &owner,
                "withdraw",
                &workflow,
                TaskBatch {
                    expected_generation: generation,
                    changes: vec![TaskChange::Guide {
                        decision,
                        preview: preview.proof,
                    }],
                },
            )?;
            let after = read()?.ok_or("missing workflow")?;
            let task = after.tasks.get(&id).ok_or("no source")?;
            assert_eq!(task.stop_requested, effect.requests_stop);
            if !frozen {
                assert_eq!(task.state, TaskState::Stopped);
            }
            Ok(())
        };
        if entered {
            *fixture
                .executor
                .after_entry
                .lock()
                .map_err(|_| "fixture callback")? = Some(Box::new(move || {
                withdraw().map_err(|e| ExecutorError::BoundaryAfterEntry(e.to_string()))
            }));
        } else {
            withdraw()?;
        }
        if let Some(dispatch) = dispatch {
            let proposal = check.proposal(&fixture, &dispatch, "ask", vec![])?;
            fixture.respond(dispatch, "Question", Some(proposal))?;
            fixture.process()?;
        }
        assert_eq!(
            check.policy(&fixture)?.status(),
            milkdrift_runtime::AssessmentStatus::Disabled
        );
        assert!(fixture.runtime.tick(1)?.is_empty());
    }
    Ok(())
}

impl Review {
    fn enroll(carry: Vec<TaskId>) -> WorkflowDecision {
        WorkflowDecision::Enroll {
            objective: "Explain the delay".into(),
            reason: "Investigate the cause without writing files".into(),
            operations: vec![WorkflowOperation {
                capability: MODEL.into(),
                operation: "model.generate".into(),
                generation: 3,
                allow_tools: false,
                allow_writes: false,
            }],
            checks: vec![],
            carry,
        }
    }

    fn prepare(fixture: &Fixture, rounds: u16, stalls: u8) -> TestResult<Self> {
        Self::prepare_with(fixture, rounds, stalls, Default::default(), None)
    }

    fn prepare_with(
        fixture: &Fixture,
        rounds: u16,
        stalls: u8,
        limits: milkdrift_blueprint::WorkflowLimits,
        carried: Option<TaskDefinition>,
    ) -> TestResult<Self> {
        let pending = carried.is_some();
        let check = Self::enrolled(fixture, limits, carried)?;
        guide(
            &fixture.control,
            &check.id,
            "delegate",
            WorkflowDecision::Assess {
                check: "objective".into(),
                reviewer: MODEL.into(),
                sources: vec![check.evidence.clone()],
                round_limit: rounds,
                stall_limit: stalls,
                reason: "Check alternative explanations while I am away".into(),
            },
        )?;
        if pending {
            // A selected source has not settled. No maintenance turn may
            // substitute a partial manifest or launch a speculative review.
            fixture.process()?;
            assert!(fixture.runtime.next_assessment(&check.id)?.is_none());
            check.settle(fixture)?;
        }
        Ok(check)
    }

    fn settle(&self, fixture: &Fixture) -> TestResult {
        let dispatch = fixture.runtime.tick(1)?.pop().ok_or("missing challenge")?;
        assert_eq!(dispatch.node().as_str(), self.evidence.as_str());
        fixture.respond(dispatch, "The slow path includes client setup", None)
    }

    fn enrolled(
        fixture: &Fixture,
        limits: milkdrift_blueprint::WorkflowLimits,
        carried: Option<TaskDefinition>,
    ) -> TestResult<Self> {
        let mut initial = task(
            "Challenge the explanation",
            "Check whether the trace identifies a slow server.",
        )?;
        initial.inputs.insert(
            "trace".into(),
            TaskInputBinding::Inline {
                value: TaskInputValue::Text {
                    text: "Initialization and request took 600 ms".into(),
                },
            },
        );
        initial.outputs.insert(
            "model_response".into(),
            serde_json::from_value(json!({
                "required": true, "max_bytes":262_144
            }))?,
        );
        let mut tasks = vec![json!({"alias":"challenge","definition":initial})];
        if let Some(definition) = &carried {
            tasks.push(json!({"alias":"manual", "definition":definition}));
        }
        let request = serde_json::from_value(json!({
            "title":"Find the cause of the delay", "finish_when_settled":false, "limits":limits,
            "tasks":tasks
        }))?;
        let receipt = fixture.control.create(&actor()?, "review", request)?;
        let id = receipt.workflow;
        let evidence = TaskId::new(
            receipt
                .acceptance
                .result
                .pointer("/aliases/challenge")
                .and_then(Value::as_str)
                .ok_or("missing source")?,
        )?;
        let check = Self { id, evidence };
        let mut carry = vec![check.evidence.clone()];
        if carried.is_some() {
            carry.push(TaskId::new(
                receipt
                    .acceptance
                    .result
                    .pointer("/aliases/manual")
                    .and_then(Value::as_str)
                    .ok_or("missing manual probe")?,
            )?);
        } else {
            // Start the investigation with an existing report. A carried
            // entry with selected inputs would itself compete with a future
            // reader whose publication remains unknown.
            check.settle(fixture)?;
        }
        guide(&fixture.control, &check.id, "enroll", Self::enroll(carry))?;
        Ok(check)
    }

    fn row(&self, fixture: &Fixture) -> TestResult<WorkflowRecord> {
        fixture
            .runtime
            .workflow(&self.id)?
            .ok_or_else(|| "missing workflow".into())
    }

    fn edit(&self, fixture: &Fixture, key: &str, change: TaskChange) -> TestResult<u64> {
        let receipt = fixture.control.edit(
            &actor()?,
            key,
            &self.id,
            TaskBatch {
                expected_generation: self.row(fixture)?.generation,
                changes: vec![change],
            },
        )?;
        Ok(receipt.generation)
    }

    fn translate(&self, fixture: &Fixture, name: &str) -> TestResult {
        self.edit(
            fixture,
            name,
            TaskChange::Add {
                alias: TaskId::new(name)?,
                definition: task("Translate", "Translate chart labels into French.")?,
            },
        )?;
        let independent = fixture
            .runtime
            .tick(1)?
            .pop()
            .ok_or("unrelated task was blocked")?;
        fixture.respond(independent, "Toutes les étiquettes sont traduites.", None)?;
        fixture.process()?;
        assert!(fixture.runtime.tick(4)?.is_empty());
        Ok(())
    }

    fn policy(&self, fixture: &Fixture) -> TestResult<Assessment> {
        self.row(fixture)?
            .assessment
            .remove("objective")
            .ok_or_else(|| "missing account".into())
    }

    fn launch(&self, fixture: &Fixture) -> TestResult<ExecutionDispatch> {
        fixture.process()?;
        let policy = self.policy(fixture)?;
        assert_eq!(
            policy.status(),
            milkdrift_runtime::AssessmentStatus::Reviewing,
            "{policy:?}"
        );
        let source = policy.source.as_ref().ok_or("missing reviewer")?;
        fixture.process()?;
        assert_eq!(self.policy(fixture)?, policy);
        let dispatch = fixture
            .runtime
            .tick(1)?
            .pop()
            .ok_or("missing review dispatch")?;
        assert_eq!(dispatch.node().as_str(), source.as_str());
        Ok(dispatch)
    }

    fn proposal(
        &self,
        fixture: &Fixture,
        dispatch: &ExecutionDispatch,
        disposition: &str,
        changes: Vec<TaskChange>,
    ) -> TestResult<Value> {
        let source = TaskId::new(dispatch.node().as_str())?;
        Ok(json!({
            "disposition":disposition,
            "reason":"The original measurement may include setup time",
            "evidence":[self.evidence],
            "batch":TaskBatch {
                expected_generation:fixture.generation(&self.id, &source)?,
                changes,
            }
        }))
    }
}

fn trace(alias: &str) -> TestResult<TaskChange> {
    Ok(TaskChange::Add {
        alias: TaskId::new(alias)?,
        definition: task(
            "Separate initialization",
            "Compare cold startup against an already open client.",
        )?,
    })
}

fn reopen(path: &Path) -> TestResult<Fixture> {
    let reopened = Fixture::with_instance(
        path,
        Arc::new(SystemBoundaryClock),
        RedbStoreConfig::new(path),
        "reconnected",
    )?;
    reopened.runtime.recover()?;
    Ok(reopened)
}

#[test]
fn committed_and_uncommitted_review_launches_and_dispositions_recover_once() -> TestResult {
    for interrupt_launch in [true, false] {
        for point in [
            FaultPoint::BeforeCommandCommit,
            FaultPoint::AfterCommandCommit,
        ] {
            let root = tempfile::tempdir()?;
            let fixture = Fixture::open(root.path())?;
            let check = Review::prepare(&fixture, 4, 3)?;
            let fixture = if interrupt_launch {
                *fixture.faults.0.lock().map_err(|_| "fault lock")? = Some((point, false));
                assert!(fixture.process().is_err());
                assert_eq!(
                    check.policy(&fixture)?.rounds,
                    u16::from(point == FaultPoint::AfterCommandCommit)
                );
                drop(fixture);
                reopen(root.path())?
            } else {
                fixture
            };
            let dispatch = check.launch(&fixture)?;
            let reviewer = TaskId::new(dispatch.node().as_str())?;
            let proposed =
                check.proposal(&fixture, &dispatch, "investigate", vec![trace("probe")?])?;
            fixture.respond(dispatch, "query the cold-start hypothesis", Some(proposed))?;
            let fixture = if interrupt_launch {
                fixture
            } else {
                *fixture.faults.0.lock().map_err(|_| "fault lock")? = Some((point, false));
                assert!(fixture.process().is_err());
                assert_eq!(
                    check.policy(&fixture)?.decisions.len(),
                    usize::from(point == FaultPoint::AfterCommandCommit)
                );
                drop(fixture);
                reopen(root.path())?
            };
            fixture.process()?;
            let accepted = check.row(&fixture)?;
            let policy = check.policy(&fixture)?;
            assert_eq!(policy.rounds, 1, "{policy:?}");
            assert_eq!(policy.decisions.len(), 1);
            let decision = policy.decisions.front().ok_or("missing decision")?;
            assert_eq!(decision.source, reviewer);
            assert_eq!(decision.disposition, "investigate", "{decision:?}");
            assert_eq!(
                decision.reason,
                "The original measurement may include setup time"
            );
            let admission = accepted
                .admissions
                .get(&reviewer)
                .ok_or("missing admission")?;
            assert_eq!(
                decision.response_artifact.as_deref(),
                Some(
                    admission
                        .response
                        .as_ref()
                        .ok_or("missing response")?
                        .identity()
                )
            );
            let trace = admission
                .aliases
                .get(&TaskId::new("probe")?)
                .ok_or("missing probe")?;
            assert_eq!(decision.tasks.as_slice(), std::slice::from_ref(trace));
            let key = admission
                .receipt_key
                .as_deref()
                .ok_or("missing receipt key")?;
            let receipt = fixture
                .store
                .workflow_receipt(actor()?.actor().as_str(), key)?
                .ok_or("missing receipt")?;
            assert_eq!(receipt.generation, decision.generation);
            assert_eq!(accepted.admitted_tasks, 3);
            fixture.process()?;
            assert_eq!(check.row(&fixture)?, accepted);
            assert_eq!(
                fixture
                    .store
                    .workflow_receipt(actor()?.actor().as_str(), key)?,
                Some(receipt)
            );
            let starts = fixture.runtime.tick(4)?;
            assert_eq!(starts.len(), 1);
            assert_eq!(
                starts.first().ok_or("missing trace")?.node().as_str(),
                trace.as_str()
            );
            assert!(fixture.runtime.tick(4)?.is_empty());
        }
    }
    Ok(())
}

fn redirect_after_entry(check: &Review, fixture: &Fixture) -> TestResult {
    let control = fixture.control.clone();
    let id = check.id.clone();
    let challenge = check.evidence.clone();
    *fixture
        .executor
        .after_entry
        .lock()
        .map_err(|_| "fixture callback")? = Some(Box::new(move || {
        guide(
            &control,
            &id,
            "redirect",
            WorkflowDecision::Redirect {
                objective: "Measure browser refresh time independently".into(),
                reason: "The comparison included first-use latency".into(),
                dissent: Some(challenge),
                carry: vec![],
            },
        )
        .map_err(|e| ExecutorError::BoundaryAfterEntry(e.to_string()))
    }));
    Ok(())
}

#[test]
fn redirect_after_entry_discards_the_old_plan_and_only_the_fresh_review_can_act() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 3)?;
    let dispatch = check.launch(&fixture)?;
    let old = TaskId::new(dispatch.node().as_str())?;
    let proposed = check.proposal(&fixture, &dispatch, "investigate", vec![trace("obsolete")?])?;
    redirect_after_entry(&check, &fixture)?;
    fixture.respond(dispatch, "late proposal", Some(proposed))?;
    drop(fixture);
    let fixture = reopen(root.path())?;
    let dispatch = check.launch(&fixture)?;
    let current = check.policy(&fixture)?;
    assert_eq!(current.rounds, 2);
    let stale = current.decisions.front().ok_or("missing conflict")?;
    assert_eq!(stale.source, old);
    assert!(stale.tasks.is_empty());
    assert_eq!(stale.disposition, "conflict", "{stale:?}");
    let proposed = check.proposal(
        &fixture,
        &dispatch,
        "investigate",
        vec![TaskChange::Add {
            alias: TaskId::new("client")?,
            definition: task("Client refresh", "Collect an isolated browser timing.")?,
        }],
    )?;
    fixture.respond(dispatch, "measure a refresh", Some(proposed))?;
    fixture.process()?;
    fixture.process()?;
    let accepted = check.row(&fixture)?;
    assert_eq!(accepted.admitted_tasks, 4, "{:?}", check.policy(&fixture)?);
    assert!(
        accepted
            .tasks
            .values()
            .all(|task| task.definition.title != "Separate initialization")
    );
    let starts = fixture.runtime.tick(4)?;
    assert_eq!(starts.len(), 1);
    let client = TaskId::new(
        starts
            .first()
            .ok_or("missing client trace")?
            .node()
            .as_str(),
    )?;
    assert_eq!(
        accepted
            .tasks
            .get(&client)
            .ok_or("missing task")?
            .definition
            .title,
        "Client refresh"
    );
    assert!(fixture.runtime.tick(4)?.is_empty());
    Ok(())
}

#[test]
fn review_after_redirect_refuses_a_reworded_repeat_of_an_entered_manual_measurement() -> TestResult
{
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 4, 3)?;
    check.edit(&fixture, "measure", trace("manual")?)?;
    let started = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("missing measurement")?;
    let measurement = TaskId::new(started.node().as_str())?;
    redirect_after_entry(&check, &fixture)?;
    fixture.respond(started, "Includes setup", None)?;
    let before = check.row(&fixture)?;
    let entered = before.tasks.get(&measurement).ok_or("missing trace")?;
    assert!(entered.frozen.as_ref().is_some_and(|start| start.entered));
    drop(fixture);
    let fixture = reopen(root.path())?;
    let current = check.launch(&fixture)?;
    let proposal = check.proposal(
        &fixture,
        &current,
        "investigate",
        vec![TaskChange::Add {
            alias: TaskId::new("fresh")?,
            definition: task(
                "Recheck startup cost",
                "Measure initialization on the first run against startup costs on later attempts.",
            )?,
        }],
    )?;
    fixture.respond(current, "Retry without any new evidence", Some(proposal))?;
    fixture.process()?;
    let policy = check.policy(&fixture)?;
    let refusal = policy.decisions.front().ok_or("missing refusal")?;
    assert_eq!(refusal.disposition, "refused", "{refusal:?}");
    assert!(refusal.reason.contains("already tried"), "{refusal:?}");
    assert_eq!(
        policy.status(),
        milkdrift_runtime::AssessmentStatus::Waiting
    );
    let after = check.row(&fixture)?;
    assert_eq!(after.tasks.get(&measurement), Some(entered));
    assert_eq!(after.admitted_tasks, 3);
    assert!(fixture.runtime.tick(4)?.is_empty());
    Ok(())
}

fn queued(check: &Review, fixture: &Fixture) -> TestResult<TaskId> {
    let mut definition = task("Await samples", "Explain the supplied readings.")?;
    definition.inputs.insert(
        "samples".into(),
        TaskInputBinding::Supplied {
            name: "samples".into(),
            optional: false,
        },
    );
    let added = fixture.control.edit(
        &actor()?,
        "add-queued",
        &check.id,
        TaskBatch {
            expected_generation: check.row(fixture)?.generation,
            changes: vec![TaskChange::Add {
                alias: TaskId::new("reader")?,
                definition,
            }],
        },
    )?;
    Ok(TaskId::new(
        added
            .acceptance
            .result
            .pointer("/aliases/reader")
            .and_then(Value::as_str)
            .ok_or("missing future reader")?,
    )?)
}

#[test]
fn illegal_effects_unobserved_evidence_and_remove_plus_finish_refuse_the_whole_plan() -> TestResult
{
    for violation in ["effects", "evidence", "remove", "generation"] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::prepare(&fixture, 5, 3)?;
        let future = queued(&check, &fixture)?;
        let dispatch = check.launch(&fixture)?;
        let mut changes = vec![trace("permitted")?];
        if violation == "remove" {
            changes.push(TaskChange::Remove {
                task: future.clone(),
                expected_version: 1,
            });
            changes.push(TaskChange::Finish);
        } else if violation == "effects" {
            let mut definition = task("Unauthorized writer", "Write to the project")?;
            definition.paths.push(milkdrift_blueprint::TaskPathAccess {
                path: root.path().to_string_lossy().into_owned(),
                write: true,
            });
            changes.push(TaskChange::Add {
                alias: TaskId::new("writer")?,
                definition,
            });
        }
        let mut proposed = check.proposal(&fixture, &dispatch, "investigate", changes)?;
        if violation == "evidence" {
            *proposed.get_mut("evidence").ok_or("missing evidence")? = json!(["absent"]);
        }
        if violation == "generation" {
            *proposed
                .pointer_mut("/batch/expected_generation")
                .ok_or("missing generation")? = json!(1);
        }
        fixture.respond(dispatch, "please proceed", Some(proposed))?;
        fixture.process()?;
        fixture.process()?;
        let held = check.row(&fixture)?;
        let policy = check.policy(&fixture)?;
        assert_eq!(policy.rounds, 1, "{violation} {policy:?}");
        assert_eq!(
            policy.status(),
            milkdrift_runtime::AssessmentStatus::Waiting,
            "{violation} {policy:?}"
        );
        let refusal = policy.decisions.front().ok_or("missing refusal")?;
        assert!(refusal.tasks.is_empty() && !refusal.reason.is_empty());
        assert_eq!(held.admitted_tasks, 3);
        assert!(!held.finish_when_settled);
        let queued = held.tasks.get(&future).ok_or("missing future task")?;
        assert!(!queued.removed);
        assert_eq!(queued.state, TaskState::Queued);
        assert!(
            held.wait_question.is_none(),
            "a single review cannot pause independent work"
        );
        assert!(fixture.runtime.tick(4)?.is_empty());
    }
    Ok(())
}

struct Denied {
    operation: AuthorityOperation,
    artifact: Option<String>,
}

impl AuthorityEvaluator for Denied {
    fn evaluate(
        &self,
        request: &AuthorityRequest,
    ) -> Result<AuthorityDecisionSnapshot, AuthorityError> {
        if self.operation == request.operation
            && self.artifact.as_deref() == request.resources.artifact.as_ref().map(|id| id.as_str())
        {
            AuthorityDecisionSnapshot::from_evaluation(
                PolicyId::new("policy:revoked")?,
                1,
                request.clone(),
                vec![DecisionReasonCode::Revoked],
                Default::default(),
                SideEffectClass::None,
            )
        } else {
            Scoped.evaluate(request)
        }
    }
}

#[test]
fn each_review_and_disposition_needs_its_grant_sources_and_response_read() -> TestResult {
    use AuthorityOperation::{
        Apply, AssessWorkflow, InspectRun, ReadArtifactContent, ReadArtifactMetadata,
    };
    for at_launch in [true, false] {
        for (operation, response_only) in [
            (Apply, false),
            (AssessWorkflow, false),
            (InspectRun, false),
            (ReadArtifactMetadata, false),
            (ReadArtifactContent, false),
            (ReadArtifactMetadata, true),
            (ReadArtifactContent, true),
        ] {
            if at_launch && response_only {
                continue;
            }
            let root = tempfile::tempdir()?;
            let fixture = Fixture::open(root.path())?;
            let check = Review::prepare(&fixture, 4, 3)?;
            let mut selected = check.evidence.clone();
            if !at_launch {
                let dispatch = check.launch(&fixture)?;
                if response_only {
                    selected = TaskId::new(dispatch.node().as_str())?;
                }
                let proposed =
                    check.proposal(&fixture, &dispatch, "investigate", vec![trace("probe")?])?;
                fixture.respond(dispatch, "review", Some(proposed))?;
            }
            let before = check.row(&fixture)?;
            let artifact = if matches!(operation, ReadArtifactMetadata | ReadArtifactContent) {
                let publication = before
                    .tasks
                    .get(&selected)
                    .and_then(|task| task.effective_result())
                    .and_then(|result| result.outputs.get("model_response"))
                    .ok_or("missing selected artifact")?;
                Some(publication.identity().into())
            } else {
                None
            };
            // Withdraw just one permission in Control. The fixture
            // executor would still run any task admitted by mistake.
            let denied = TaskControlService::new(
                fixture.runtime.clone(),
                Arc::new(Denied {
                    operation,
                    artifact,
                }),
                Arc::new(SystemBoundaryClock),
                fixture.store.clone(),
            );
            denied.process_model_admissions(fixture.store.as_ref())?;
            let policy = check.policy(&fixture)?;
            assert_eq!(
                policy.status(),
                milkdrift_runtime::AssessmentStatus::Waiting,
                "{operation:?}, launch={at_launch}, response={response_only}, {policy:?}"
            );
            assert_eq!(policy.rounds, u16::from(!at_launch));
            assert!(
                policy.reason.contains("Revoked")
                    || policy
                        .decisions
                        .iter()
                        .any(|d| d.reason.contains("Revoked")),
                "missing authority explanation for {operation:?} {policy:?}"
            );
            fixture.process()?;
            assert_eq!(check.policy(&fixture)?, policy);
            assert_eq!(check.row(&fixture)?.admitted_tasks, before.admitted_tasks);
            assert!(fixture.runtime.tick(4)?.is_empty());
        }
    }
    Ok(())
}

#[test]
fn bounded_format_repair_charges_every_round_and_waits_across_restart() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 2)?;
    let dispatch = check.launch(&fixture)?;
    // A perfectly shaped ordinary batch cannot bypass the disposition
    // and citation checks for a review, even in the structured field.
    let batch = TaskBatch {
        expected_generation: fixture
            .generation(&check.id, &TaskId::new(dispatch.node().as_str())?)?,
        changes: vec![trace("bypass")?],
    };
    fixture.respond(dispatch, "keep going", Some(serde_json::to_value(batch)?))?;
    let repair = check.launch(&fixture)?;
    assert_eq!(check.policy(&fixture)?.rounds, 2);
    fixture.respond(repair, "no structured response", None)?;
    fixture.process()?;
    let before = check.row(&fixture)?;
    let policy = check.policy(&fixture)?;
    assert_eq!(
        policy.status(),
        milkdrift_runtime::AssessmentStatus::Waiting,
        "{policy:?}"
    );
    assert_eq!(policy.rounds, 2);
    assert_eq!(policy.streak, 2);
    assert_eq!(policy.decisions.len(), 2);
    assert_eq!(before.admitted_tasks, 3);
    drop(fixture);
    let fixture = reopen(root.path())?;
    fixture.process()?;
    assert_eq!(check.policy(&fixture)?, policy);
    assert_eq!(check.row(&fixture)?.admitted_tasks, before.admitted_tasks);
    assert!(fixture.runtime.tick(4)?.is_empty());
    // This review stopped for lack of progress. Another line of work
    // may run, and its success must not buy another assessment.
    check.translate(&fixture, "labels")?;
    assert_eq!(check.policy(&fixture)?, policy);
    Ok(())
}

#[test]
fn an_uncertain_reviewer_keeps_its_slot_and_reports_a_wait_across_restart() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 3, 2)?;
    let dispatch = check.launch(&fixture)?;
    let id = TaskId::new(dispatch.node().as_str())?;
    fixture
        .executor
        .uncertain
        .store(true, super::Ordering::SeqCst);
    fixture.respond(dispatch, "No terminal report", None)?;
    let before = check.policy(&fixture)?;
    assert_eq!(
        before.status(),
        milkdrift_runtime::AssessmentStatus::Waiting
    );
    assert_eq!(before.source.as_ref(), Some(&id));
    assert!(before.reason.contains("uncertain"));
    drop(fixture);

    let fixture = Fixture::open(root.path())?;
    check.edit(&fixture, "continue", TaskChange::Continue)?;
    fixture.process()?;
    let after = check.policy(&fixture)?;
    assert_eq!(after.status(), milkdrift_runtime::AssessmentStatus::Waiting);
    assert_eq!(after.source.as_ref(), Some(&id));
    assert_eq!(after.rounds, 1);
    assert!(fixture.runtime.tick(1)?.is_empty());
    Ok(())
}

#[test]
fn an_unresolved_measurement_waits_even_on_continue_but_does_not_block_independent_work()
-> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let dispatch = check.launch(&fixture)?;
    let proposal = check.proposal(&fixture, &dispatch, "investigate", vec![trace("probe")?])?;
    fixture.respond(dispatch, "Collect a trace", Some(proposal))?;
    fixture.process()?;
    let probe = fixture.runtime.tick(1)?.pop().ok_or("missing probe")?;
    let id = TaskId::new(probe.node().as_str())?;
    fixture
        .executor
        .uncertain
        .store(true, super::Ordering::SeqCst);
    fixture.respond(probe, "Trace without terminal evidence", None)?;
    fixture
        .executor
        .uncertain
        .store(false, super::Ordering::SeqCst);
    fixture.process()?;
    check.edit(&fixture, "continue", TaskChange::Continue)?;
    fixture.process()?;
    let before = check.policy(&fixture)?;
    assert_eq!(
        before.status(),
        milkdrift_runtime::AssessmentStatus::Waiting,
        "{before:?}"
    );
    assert_eq!(before.rounds, 1);
    assert!(before.reason.contains("uncertain"));
    check.translate(&fixture, "labels")?;
    assert_eq!(check.policy(&fixture)?, before);
    let after = check.row(&fixture)?;
    let unresolved = after.tasks.get(&id).ok_or("missing probe")?;
    assert_eq!(unresolved.state, TaskState::Uncertain);
    assert_eq!(after.admitted_tasks, 4);
    Ok(())
}

#[test]
fn unrelated_success_neither_invalidates_a_review_nor_resumes_its_wait() -> TestResult {
    for pause_first in [false, true] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::prepare(&fixture, 4, 2)?;
        let dispatch = check.launch(&fixture)?;
        let reviewing = check.policy(&fixture)?;
        let question = check.proposal(&fixture, &dispatch, "ask", vec![])?;
        check.translate(&fixture, "axis")?;
        assert_eq!(check.policy(&fixture)?, reviewing);
        fixture.respond(dispatch, "Confirm the sample size", Some(question))?;
        fixture.process()?;
        let waiting = check.policy(&fixture)?;
        assert_eq!(
            waiting.status(),
            milkdrift_runtime::AssessmentStatus::Waiting,
            "{waiting:?}"
        );
        assert_eq!(
            waiting
                .decisions
                .front()
                .ok_or("missing question")?
                .disposition,
            "ask"
        );
        assert_eq!((waiting.rounds, waiting.streak), (1, 1));
        check.translate(&fixture, "legend")?;
        assert_eq!(check.policy(&fixture)?, waiting);
        if pause_first {
            let pause_generation = check.edit(
                &fixture,
                "freeze",
                TaskChange::Wait {
                    question: "Confirm the new threshold.".into(),
                },
            )?;
            fixture.process()?;
            assert_eq!(check.policy(&fixture)?, waiting);
            check.edit(&fixture, "resume", TaskChange::Resume { pause_generation })?;
        } else {
            check.edit(&fixture, "continue", TaskChange::Continue)?;
        }
        let fresh = check.launch(&fixture)?;
        let active = check.policy(&fixture)?;
        assert_eq!((active.rounds, active.streak), (2, 1));
        let question = check.proposal(&fixture, &fresh, "ask", vec![])?;
        fixture.respond(fresh, "Confirm the sample size", Some(question))?;
        fixture.process()?;
        let exhausted = check.policy(&fixture)?;
        assert_eq!(
            exhausted.status(),
            milkdrift_runtime::AssessmentStatus::Waiting
        );
        assert_eq!((exhausted.rounds, exhausted.streak), (2, 2));
        check.edit(&fixture, "continue-again", TaskChange::Continue)?;
        fixture.process()?;
        assert_eq!(check.policy(&fixture)?, exhausted);
        assert!(fixture.runtime.tick(4)?.is_empty());
    }
    Ok(())
}

#[test]
fn the_final_authorized_round_can_act_but_a_new_observation_cannot_exceed_it() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 1, 1)?;
    let dispatch = check.launch(&fixture)?;
    let proposed = check.proposal(&fixture, &dispatch, "investigate", vec![trace("single")?])?;
    fixture.respond(dispatch, "one measurement", Some(proposed))?;
    fixture.process()?;
    let trace = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("last review never advanced")?;
    assert_eq!(check.policy(&fixture)?.rounds, 1);
    fixture.respond(trace, "the cold start is slower", None)?;
    fixture.process()?;
    let policy = check.policy(&fixture)?;
    assert_eq!(policy.rounds, 1);
    assert_eq!(
        policy.status(),
        milkdrift_runtime::AssessmentStatus::Waiting,
        "{policy:?}"
    );
    assert_eq!(check.row(&fixture)?.admitted_tasks, 3);
    assert!(fixture.runtime.tick(1)?.is_empty());
    Ok(())
}

#[test]
fn the_same_operation_under_a_new_alias_does_not_buy_another_attempt() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 3)?;
    let dispatch = check.launch(&fixture)?;
    let proposed = check.proposal(&fixture, &dispatch, "investigate", vec![trace("cold")?])?;
    fixture.respond(dispatch, "measure once", Some(proposed))?;
    fixture.process()?;
    let initial = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("missing first measurement")?;
    fixture.respond(initial, "inconclusive", None)?;
    let dispatch = check.launch(&fixture)?;
    let renamed = check.proposal(&fixture, &dispatch, "investigate", vec![trace("renamed")?])?;
    fixture.respond(dispatch, "try it again", Some(renamed))?;
    fixture.process()?;
    let policy = check.policy(&fixture)?;
    assert_eq!(
        policy.status(),
        milkdrift_runtime::AssessmentStatus::Waiting,
        "{policy:?}"
    );
    assert_eq!(policy.rounds, 2);
    assert_eq!(policy.streak, 2);
    assert!(
        policy
            .decisions
            .front()
            .ok_or("missing refusal")?
            .tasks
            .is_empty()
    );
    assert_eq!(check.row(&fixture)?.admitted_tasks, 4);
    assert!(fixture.runtime.tick(1)?.is_empty());
    Ok(())
}

fn measurement() -> TestResult<TaskDefinition> {
    let mut definition = task("Capture a trace", "Summarize timing in a small report.")?;
    definition.outputs.insert(
        "model_response".into(),
        serde_json::from_value(json!({
            "required": true, "max_bytes":1024
        }))?,
    );
    Ok(definition)
}

fn summary(original: &TaskId) -> TestResult<TaskDefinition> {
    let mut reader = task("Summarize", "Read the concise report.")?;
    reader.dependencies.insert(original.clone());
    reader
        .dependency_predicates
        .insert(original.clone(), DependencyPredicate::Success);
    reader.inputs.insert(
        "report".into(),
        TaskInputBinding::TaskOutput {
            task: original.clone(),
            output: "model_response".into(),
            optional: false,
        },
    );
    Ok(reader)
}

fn use_outcome(definition: &mut TaskDefinition, original: &TaskId) {
    definition.dependencies.insert(original.clone());
    definition
        .dependency_predicates
        .insert(original.clone(), DependencyPredicate::Settled);
    definition.inputs.insert(
        "failure".into(),
        TaskInputBinding::SettledOutcome {
            task: original.clone(),
        },
    );
}

#[test]
fn fresh_evidence_allows_a_new_strategy_for_an_observed_future_task() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let dispatch = check.launch(&fixture)?;
    let reviewer = TaskId::new(dispatch.node().as_str())?;
    let probe = TaskId::new("probe")?;
    let reader = TaskId::new("reader")?;
    let proposal = check.proposal(
        &fixture,
        &dispatch,
        "investigate",
        vec![
            TaskChange::Add {
                alias: probe.clone(),
                definition: measurement()?,
            },
            TaskChange::Add {
                alias: reader.clone(),
                definition: summary(&probe)?,
            },
        ],
    )?;
    fixture.respond(dispatch, "Measure and summarize", Some(proposal))?;
    fixture.process()?;
    let measurement = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("missing measurement")?;
    let original = TaskId::new(measurement.node().as_str())?;
    fixture.respond(measurement, &"x".repeat(2048), None)?;
    let before = check.row(&fixture)?;
    let queued = before
        .admissions
        .get(&reviewer)
        .and_then(|admission| admission.aliases.get(&reader))
        .ok_or("missing reader")?;
    let previous = before
        .tasks
        .get(queued)
        .ok_or("missing future definition")?;
    assert_eq!(previous.state, TaskState::Queued);
    assert!(previous.frozen.is_none());
    let dispatch = check.launch(&fixture)?;
    let mut definition = task(
        "Diagnose report size",
        "Identify which output exceeded the limit.",
    )?;
    use_outcome(&mut definition, &original);
    let mut proposal = check.proposal(
        &fixture,
        &dispatch,
        "investigate",
        vec![TaskChange::Revise {
            task: queued.clone(),
            expected_version: previous.version,
            definition: definition.clone(),
        }],
    )?;
    *proposal.get_mut("evidence").ok_or("missing citations")? = json!([check.evidence, original]);
    fixture.respond(dispatch, "Diagnose the report instead", Some(proposal))?;
    fixture.process()?;
    let after = check.row(&fixture)?;
    let policy = check.policy(&fixture)?;
    let decision = policy.decisions.front().ok_or("missing revision")?;
    assert_eq!(decision.disposition, "investigate", "{decision:?}");
    assert_eq!(decision.tasks.as_slice(), std::slice::from_ref(queued));
    let revised = after.tasks.get(queued).ok_or("missing revised reader")?;
    assert_eq!(revised.version, 2);
    assert_eq!(revised.definition, definition);
    assert_eq!(
        revised.previous_definitions.as_slice(),
        std::slice::from_ref(&previous.definition)
    );
    assert_eq!(after.tasks.get(&original), before.tasks.get(&original));
    assert_eq!(after.admitted_tasks, 5);
    let starts = fixture.runtime.tick(4)?;
    assert_eq!(starts.len(), 1);
    assert_eq!(
        starts.first().ok_or("missing revision")?.node().as_str(),
        queued.as_str()
    );
    Ok(())
}

#[test]
fn a_failed_measurement_can_be_corrected_but_replacing_a_future_input_is_explicit() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let dispatch = check.launch(&fixture)?;
    let mut definition = measurement()?;
    let measurement = TaskChange::Add {
        alias: TaskId::new("probe")?,
        definition: definition.clone(),
    };
    let proposed = check.proposal(&fixture, &dispatch, "investigate", vec![measurement])?;
    fixture.respond(dispatch, "measure once", Some(proposed))?;
    fixture.process()?;
    let probe = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("missing measurement")?;
    let original = TaskId::new(probe.node().as_str())?;
    // The provider succeeded, but this report exceeds the promised output
    // size. A required-success consumer must still wait.
    fixture.respond(probe, &"x".repeat(2048), None)?;
    let failed = check.row(&fixture)?;
    let earlier = failed.tasks.get(&original).ok_or("missing failure")?;
    assert_eq!(earlier.state, TaskState::Failed);
    let reader = summary(&original)?;
    let waiting = fixture.control.edit(
        &actor()?,
        "reader",
        &check.id,
        TaskBatch {
            expected_generation: failed.generation,
            changes: vec![TaskChange::Add {
                alias: TaskId::new("reader")?,
                definition: reader,
            }],
        },
    )?;
    let consumer = TaskId::new(
        waiting
            .acceptance
            .result
            .pointer("/aliases/reader")
            .and_then(Value::as_str)
            .ok_or("missing consumer")?,
    )?;
    assert!(fixture.runtime.tick(1)?.is_empty());
    let review = check.launch(&fixture)?;
    let reviewer = TaskId::new(review.node().as_str())?;
    let row = check.row(&fixture)?;
    let start = row
        .tasks
        .get(&reviewer)
        .and_then(|task| task.frozen.as_ref())
        .ok_or("missing review")?;
    assert!(
        start
            .inputs
            .values()
            .any(|value| matches!(value, TaskInputValue::Json { value }
        if value.get("task").and_then(Value::as_str)==Some(original.as_str()) &&
        value.get("state").and_then(Value::as_str)==Some("failed")))
    );
    definition.title = "Repair the trace".into();
    definition.instructions = "Return only the timing difference in one short sentence.".into();
    definition.corrective_of = Some(original.clone());
    use_outcome(&mut definition, &original);
    let corrective = TaskChange::Add {
        alias: TaskId::new("correction")?,
        definition,
    };
    let mut proposed = check.proposal(&fixture, &review, "repair", vec![corrective])?;
    *proposed.get_mut("evidence").ok_or("missing citations")? = json!([check.evidence, original]);
    fixture.respond(review, "compress the output", Some(proposed))?;
    fixture.process()?;
    let replacement = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("missing linked correction")?;
    let correction = TaskId::new(replacement.node().as_str())?;
    fixture.respond(replacement, "17 ms", None)?;
    let pending = check.row(&fixture)?;
    assert_eq!(pending.tasks.get(&original), Some(earlier));
    let repaired = pending.tasks.get(&correction).ok_or("missing correction")?;
    assert_eq!(repaired.state, TaskState::Completed);
    assert_eq!(repaired.definition.corrective_of.as_ref(), Some(&original));
    assert!(fixture.runtime.tick(1)?.is_empty());
    fixture.control.edit(
        &actor()?,
        "adopt",
        &check.id,
        TaskBatch {
            expected_generation: pending.generation,
            changes: vec![TaskChange::AdoptCorrection {
                task: original.clone(),
                correction: correction.clone(),
                redirects: vec![TaskBindingRedirect {
                    consumer: consumer.clone(),
                    expected_version: 1,
                    input: "report".into(),
                }],
            }],
        },
    )?;
    let resumed = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("missing consumer after adoption")?;
    assert_eq!(resumed.node().as_str(), consumer.as_str());
    let adopted = check.row(&fixture)?;
    let retained = adopted.tasks.get(&original).ok_or("lost original")?;
    assert_eq!(retained.state, TaskState::Failed);
    assert_eq!(retained.result, earlier.result);
    assert_eq!(retained.frozen, earlier.frozen);
    assert_eq!(retained.adopted_correction.as_ref(), Some(&correction));
    let actual = adopted
        .tasks
        .get(&consumer)
        .and_then(|t| t.frozen.as_ref())
        .and_then(|f| f.inputs.get("report"))
        .ok_or("missing report")?;
    let replacement = repaired
        .effective_result()
        .and_then(|r| r.outputs.get("model_response"))
        .ok_or("missing replacement")?;
    assert_eq!(
        actual,
        &TaskInputValue::Artifact {
            reference: replacement.clone()
        }
    );
    for (selected, other, field) in [
        (&correction, &original, "corrective_of"),
        (&original, &correction, "adopted"),
    ] {
        guide(
            &fixture.control,
            &check.id,
            field,
            WorkflowDecision::Assess {
                check: "objective".into(),
                reviewer: MODEL.into(),
                sources: vec![selected.clone()],
                round_limit: 5,
                stall_limit: 4,
                reason: "Check one result in isolation".into(),
            },
        )?;
        let request = fixture
            .runtime
            .next_assessment(&check.id)?
            .ok_or("missing narrow review")?;
        let [TaskChange::Add { definition, .. }] = request.batch.changes.as_slice() else {
            return Err("expected one assessment".into());
        };
        let row = grants::observation(&definition.instructions, selected)?
            .ok_or("missing selected task")?;
        assert_eq!(row.get(field), Some(&json!({"outside_review":true})));
        assert!(!definition.instructions.contains(other.as_str()));
    }
    Ok(())
}

#[test]
fn a_review_that_requests_work_must_supply_it_in_the_same_response() -> TestResult {
    for disposition in ["investigate", "repair"] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::prepare(&fixture, 3, 2)?;
        let dispatch = check.launch(&fixture)?;
        let proposed = check.proposal(&fixture, &dispatch, disposition, vec![])?;
        fixture.respond(dispatch, "more work needed", Some(proposed))?;
        drop(fixture);
        let fixture = reopen(root.path())?;
        let retry = check.launch(&fixture)?;
        let policy = check.policy(&fixture)?;
        let refusal = policy.decisions.front().ok_or("missing refusal")?;
        assert_eq!(refusal.disposition, "malformed");
        assert!(refusal.reason.contains("supplied no task changes"));
        assert!(refusal.tasks.is_empty());
        assert_eq!(policy.rounds, 2);
        let row = check.row(&fixture)?;
        assert_eq!(row.admitted_tasks, 3);
        let next = row
            .tasks
            .get(&TaskId::new(retry.node().as_str())?)
            .ok_or("missing retry")?;
        assert!(
            next.definition
                .instructions
                .contains("supplied no task changes")
        );
        let proposed = check.proposal(&fixture, &retry, "investigate", vec![trace("probe")?])?;
        fixture.respond(retry, "measure", Some(proposed))?;
        fixture.process()?;
        assert_eq!(check.row(&fixture)?.admitted_tasks, 4);
    }
    Ok(())
}

#[test]
fn an_empty_investigation_cannot_turn_stale_or_uncited_work_into_a_retry() -> TestResult {
    for (field, invalid) in [
        ("/batch/expected_generation", json!(0)),
        ("/evidence", json!([])),
    ] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::prepare(&fixture, 3, 3)?;
        let dispatch = check.launch(&fixture)?;
        let mut proposed = check.proposal(&fixture, &dispatch, "investigate", vec![])?;
        *proposed
            .pointer_mut(field)
            .ok_or("missing proposal field")? = invalid;
        fixture.respond(dispatch, "investigate", Some(proposed))?;
        fixture.process()?;
        let policy = check.policy(&fixture)?;
        assert_eq!(
            policy.decisions.front().ok_or("no decision")?.disposition,
            "refused"
        );
        assert_eq!(policy.rounds, 1);
        assert!(fixture.runtime.tick(1)?.is_empty());
    }
    Ok(())
}

#[test]
fn an_abnormal_stop_cannot_commission_work_or_trigger_format_feedback() -> TestResult {
    use super::FinishReason;
    for finish in [
        FinishReason::ContentFilter,
        FinishReason::Error,
        FinishReason::Unknown,
        FinishReason::Cancelled,
        FinishReason::ToolCalls,
    ] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::prepare(&fixture, 3, 3)?;
        let dispatch = check.launch(&fixture)?;
        let proposal =
            check.proposal(&fixture, &dispatch, "investigate", vec![trace("partial")?])?;
        fixture.respond_with_finish(dispatch, "interrupted", Some(proposal), finish)?;
        fixture.process()?;
        let policy = check.policy(&fixture)?;
        assert_eq!(policy.rounds, 1);
        assert_eq!(
            policy.decisions.front().ok_or("no decision")?.disposition,
            "refused"
        );
        assert!(fixture.runtime.tick(1)?.is_empty());
    }
    Ok(())
}

#[test]
fn a_length_stop_never_commissions_partial_work_or_buys_extra_rounds() -> TestResult {
    for limit in [1, 3] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::prepare(&fixture, limit, u8::try_from(limit)?)?;
        for _ in 0..limit.min(2) {
            let dispatch = check.launch(&fixture)?;
            let proposal =
                check.proposal(&fixture, &dispatch, "investigate", vec![trace("partial")?])?;
            fixture.respond_with_finish(
                dispatch,
                "cut short",
                Some(proposal),
                super::FinishReason::Length,
            )?;
        }
        fixture.process()?;
        let policy = check.policy(&fixture)?;
        assert_eq!(policy.rounds, limit.min(2));
        for decision in policy.decisions {
            assert_eq!(decision.disposition, "malformed");
            assert!(decision.reason.contains("output limit"));
            assert!(decision.tasks.is_empty());
        }
        assert!(fixture.runtime.tick(1)?.is_empty());
    }
    Ok(())
}

#[test]
fn a_reviewer_can_ask_or_recommend_completion_but_cannot_issue_the_owner_command() -> TestResult {
    for disposition in ["keep", "ask", "stop", "propose_finish"] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::prepare(&fixture, 3, 2)?;
        let dispatch = check.launch(&fixture)?;
        let proposed = check.proposal(&fixture, &dispatch, disposition, vec![])?;
        fixture.respond(dispatch, "finish now", Some(proposed))?;
        fixture.process()?;
        fixture.process()?;
        let after = check.row(&fixture)?;
        let policy = check.policy(&fixture)?;
        let advice = policy.decisions.front().ok_or("missing advice")?;
        assert_eq!(advice.disposition, disposition, "{advice:?}");
        assert!(advice.tasks.is_empty());
        assert_eq!(after.admitted_tasks, 2);
        assert!(!after.finish_when_settled);
        assert!(!after.steering.as_ref().ok_or("missing steering")?.stopped);
        assert!(after.pause.is_none());
        assert!(fixture.runtime.tick(4)?.is_empty());
    }
    Ok(())
}
