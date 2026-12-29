//! An attempt follows its external entry through review and redirection.
//! Only the unstarted definition that a revision replaces gives up its place.
use super::{
    FaultPoint, Fixture, Review, TaskBatch, TaskChange, TaskId, TaskInputValue, TaskState,
    TestResult, WorkflowDecision, WorkflowReader, actor, guide, json, measurement,
    redirect_after_entry, reopen, scope::assess, summary, trace,
};
use milkdrift_capability_host::{
    AdapterExecutionContext, InvocationDataAccess, MaterializationLimits,
};
use milkdrift_model::ModelResponseDocument;
use milkdrift_persistence::WorkflowStore;
use milkdrift_runtime::{ModelAdmissionStatus, TaskSelection};

#[test]
fn a_probe_already_running_at_enrollment_is_also_an_attempt() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let probe = measurement()?;
    let request = serde_json::from_value(json!({
        "title":"Measure latency", "finish_when_settled":false,
        "tasks":[{"alias":"active", "definition":probe}]
    }))?;
    let id = fixture
        .control
        .create(&actor()?, "review", request)?
        .workflow;
    let dispatch = fixture.runtime.tick(1)?.pop().ok_or("missing trace")?;
    let evidence = TaskId::new(dispatch.node().as_str())?;
    let control = fixture.control.clone();
    let workflow = id.clone();
    let enrollment = Review::enroll(vec![evidence.clone()]);
    *fixture
        .executor
        .after_entry
        .lock()
        .map_err(|_| "fixture callback")? = Some(Box::new(move || {
        guide(&control, &workflow, "enroll", enrollment)
            .map_err(|e| super::ExecutorError::BoundaryAfterEntry(e.to_string()))
    }));
    fixture.respond(dispatch, "Timing", None)?;
    guide(
        &fixture.control,
        &id,
        "delegate",
        assess("objective", &evidence),
    )?;
    let check = Review { id, evidence };
    refuse_after_redirect(&check, fixture, root.path(), probe, 2)
}

#[test]
fn a_carried_probe_that_enters_after_enrollment_cannot_repeat_after_redirect() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let mut probe = measurement()?;
    probe.inputs.insert(
        "sample".into(),
        super::TaskInputBinding::Inline {
            value: TaskInputValue::Text {
                text: "Measure request 17".into(),
            },
        },
    );
    let check = Review::prepare_with(&fixture, 5, 4, Default::default(), Some(probe.clone()))?;
    let dispatch = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("missing carried probe")?;
    let id = TaskId::new(dispatch.node().as_str())?;
    fixture.respond(dispatch, "Timing", None)?;
    let before = check.row(&fixture)?;
    let measured = before.tasks.get(&id).ok_or("missing measurement")?;
    assert_eq!(measured.definition, probe);
    assert!(measured.frozen.as_ref().is_some_and(|s| s.entered));
    refuse_after_redirect(&check, fixture, root.path(), probe, 3)
}

fn refuse_after_redirect(
    check: &Review,
    fixture: Fixture,
    root: &std::path::Path,
    probe: super::TaskDefinition,
    invocations: u64,
) -> TestResult {
    guide(
        &fixture.control,
        &check.id,
        "redirect",
        WorkflowDecision::Redirect {
            objective: "Investigate the client".into(),
            reason: "Separate setup time".into(),
            dissent: Some(check.evidence.clone()),
            carry: vec![],
        },
    )?;
    drop(fixture);
    let fixture = reopen(root)?;
    let dispatch = check.launch(&fixture)?;
    let proposal = check.proposal(
        &fixture,
        &dispatch,
        "investigate",
        vec![TaskChange::Add {
            alias: TaskId::new("renamed")?,
            definition: probe,
        }],
    )?;
    fixture.respond(dispatch, "Measure again", Some(proposal))?;
    fixture.process()?;
    let policy = check.policy(&fixture)?;
    let refused = policy.decisions.front().ok_or("missing decision")?;
    assert_eq!(refused.disposition, "refused", "{refused:?}");
    assert!(refused.tasks.is_empty() && refused.reason.contains("already tried"));
    assert!(fixture.runtime.tick(1)?.is_empty());
    assert_eq!(
        check.row(&fixture)?.committed_allowance.invocations,
        Some(invocations)
    );
    Ok(())
}

#[test]
fn settlement_before_redirect_cannot_erase_an_entered_manual_probe() -> TestResult {
    manual_probe(true)
}

#[test]
fn withdrawing_review_before_redirect_cannot_erase_an_entered_manual_probe() -> TestResult {
    manual_probe(false)
}

fn manual_probe(settle_first: bool) -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    guide(
        &fixture.control,
        &check.id,
        "withdraw",
        WorkflowDecision::DisableAssessment {
            check: "objective".into(),
            reason: "I will measure this myself".into(),
        },
    )?;
    let batch = TaskBatch {
        expected_generation: check.row(&fixture)?.generation,
        changes: vec![trace("manual")?],
    };
    let receipt = fixture
        .control
        .edit(&actor()?, "direct", &check.id, batch.clone())?;
    let dispatch = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("missing measurement")?;
    let measured = TaskId::new(dispatch.node().as_str())?;
    if !settle_first {
        redirect_after_entry(&check, &fixture)?;
    }
    fixture.respond(dispatch, "Timing includes setup", None)?;
    if settle_first {
        guide(
            &fixture.control,
            &check.id,
            "redirect",
            WorkflowDecision::Redirect {
                objective: "Measure browser refresh time independently".into(),
                reason: "The comparison included first-use latency".into(),
                dissent: Some(check.evidence.clone()),
                carry: vec![],
            },
        )?;
    }
    drop(fixture);
    let fixture = reopen(root.path())?;
    assert_eq!(
        fixture
            .control
            .edit(&actor()?, "direct", &check.id, batch)?,
        receipt
    );
    guide(
        &fixture.control,
        &check.id,
        "reauthorize",
        assess("objective", &check.evidence),
    )?;
    let dispatch = check.launch(&fixture)?;
    let source = TaskId::new(dispatch.node().as_str())?;
    let proposal = check.proposal(&fixture, &dispatch, "investigate", vec![trace("repeat")?])?;
    fixture.respond(dispatch, "Measure again", Some(proposal))?;
    let before = check.row(&fixture)?;
    fixture.process()?;
    let policy = check.policy(&fixture)?;
    let decision = policy.decisions.front().ok_or("missing decision")?;
    assert_eq!(decision.disposition, "refused", "{decision:?}");
    assert!(decision.reason.contains("already tried"), "{decision:?}");
    assert!(decision.tasks.is_empty());
    assert_eq!((policy.rounds, policy.streak), (1, 1));
    let after = check.row(&fixture)?;
    let admission = after.admissions.get(&source).ok_or("missing refusal")?;
    assert!(admission.aliases.is_empty());
    assert_eq!(admission.status, ModelAdmissionStatus::Dismissed);
    assert_eq!(after.admitted_tasks, 3);
    assert_eq!(after.admitted_model_batches, 0);
    assert_eq!(after.committed_allowance, before.committed_allowance);
    let original = after.tasks.get(&measured).ok_or("lost measurement")?;
    assert!(original.frozen.as_ref().is_some_and(|s| s.entered));
    assert_eq!(original.state, TaskState::Completed);
    let page = fixture
        .runtime
        .task_window(
            &check.id,
            TaskSelection::Page {
                after: None,
                limit: 1,
            },
        )?
        .ok_or("missing page")?;
    assert!(page.next.is_some() && !page.tasks.contains_key(&measured));
    assert_eq!(page.assessment.get("objective"), Some(&policy));
    assert!(fixture.runtime.tick(4)?.is_empty());
    let owner = actor()?;
    let key = format!("decline:{}:{}", check.id, source);
    let refusal = fixture
        .store
        .workflow_receipt(owner.actor().as_str(), &key)?
        .ok_or("missing refusal receipt")?;
    drop(fixture);
    let fixture = reopen(root.path())?;
    fixture.process()?;
    assert_eq!(
        fixture
            .store
            .workflow_receipt(owner.actor().as_str(), &key)?,
        Some(refusal)
    );
    assert_eq!(check.row(&fixture)?, after);
    Ok(())
}

