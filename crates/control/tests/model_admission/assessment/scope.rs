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

pub(super) fn schema_for(dispatch: &super::ExecutionDispatch) -> TestResult<serde_json::Value> {
    let input = dispatch
        .request()
        .inputs()
        .iter()
        .find(|input| input.name() == milkdrift_model::MODEL_TASK_INPUT_NAME)
        .ok_or("missing review input")?;
    let milkdrift_capability::InvocationValueReference::Inline { value } = input.value() else {
        return Err("expected inline review request".into());
    };
    let request =
        milkdrift_model::ModelTaskRequestDocument::from_json(&serde_json::to_vec(value.value())?)?;
    let schema = request
        .body()
        .structured_output()
        .ok_or("missing review schema")?
        .schema()
        .value();
    Ok(schema.clone())
}

#[test]
fn reviewer_schema_offers_only_observed_ids_and_handles_no_sources() -> TestResult {
    for selected in [false, true] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::enrolled(&fixture, Default::default(), None)?;
        guide(
            &fixture.control,
            &check.id,
            "assess-evidence",
            WorkflowDecision::Assess {
                check: "objective".into(),
                reviewer: MODEL.into(),
                sources: if selected {
                    vec![check.evidence.clone()]
                } else {
                    Vec::new()
                },
                round_limit: 2,
                stall_limit: 2,
                reason: "Verify the evidence scope".into(),
            },
        )?;
        let dispatch = check.launch(&fixture)?;
        let output = schema_for(&dispatch)?;
        let branches = output
            .get("oneOf")
            .and_then(serde_json::Value::as_array)
            .ok_or("missing alternatives")?;
        assert_eq!(branches.len(), 2);
        let generation = fixture.generation(&check.id, &TaskId::new(dispatch.node().as_str())?)?;
        for schema in branches {
            assert_eq!(
                schema.pointer("/properties/batch/properties/expected_generation/const"),
                Some(&json!(generation))
            );
            let changes = schema
                .pointer("/properties/batch/properties/changes")
                .ok_or("missing changes")?;
            if schema.pointer("/properties/disposition/enum")
                == Some(&json!(["investigate", "repair"]))
            {
                assert_eq!(changes.get("minItems"), Some(&json!(1)));
                assert_eq!(
                    changes.pointer("/items/oneOf/0/properties/kind/const"),
                    Some(&json!("add"))
                );
                assert_eq!(
                    changes.pointer("/items/oneOf/1/properties/kind/const"),
                    Some(&json!("revise"))
                );
                let edits = changes
                    .pointer("/items/oneOf")
                    .and_then(serde_json::Value::as_array)
                    .ok_or("missing edits")?;
                for edit in edits {
                    let fields = edit
                        .pointer("/properties/definition/properties")
                        .ok_or("missing task schema")?;
                    assert_eq!(
                        fields.pointer("/dependencies/items/type"),
                        Some(&json!("string"))
                    );
                    assert_eq!(
                        fields.pointer("/dependency_predicates/additionalProperties/enum"),
                        Some(&json!(["success", "settled"]))
                    );
                    assert_eq!(
                        fields.pointer("/outputs/additionalProperties/required"),
                        Some(&json!(["max_bytes"]))
                    );
                    assert_eq!(fields.pointer("/actions/type"), Some(&json!("null")));
                }
            } else {
                assert_eq!(changes.get("const"), Some(&json!([])));
            }
            assert_eq!(
                schema.pointer("/properties/reason/maxLength"),
                Some(&json!(256))
            );
            let evidence = schema
                .pointer("/properties/evidence")
                .ok_or("missing evidence")?;
            if selected {
                assert_eq!(
                    evidence.pointer("/items/enum"),
                    Some(&json!([check.evidence]))
                );
                assert_eq!(evidence.get("minItems"), Some(&json!(1)));
                assert_eq!(evidence.get("maxItems"), Some(&json!(1)));
            } else {
                assert_eq!(evidence.get("const"), Some(&json!([])));
                assert!(evidence.pointer("/items/enum").is_none());
            }
        }
    }
    Ok(())
}

#[test]
fn reviewer_over_byte_limit_gets_a_reason_error_even_with_an_exact_citation() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 2, 2)?;
    let dispatch = check.launch(&fixture)?;
    let mut proposal = check.proposal(&fixture, &dispatch, "investigate", vec![trace("probe")?])?;
    *proposal.get_mut("reason").ok_or("missing reason")? = json!(format!("{}…", "x".repeat(1023)));
    fixture.respond(dispatch, "Check the measurement", Some(proposal))?;
    fixture.process()?;
    let policy = check.policy(&fixture)?;
    let refusal = policy.decisions.front().ok_or("missing refusal")?;
    assert_eq!(refusal.disposition, "refused");
    assert!(refusal.reason.contains("1024 UTF-8 bytes"), "{refusal:?}");
    assert!(refusal.tasks.is_empty());
    assert!(fixture.runtime.tick(1)?.is_empty());
    Ok(())
}

