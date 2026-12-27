//! Exercise the owner's authorization and the evidence shown to the actual reviewer.
//! A display name, frozen start or previously accepted reply cannot confer new rights.
use super::{
    ExecutionDispatch, ExecutorError, Fixture, Review, TaskChange, TaskId, TaskState, TestResult,
    Value, WorkflowDecision, WorkflowRecord, actor, guide, reopen,
    scope::{assess, freeze_verifier, protect},
};
use milkdrift_blueprint::ProtectedCheck;
use std::sync::mpsc::sync_channel;

fn amend(fixture: &Fixture, check: &Review, key: &str, checks: Vec<ProtectedCheck>) -> TestResult {
    guide(
        &fixture.control,
        &check.id,
        key,
        WorkflowDecision::Amend {
            reason: "Revise the protected checks".into(),
            checks,
        },
    )
}

fn ask(fixture: &Fixture, check: &Review, name: &str, key: &str) -> TestResult {
    guide(
        &fixture.control,
        &check.id,
        key,
        assess(name, &check.evidence),
    )?;
    fixture.process()?;
    let dispatch = fixture.runtime.tick(1)?.pop().ok_or("missing review")?;
    let proposal = check.proposal(fixture, &dispatch, "ask", vec![])?;
    fixture.respond(dispatch, "Which measurement?", Some(proposal))?;
    fixture.process()?;
    Ok(())
}

pub(super) fn limited(name: &str, evidence: &TaskId, rounds: u8) -> WorkflowDecision {
    let mut decision = assess(name, evidence);
    if let WorkflowDecision::Assess {
        round_limit,
        stall_limit,
        ..
    } = &mut decision
    {
        *round_limit = u16::from(rounds);
        *stall_limit = rounds;
    }
    decision
}

fn assert_spent(fixture: &Fixture, check: &Review, name: &str) -> TestResult {
    let row = check.row(fixture)?;
    let rejected = fixture
        .control
        .preview_direction(
            &actor()?,
            &check.id,
            row.generation,
            &limited(name, &check.evidence, 1),
        )
        .err()
        .ok_or("spent allowance accepted again")?;
    assert!(
        rejected.to_string().contains("rounds already spent"),
        "{rejected}"
    );
    assert_eq!(check.row(fixture)?, row);
    Ok(())
}

#[test]
fn exchanging_labels_moves_neither_the_grant_nor_the_spent_round() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let [mut server, mut client] = protect(&fixture, &check)?;
    ask(&fixture, &check, "server", "inspect")?;
    let spent = check.row(&fixture)?;
    std::mem::swap(&mut server.name, &mut client.name);
    amend(&fixture, &check, "swap", vec![server, client])?;
    drop(fixture);
    let fixture = reopen(root.path())?;
    fixture.process()?;
    assert_eq!(check.row(&fixture)?.admitted_tasks, spent.admitted_tasks);
    assert!(fixture.runtime.tick(2)?.is_empty());
    assert_spent(&fixture, &check, "client")?;
    guide(
        &fixture.control,
        &check.id,
        "authorize",
        assess("client", &check.evidence),
    )?;
    fixture.process()?;
    let current = check.row(&fixture)?;
    let prior = current
        .assessment
        .get("server")
        .ok_or("missing old account")?;
    assert_eq!(
        prior.status(),
        milkdrift_runtime::AssessmentStatus::Disabled
    );
    let policy = current.assessment.get("client").ok_or("missing review")?;
    assert_eq!((policy.rounds, policy.streak), (2, 1));
    let source = policy.source.as_ref().ok_or("review not admitted")?;
    let dispatch = fixture.runtime.tick(1)?.pop().ok_or("missing review")?;
    assert_eq!(dispatch.node().as_str(), source.as_str());
    Ok(())
}

#[test]
fn reassignment_reports_displaced_rounds_even_after_the_old_label_is_reused() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let [mut left, mut right] = protect(&fixture, &check)?;
    ask(&fixture, &check, "server", "inspect")?;
    std::mem::swap(&mut left.name, &mut right.name);
    amend(&fixture, &check, "swap", vec![left, right])?;
    guide(
        &fixture.control,
        &check.id,
        "replace",
        limited("server", &check.evidence, 2),
    )?;
    drop(fixture);
    let fixture = reopen(root.path())?;
    let row = check.row(&fixture)?;
    assert!(row.assessment.values().all(|policy| policy.rounds == 0));
    let result = fixture.control.preview_direction(
        &actor()?,
        &check.id,
        row.generation,
        &limited("client", &check.evidence, 1),
    );
    assert!(matches!(
        result,
        Err(milkdrift_control::ControlError::Runtime(
            milkdrift_runtime::RuntimeError::AssessmentLimit { rounds: 1 }
        ))
    ));
    assert_eq!(check.row(&fixture)?, row);
    fixture.control.preview_direction(
        &actor()?,
        &check.id,
        row.generation,
        &limited("client", &check.evidence, 2),
    )?;
    Ok(())
}