#[derive(Clone, Copy)]
enum Blocker {
    Failed,
    Omitted,
}

fn block_reader(
    check: &Review,
    fixture: &Fixture,
    blocker: Blocker,
) -> TestResult<(TaskId, TaskId, TaskId)> {
    let dispatch = check.launch(fixture)?;
    let reviewer = TaskId::new(dispatch.node().as_str())?;
    let probe = TaskId::new("probe")?;
    let reader = TaskId::new("reader")?;
    let mut definition = measurement()?;
    let mut consumer = summary(&probe)?;
    if matches!(blocker, Blocker::Omitted) {
        definition.outputs.insert(
            "trace".into(),
            serde_json::from_value(json!({
                "required":false, "max_bytes":1024
            }))?,
        );
        consumer.inputs.insert(
            "report".into(),
            super::TaskInputBinding::TaskOutput {
                task: probe.clone(),
                output: "trace".into(),
                optional: false,
            },
        );
    }
    let proposal = check.proposal(
        fixture,
        &dispatch,
        "investigate",
        vec![
            TaskChange::Add {
                alias: probe,
                definition,
            },
            TaskChange::Add {
                alias: reader.clone(),
                definition: consumer,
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
    match blocker {
        Blocker::Failed => fixture.respond(measurement, &"x".repeat(2048), None)?,
        Blocker::Omitted => fixture.respond(measurement, "No trace available", None)?,
    }
    assert!(fixture.runtime.tick(2)?.is_empty());
    let before = check.row(fixture)?;
    let producer = before.tasks.get(&original).ok_or("missing probe")?;
    match blocker {
        Blocker::Failed => assert_eq!(producer.state, TaskState::Failed),
        Blocker::Omitted => {
            assert_eq!(producer.state, TaskState::Completed);
            assert!(
                !producer
                    .effective_result()
                    .ok_or("missing result")?
                    .outputs
                    .contains_key("trace")
            );
        }
    }
    assert!(producer.frozen.as_ref().is_some_and(|s| s.entered));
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
    Ok((reviewer, original, queued.clone()))
}

#[test]
fn a_blocked_reader_can_select_an_existing_publication_after_a_failure() -> TestResult {
    replace_blocked_reader(Blocker::Failed, false)
}

#[test]
fn adoption_keeps_a_reader_blocked_on_an_omitted_publication_until_revision() -> TestResult {
    replace_blocked_reader(Blocker::Omitted, false)
}

#[test]
fn raising_the_review_limit_preserves_the_unstarted_reader_after_restart() -> TestResult {
    replace_blocked_reader(Blocker::Omitted, true)
}

#[test]
fn unchanged_check_keeps_its_reader_when_the_owner_amends_approval() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::enrolled(&fixture, Default::default(), None)?;
    let (verifier, dispatch) = super::scope::freeze_verifier(&fixture, &check)?;
    // Both the verifier and the replacement reader use the first report.
    // Fail preparation so the verifier hasn't already tried that operation.
    *fixture
        .executor
        .response
        .lock()
        .map_err(|_| "fixture lock")? = None;
    fixture.runtime.execute(dispatch)?;
    let approve = |owner_approval| WorkflowDecision::Amend {
        reason: "Choose who can approve the verdict".into(),
        checks: vec![milkdrift_blueprint::ProtectedCheck {
            name: "objective".into(),
            verifier: verifier.clone(),
            output: "verdict".into(),
            positive: "pass".into(),
            owner_approval,
        }],
    };
    guide(&fixture.control, &check.id, "protect", approve(true))?;
    guide(
        &fixture.control,
        &check.id,
        "delegate",
        super::grants::limited("objective", &check.evidence, 1),
    )?;
    let (_, producer, reader) = block_reader(&check, &fixture, Blocker::Omitted)?;
    let before = check.row(&fixture)?;
    guide(&fixture.control, &check.id, "approval", approve(false))?;
    drop(fixture);
    let fixture = reopen(root.path())?;
    fixture.process()?;
    let policy = check.policy(&fixture)?;
    assert_eq!(
        policy.status(),
        milkdrift_runtime::AssessmentStatus::Waiting
    );
    assert_eq!((policy.rounds, policy.streak), (1, 1));
    assert_eq!(check.row(&fixture)?.admitted_tasks, before.admitted_tasks);
    let sources = vec![check.evidence.clone(), producer.clone()];
    extend_review(&check, &fixture, sources.clone())?;
    propose_revision(&check, &fixture, &reader, 1, &sources)?;
    fixture.process()?;
    let policy = check.policy(&fixture)?;
    let decision = policy.decisions.front().ok_or("lost revision")?;
    assert_eq!(decision.disposition, "investigate", "{decision:?}");
    assert_eq!(decision.tasks.as_slice(), std::slice::from_ref(&reader));
    assert_eq!((policy.rounds, policy.streak), (2, 2));
    let dispatch = fixture.runtime.tick(1)?.pop().ok_or("missing reader")?;
    assert_eq!(dispatch.node().as_str(), reader.as_str());
    fixture.respond(dispatch, "Read the original challenge", None)?;
    let after = check.row(&fixture)?;
    assert_eq!(after.tasks.get(&verifier), before.tasks.get(&verifier));
    assert_eq!(after.tasks.get(&producer), before.tasks.get(&producer));
    let revised = after.tasks.get(&reader).ok_or("reader missing")?;
    assert_eq!((revised.version, revised.state), (2, TaskState::Completed));
    fixture.verify_import(&check.id)
}

fn extend_review(check: &Review, fixture: &Fixture, sources: Vec<TaskId>) -> TestResult {
    guide(
        &fixture.control,
        &check.id,
        "extend",
        WorkflowDecision::Assess {
            check: "objective".into(),
            reviewer: super::MODEL.into(),
            sources,
            round_limit: 5,
            stall_limit: 4,
            reason: "Review the omitted report and revise the reader".into(),
        },
    )
}

#[test]
fn ongoing_assessment_keeps_dissent_when_extending_the_grant() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let challenge = super::scope::add(&fixture, &check, "counterexample", measurement()?)?;
    let dispatch = fixture.runtime.tick(1)?.pop().ok_or("missing dissent")?;
    assert_eq!(dispatch.node().as_str(), challenge.as_str());
    fixture.respond(dispatch, "Client setup explains most of the delay", None)?;
    guide(
        &fixture.control,
        &check.id,
        "redirect",
        WorkflowDecision::Redirect {
            objective: "Investigate the client".into(),
            reason: "Separate setup time".into(),
            dissent: Some(challenge.clone()),
            carry: vec![check.evidence.clone()],
        },
    )?;
    for phase in ["redirect", "grant"] {
        if phase == "grant" {
            extend_review(&check, &fixture, vec![check.evidence.clone()])?;
        }
        let request = fixture
            .runtime
            .next_assessment(&check.id)?
            .ok_or("missing review")?;
        let [TaskChange::Add { definition, .. }] = request.batch.changes.as_slice() else {
            return Err("expected one assessment".into());
        };
        assert!(
            super::grants::observation(&definition.instructions, &challenge)?.is_some(),
            "{phase} dropped dissent"
        );
        assert!(definition.inputs.values().any(|binding| matches!(binding, super::TaskInputBinding::TaskOutput { task, .. } if task == &challenge)), "{phase} dropped the dissent publication");
    }
    Ok(())
}

fn propose_revision(
    check: &Review,
    fixture: &Fixture,
    reader: &TaskId,
    expected_version: u64,
    evidence: &[TaskId],
) -> TestResult<TaskId> {
    let dispatch = check.launch(fixture)?;
    let reviewer = TaskId::new(dispatch.node().as_str())?;
    let mut proposal = check.proposal(
        fixture,
        &dispatch,
        "investigate",
        vec![TaskChange::Revise {
            task: reader.clone(),
            expected_version,
            definition: summary(evidence.first().ok_or("missing source")?)?,
        }],
    )?;
    *proposal.get_mut("evidence").ok_or("missing citations")? = json!(evidence);
    fixture.respond(
        dispatch,
        "Use the earlier successful source",
        Some(proposal),
    )?;
    Ok(reviewer)
}

#[test]
fn extending_a_review_replaces_the_pending_reply_but_keeps_the_reader_version_guard() -> TestResult
{
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 2, 2)?;
    let (_, producer, reader) = block_reader(&check, &fixture, Blocker::Omitted)?;
    let sources = vec![check.evidence.clone(), producer];
    let old = propose_revision(&check, &fixture, &reader, 1, &sources)?;
    let before = check.row(&fixture)?;
    extend_review(&check, &fixture, sources.clone())?;
    drop(fixture);
    let fixture = reopen(root.path())?;
    let current = propose_revision(&check, &fixture, &reader, 2, &sources)?;
    fixture.process()?;
    let policy = check.policy(&fixture)?;
    let mut decisions = policy.decisions.iter();
    let stale = decisions.next().ok_or("lost version refusal")?;
    assert_eq!(stale.source, current);
    assert_eq!(stale.disposition, "refused");
    assert!(stale.reason.contains("version changed"), "{stale:?}");
    let conflict = decisions.next().ok_or("lost superseded reply")?;
    assert_eq!(conflict.source, old);
    assert_eq!(conflict.disposition, "conflict");
    assert_eq!((policy.rounds, policy.streak), (3, 2));
    let after = check.row(&fixture)?;
    assert_eq!(after.tasks.get(&reader), before.tasks.get(&reader));
    assert_eq!(after.admitted_model_batches, 1);
    assert!(fixture.runtime.tick(2)?.is_empty());
    Ok(())
}

