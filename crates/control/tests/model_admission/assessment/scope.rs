//! A shared source can support multiple reviews under their own permissions.
//! Changes to one check must neither fund a retry nor disclose other tasks.
use super::{
    Arc, Fixture, MODEL, RedbStoreConfig, Review, TaskBatch, TaskChange, TaskDefinition, TaskId,
    TaskInputBinding, TaskInputValue, TestResult, WorkflowDecision, actor, guide, json,
    measurement, redirect_after_entry, reopen, summary, task, trace, use_outcome,
};
use milkdrift_blueprint::{ProtectedCheck, TaskPathAccess};
use milkdrift_persistence::{PersistenceError, TimestampMillis};
use milkdrift_runtime::{BoundaryClock, ManualClock};

fn add(
    fixture: &Fixture,
    check: &Review,
    alias: &str,
    definition: TaskDefinition,
) -> TestResult<TaskId> {
    let saved = fixture.control.edit(
        &actor()?,
        alias,
        &check.id,
        TaskBatch {
            expected_generation: check.row(fixture)?.generation,
            changes: vec![TaskChange::Add {
                alias: TaskId::new(alias)?,
                definition,
            }],
        },
    )?;
    Ok(TaskId::new(
        saved
            .acceptance
            .result
            .get("aliases")
            .and_then(|v| v.get(alias))
            .and_then(|v| v.as_str())
            .ok_or("missing alias")?,
    )?)
}

fn assess(name: &str, evidence: &TaskId) -> WorkflowDecision {
    WorkflowDecision::Assess {
        check: name.into(),
        reviewer: MODEL.into(),
        sources: vec![evidence.clone()],
        round_limit: 5,
        stall_limit: 4,
        reason: "Check the selected measurement".into(),
    }
}

fn protect(fixture: &Fixture, check: &Review) -> TestResult<[ProtectedCheck; 2]> {
    let mut verifier = summary(&check.evidence)?;
    verifier.outputs.insert(
        "verdict".into(),
        serde_json::from_value(json!({
            "required": true, "max_bytes": 64, "media_type":"text/plain"
        }))?,
    );
    let verifier = add(fixture, check, "verify", verifier)?;
    let dispatch = fixture.runtime.tick(1)?.pop().ok_or("missing verifier")?;
    fixture.respond(dispatch, "No verdict yet", None)?;
    let checks = ["server", "client"].map(|name| ProtectedCheck {
        name: name.into(),
        verifier: verifier.clone(),
        output: "verdict".into(),
        positive: name.into(),
        owner_approval: true,
    });
    guide(
        &fixture.control,
        &check.id,
        "checks",
        WorkflowDecision::Amend {
            reason: "Require both observations".into(),
            checks: checks.to_vec(),
        },
    )?;
    Ok(checks)
}

#[test]
fn two_checks_can_read_a_publication_but_cannot_issue_the_same_probe_twice() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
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
    let starts = fixture.runtime.tick(2)?;
    assert_eq!(starts.len(), 2);
    let before = check.row(&fixture)?;
    let publication = before
        .tasks
        .get(&check.evidence)
        .and_then(|t| t.effective_result())
        .and_then(|r| r.outputs.get("model_response"))
        .ok_or("missing source")?;
    for dispatch in starts {
        let id = TaskId::new(dispatch.node().as_str())?;
        let source = before
            .tasks
            .get(&id)
            .and_then(|t| t.frozen.as_ref())
            .ok_or("missing review")?;
        assert!(source.assessment);
        assert!(source.inputs.values().any(|value| matches!(value, TaskInputValue::Artifact {reference} if reference == publication)));
        let proposal = check.proposal(&fixture, &dispatch, "investigate", vec![trace("probe")?])?;
        fixture.respond(dispatch, "Measure latency", Some(proposal))?;
    }
    fixture.process()?;
    let after = check.row(&fixture)?;
    assert_eq!(after.admitted_tasks, before.admitted_tasks + 1);
    let mut decisions = Vec::new();
    for name in ["server", "client"] {
        let policy = after.assessment.get(name).ok_or("missing account")?;
        assert_eq!((policy.rounds, policy.streak), (1, 1));
        decisions.push(
            policy
                .decisions
                .front()
                .ok_or("missing decision")?
                .disposition
                .as_str(),
        );
    }
    decisions.sort_unstable();
    assert_eq!(decisions, ["investigate", "refused"]);
    assert_eq!(fixture.runtime.tick(2)?.len(), 1);
    Ok(())
}