fn install_earlier_balances(fixture: &Fixture, check: &Review) -> TestResult {
    use milkdrift_persistence::{WorkflowCommandAcceptance, WorkflowCommit, WorkflowStore};
    use serde_json::json;

    // Each name has one real review and decision. Physical 48 recorded
    // each charge separately, with no identity for the shared criterion.
    let mut snapshot = fixture
        .store
        .workflow(&check.id)?
        .ok_or("missing snapshot")?;
    let grants = snapshot
        .document
        .get_mut("assessment")
        .and_then(Value::as_object_mut)
        .ok_or("missing assessments")?;
    assert_eq!(grants.len(), 2);
    for grant in grants.values_mut() {
        let fields = grant.as_object_mut().ok_or("missing grant")?;
        assert!(fields.remove("requirement").is_some());
        assert_eq!(
            fields
                .get("decisions")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(1)
        );
        fields.insert("rounds".into(), 1.into());
        fields.insert("streak".into(), 1.into());
    }
    let mut stopped = snapshot.clone();
    stopped
        .document
        .as_object_mut()
        .ok_or("metadata")?
        .remove("operations");
    WorkflowRecord::upgrade_work_index(fixture.store.as_ref(), stopped, 48)?;

    // Overlay just the old balances in the disposable store, keeping the
    // existing operation comparisons, receipts, decisions and task rows.
    let generation = snapshot.generation;
    snapshot.generation = generation.checked_add(1).ok_or("generation overflow")?;
    *snapshot
        .document
        .get_mut("generation")
        .ok_or("missing generation")? = snapshot.generation.into();
    fixture.store.commit_workflow(WorkflowCommit {
        project_id: None,
        project_guard: None,
        method_activation: None,
        expected_generation: Some(generation),
        command: Some(WorkflowCommandAcceptance {
            actor: snapshot.owner_actor.clone(),
            key: "install-earlier-balances".into(),
            reserved_action: None,
            canonical_request: serde_json::to_vec(
                &json!({"fixture":"earlier balances","workflow":check.id}),
            )?,
            result: json!({"workflow_id":check.id,"generation":snapshot.generation,"aliases":{}}),
        }),
        snapshot,
        task_rows: Default::default(),
        input_bindings: vec![],
        lineage_changes: Default::default(),
    })?;
    fixture.verify_import(&check.id)
}

#[test]
fn disabled_earlier_grants_cannot_hide_separate_charges_for_the_same_result() -> TestResult {
    for (first, last, same_result) in [
        ("server", "client", true),
        ("client", "server", true),
        ("server", "client", false),
    ] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::enrolled(&fixture, Default::default(), None)?;
        let [server, mut client] = protect(&fixture, &check)?;
        if same_result {
            client.positive.clone_from(&server.positive);
            amend(&fixture, &check, "shared", vec![server, client])?;
        }
        let disable = |fixture: &Fixture, name: &str| {
            guide(
                &fixture.control,
                &check.id,
                &format!("disable-{name}"),
                WorkflowDecision::DisableAssessment {
                    check: name.into(),
                    reason: "Stop this reviewer".into(),
                },
            )
        };
        ask(&fixture, &check, first, "first")?;
        disable(&fixture, first)?;
        ask(&fixture, &check, last, "last")?;
        install_earlier_balances(&fixture, &check)?;
        drop(fixture);
        let fixture = reopen(root.path())?;
        let before = check.row(&fixture)?;
        check.edit(&fixture, "resume", TaskChange::Continue)?;
        fixture.process()?;
        let current = check.row(&fixture)?;
        let active = current.assessment.get(last).ok_or("lost active grant")?;
        if !same_result {
            assert_eq!(
                (active.status(), active.rounds),
                (milkdrift_runtime::AssessmentStatus::Reviewing, 2)
            );
            assert_eq!(fixture.runtime.tick(2)?.len(), 1);
            continue;
        }
        assert_eq!(current.admitted_tasks, before.admitted_tasks);
        assert_eq!(
            (active.status(), active.rounds),
            (milkdrift_runtime::AssessmentStatus::Waiting, 1)
        );
        assert!(active.reason.contains("cannot be matched"), "{active:?}");
        disable(&fixture, last)?;
        drop(fixture);
        let fixture = reopen(root.path())?;
        let disabled = check.row(&fixture)?;
        for (name, original) in &before.assessment {
            let grant = disabled.assessment.get(name).ok_or("lost earlier grant")?;
            assert_eq!(
                (grant.status(), grant.rounds),
                (milkdrift_runtime::AssessmentStatus::Disabled, 1)
            );
            assert_eq!(grant.decisions, original.decisions);
            let decision = limited(name, &check.evidence, 2);
            let refusal = fixture
                .control
                .preview_direction(&actor()?, &check.id, disabled.generation, &decision)
                .err()
                .ok_or("reused a spent round")?;
            assert!(
                refusal.to_string().contains("cannot be linked"),
                "{refusal}"
            );
        }
        assert_eq!(check.row(&fixture)?, disabled);
        check.translate(&fixture, "manual")?;
        fixture.verify_import(&check.id)?;
    }
    Ok(())
}

#[test]
fn an_intervening_grant_cannot_change_which_check_inherits_spending() -> TestResult {
    for regrant in [false, true] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::prepare(&fixture, 5, 4)?;
        let [mut left, mut right] = protect(&fixture, &check)?;
        ask(&fixture, &check, "server", "inspect")?;
        std::mem::swap(&mut left.name, &mut right.name);
        amend(&fixture, &check, "swap", vec![left.clone(), right.clone()])?;
        if regrant {
            guide(
                &fixture.control,
                &check.id,
                "regrant",
                assess("client", &check.evidence),
            )?;
        }
        amend(&fixture, &check, "remove", vec![right.clone()])?;
        drop(fixture);
        let fixture = reopen(root.path())?;
        // The surviving criterion was never reviewed, even though its
        // current label used to carry a charge.
        guide(
            &fixture.control,
            &check.id,
            "unspent",
            limited("server", &check.evidence, 1),
        )?;
        left.name = "renamed".into();
        amend(
            &fixture,
            &check,
            "restore",
            vec![left.clone(), right.clone()],
        )?;
        left.positive = "different result".into();
        amend(
            &fixture,
            &check,
            "replace",
            vec![left.clone(), right.clone()],
        )?;
        left.name = "final".into();
        amend(&fixture, &check, "rename", vec![left, right])?;
        assert_spent(&fixture, &check, "final")?;
    }
    Ok(())
}