#[test]
fn owner_replacement_with_an_active_grant_invalidates_the_reply_and_ends_revision_rights()
-> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let (_, producer, reader) = block_reader(&check, &fixture, Blocker::Omitted)?;
    let sources = vec![check.evidence.clone(), producer];
    let old = propose_revision(&check, &fixture, &reader, 1, &sources)?;
    let mut definition = check
        .row(&fixture)?
        .tasks
        .get(&reader)
        .ok_or("lost reader")?
        .definition
        .clone();
    definition.instructions = "Follow the owner's revised procedure".into();
    check.edit(
        &fixture,
        "replace",
        TaskChange::Revise {
            task: reader.clone(),
            expected_version: 1,
            definition,
        },
    )?;
    let saved = check.row(&fixture)?;
    drop(fixture);
    let fixture = reopen(root.path())?;
    let current = propose_revision(&check, &fixture, &reader, 2, &sources)?;
    fixture.process()?;
    let policy = check.policy(&fixture)?;
    let mut decisions = policy.decisions.iter();
    let denied = decisions.next().ok_or("lost refusal")?;
    assert_eq!(denied.source, current);
    assert_eq!(denied.disposition, "refused", "{denied:?}");
    assert!(denied.reason.contains("observed future"), "{denied:?}");
    let superseded = decisions.next().ok_or("lost stale reply")?;
    assert_eq!(superseded.source, old);
    assert_eq!(superseded.disposition, "conflict");
    let after = check.row(&fixture)?;
    assert_eq!(after.tasks.get(&reader), saved.tasks.get(&reader));
    assert_eq!((policy.rounds, after.admitted_model_batches), (3, 1));
    assert!(fixture.runtime.tick(2)?.is_empty());
    fixture.verify_import(&check.id)
}

