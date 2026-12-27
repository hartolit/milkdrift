//! An old comparison can block automatic work. It cannot consume another
//! round, undo the original command, or prevent an owner from acting.
use super::{
    Fixture, Review, TestResult, WorkflowDecision, WorkflowReader, actor, guide, json, reopen,
    scope::{assess, protect},
    trace,
};
use milkdrift_persistence::{PersistenceError, WorkflowCommit, WorkflowStore};
use milkdrift_runtime::{AssessmentProposal, RuntimeError};

#[test]
fn an_unchanged_review_cannot_acquire_an_attempt_by_advancing_the_generation() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let saved = fixture.store.workflow(&check.id)?.ok_or("workflow")?;
    let usage = fixture.store.workflow_storage_usage()?;
    fixture.verify_import(&check.id)?;
    let advance = |mut snapshot: milkdrift_persistence::WorkflowSnapshot| -> TestResult {
        snapshot.generation = saved
            .generation
            .checked_add(1)
            .ok_or("generation overflow")?;
        *snapshot
            .document
            .get_mut("generation")
            .ok_or("generation")? = snapshot.generation.into();
        fixture.store.commit_workflow(WorkflowCommit {
            project_id: None,
            project_guard: None,
            method_activation: None,
            expected_generation: Some(saved.generation),
            snapshot,
            task_rows: Default::default(),
            input_bindings: vec![],
            command: None,
            lineage_changes: Default::default(),
        })?;
        Ok(())
    };
    for (evidence, malformed) in [
        (json!({"selected":"wrong"}), true),
        (json!({"settlement":"D".repeat(64)}), true),
        (json!("empty"), false),
    ] {
        let mut changed = saved.clone();
        changed.document.as_object_mut().ok_or("workflow")?.insert(
            "operations".into(),
            json!({
                "entered":[{"configuration":"a".repeat(64),"evidence":evidence}],
                "reserved":{}, "truncated":false
            }),
        );
        if malformed {
            assert!(
                super::WorkflowRecord::verify_import(fixture.store.as_ref(), changed.clone())
                    .is_err()
            );
        }
        assert!(advance(changed).is_err(), "{evidence}");
        assert_eq!(fixture.store.workflow_storage_usage()?, usage);
        assert_eq!(fixture.store.workflow(&check.id)?.as_ref(), Some(&saved));
    }
    advance(saved.clone())?;
    drop(fixture);
    let fixture = reopen(root.path())?;
    fixture.verify_import(&check.id)?;
    let dispatch = check.launch(&fixture)?;
    fixture.respond(dispatch, "No new measurement", None)?;
    fixture.process()?;
    fixture.verify_import(&check.id)
}

#[test]
fn pending_and_accepted_reviews_verify_and_only_the_exact_disposition_replays() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let dispatch = check.launch(&fixture)?;
    let proposal = check.proposal(&fixture, &dispatch, "investigate", vec![trace("probe")?])?;
    fixture.respond(dispatch, "Measure", Some(proposal.clone()))?;
    fixture.verify_import(&check.id)?;
    let pending = fixture
        .runtime
        .next_model_response(&check.id, None)?
        .ok_or("missing response")?;
    let accepted: AssessmentProposal = serde_json::from_value(proposal)?;
    fixture.process()?;
    fixture.verify_import(&check.id)?;
    let committed = check.row(&fixture)?;
    let key = committed
        .admissions
        .get(&pending.task.id)
        .and_then(|a| a.receipt_key.as_deref())
        .ok_or("missing key")?;
    let receipt = fixture
        .store
        .workflow_receipt(actor()?.actor().as_str(), key)?
        .ok_or("missing receipt")?;
    drop(fixture);
    let fixture = reopen(root.path())?;
    let replay = |recommendation: AssessmentProposal| {
        let original = serde_json::to_value(&recommendation)?;
        fixture
            .runtime
            .admit_assessment(&pending, recommendation, original)
    };
    assert_eq!(replay(accepted.clone())?, receipt);
    let mut changed = accepted;
    changed.reason = "A different explanation".into();
    assert!(matches!(
        replay(changed),
        Err(RuntimeError::Persistence(
            PersistenceError::WorkflowIdempotencyConflict { .. }
        ))
    ));
    assert_eq!(check.row(&fixture)?, committed);
    Ok(())
}