#[test]
fn retiring_exchanged_labels_does_not_move_the_spending_to_the_last_occupant() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let [mut left, mut right] = protect(&fixture, &check)?;
    ask(&fixture, &check, "server", "inspect")?;
    std::mem::swap(&mut left.name, &mut right.name);
    amend(&fixture, &check, "swap", vec![left.clone(), right.clone()])?;
    amend(&fixture, &check, "remove", vec![])?;
    drop(fixture);
    let fixture = reopen(root.path())?;
    left.name = "restored".into();
    right.name = "other".into();
    amend(&fixture, &check, "restore", vec![left, right])?;
    assert_spent(&fixture, &check, "restored")?;
    guide(
        &fixture.control,
        &check.id,
        "authorize",
        limited("other", &check.evidence, 1),
    )?;
    fixture.process()?;
    assert_eq!(fixture.runtime.tick(2)?.len(), 1);
    Ok(())
}

fn review_verifier(fixture: &Fixture, check: &Review) -> TestResult<(TaskId, ExecutionDispatch)> {
    let (id, dispatch) = freeze_verifier(fixture, check)?;
    amend(
        fixture,
        check,
        "checks",
        vec![ProtectedCheck {
            name: "server".into(),
            verifier: id.clone(),
            output: "verdict".into(),
            positive: "pass".into(),
            owner_approval: true,
        }],
    )?;
    guide(
        &fixture.control,
        &check.id,
        "inspect",
        limited("server", &check.evidence, 1),
    )?;
    Ok((id, dispatch))
}

pub(super) fn observation(instructions: &str, id: &TaskId) -> TestResult<Option<Value>> {
    let (_, json) = instructions
        .split_once("bytes): ")
        .ok_or("missing review manifest")?;
    let value: Value = serde_json::from_str(json)?;
    let observations = value
        .get("observations")
        .and_then(Value::as_array)
        .ok_or("missing observations")?;
    Ok(observations
        .iter()
        .find(|f| f.get("task").and_then(Value::as_str) == Some(id.as_str()))
        .cloned())
}

fn fact(instructions: &str, id: &TaskId) -> TestResult<Value> {
    observation(instructions, id)?.ok_or_else(|| "verifier missing from manifest".into())
}

fn assert_manifest(
    row: &WorkflowRecord,
    batch: &super::TaskBatch,
    id: &TaskId,
    state: TaskState,
    entered: bool,
) -> TestResult {
    let task = row.tasks.get(id).ok_or("missing verifier")?;
    assert_eq!(task.state, state);
    assert_eq!(task.frozen.as_ref().map(|f| f.entered), Some(entered));
    let [TaskChange::Add { definition, .. }] = batch.changes.as_slice() else {
        return Err("expected one assessment".into());
    };
    let shown = fact(&definition.instructions, id)?;
    assert_eq!(shown.get("entered").and_then(Value::as_bool), Some(entered));
    assert_eq!(shown.get("state"), Some(&serde_json::to_value(state)?));
    Ok(())
}

#[test]
fn a_running_verifier_is_only_entered_at_the_durable_invocation_boundary() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let (id, dispatch) = review_verifier(&fixture, &check)?;
    let before = fixture
        .runtime
        .next_assessment(&check.id)?
        .ok_or("no review before entry")?;
    assert_manifest(
        &check.row(&fixture)?,
        &before.batch,
        &id,
        TaskState::Running,
        false,
    )?;
    let (send, receive) = sync_channel(1);
    let workflow = check.id.clone();
    let runtime = fixture.runtime.clone();
    *fixture
        .executor
        .after_entry
        .lock()
        .map_err(|_| "fixture callback")? = Some(Box::new(move || {
        send.send((
            runtime.workflow(&workflow),
            runtime.next_assessment(&workflow),
        ))
        .map_err(|_| ExecutorError::BoundaryAfterEntry("observation lost".into()))
    }));
    fixture.respond(dispatch, "measurement", None)?;
    let (row, review) = receive.try_recv()?;
    let after = review?.ok_or("no review after entry")?;
    assert_manifest(
        &row?.ok_or("missing workflow")?,
        &after.batch,
        &id,
        TaskState::Running,
        true,
    )?;
    assert_eq!(
        check
            .row(&fixture)?
            .assessment
            .get("server")
            .map(|p| p.rounds),
        Some(0)
    );
    Ok(())
}