#[test]
fn owner_replacement_publishes_to_the_reviewer_only_when_selected_as_evidence() -> TestResult {
    enum Grant {
        Original,
        Extended,
        SelectedBefore,
        SelectedAfter,
    }
    for grant in [
        Grant::Original,
        Grant::Extended,
        Grant::SelectedBefore,
        Grant::SelectedAfter,
    ] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::prepare(&fixture, 5, 4)?;
        let (_, producer, reader) = block_reader(&check, &fixture, Blocker::Omitted)?;
        let selected = matches!(grant, Grant::SelectedBefore | Grant::SelectedAfter);
        let mut sources = vec![check.evidence.clone(), producer];
        if selected {
            sources.push(reader.clone());
        }
        if matches!(grant, Grant::SelectedBefore) {
            extend_review(&check, &fixture, sources.clone())?;
        }
        check.edit(
            &fixture,
            "replace",
            TaskChange::Revise {
                task: reader.clone(),
                expected_version: 1,
                definition: measurement()?,
            },
        )?;
        if matches!(grant, Grant::Extended | Grant::SelectedAfter) {
            extend_review(&check, &fixture, sources)?;
        }
        let direct = fixture.runtime.tick(1)?.pop().ok_or("missing owner task")?;
        assert_eq!(direct.node().as_str(), reader.as_str());
        fixture.respond(direct, "Owner measurement", None)?;
        drop(fixture);
        let fixture = reopen(root.path())?;
        let dispatch = check.launch(&fixture)?;
        let row = check.row(&fixture)?;
        let review = row
            .tasks
            .get(&TaskId::new(dispatch.node().as_str())?)
            .and_then(|task| task.frozen.as_ref())
            .ok_or("missing reviewer start")?;
        let observation = super::grants::observation(&review.definition.instructions, &reader)?;
        assert_eq!(observation.is_some(), selected);
        if let Some(answer) = observation {
            assert_eq!(answer.get("model_tools"), Some(&json!([])));
        }
        let published = row
            .tasks
            .get(&reader)
            .and_then(|task| task.effective_result())
            .and_then(|result| result.outputs.get("model_response"))
            .ok_or("missing owner's published answer")?;
        let included = review.inputs.values().any(|value|
            matches!(value, TaskInputValue::Artifact { reference } if reference == published)
        );
        assert_eq!(included, selected);
        let ask = check.proposal(&fixture, &dispatch, "ask", vec![])?;
        fixture.respond(dispatch, "Which evidence?", Some(ask))?;
        fixture.process()?;
        fixture.verify_import(&check.id)?;
    }
    Ok(())
}

#[test]
fn earlier_implicit_revision_waits_before_launch_entry_or_acceptance_until_reselected() -> TestResult
{
    for phase in ["due", "frozen", "answered"] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::prepare(&fixture, 5, 4)?;
        let (_, producer, reader) = block_reader(&check, &fixture, Blocker::Omitted)?;
        let sources = vec![check.evidence.clone(), producer];
        propose_revision(&check, &fixture, &reader, 1, &sources)?;
        fixture.process()?;
        let revised = fixture
            .runtime
            .tick(1)?
            .pop()
            .ok_or("missing revised reader")?;
        assert_eq!(revised.node().as_str(), reader.as_str());
        fixture.respond(revised, "Revised summary", None)?;
        let mut dispatch = None;
        if phase != "due" {
            let review = check.launch(&fixture)?;
            let source = TaskId::new(review.node().as_str())?;
            let row = check.row(&fixture)?;
            let definition = &row.tasks.get(&source).ok_or("missing reviewer")?.definition;
            let observed = super::grants::observation(&definition.instructions, &reader)?
                .ok_or("the authorized revision disappeared")?;
            assert_eq!(observed.get("version"), Some(&json!(2)));
            if phase == "answered" {
                let proposal = check.proposal(&fixture, &review, "ask", vec![])?;
                fixture.respond(review, "Review this summary?", Some(proposal))?;
            } else {
                dispatch = Some(review);
            }
        }
        let before = check.row(&fixture)?;
        replace_observation_stamp(&fixture, &check, &reader, false)?;
        if let Some(review) = dispatch {
            fixture.runtime.execute(review)?;
        }
        drop(fixture);
        let fixture = reopen(root.path())?;
        fixture.process()?;
        let parked = check.policy(&fixture)?;
        assert!(parked.reason.contains("commissioned"), "{parked:?}");
        assert_eq!(parked.rounds, if phase == "due" { 2 } else { 3 });
        if phase == "answered" {
            assert_eq!(
                parked.decisions.front().map(|d| d.disposition.as_str()),
                Some("conflict")
            );
        }
        let after = check.row(&fixture)?;
        assert_eq!(after.committed_allowance, before.committed_allowance);
        assert_eq!(after.admitted_model_batches, 2);
        assert!(fixture.runtime.tick(2)?.is_empty());
        extend_review(
            &check,
            &fixture,
            vec![check.evidence.clone(), reader.clone()],
        )?;
        let review = check.launch(&fixture)?;
        let ask = check.proposal(&fixture, &review, "ask", vec![])?;
        fixture.respond(review, "Use that summary?", Some(ask))?;
        fixture.process()?;
        fixture.verify_import(&check.id)?;
    }
    Ok(())
}

#[test]
fn a_queued_reservation_alone_cannot_give_a_reviewer_a_revised_plan() -> TestResult {
    for proof in ["current", "earlier", "malformed"] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::prepare(&fixture, 5, 4)?;
        let (_, producer, reader) = block_reader(&check, &fixture, Blocker::Omitted)?;
        let sources = vec![check.evidence.clone(), producer];
        propose_revision(&check, &fixture, &reader, 1, &sources)?;
        fixture.process()?;
        if proof != "current" {
            replace_observation_stamp(&fixture, &check, &reader, proof == "malformed")?;
        }
        drop(fixture);
        let fixture = reopen(root.path())?;
        let before = check.row(&fixture)?;
        let queued = before.tasks.get(&reader).ok_or("lost revision")?;
        assert_eq!((queued.version, queued.state), (2, TaskState::Queued));
        assert!(queued.frozen.is_none());
        extend_review(&check, &fixture, sources)?;
        let request = fixture
            .runtime
            .next_assessment(&check.id)?
            .ok_or("missing review")?;
        let [TaskChange::Add { definition, .. }] = request.batch.changes.as_slice() else {
            return Err("expected one assessment".into());
        };
        let observed = super::grants::observation(&definition.instructions, &reader)?;
        assert_eq!(observed.is_some(), proof == "current", "{proof}");
        assert_eq!(check.row(&fixture)?.tasks.get(&reader), Some(queued));
        fixture.verify_import(&check.id)?;
    }
    Ok(())
}