pub(super) fn add(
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

pub(super) fn assess(name: &str, evidence: &TaskId) -> WorkflowDecision {
    WorkflowDecision::Assess {
        check: name.into(),
        reviewer: MODEL.into(),
        sources: vec![evidence.clone()],
        round_limit: 5,
        stall_limit: 4,
        reason: "Check the selected measurement".into(),
    }
}

pub(super) fn freeze_verifier(
    fixture: &Fixture,
    check: &Review,
) -> TestResult<(TaskId, super::ExecutionDispatch)> {
    let mut verifier = summary(&check.evidence)?;
    verifier.outputs.insert(
        "verdict".into(),
        serde_json::from_value(json!({
            "required": true, "max_bytes": 64, "media_type":"text/plain"
        }))?,
    );
    let verifier = add(fixture, check, "verify", verifier)?;
    let dispatch = fixture.runtime.tick(1)?.pop().ok_or("missing verifier")?;
    Ok((verifier, dispatch))
}

pub(super) fn protect(fixture: &Fixture, check: &Review) -> TestResult<[ProtectedCheck; 2]> {
    let (verifier, dispatch) = freeze_verifier(fixture, check)?;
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
    assert_eq!(old.status(), milkdrift_runtime::AssessmentStatus::Disabled);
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
    let fixture = Fixture::with_grant(
        root.path(),
        Arc::new(super::SystemBoundaryClock),
        RedbStoreConfig::new(root.path()),
        "read-only",
        super::super::FixtureGrant {
            paths: scopes,
            ..Default::default()
        },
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

pub(super) struct StoreTime(pub(super) Arc<ManualClock>);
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
    propose_reader_after_omission(true)
}

#[test]
fn a_new_reader_cannot_require_a_publication_already_omitted() -> TestResult {
    propose_reader_after_omission(false)
}

fn omit_publication(check: &Review, fixture: &Fixture) -> TestResult<TaskId> {
    let dispatch = check.launch(fixture)?;
    let mut definition = measurement()?;
    definition.outputs.insert(
        "extra".into(),
        serde_json::from_value(json!({
            "required":false, "max_bytes":64
        }))?,
    );
    let proposal = check.proposal(
        fixture,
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
    Ok(id)
}

fn propose_reader_after_omission(optional: bool) -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let id = omit_publication(&check, &fixture)?;
    let dispatch = check.launch(&fixture)?;
    let reviewer = TaskId::new(dispatch.node().as_str())?;
    let mut retry = summary(&id)?;
    retry.inputs.insert(
        "report".into(),
        TaskInputBinding::TaskOutput {
            task: id.clone(),
            output: "extra".into(),
            optional,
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
    let before = check.row(&fixture)?;
    fixture.process()?;
    let policy = check.policy(&fixture)?;
    let decision = policy.decisions.front().ok_or("missing disposition")?;
    assert_eq!(decision.disposition, "refused", "{decision:?}");
    let reason = if optional {
        "already tried"
    } else {
        "missing output"
    };
    assert!(decision.reason.contains(reason), "{decision:?}");
    assert!(decision.tasks.is_empty());
    let after = check.row(&fixture)?;
    let entry = after.admissions.get(&reviewer).ok_or("lost review")?;
    assert!(entry.aliases.is_empty());
    assert_eq!(after.admitted_tasks, before.admitted_tasks);
    assert_eq!(after.admitted_model_batches, before.admitted_model_batches);
    assert_eq!(after.tasks.get(&id), before.tasks.get(&id));
    assert!(fixture.runtime.tick(2)?.is_empty());
    drop(fixture);
    let fixture = reopen(root.path())?;
    fixture.process()?;
    assert_eq!(check.row(&fixture)?, after);
    Ok(())
}

#[test]
fn extending_a_review_keeps_an_inline_reader_only_with_its_publication() -> TestResult {
    for selected in [true, false] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::prepare(&fixture, 5, 4)?;
        let producer = omit_publication(&check, &fixture)?;
        let dispatch = check.launch(&fixture)?;
        let reference = check
            .row(&fixture)?
            .tasks
            .get(&producer)
            .and_then(|t| t.effective_result())
            .and_then(|r| r.outputs.get("model_response"))
            .ok_or("missing report")?
            .clone();
        let mut reader = task("Summarize", "Read the report.")?;
        reader.inputs.insert(
            "report".into(),
            TaskInputBinding::Inline {
                value: TaskInputValue::Artifact { reference },
            },
        );
        let mut proposal = check.proposal(
            &fixture,
            &dispatch,
            "investigate",
            vec![TaskChange::Add {
                alias: TaskId::new("reader")?,
                definition: reader,
            }],
        )?;
        *proposal.get_mut("evidence").ok_or("missing citations")? =
            json!([check.evidence, producer]);
        fixture.respond(dispatch, "Read", Some(proposal))?;
        fixture.process()?;
        let prior = check.policy(&fixture)?;
        let decision = prior.decisions.front().ok_or("missing disposition")?;
        assert_eq!(decision.disposition, "investigate", "{decision:?}");
        let id = decision.tasks.first().ok_or("missing reader")?;
        let mut grant = assess("objective", &check.evidence);
        if selected && let WorkflowDecision::Assess { sources, .. } = &mut grant {
            sources.push(producer);
        }
        guide(&fixture.control, &check.id, "renew", grant)?;
        let request = fixture
            .runtime
            .next_assessment(&check.id)?
            .ok_or("no review")?;
        let [TaskChange::Add { definition, .. }] = request.batch.changes.as_slice() else {
            return Err("expected one assessment".into());
        };
        let shown = super::grants::observation(&definition.instructions, id)?;
        assert_eq!(shown.is_some(), selected);
        if let Some(shown) = shown {
            assert_eq!(shown.get("version"), Some(&json!(1)));
            assert_eq!(shown.get("selected"), Some(&json!(false)));
            assert_eq!(shown.get("entered"), Some(&json!(false)));
        }
    }
    Ok(())
}

#[test]
fn an_expired_manual_failure_fences_another_check_but_not_an_owner_edit() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let config = RedbStoreConfig::new(root.path()).with_clock(Arc::new(StoreTime(clock.clone())));
    let fixture = Fixture::with_time(root.path(), clock.clone(), config)?;
    let check = Review::prepare(&fixture, 5, 4)?;
    guide(
        &fixture.control,
        &check.id,
        "withdraw",
        WorkflowDecision::DisableAssessment {
            check: "objective".into(),
            reason: "I will measure this myself.".into(),
        },
    )?;
    let mut definition = measurement()?;
    definition.required = false;
    let probe = add(&fixture, &check, "manual", definition)?;
    let dispatch = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("missing manual probe")?;
    *fixture
        .executor
        .failure
        .lock()
        .map_err(|_| "fixture failure lock")? = Some(milkdrift_capability::InvocationFailure::new(
        milkdrift_capability::ErrorClass::Provider,
        false,
        "expired",
        "No reading",
        None,
    )?);
    fixture.respond(dispatch, "No reading", None)?;
    let saved = check.row(&fixture)?;
    let failed = saved.tasks.get(&probe).ok_or("missing probe")?;
    assert_eq!(failed.state, super::TaskState::Failed);
    assert!(failed.frozen.as_ref().is_some_and(|s| s.entered));
    clock.advance(31 * 24 * 60 * 60 * 1000)?;
    assert!(
        fixture
            .runtime
            .collect_workflow_task(&check.id, saved.generation, &probe)?
    );
    drop(fixture);
    let fixture = reopen(root.path())?;
    assert!(!check.row(&fixture)?.tasks.contains_key(&probe));
    protect(&fixture, &check)?;
    guide(
        &fixture.control,
        &check.id,
        "server",
        assess("server", &check.evidence),
    )?;
    fixture.process()?;
    let dispatch = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("missing server review")?;
    let proposal = check.proposal(&fixture, &dispatch, "investigate", vec![trace("repeat")?])?;
    fixture.respond(dispatch, "Try the old measurement", Some(proposal))?;
    fixture.process()?;
    let after = check.row(&fixture)?;
    let decision = after
        .assessment
        .get("server")
        .and_then(|p| p.decisions.front())
        .ok_or("missing decision")?;
    assert_eq!(decision.disposition, "refused");
    assert!(decision.reason.contains("already tried"), "{decision:?}");
    assert!(fixture.runtime.tick(1)?.is_empty());
    check.edit(&fixture, "direct", trace("requested")?)?;
    let dispatch = fixture.runtime.tick(1)?.pop().ok_or("owner blocked")?;
    fixture.respond(dispatch, "Directly requested", None)?;
    assert_eq!(
        check.row(&fixture)?.committed_allowance.invocations,
        Some(5)
    );
    Ok(())
}