#[test]
fn three_requirements_keep_distinct_balances_through_reuse_and_repeated_swaps() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let [mut a, mut b] = protect(&fixture, &check)?;
    let mut c = a.clone();
    c.name = "network".into();
    c.positive = "network".into();
    let original = vec![a.clone(), b.clone(), c.clone()];
    amend(&fixture, &check, "third", original.clone())?;
    ask(&fixture, &check, "server", "one")?;
    ask(&fixture, &check, "server", "two")?;
    ask(&fixture, &check, "client", "three")?;
    a.name = "client".into();
    b.name = "network".into();
    c.name = "server".into();
    amend(
        &fixture,
        &check,
        "rotate",
        vec![c.clone(), a.clone(), b.clone()],
    )?;
    // Reuse the most expensive label for a previously unreviewed check first.
    // Its old account will be needed after the restart.
    guide(
        &fixture.control,
        &check.id,
        "fresh",
        limited("server", &check.evidence, 1),
    )?;
    drop(fixture);
    let fixture = reopen(root.path())?;
    for (name, rounds) in [("client", 2), ("network", 1)] {
        assert_spent(&fixture, &check, name)?;
        guide(
            &fixture.control,
            &check.id,
            name,
            assess(name, &check.evidence),
        )?;
        let row = check.row(&fixture)?;
        let grant = row.assessment.get(name).ok_or("lost account")?;
        assert_eq!((grant.rounds, grant.streak), (u16::from(rounds), rounds));
    }
    let before = check.row(&fixture)?;
    assert_eq!(before.assessment.get("server").map(|p| p.rounds), Some(0));
    amend(&fixture, &check, "restore", original)?;
    for (key, checks) in [
        ("exchange", vec![a.clone(), b.clone(), c]),
        ("remove", vec![b.clone()]),
        ("reinstate", vec![a, b]),
    ] {
        amend(&fixture, &check, key, checks)?;
        fixture.process()?;
        assert_eq!(check.row(&fixture)?.admitted_tasks, before.admitted_tasks);
    }
    assert_spent(&fixture, &check, "client")?;
    assert_spent(&fixture, &check, "network")?;
    Ok(())
}

#[test]
fn a_new_name_and_verdict_keep_spending_in_either_order_or_one_amendment() -> TestResult {
    enum First {
        Name,
        Verdict,
        Together,
    }
    for first in [First::Name, First::Verdict, First::Together] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::prepare(&fixture, 5, 4)?;
        let [mut left, right] = protect(&fixture, &check)?;
        ask(&fixture, &check, "server", "inspect")?;
        let before = check.row(&fixture)?;
        if matches!(first, First::Name) {
            left.name = "renamed".into();
            amend(&fixture, &check, "name", vec![left.clone(), right.clone()])?;
        }
        left.positive = "corrected".into();
        if matches!(first, First::Verdict) {
            amend(
                &fixture,
                &check,
                "verdict",
                vec![left.clone(), right.clone()],
            )?;
        }
        left.name = "renamed".into();
        amend(&fixture, &check, "both", vec![right, left])?;
        drop(fixture);
        let fixture = reopen(root.path())?;
        fixture.process()?;
        assert_eq!(check.row(&fixture)?.admitted_tasks, before.admitted_tasks);
        assert_spent(&fixture, &check, "renamed")?;
        guide(
            &fixture.control,
            &check.id,
            "permit",
            limited("renamed", &check.evidence, 2),
        )?;
        fixture.process()?;
        let current = check.row(&fixture)?;
        let policy = current.assessment.get("renamed").ok_or("lost review")?;
        assert_eq!((policy.rounds, policy.streak), (2, 0));
        assert_eq!(fixture.runtime.tick(2)?.len(), 1);
    }
    Ok(())
}

#[test]
fn ambiguous_replacements_keep_the_largest_floor_without_charging_survivors_or_additions()
-> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let [mut left, mut right] = protect(&fixture, &check)?;
    ask(&fixture, &check, "server", "first")?;
    ask(&fixture, &check, "server", "second")?;
    ask(&fixture, &check, "client", "third")?;
    // Introduce another requirement independently, before retiring either.
    let mut extra = ProtectedCheck {
        name: "extra".into(),
        positive: "other".into(),
        ..left.clone()
    };
    amend(
        &fixture,
        &check,
        "add",
        vec![left.clone(), right.clone(), extra.clone()],
    )?;
    let old = right.clone();
    extra.name = "server".into();
    left.name = "client".into();
    left.positive = "revised".into();
    right.name = "renamed".into();
    right.positive = "different".into();
    let alias = ProtectedCheck {
        name: "alias".into(),
        ..left.clone()
    };
    amend(
        &fixture,
        &check,
        "replace",
        vec![right.clone(), alias.clone(), extra.clone(), left],
    )?;
    guide(
        &fixture.control,
        &check.id,
        "fresh",
        limited("server", &check.evidence, 1),
    )?;
    drop(fixture);
    let fixture = reopen(root.path())?;
    let row = check.row(&fixture)?;
    assert_eq!(row.assessment.get("server").map(|p| p.rounds), Some(0));
    for name in ["client", "renamed", "alias"] {
        let rejected = fixture.control.preview_direction(
            &actor()?,
            &check.id,
            row.generation,
            &limited(name, &check.evidence, 2),
        );
        assert!(
            matches!(
                rejected,
                Err(milkdrift_control::ControlError::Runtime(
                    milkdrift_runtime::RuntimeError::AssessmentLimit { rounds: 2 }
                ))
            ),
            "{name}"
        );
    }
    // Restoring an independent account displaces nothing. Keep the
    // replacement under its other name until after the restoration.
    let restored = vec![extra, old, right];
    let mut alongside = restored.clone();
    alongside.push(alias);
    amend(&fixture, &check, "restore", alongside)?;
    amend(&fixture, &check, "retire", restored)?;
    guide(
        &fixture.control,
        &check.id,
        "restored",
        limited("client", &check.evidence, 2),
    )?;
    let restored = check.row(&fixture)?;
    let previous = restored
        .assessment
        .get("client")
        .ok_or("lost prior grant")?;
    assert_eq!((previous.rounds, previous.streak), (1, 1));
    fixture.verify_import(&check.id)
}