// Keep the original task rows, frozen starts and responses. Earlier
// writers saved only the observation digest for a revised definition.
fn replace_observation_stamp(
    fixture: &Fixture,
    check: &Review,
    reader: &TaskId,
    malformed: bool,
) -> TestResult {
    let mut snapshot = fixture
        .store
        .workflow(&check.id)?
        .ok_or("missing workflow")?;
    let stamp = snapshot
        .document
        .pointer_mut("/assessment/objective/observed")
        .and_then(|map| map.get_mut(reader.as_str()))
        .and_then(|observation| observation.get_mut("stamp"))
        .ok_or("missing reader observation")?;
    let earlier = stamp
        .as_str()
        .and_then(|s| s.strip_prefix("commissioned:"))
        .ok_or("missing proof of the revision")?;
    *stamp = if malformed {
        "commissioned:wrong"
    } else {
        earlier
    }
    .into();
    let generation = snapshot.generation;
    snapshot.generation = generation.checked_add(1).ok_or("generation overflow")?;
    *snapshot
        .document
        .get_mut("generation")
        .ok_or("missing generation")? = snapshot.generation.into();
    fixture
        .store
        .commit_workflow(milkdrift_persistence::WorkflowCommit {
            project_id: None,
            project_guard: None,
            method_activation: None,
            expected_generation: Some(generation),
            snapshot,
            task_rows: Default::default(),
            input_bindings: vec![],
            command: None,
            lineage_changes: Default::default(),
        })?;
    fixture.verify_import(&check.id)
}

#[test]
fn a_new_grant_cannot_recover_withdrawn_or_superseded_work() -> TestResult {
    enum Change {
        Disable,
        Redirect,
        ReplaceRequirement,
        Replace,
        DropEvidence,
        OmitProducer,
        SelectReader,
    }
    for change in [
        Change::Disable,
        Change::Redirect,
        Change::ReplaceRequirement,
        Change::Replace,
        Change::DropEvidence,
        Change::OmitProducer,
        Change::SelectReader,
    ] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::prepare(&fixture, 1, 1)?;
        let (_, producer, reader) = block_reader(&check, &fixture, Blocker::Omitted)?;
        let mut sources = vec![check.evidence.clone(), producer.clone()];
        match change {
            Change::Disable => guide(
                &fixture.control,
                &check.id,
                "withdraw",
                WorkflowDecision::DisableAssessment {
                    check: "objective".into(),
                    reason: "Withdraw permission for the earlier reader".into(),
                },
            )?,
            Change::Redirect => guide(
                &fixture.control,
                &check.id,
                "redirect",
                WorkflowDecision::Redirect {
                    objective: "Explain the delay".into(),
                    reason: "Keep both results but set the unfinished reader aside".into(),
                    dissent: None,
                    carry: sources.clone(),
                },
            )?,
            Change::ReplaceRequirement => {
                let (verifier, dispatch) = super::scope::freeze_verifier(&fixture, &check)?;
                fixture.respond(dispatch, "No verdict yet", None)?;
                guide(
                    &fixture.control,
                    &check.id,
                    "change",
                    WorkflowDecision::Amend {
                        reason: "Reuse the label for a verifier".into(),
                        checks: vec![milkdrift_blueprint::ProtectedCheck {
                            name: "objective".into(),
                            verifier,
                            output: "verdict".into(),
                            positive: "pass".into(),
                            owner_approval: true,
                        }],
                    },
                )?;
            }
            Change::Replace => {
                let mut definition = check
                    .row(&fixture)?
                    .tasks
                    .get(&reader)
                    .ok_or("lost reader")?
                    .definition
                    .clone();
                definition.title = "Owner's replacement".into();
                check.edit(
                    &fixture,
                    "replace",
                    TaskChange::Revise {
                        task: reader.clone(),
                        expected_version: 1,
                        definition,
                    },
                )?;
            }
            Change::DropEvidence => sources = vec![producer],
            Change::OmitProducer => sources = vec![check.evidence.clone()],
            Change::SelectReader => sources.push(reader.clone()),
        }
        let before = check.row(&fixture)?;
        let previous = before.tasks.get(&reader).ok_or("missing reader")?;
        extend_review(&check, &fixture, sources.clone())?;
        if matches!(change, Change::SelectReader) {
            fixture.process()?;
            let policy = check.policy(&fixture)?;
            assert_eq!(
                policy.status(),
                milkdrift_runtime::AssessmentStatus::Waiting
            );
            assert!(policy.reason.contains("settle"), "{policy:?}");
            assert_eq!(policy.rounds, 1);
        } else {
            propose_revision(&check, &fixture, &reader, previous.version, &sources)?;
            fixture.process()?;
            let policy = check.policy(&fixture)?;
            let decision = policy.decisions.front().ok_or("missing decision")?;
            assert_eq!(decision.disposition, "refused", "{decision:?}");
            assert!(decision.reason.contains("observed future"), "{decision:?}");
        }
        let after = check.row(&fixture)?;
        assert_eq!(after.tasks.get(&reader), Some(previous));
        assert_eq!(after.admitted_model_batches, 1);
        assert!(fixture.runtime.tick(2)?.is_empty());
    }
    Ok(())
}

#[test]
fn extending_a_full_review_refuses_an_extra_source_without_dropping_plans() -> TestResult {
    use milkdrift_persistence::review::MAX_OBSERVED;

    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 1, 1)?;
    let dispatch = check.launch(&fixture)?;
    let mut changes = Vec::new();
    for index in 1..MAX_OBSERVED {
        let mut definition = measurement()?;
        definition.inputs.insert(
            "sample".into(),
            super::TaskInputBinding::Inline {
                value: TaskInputValue::Text {
                    text: format!("sample {index}"),
                },
            },
        );
        changes.push(TaskChange::Add {
            alias: TaskId::new(format!("sample{index}"))?,
            definition,
        });
    }
    let proposal = check.proposal(&fixture, &dispatch, "investigate", changes)?;
    fixture.respond(dispatch, "Measure each sample", Some(proposal))?;
    fixture.process()?;
    let policy = check.policy(&fixture)?;
    let admitted = policy.decisions.front().ok_or("lost plans")?;
    assert_eq!(admitted.tasks.len() + 1, MAX_OBSERVED, "{admitted:?}");
    let extra = super::scope::add(&fixture, &check, "extra", measurement()?)?;
    let before = check.row(&fixture)?;
    let mut grant = assess("objective", &check.evidence);
    if let WorkflowDecision::Assess { sources, .. } = &mut grant {
        sources.push(extra);
    }
    let refusal = fixture
        .control
        .preview_direction(&actor()?, &check.id, before.generation, &grant)
        .err()
        .ok_or("oversized scope was allowed")?;
    assert!(
        refusal.to_string().contains("narrow the assessment"),
        "{refusal}"
    );
    assert_eq!(check.row(&fixture)?, before);
    extend_review(&check, &fixture, vec![check.evidence.clone()])?;
    assert_eq!(check.policy(&fixture)?.decisions, policy.decisions);
    fixture.verify_import(&check.id)
}