#[test]
fn a_renamed_requirement_needs_its_own_grant_and_keeps_the_spent_rounds() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let [mut server, mut client] = protect(&fixture, &check)?;
    for name in ["server", "client"] {
        guide(
            &fixture.control,
            &check.id,
            name,
            assess(name, &check.evidence),
        )?;
        fixture.process()?;
    }
    let starts = fixture.runtime.tick(2)?;
    assert_eq!(starts.len(), 2);
    for dispatch in starts {
        let proposal = check.proposal(&fixture, &dispatch, "ask", vec![])?;
        fixture.respond(dispatch, "Which measurement?", Some(proposal))?;
    }
    fixture.process()?;
    server.name = "renamed".into();
    client.owner_approval = false;
    guide(
        &fixture.control,
        &check.id,
        "rename",
        WorkflowDecision::Amend {
            reason: "Label the server and change who can approve the client".into(),
            checks: vec![server, client],
        },
    )?;
    drop(fixture);
    let fixture = reopen(root.path())?;
    let saved = check.row(&fixture)?;
    assert!(!saved.assessment.contains_key("renamed"));
    let old = saved
        .assessment
        .get("server")
        .ok_or("lost earlier review")?;
    assert_eq!(old.status(), "disabled");
    let prior = saved.assessment.get("client").ok_or("lost client review")?;
    assert_eq!((prior.rounds, prior.streak), (1, 1));
    let decision = assess("renamed", &check.evidence);
    let mut exhausted = decision.clone();
    if let WorkflowDecision::Assess {
        round_limit,
        stall_limit,
        ..
    } = &mut exhausted
    {
        *round_limit = 1;
        *stall_limit = 1;
    }
    assert!(
        fixture
            .control
            .preview_direction(&actor()?, &check.id, saved.generation, &exhausted)
            .is_err()
    );
    guide(&fixture.control, &check.id, "new-grant", decision)?;
    let current = check.row(&fixture)?;
    let renamed = current
        .assessment
        .get("renamed")
        .ok_or("missing new grant")?;
    assert_eq!((renamed.rounds, renamed.streak), (1, 1));
    assert!(renamed.source.is_none() && renamed.decisions.is_empty());
    assert_eq!(
        current.assessment.get("server").map(|p| &p.decisions),
        Some(&old.decisions)
    );
    Ok(())
}

#[test]
fn redirect_compares_the_original_frozen_input_after_the_workflow_value_changes() -> TestResult {
    for old in [true, false] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::prepare(&fixture, 5, 4)?;
        let text = |value: &str| TaskInputValue::Text { text: value.into() };
        let bind = |value: &str| TaskChange::BindInput {
            name: "sample".into(),
            value: text(value),
        };
        check.edit(&fixture, "first", bind("cold"))?;
        let mut original = measurement()?;
        original.inputs.insert(
            "input".into(),
            TaskInputBinding::Supplied {
                name: "sample".into(),
                optional: false,
            },
        );
        add(&fixture, &check, "measure", original)?;
        let probe = fixture.runtime.tick(1)?.pop().ok_or("missing probe")?;
        check.edit(&fixture, "change", bind("warm"))?;
        redirect_after_entry(&check, &fixture)?;
        fixture.respond(probe, "Late reading", None)?;
        drop(fixture);
        let fixture = reopen(root.path())?;
        let dispatch = check.launch(&fixture)?;
        let mut reader = task("New title", "Measure the selected sample")?;
        reader.inputs.insert(
            "renamed".into(),
            TaskInputBinding::Inline {
                value: text(if old { "cold" } else { "warm" }),
            },
        );
        let proposal = check.proposal(
            &fixture,
            &dispatch,
            "investigate",
            vec![TaskChange::Add {
                alias: TaskId::new("renamed")?,
                definition: reader,
            }],
        )?;
        fixture.respond(dispatch, "Compare", Some(proposal))?;
        fixture.process()?;
        let policy = check.policy(&fixture)?;
        let decision = policy.decisions.front().ok_or("missing decision")?;
        assert_eq!(
            decision.disposition,
            if old { "refused" } else { "investigate" },
            "{decision:?}"
        );
        assert_eq!(decision.tasks.len(), usize::from(!old));
    }
    Ok(())
}

#[test]
fn withdrawing_review_before_redirect_cannot_erase_an_entered_manual_probe() -> TestResult {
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
    check.edit(&fixture, "direct", trace("manual")?)?;
    let dispatch = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("missing measurement")?;
    redirect_after_entry(&check, &fixture)?;
    fixture.respond(dispatch, "Late result", None)?;
    drop(fixture);
    let fixture = reopen(root.path())?;
    guide(
        &fixture.control,
        &check.id,
        "reauthorize",
        assess("objective", &check.evidence),
    )?;
    let dispatch = check.launch(&fixture)?;
    let proposal = check.proposal(&fixture, &dispatch, "investigate", vec![trace("repeat")?])?;
    fixture.respond(dispatch, "Measure again", Some(proposal))?;
    fixture.process()?;
    let policy = check.policy(&fixture)?;
    let decision = policy.decisions.front().ok_or("missing decision")?;
    assert_eq!(decision.disposition, "refused");
    assert!(decision.reason.contains("already tried"), "{decision:?}");
    assert!(decision.tasks.is_empty());
    Ok(())
}