#[test]
fn replacement_can_clear_stalls_but_cannot_refund_spending_or_copy_a_grant() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let [mut server, mut client] = protect(&fixture, &check)?;
    ask(&fixture, &check, "server", "first")?;
    server.owner_approval = false;
    amend(
        &fixture,
        &check,
        "approval",
        vec![server.clone(), client.clone()],
    )?;
    let before = check.row(&fixture)?;
    let prior = before.assessment.get("server").ok_or("lost grant")?;
    assert_eq!((prior.rounds, prior.streak), (1, 1));
    server.positive = "network".into();
    client.positive.clone_from(&server.positive);
    amend(&fixture, &check, "threshold", vec![server, client])?;
    fixture.process()?;
    assert_eq!(check.row(&fixture)?.admitted_tasks, before.admitted_tasks);
    assert_spent(&fixture, &check, "server")?;
    assert_spent(&fixture, &check, "client")?;
    guide(
        &fixture.control,
        &check.id,
        "changed",
        assess("server", &check.evidence),
    )?;
    let changed = check.row(&fixture)?;
    let next = changed
        .assessment
        .get("server")
        .ok_or("missing new grant")?;
    assert_eq!((next.rounds, next.streak), (1, 0));
    // The second label now asks for precisely the same result.
    let duplicate = fixture
        .control
        .preview_direction(
            &actor()?,
            &check.id,
            changed.generation,
            &assess("client", &check.evidence),
        )
        .err()
        .ok_or("ambiguous second review allowed")?;
    assert!(
        duplicate.to_string().contains("outstanding review"),
        "{duplicate}"
    );
    assert_eq!(check.row(&fixture)?, changed);
    Ok(())
}

#[test]
fn objective_and_identically_named_protected_check_cannot_exchange_grants() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    ask(&fixture, &check, "objective", "question")?;
    let [mut server, _] = protect(&fixture, &check)?;
    server.name = "objective".into();
    amend(&fixture, &check, "same-name", vec![server])?;
    let before = check.row(&fixture)?;
    fixture.process()?;
    assert_eq!(check.row(&fixture)?.admitted_tasks, before.admitted_tasks);
    guide(
        &fixture.control,
        &check.id,
        "named",
        limited("objective", &check.evidence, 1),
    )?;
    assert_eq!(check.policy(&fixture)?.rounds, 0);
    amend(&fixture, &check, "remove", vec![])?;
    assert_spent(&fixture, &check, "objective")?;
    guide(
        &fixture.control,
        &check.id,
        "original",
        assess("objective", &check.evidence),
    )?;
    let current = check.policy(&fixture)?;
    assert_eq!((current.rounds, current.streak), (1, 1));
    Ok(())
}

#[test]
fn changing_the_execution_grant_before_launch_needs_the_new_authority() -> TestResult {
    use super::super::grant::{bind, new_owner_claim};
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let request = fixture
        .runtime
        .next_assessment(&check.id)?
        .ok_or("missing first authorization")?;
    bind(&fixture.control, &fixture.runtime, &check.id)?;
    assert!(fixture.runtime.launch_assessment(&request).is_err());
    fixture.process()?;
    let held = check.policy(&fixture)?;
    assert_eq!(held.status(), milkdrift_runtime::AssessmentStatus::Waiting);
    assert_eq!(held.rounds, 0);
    assert!(held.reason.contains("grant changed"), "{held:?}");
    let decision = assess("objective", &check.evidence);
    let expected_generation = check.row(&fixture)?.generation;
    let error = fixture
        .control
        .preview_direction(&actor()?, &check.id, expected_generation, &decision)
        .err()
        .ok_or("an obsolete grant must fail before confirmation")?;
    assert!(
        error
            .to_string()
            .contains("current workflow execution grant"),
        "{error}"
    );
    assert!(
        guide(
            &fixture.control,
            &check.id,
            "old-grant",
            assess("objective", &check.evidence)
        )
        .is_err()
    );
    let owner = new_owner_claim()?;
    let preview =
        fixture
            .control
            .preview_direction(&owner, &check.id, expected_generation, &decision)?;
    fixture.control.edit(
        &owner,
        "fresh-grant",
        &check.id,
        super::TaskBatch {
            expected_generation,
            changes: vec![TaskChange::Guide {
                decision,
                preview: preview.proof,
            }],
        },
    )?;
    let launch = check.launch(&fixture)?;
    let proposal = check.proposal(&fixture, &launch, "ask", vec![])?;
    fixture.respond(launch, "Question", Some(proposal))?;
    fixture.process()?;
    assert_eq!(check.policy(&fixture)?.rounds, 1);
    Ok(())
}

#[test]
fn reverting_a_replacement_keeps_its_additional_round() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let [original, right] = protect(&fixture, &check)?;
    ask(&fixture, &check, "server", "spend-one")?;
    let replacement = ProtectedCheck {
        name: "replacement".into(),
        positive: "adjusted verdict".into(),
        ..original.clone()
    };
    amend(
        &fixture,
        &check,
        "replace",
        vec![replacement, right.clone()],
    )?;
    ask(&fixture, &check, "replacement", "spend-two")?;
    assert_eq!(
        check
            .row(&fixture)?
            .assessment
            .get("replacement")
            .map(|p| p.rounds),
        Some(2)
    );
    amend(&fixture, &check, "undo", vec![original, right])?;
    drop(fixture);
    let fixture = reopen(root.path())?;
    let row = check.row(&fixture)?;
    let held = fixture.control.preview_direction(
        &actor()?,
        &check.id,
        row.generation,
        &limited("server", &check.evidence, 2),
    );
    assert!(
        matches!(
            held,
            Err(milkdrift_control::ControlError::Runtime(
                milkdrift_runtime::RuntimeError::AssessmentLimit { rounds: 2 }
            ))
        ),
        "restoring the only prior criterion discarded the second charge"
    );
    Ok(())
}