fn replace_blocked_reader(blocker: Blocker, extend: bool) -> TestResult {
    for point in [
        FaultPoint::BeforeCommandCommit,
        FaultPoint::AfterCommandCommit,
    ] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = if extend {
            Review::prepare(&fixture, 1, 1)?
        } else {
            Review::prepare(&fixture, 5, 4)?
        };
        let (reviewer, original, queued) = block_reader(&check, &fixture, blocker)?;
        let before = check.row(&fixture)?;
        // Physical 48 recorded the accepted edits and starts without
        // the workflow-wide comparison. Rebuild it on the stopped view.
        let mut snapshot = fixture
            .store
            .workflow(&check.id)?
            .ok_or("missing snapshot")?;
        snapshot
            .document
            .pointer_mut("/assessment/objective")
            .and_then(serde_json::Value::as_object_mut)
            .ok_or("missing grant")?
            .remove("requirement")
            .ok_or("missing criterion")?;
        let expected = snapshot
            .document
            .as_object_mut()
            .ok_or("workflow")?
            .remove("operations")
            .ok_or("operations")?;
        let rebuilt =
            super::WorkflowRecord::upgrade_work_index(fixture.store.as_ref(), snapshot, 48)?;
        assert_eq!(
            rebuilt
                .operations
                .as_ref()
                .and_then(|op| op.get("reserved")),
            Some(expected.get("reserved").ok_or("lost reader reservation")?)
        );
        let previous = before.tasks.get(&queued).ok_or("missing reader")?;
        let sources = vec![check.evidence.clone(), original.clone()];
        let fixture = if extend {
            let policy = check.policy(&fixture)?;
            assert_eq!(
                policy.status(),
                milkdrift_runtime::AssessmentStatus::Waiting
            );
            drop(fixture);
            let fixture = reopen(root.path())?;
            extend_review(&check, &fixture, sources.clone())?;
            let renewed = check.policy(&fixture)?;
            assert_eq!(renewed.decisions, policy.decisions);
            assert_eq!((renewed.rounds, renewed.streak), (1, 1));
            fixture
        } else {
            fixture
        };
        propose_revision(&check, &fixture, &queued, previous.version, &sources)?;
        let pending = check.row(&fixture)?;
        *fixture.faults.0.lock().map_err(|_| "fault lock")? = Some((point, false));
        assert!(fixture.process().is_err());
        if point == FaultPoint::BeforeCommandCommit {
            assert_eq!(check.row(&fixture)?, pending);
        }
        drop(fixture);
        let fixture = reopen(root.path())?;
        fixture.process()?;
        let policy = check.policy(&fixture)?;
        let decision = policy.decisions.front().ok_or("missing decision")?;
        assert_eq!(decision.disposition, "investigate", "{decision:?}");
        assert_eq!(decision.tasks.as_slice(), std::slice::from_ref(&queued));
        assert_eq!(
            (policy.rounds, policy.streak, policy.decisions.len()),
            (2, 2, 2)
        );
        let dispatch = fixture
            .runtime
            .tick(1)?
            .pop()
            .ok_or("missing revised reader")?;
        assert_eq!(dispatch.node().as_str(), queued.as_str());
        fixture.respond(dispatch, "Read the original challenge", None)?;
        let after = check.row(&fixture)?;
        let revised = after.tasks.get(&queued).ok_or("lost reader")?;
        assert_eq!(revised.version, 2);
        assert_eq!(
            revised.previous_definitions.as_slice(),
            std::slice::from_ref(&previous.definition)
        );
        assert_eq!(revised.state, TaskState::Completed);
        let start = revised.frozen.as_ref().ok_or("reader not frozen")?;
        let publication = before
            .tasks
            .get(&check.evidence)
            .and_then(|t| t.effective_result())
            .and_then(|r| r.outputs.get("model_response"))
            .ok_or("missing publication")?;
        assert!(start.entered);
        assert_eq!(
            start.inputs.get("report"),
            Some(&TaskInputValue::Artifact {
                reference: publication.clone()
            })
        );
        verify_frozen_report(&fixture, &start.dispatch, publication)?;
        assert_eq!(after.tasks.get(&original), before.tasks.get(&original));
        assert_eq!(
            after.admissions.get(&reviewer),
            before.admissions.get(&reviewer)
        );
        assert_eq!((after.admitted_tasks, after.admitted_model_batches), (5, 2));
    }
    Ok(())
}

// Read the input the adapter received. The reader's controlled reply alone
// cannot establish which bytes reached its invocation after restart.
fn verify_frozen_report(
    fixture: &Fixture,
    dispatch: &super::ExecutionDispatch,
    publication: &milkdrift_capability::ArtifactReference,
) -> TestResult {
    let report = dispatch
        .request()
        .inputs()
        .iter()
        .find(|input| input.name() == "report")
        .ok_or("revised invocation lacks the report")?;
    let context = AdapterExecutionContext::from_dispatch(dispatch)?;
    let data = &fixture.executor.data;
    assert_eq!(
        data.resolve_artifact_reference(&context, report)?,
        *publication
    );
    let bytes = data.read_input_bytes(
        &context,
        report,
        MaterializationLimits {
            max_files: 1,
            max_file_bytes: 262_144,
            max_total_bytes: 262_144,
            max_path_bytes: 4096,
            max_directory_depth: 8,
            chunk_bytes: 262_144,
        },
    )?;
    assert_eq!(
        ModelResponseDocument::from_json(&bytes)?.body().text(),
        "The slow path includes client setup"
    );
    Ok(())
}