#[test]
fn reordering_claims_cannot_distinguish_two_readers() -> TestResult {
    let root = tempfile::tempdir()?;
    let mut scopes = Vec::new();
    let mut reader = task("Inspect", "Inspect the observed latency")?;
    for folder in ["a", "b"] {
        let path = root.path().join(folder);
        std::fs::create_dir(&path)?;
        scopes.push(
            milkdrift_authority::FilesystemScope::from_canonical_host_path(
                &path.canonicalize()?,
                [milkdrift_authority::AccessMode::Read].into(),
            )?,
        );
        reader.paths.push(TaskPathAccess {
            path: path.to_string_lossy().into_owned(),
            write: false,
        });
    }
    let fixture = Fixture::with_paths(
        root.path(),
        Arc::new(super::SystemBoundaryClock),
        RedbStoreConfig::new(root.path()),
        "read-only",
        super::super::FixturePaths(scopes),
    )?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let dispatch = check.launch(&fixture)?;
    use_outcome(&mut reader, &check.evidence);
    let mut changes = Vec::new();
    for name in ["one", "two"] {
        changes.push(TaskChange::Add {
            alias: TaskId::new(name)?,
            definition: reader.clone(),
        });
        reader.paths.reverse();
    }
    let proposal = check.proposal(&fixture, &dispatch, "investigate", changes)?;
    fixture.respond(dispatch, "Compare", Some(proposal))?;
    fixture.process()?;
    let policy = check.policy(&fixture)?;
    let decision = policy.decisions.front().ok_or("missing decision")?;
    assert_eq!(decision.disposition, "refused");
    assert!(decision.reason.contains("already tried"), "{decision:?}");
    assert!(decision.tasks.is_empty());
    Ok(())
}

struct StoreTime(Arc<ManualClock>);
impl milkdrift_redb_store::StoreClock for StoreTime {
    fn now(&self) -> Result<TimestampMillis, PersistenceError> {
        self.0
            .now()
            .map_err(|error| PersistenceError::InvalidDocument(error.to_string()))
    }
}

#[test]
fn disabling_review_releases_a_stopped_source_and_expired_detail_cannot_be_selected() -> TestResult
{
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let config = RedbStoreConfig::new(root.path()).with_clock(Arc::new(StoreTime(clock.clone())));
    let fixture = Fixture::with_time(root.path(), clock.clone(), config)?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let mut optional = measurement()?;
    optional.required = false;
    let source = add(&fixture, &check, "optional", optional)?;
    let decision = assess("objective", &source);
    guide(&fixture.control, &check.id, "select", decision.clone())?;
    check.edit(
        &fixture,
        "stop",
        TaskChange::Stop {
            task: source.clone(),
        },
    )?;
    clock.advance(31 * 24 * 60 * 60 * 1000)?;
    for _ in 0..8 {
        if !fixture.runtime.process_expiry()? {
            break;
        }
    }
    assert!(check.row(&fixture)?.tasks.contains_key(&source));
    guide(
        &fixture.control,
        &check.id,
        "disable",
        WorkflowDecision::DisableAssessment {
            check: "objective".into(),
            reason: "Retire the optional reading".into(),
        },
    )?;
    for _ in 0..8 {
        if !fixture.runtime.process_expiry()? {
            break;
        }
    }
    let after = check.row(&fixture)?;
    assert!(!after.tasks.contains_key(&source));
    assert!(
        fixture
            .control
            .preview_direction(&actor()?, &check.id, after.generation, &decision)
            .is_err()
    );
    assert_eq!(check.row(&fixture)?, after);
    Ok(())
}

#[test]
fn an_absent_optional_output_cannot_justify_a_second_measurement() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let dispatch = check.launch(&fixture)?;
    let mut definition = measurement()?;
    definition.outputs.insert(
        "extra".into(),
        serde_json::from_value(json!({
            "required":false, "max_bytes":64
        }))?,
    );
    let proposal = check.proposal(
        &fixture,
        &dispatch,
        "investigate",
        vec![TaskChange::Add {
            alias: TaskId::new("sample")?,
            definition,
        }],
    )?;
    fixture.respond(dispatch, "Measure", Some(proposal))?;
    fixture.process()?;
    let probe = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("missing measurement")?;
    let id = TaskId::new(probe.node().as_str())?;
    fixture.respond(probe, "No optional report", None)?;
    let dispatch = check.launch(&fixture)?;
    let mut retry = summary(&id)?;
    retry.inputs.insert(
        "report".into(),
        TaskInputBinding::TaskOutput {
            task: id.clone(),
            output: "extra".into(),
            optional: true,
        },
    );
    let mut proposal = check.proposal(
        &fixture,
        &dispatch,
        "investigate",
        vec![TaskChange::Add {
            alias: TaskId::new("repeat")?,
            definition: retry,
        }],
    )?;
    *proposal.get_mut("evidence").ok_or("missing citations")? = json!([check.evidence, id]);
    fixture.respond(dispatch, "Measure again", Some(proposal))?;
    fixture.process()?;
    let policy = check.policy(&fixture)?;
    let decision = policy.decisions.front().ok_or("missing disposition")?;
    assert_eq!(decision.disposition, "refused");
    assert!(decision.reason.contains("already tried"), "{decision:?}");
    Ok(())
}