#[test]
fn raising_a_historical_balance_refuses_if_the_floor_cannot_be_kept() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let [original, mut replacement] = protect(&fixture, &check)?;
    ask(&fixture, &check, "server", "earlier")?;
    ask(&fixture, &check, "client", "first")?;
    ask(&fixture, &check, "client", "second")?;
    for i in 1..=9 {
        replacement.positive = format!("value-{i}");
        amend(
            &fixture,
            &check,
            &format!("replace-{i}"),
            vec![replacement.clone()],
        )?;
    }
    drop(fixture);
    let fixture = reopen(root.path())?;
    let before = check.row(&fixture)?;
    let refusal = amend(&fixture, &check, "replace-again", vec![original.clone()])
        .err()
        .ok_or("restored the earlier, cheaper grant")?;
    assert!(
        refusal.to_string().contains("displaced review account"),
        "{refusal}"
    );
    assert_eq!(check.row(&fixture)?, before);
    amend(&fixture, &check, "independent", vec![replacement, original])?;
    guide(
        &fixture.control,
        &check.id,
        "restore",
        limited("server", &check.evidence, 2),
    )?;
    assert_eq!(
        check
            .row(&fixture)?
            .assessment
            .get("server")
            .map(|p| p.rounds),
        Some(1)
    );
    fixture.verify_import(&check.id)
}

#[test]
fn the_ninth_grant_refuses_without_erasing_disabled_accounts() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let [template, _] = protect(&fixture, &check)?;
    let checks = (1..=8)
        .map(|i| ProtectedCheck {
            name: format!("check-{i}"),
            positive: format!("value-{i}"),
            ..template.clone()
        })
        .collect();
    amend(&fixture, &check, "eight", checks)?;
    for i in 1..=7 {
        let name = format!("check-{i}");
        guide(
            &fixture.control,
            &check.id,
            &name,
            assess(&name, &check.evidence),
        )?;
    }
    let row = check.row(&fixture)?;
    // The disabled objective remains the eighth account.
    let refusal = fixture
        .control
        .preview_direction(
            &actor()?,
            &check.id,
            row.generation,
            &assess("check-8", &check.evidence),
        )
        .err()
        .ok_or("ninth check replaced history")?;
    assert!(
        refusal.to_string().contains("eight review accounts"),
        "{refusal}"
    );
    assert_eq!(check.row(&fixture)?, row);
    guide(
        &fixture.control,
        &check.id,
        "replace",
        assess("check-1", &check.evidence),
    )?;
    Ok(())
}

#[test]
fn retaining_the_last_displaced_balance_keeps_the_old_grant_recoverable() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let [mut criterion, _] = protect(&fixture, &check)?;
    let first = criterion.clone();
    ask(&fixture, &check, "server", "initial")?;
    for i in 1..=8 {
        criterion.positive = format!("value-{i}");
        amend(
            &fixture,
            &check,
            &format!("replace-{i}"),
            vec![criterion.clone()],
        )?;
        guide(
            &fixture.control,
            &check.id,
            &format!("grant-{i}"),
            assess("server", &check.evidence),
        )?;
    }
    criterion.positive = "one too many".into();
    amend(&fixture, &check, "ninth", vec![criterion])?;
    let before = check.row(&fixture)?;
    let refusal = fixture
        .control
        .preview_direction(
            &actor()?,
            &check.id,
            before.generation,
            &assess("server", &check.evidence),
        )
        .err()
        .ok_or("lost a displaced account")?;
    assert!(
        refusal.to_string().contains("displaced review account"),
        "{refusal}"
    );
    assert_eq!(check.row(&fixture)?, before);
    drop(fixture);
    let fixture = reopen(root.path())?;
    amend(&fixture, &check, "restore", vec![first])?;
    assert_spent(&fixture, &check, "server")?;
    guide(
        &fixture.control,
        &check.id,
        "original",
        assess("server", &check.evidence),
    )?;
    let current = check.row(&fixture)?;
    let restored = current
        .assessment
        .get("server")
        .ok_or("missing original account")?;
    assert_eq!((restored.rounds, restored.streak), (1, 1));
    Ok(())
}