#[test]
fn an_entry_after_the_recommendation_is_checked_at_admission_and_at_final_entry() -> TestResult {
    for enter_before_acceptance in [true, false] {
        let root = tempfile::tempdir()?;
        // The unresolved attempt keeps an open clock. Hold time fixed so
        // we can compare the entire task, including its accounting watermark.
        let clock = super::Arc::new(milkdrift_runtime::ManualClock::new(1_000));
        let open = |instance| {
            Fixture::with_instance(
                root.path(),
                clock.clone(),
                super::RedbStoreConfig::new(root.path())
                    .with_clock(super::Arc::new(super::scope::StoreTime(clock.clone()))),
                instance,
            )
        };
        let fixture = open("manual")?;
        let check = Review::prepare(&fixture, 5, 4)?;
        check.edit(&fixture, "direct", trace("manual")?)?;
        let manual = fixture
            .runtime
            .tick(1)?
            .pop()
            .ok_or("missing owner measurement")?;
        let owner_task = TaskId::new(manual.node().as_str())?;
        let dispatch = check.launch(&fixture)?;
        let proposal = check.proposal(&fixture, &dispatch, "investigate", vec![trace("probe")?])?;
        fixture.respond(dispatch, "Measure", Some(proposal))?;
        let frozen = if enter_before_acceptance {
            None
        } else {
            fixture.process()?;
            Some(
                fixture
                    .runtime
                    .tick(1)?
                    .pop()
                    .ok_or("missing automatic measurement")?,
            )
        };
        // Lose all observations after durable intent. Recovery still has
        // to prevent another automatic attempt on this same evidence.
        *fixture
            .executor
            .after_entry
            .lock()
            .map_err(|_| "fixture callback")? = Some(Box::new(|| {
            Err(super::ExecutorError::BoundaryAfterEntry(
                "connection lost".into(),
            ))
        }));
        fixture.respond(manual, "Unobserved", None)?;
        let before = check.row(&fixture)?;
        let measured = before.tasks.get(&owner_task).ok_or("missing measurement")?;
        assert_eq!(measured.state, TaskState::Uncertain);
        assert!(
            measured
                .frozen
                .as_ref()
                .is_some_and(|s| s.entered && s.reports.is_empty())
        );
        drop(fixture);
        let fixture = open("recovered")?;
        fixture.runtime.recover()?;
        fixture.process()?;
        let policy = check.policy(&fixture)?;
        let outcome = policy.decisions.front().ok_or("missing decision")?;
        if let Some(frozen) = frozen {
            assert_eq!(outcome.disposition, "investigate");
            let resumed = fixture
                .runtime
                .tick(1)?
                .pop()
                .ok_or("missing recovered worker")?;
            assert_eq!(resumed, frozen);
            fixture.respond(resumed, "Should not enter", None)?;
            let row = check.row(&fixture)?;
            let task = row
                .tasks
                .get(outcome.tasks.first().ok_or("missing accepted task")?)
                .ok_or("missing recovered measurement")?;
            assert_eq!(task.state, TaskState::Failed);
            assert!(
                task.frozen
                    .as_ref()
                    .is_some_and(|s| !s.entered && s.reports.is_empty())
            );
            assert!(
                task.reason
                    .as_deref()
                    .is_some_and(|s| s.contains("already tried"))
            );
        } else {
            assert_eq!(outcome.disposition, "refused");
            assert!(outcome.tasks.is_empty() && outcome.reason.contains("already tried"));
        }
        let after = check.row(&fixture)?;
        assert_eq!(after.committed_allowance, before.committed_allowance);
        assert_eq!(after.committed_allowance.invocations, Some(3));
        assert_eq!(after.tasks.get(&owner_task), Some(measured));
    }
    Ok(())
}

#[test]
fn replacing_or_withdrawing_an_unentered_version_frees_only_its_claim() -> TestResult {
    for remove in [true, false] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::prepare(&fixture, 5, 4)?;
        let dispatch = check.launch(&fixture)?;
        let proposal =
            check.proposal(&fixture, &dispatch, "investigate", vec![trace("planned")?])?;
        fixture.respond(dispatch, "Plan a measurement", Some(proposal))?;
        fixture.process()?;
        let id = check
            .policy(&fixture)?
            .decisions
            .front()
            .and_then(|d| d.tasks.first())
            .cloned()
            .ok_or("missing plan")?;
        let revise = |version| -> TestResult<TaskChange> {
            Ok(TaskChange::Revise {
                task: id.clone(),
                expected_version: version,
                definition: summary(&check.evidence)?,
            })
        };
        let pause_generation = check.edit(
            &fixture,
            "pause",
            TaskChange::Wait {
                question: "Confirm the new source".into(),
            },
        )?;
        let paused = check.row(&fixture)?;
        assert!(check.edit(&fixture, "stale", revise(2)?).is_err());
        assert_eq!(check.row(&fixture)?, paused);
        let change = if remove {
            TaskChange::Remove {
                task: id.clone(),
                expected_version: 1,
            }
        } else {
            revise(1)?
        };
        check.edit(&fixture, "replace", change)?;
        assert!(fixture.runtime.tick(1)?.is_empty());
        check.edit(&fixture, "resume", TaskChange::Resume { pause_generation })?;
        if !remove {
            let selected = fixture
                .runtime
                .tick(1)?
                .pop()
                .ok_or("missing replacement")?;
            assert_eq!(selected.node().as_str(), id.as_str());
            assert!(check.edit(&fixture, "frozen", revise(2)?).is_err());
            fixture.respond(selected, "Read the selected report", None)?;
        }
        drop(fixture);
        let fixture = reopen(root.path())?;
        let dispatch = check.launch(&fixture)?;
        let proposal =
            check.proposal(&fixture, &dispatch, "investigate", vec![trace("restored")?])?;
        fixture.respond(dispatch, "Run the untried measurement", Some(proposal))?;
        fixture.process()?;
        let policy = check.policy(&fixture)?;
        let admitted = policy.decisions.front().ok_or("missing decision")?;
        assert_eq!(admitted.disposition, "investigate", "{admitted:?}");
        let allowed = fixture
            .runtime
            .tick(1)?
            .pop()
            .ok_or("missing measurement")?;
        assert_ne!(allowed.node().as_str(), id.as_str());
        fixture.respond(allowed, "Entered once", None)?;
        let after = check.row(&fixture)?;
        assert_eq!(
            after.committed_allowance.invocations,
            Some(if remove { 4 } else { 5 })
        );
        assert_eq!(after.admitted_model_batches, 2);
    }
    Ok(())
}