#[test]
fn earlier_opaque_operations_hold_the_pending_decision_and_preserve_manual_control() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let dispatch = check.launch(&fixture)?;
    let proposal = check.proposal(&fixture, &dispatch, "investigate", vec![trace("probe")?])?;
    fixture.respond(dispatch, "Measure", Some(proposal))?;
    fixture.process()?;
    let probe = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("missing measurement")?;
    fixture.respond(probe, "Inconclusive", None)?;
    let dispatch = check.launch(&fixture)?;
    let proposal = check.proposal(&fixture, &dispatch, "investigate", vec![trace("retry")?])?;
    fixture.respond(dispatch, "Try again", Some(proposal))?;

    // Install the pre-comparison memory shape in this disposable fixture.
    // The pending reply, earlier disposition and command receipts are unchanged.
    let mut snapshot = fixture
        .store
        .workflow(&check.id)?
        .ok_or("missing snapshot")?;
    let generation = snapshot.generation;
    snapshot.generation = generation.checked_add(1).ok_or("generation overflow")?;
    *snapshot
        .document
        .get_mut("generation")
        .ok_or("missing generation")? = snapshot.generation.into();
    let earlier = json!(
        blake3::hash(&serde_json::to_vec(&json!([
            super::MODEL,
            "model.generate",
            3,
            [],
            [],
            []
        ]))?)
        .to_string()
    );
    let path = "/assessment/objective/operations/0";
    *snapshot
        .document
        .pointer_mut("/assessment/objective/operations")
        .ok_or("missing operation")? = json!([earlier]);
    fixture.store.commit_workflow(WorkflowCommit {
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
    fixture.verify_import(&check.id)?;
    let before = check.row(&fixture)?;
    let policy = check.policy(&fixture)?;
    assert_eq!((policy.rounds, policy.streak), (2, 1));
    drop(fixture);
    let fixture = reopen(root.path())?;
    fixture.process()?;
    let held = check.policy(&fixture)?;
    assert_eq!(held.status(), milkdrift_runtime::AssessmentStatus::Waiting);
    assert_eq!((held.rounds, held.streak), (2, 2));
    assert_eq!(held.decisions.back(), policy.decisions.back());
    let refusal = held.decisions.front().ok_or("missing refusal")?;
    assert_eq!(refusal.disposition, "refused");
    assert!(
        refusal.reason.contains("lacks comparable evidence"),
        "{refusal:?}"
    );
    assert_eq!(check.row(&fixture)?.admitted_tasks, before.admitted_tasks);
    guide(
        &fixture.control,
        &check.id,
        "disable",
        WorkflowDecision::DisableAssessment {
            check: "objective".into(),
            reason: "I will inspect the old evidence and choose the next task".into(),
        },
    )?;
    // Neither a new verifier nor a new name can establish what the
    // earlier opaque operation measured. The owner can still run both.
    protect(&fixture, &check)?;
    for name in ["server", "client"] {
        guide(
            &fixture.control,
            &check.id,
            name,
            assess(name, &check.evidence),
        )?;
        fixture.process()?;
    }
    let current = check.row(&fixture)?;
    for name in ["server", "client"] {
        let account = current.assessment.get(name).ok_or("missing account")?;
        assert_eq!(
            (account.status(), account.rounds),
            (milkdrift_runtime::AssessmentStatus::Waiting, 0)
        );
        assert!(account.reason.contains("lacks comparable evidence"));
    }
    assert!(fixture.runtime.tick(2)?.is_empty());
    check.edit(&fixture, "manual", trace("requested")?)?;
    assert_eq!(fixture.runtime.tick(1)?.len(), 1);
    let saved = fixture
        .store
        .workflow(&check.id)?
        .ok_or("missing snapshot")?;
    assert_eq!(saved.document.pointer(path), Some(&earlier));
    fixture.verify_import(&check.id)?;
    Ok(())
}