#[test]
fn freeing_a_slot_cannot_reconstruct_an_unknown_balance_from_a_cheaper_check() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let [mut server, mut client] = protect(&fixture, &check)?;
    ask(&fixture, &check, "server", "first")?;
    ask(&fixture, &check, "server", "second")?;
    ask(&fixture, &check, "client", "third")?;
    // Each replacement inherits two rounds. The ninth balance cannot fit.
    for i in 1..=9 {
        server.positive = format!("value-{i}");
        amend(
            &fixture,
            &check,
            &format!("replace-{i}"),
            vec![server.clone(), client.clone()],
        )?;
    }
    let unknown = |fixture: &Fixture, name: &str| -> TestResult {
        let before = check.row(fixture)?;
        let refusal = fixture
            .control
            .preview_direction(
                &actor()?,
                &check.id,
                before.generation,
                &limited(name, &check.evidence, 2),
            )
            .err()
            .ok_or("granted an unknown balance")?;
        assert!(
            refusal.to_string().contains("displaced review account"),
            "{refusal}"
        );
        assert_eq!(check.row(fixture)?, before);
        Ok(())
    };
    unknown(&fixture, "server")?;
    // Moving a retained balance to a new name frees a slot. The owner
    // can still review it, but the omitted balance remains unknown.
    let mut known = server.clone();
    known.name = "restored".into();
    known.positive = "value-1".into();
    amend(
        &fixture,
        &check,
        "restore",
        vec![known.clone(), client.clone()],
    )?;
    guide(
        &fixture.control,
        &check.id,
        "grant",
        assess("restored", &check.evidence),
    )?;
    drop(fixture);
    let fixture = reopen(root.path())?;
    client.positive = server.positive;
    amend(&fixture, &check, "reuse", vec![known, client])?;
    unknown(&fixture, "client")?;
    drop(fixture);
    let fixture = reopen(root.path())?;
    unknown(&fixture, "client")?;
    fixture.process()?;
    let row = check.row(&fixture)?;
    let restored = row.assessment.get("restored").ok_or("lost known balance")?;
    assert_eq!(
        (restored.status(), restored.rounds),
        (milkdrift_runtime::AssessmentStatus::Reviewing, 3)
    );
    assert_eq!(fixture.runtime.tick(2)?.len(), 1);
    Ok(())
}

#[test]
fn a_swap_fences_a_pending_launch_and_an_earlier_reply_at_each_boundary() -> TestResult {
    use super::{WorkflowReader, trace};
    for phase in ["authorized", "queued", "frozen", "entered", "answered"] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::prepare(&fixture, 5, 4)?;
        let [mut a, mut b] = protect(&fixture, &check)?;
        guide(
            &fixture.control,
            &check.id,
            "first",
            assess("server", &check.evidence),
        )?;
        let request = fixture
            .runtime
            .next_assessment(&check.id)?
            .ok_or("missing request")?;
        if phase != "authorized" {
            fixture.process()?;
        }
        let dispatch = if matches!(phase, "frozen" | "entered" | "answered") {
            Some(fixture.runtime.tick(1)?.pop().ok_or("missing review")?)
        } else {
            None
        };
        let before = check.row(&fixture)?;
        std::mem::swap(&mut a.name, &mut b.name);
        let decision = WorkflowDecision::Amend {
            reason: "Exchange both names".into(),
            checks: vec![a, b],
        };
        if phase == "entered" {
            let workflow = check.id.clone();
            let control = fixture.control.clone();
            let swap = decision.clone();
            *fixture
                .executor
                .after_entry
                .lock()
                .map_err(|_| "fixture callback")? = Some(Box::new(move || {
                guide(&control, &workflow, "swap", swap)
                    .map_err(|e| ExecutorError::BoundaryAfterEntry(e.to_string()))
            }));
        } else if phase != "answered" {
            guide(&fixture.control, &check.id, "swap", decision.clone())?;
        }
        if let Some(dispatch) = dispatch {
            let proposal =
                check.proposal(&fixture, &dispatch, "investigate", vec![trace("obsolete")?])?;
            fixture.respond(dispatch, "Launch work", Some(proposal))?;
        }
        if phase == "answered" {
            guide(&fixture.control, &check.id, "swap", decision)?;
        }
        if phase == "authorized" {
            assert!(fixture.runtime.launch_assessment(&request).is_err());
        }
        if matches!(phase, "entered" | "answered") {
            let pending = check.row(&fixture)?;
            let refusal = fixture
                .control
                .preview_direction(
                    &actor()?,
                    &check.id,
                    pending.generation,
                    &assess("client", &check.evidence),
                )
                .err()
                .ok_or("two grants for an outstanding review")?;
            assert!(
                refusal.to_string().contains("outstanding review"),
                "{refusal}"
            );
        }
        fixture.process()?;
        let after = check.row(&fixture)?;
        let prior = after.assessment.get("server").ok_or("missing grant")?;
        assert_eq!(
            prior.status(),
            milkdrift_runtime::AssessmentStatus::Disabled,
            "{phase}"
        );
        assert_eq!(prior.rounds, u16::from(phase != "authorized"), "{phase}");
        assert_eq!(after.admitted_tasks, before.admitted_tasks, "{phase}");
        assert!(fixture.runtime.tick(2)?.is_empty(), "{phase}");
        if phase == "authorized" {
            continue;
        }
        let closed = prior.decisions.front().ok_or("no decision")?;
        assert!(closed.tasks.is_empty());
        let task = after
            .tasks
            .get(&closed.source)
            .ok_or("missing prior review")?;
        let entered = matches!(phase, "entered" | "answered");
        assert_eq!(task.frozen.as_ref().is_some_and(|s| s.entered), entered);
        if !entered {
            assert_eq!(closed.disposition, "unavailable");
            assert_eq!(task.state, TaskState::Stopped);
            continue;
        }
        assert_eq!(closed.disposition, "conflict", "{phase}");
        let key = format!("decline:{}:{}", check.id, closed.source);
        let refusal = fixture
            .store
            .workflow_receipt(actor()?.actor().as_str(), &key)?
            .ok_or("missing refusal")?;
        drop(fixture);
        let fixture = reopen(root.path())?;
        fixture.process()?;
        assert_eq!(check.row(&fixture)?, after);
        assert_eq!(
            fixture
                .store
                .workflow_receipt(actor()?.actor().as_str(), &key)?,
            Some(refusal)
        );
        assert_spent(&fixture, &check, "client")?;
    }
    Ok(())
}