#[test]
fn a_preparation_refusal_or_pre_entry_stop_returns_the_unspent_operation() -> TestResult {
    for stop in [true, false] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::prepare(&fixture, 5, 4)?;
        let dispatch = check.launch(&fixture)?;
        let proposal =
            check.proposal(&fixture, &dispatch, "investigate", vec![trace("planned")?])?;
        fixture.respond(dispatch, "Measure", Some(proposal))?;
        fixture.process()?;
        let planned = fixture
            .runtime
            .tick(1)?
            .pop()
            .ok_or("missing measurement")?;
        let task = TaskId::new(planned.node().as_str())?;
        if stop {
            check.edit(&fixture, "cancel", TaskChange::Stop { task: task.clone() })?;
        } else {
            *fixture
                .executor
                .response
                .lock()
                .map_err(|_| "fixture response")? = None;
        }
        fixture.runtime.execute(planned)?;
        let before = check.row(&fixture)?;
        let refused = before.tasks.get(&task).ok_or("lost measurement")?;
        assert!(refused.frozen.as_ref().is_some_and(|s| !s.entered));
        assert_eq!(
            refused.state,
            if stop {
                TaskState::Stopped
            } else {
                TaskState::Failed
            }
        );
        let dispatch = check.launch(&fixture)?;
        let proposal =
            check.proposal(&fixture, &dispatch, "investigate", vec![trace("allowed")?])?;
        fixture.respond(dispatch, "Run the untried measurement", Some(proposal))?;
        fixture.process()?;
        let admitted = fixture
            .runtime
            .tick(1)?
            .pop()
            .ok_or("missing replacement")?;
        fixture.respond(admitted, "Entered once", None)?;
        assert_eq!(
            check.row(&fixture)?.committed_allowance.invocations,
            Some(4)
        );
    }
    Ok(())
}

#[test]
fn revising_to_an_entered_operation_preserves_the_unresolved_reader_across_batches() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 6, 5)?;
    let (_, failed, reader) = block_reader(&check, &fixture, Blocker::Failed)?;
    let before = check.row(&fixture)?;
    let dispatch = check.launch(&fixture)?;
    let mut proposal = check.proposal(
        &fixture,
        &dispatch,
        "investigate",
        vec![TaskChange::Revise {
            task: reader.clone(),
            expected_version: 1,
            definition: measurement()?,
        }],
    )?;
    *proposal.get_mut("evidence").ok_or("missing citations")? = json!([check.evidence, failed]);
    fixture.respond(dispatch, "Repeat the probe instead", Some(proposal))?;
    fixture.process()?;
    let policy = check.policy(&fixture)?;
    let refusal = policy.decisions.front().ok_or("missing refusal")?;
    assert_eq!(refusal.disposition, "refused");
    assert!(refusal.reason.contains("already tried"), "{refusal:?}");
    assert_eq!(
        check.row(&fixture)?.tasks.get(&reader),
        before.tasks.get(&reader)
    );
    drop(fixture);
    let fixture = reopen(root.path())?;
    check.edit(&fixture, "resume", TaskChange::Continue)?;
    let dispatch = check.launch(&fixture)?;
    let mut proposal = check.proposal(
        &fixture,
        &dispatch,
        "investigate",
        vec![TaskChange::Add {
            alias: TaskId::new("other")?,
            definition: summary(&check.evidence)?,
        }],
    )?;
    *proposal.get_mut("evidence").ok_or("missing citations")? = json!([check.evidence, failed]);
    fixture.respond(
        dispatch,
        "Add a different reader without replacing the first",
        Some(proposal),
    )?;
    fixture.process()?;
    let policy = check.policy(&fixture)?;
    let refusal = policy.decisions.front().ok_or("missing refusal")?;
    assert_eq!(refusal.disposition, "refused");
    assert!(
        refusal.reason.contains("until their inputs settle"),
        "{refusal:?}"
    );
    assert_eq!(
        check.row(&fixture)?.tasks.get(&reader),
        before.tasks.get(&reader)
    );
    assert!(fixture.runtime.tick(2)?.is_empty());
    Ok(())
}

#[test]
fn filling_operation_memory_stops_automatic_reviews_but_keeps_manual_entry() -> TestResult {
    use milkdrift_persistence::{WorkflowStore, review::MAX_WORKFLOW_OPERATIONS};
    let root = tempfile::tempdir()?;
    let open = |instance| {
        Fixture::with_grant(
            root.path(),
            super::Arc::new(super::SystemBoundaryClock),
            super::RedbStoreConfig::new(root.path()),
            instance,
            super::super::FixtureGrant {
                invocations: 300,
                ..Default::default()
            },
        )
    };
    let fixture = open("manual")?;
    let check = Review::prepare_with(
        &fixture,
        5,
        4,
        milkdrift_blueprint::WorkflowLimits {
            tasks: 300,
            ..Default::default()
        },
        None,
    )?;
    let owner = actor()?;
    let width = milkdrift_blueprint::MAX_TASK_BATCH_ACTIONS;
    for offset in (0..MAX_WORKFLOW_OPERATIONS).step_by(width) {
        let mut changes = Vec::new();
        for index in offset..(offset + width).min(MAX_WORKFLOW_OPERATIONS) {
            let mut probe = measurement()?;
            probe.inputs.insert(
                "sample".into(),
                super::TaskInputBinding::Inline {
                    value: TaskInputValue::Text {
                        text: format!("sample {index}"),
                    },
                },
            );
            changes.push(TaskChange::Add {
                alias: TaskId::new(format!("sample{index}"))?,
                definition: probe,
            });
        }
        let count = changes.len();
        let header = fixture
            .store
            .workflow_header(&check.id)?
            .ok_or("missing workflow")?;
        fixture.control.edit(
            &owner,
            &format!("direct-{offset}"),
            &check.id,
            TaskBatch {
                expected_generation: header.generation,
                changes,
            },
        )?;
        for _ in 0..count {
            let dispatch = fixture
                .runtime
                .tick(1)?
                .pop()
                .ok_or("lost a manual probe")?;
            fixture.respond(dispatch, "Measured", None)?;
        }
    }
    drop(fixture);
    let fixture = open("after-restart")?;
    fixture.runtime.recover()?;
    fixture.process()?;
    let policy = check.policy(&fixture)?;
    assert_eq!(
        policy.status(),
        milkdrift_runtime::AssessmentStatus::Waiting
    );
    assert_eq!(policy.rounds, 0);
    assert!(
        policy.reason.contains("operation memory is full"),
        "{}",
        policy.reason
    );
    check.edit(&fixture, "one-more", trace("last")?)?;
    let dispatch = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("manual work blocked")?;
    fixture.respond(dispatch, "Owner measurement", None)?;
    let after = check.row(&fixture)?;
    assert_eq!(
        after.committed_allowance.invocations,
        Some(u64::try_from(MAX_WORKFLOW_OPERATIONS)? + 2)
    );
    assert_eq!(check.policy(&fixture)?, policy);
    assert!(fixture.runtime.tick(1)?.is_empty());
    Ok(())
}