#[test]
fn entering_a_running_verifier_supersedes_a_reply_before_any_report_arrives() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let (id, dispatch) = review_verifier(&fixture, &check)?;
    fixture.process()?;
    let review = fixture.runtime.tick(1)?.pop().ok_or("missing review")?;
    let source = TaskId::new(review.node().as_str())?;
    let proposal = check.proposal(
        &fixture,
        &review,
        "investigate",
        vec![super::trace("stale")?],
    )?;
    fixture.respond(review, "Investigate", Some(proposal))?;
    let before = check.row(&fixture)?;
    let original = before.tasks.get(&source).ok_or("missing review")?;
    let frozen = original.frozen.as_ref().ok_or("missing manifest")?;
    let shown = fact(&frozen.definition.instructions, &id)?;
    assert_eq!(shown.get("entered").and_then(Value::as_bool), Some(false));
    let (send, receive) = sync_channel(1);
    let workflow = check.id.clone();
    let runtime = fixture.runtime.clone();
    let control = fixture.control.clone();
    let store = fixture.store.clone();
    *fixture
        .executor
        .after_entry
        .lock()
        .map_err(|_| "fixture callback")? = Some(Box::new(move || {
        control
            .process_model_admissions(store.as_ref())
            .map_err(|e| ExecutorError::BoundaryAfterEntry(e.to_string()))?;
        send.send(runtime.workflow(&workflow))
            .map_err(|_| ExecutorError::BoundaryAfterEntry("lost observation".into()))
    }));
    fixture.respond(dispatch, "No verdict", None)?;
    let after = receive.try_recv()??.ok_or("missing workflow")?;
    let current = after.tasks.get(&id).ok_or("missing verifier")?;
    assert_eq!(current.state, TaskState::Running);
    assert!(current.frozen.as_ref().is_some_and(|s| s.entered));
    let policy = after.assessment.get("server").ok_or("missing check")?;
    let disposition = policy.decisions.front().ok_or("missing decision")?;
    assert_eq!(disposition.disposition, "conflict");
    assert!(disposition.tasks.is_empty());
    assert_eq!(after.admitted_tasks, before.admitted_tasks);
    assert_eq!((policy.rounds, policy.streak), (1, 0));
    assert!(policy.reason.contains("allowance is spent"), "{policy:?}");
    drop(fixture);
    let fixture = reopen(root.path())?;
    fixture.process()?;
    let saved = check.row(&fixture)?;
    assert_eq!(saved.tasks.get(&source), Some(original));
    assert_eq!(saved.admitted_tasks, before.admitted_tasks);
    assert!(fixture.runtime.tick(2)?.is_empty());
    Ok(())
}

#[test]
fn a_paused_failed_stopped_or_recovered_start_is_not_entry() -> TestResult {
    for phase in ["pause", "preparation", "stop", "restart"] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::prepare(&fixture, 5, 4)?;
        let (id, dispatch) = review_verifier(&fixture, &check)?;
        let (fixture, state) = match phase {
            "pause" => {
                let pause_generation = check.edit(
                    &fixture,
                    "pause",
                    TaskChange::Wait {
                        question: "Inspect the setup".into(),
                    },
                )?;
                fixture.runtime.execute(dispatch)?;
                assert!(fixture.runtime.next_assessment(&check.id)?.is_none());
                check.edit(&fixture, "resume", TaskChange::Resume { pause_generation })?;
                (fixture, TaskState::Queued)
            }
            "preparation" => {
                *fixture
                    .executor
                    .response
                    .lock()
                    .map_err(|_| "fixture lock")? = None;
                fixture.runtime.execute(dispatch)?;
                (fixture, TaskState::Failed)
            }
            "stop" => {
                check.edit(&fixture, "stop", TaskChange::Stop { task: id.clone() })?;
                fixture.runtime.execute(dispatch)?;
                (fixture, TaskState::Stopped)
            }
            _ => {
                drop(fixture);
                (reopen(root.path())?, TaskState::Queued)
            }
        };
        let review = fixture
            .runtime
            .next_assessment(&check.id)?
            .ok_or("missing review")?;
        assert_manifest(&check.row(&fixture)?, &review.batch, &id, state, false)?;
    }
    Ok(())
}

#[test]
fn uncertainty_holds_review_across_recovery_without_reversing_entry() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let (id, dispatch) = review_verifier(&fixture, &check)?;
    fixture
        .executor
        .uncertain
        .store(true, std::sync::atomic::Ordering::SeqCst);
    fixture.respond(dispatch, "Partial report", None)?;
    drop(fixture);
    let fixture = reopen(root.path())?;
    check.edit(&fixture, "continue", TaskChange::Continue)?;
    fixture.process()?;
    let row = check.row(&fixture)?;
    let task = row.tasks.get(&id).ok_or("verifier absent")?;
    assert_eq!(task.state, TaskState::Uncertain);
    assert!(task.frozen.as_ref().is_some_and(|s| s.entered));
    let policy = row.assessment.get("server").ok_or("lost review")?;
    assert_eq!(
        policy.status(),
        milkdrift_runtime::AssessmentStatus::Waiting
    );
    assert!(policy.reason.contains("uncertain"));
    assert_eq!(policy.rounds, 0);
    assert!(fixture.runtime.next_assessment(&check.id)?.is_none());
    Ok(())
}
