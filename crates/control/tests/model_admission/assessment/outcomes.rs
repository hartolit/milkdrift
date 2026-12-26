//! Permission to compare two results must follow their evidence.
use super::{
    Fixture, Review, TaskChange, TaskId, TaskInputBinding, TaskInputValue, TaskState, TestResult,
    json, measurement, summary, task, use_outcome,
};
use milkdrift_capability::{ErrorClass, InvocationFailure};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Comparison {
    DifferentOutcomes,
    RepeatedOutcome,
    DifferentOutputs,
    SameViaOutput,
    SameBytes,
    DifferentFailures,
    RewordedFailure,
}

#[test]
fn different_settled_outcomes_admit_both_readers() -> TestResult {
    compare(Comparison::DifferentOutcomes)
}

#[test]
fn same_settled_outcome_refuses_both_readers() -> TestResult {
    compare(Comparison::RepeatedOutcome)
}

#[test]
fn different_named_publications_admit_both_readers() -> TestResult {
    compare(Comparison::DifferentOutputs)
}

#[test]
fn one_publication_as_an_outcome_and_as_a_named_output_is_still_one_measurement() -> TestResult {
    compare(Comparison::SameViaOutput)
}

#[test]
fn a_second_handle_with_the_same_content_refuses_both_readers() -> TestResult {
    compare(Comparison::SameBytes)
}

#[test]
fn classified_failures_can_differ_without_named_outputs() -> TestResult {
    compare(Comparison::DifferentFailures)
}

#[test]
fn a_changed_error_message_or_retry_delay_does_not_make_another_failure() -> TestResult {
    compare(Comparison::RewordedFailure)
}

fn fail(fixture: &Fixture, code: &str, detail: &str, retry_ms: u64) -> TestResult {
    *fixture
        .executor
        .failure
        .lock()
        .map_err(|_| "fixture failure lock")? = Some(InvocationFailure::new(
        ErrorClass::Provider,
        true,
        code,
        detail,
        Some(retry_ms),
    )?);
    Ok(())
}

fn compare(mode: Comparison) -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let failures = matches!(
        mode,
        Comparison::DifferentFailures | Comparison::RewordedFailure
    );
    if failures {
        fail(&fixture, "timeout", "First measurement expired", 5)?;
    }
    let check = Review::prepare(&fixture, 5, 4)?;
    let dispatch = check.launch(&fixture)?;
    let proposal = check.proposal(
        &fixture,
        &dispatch,
        "investigate",
        vec![TaskChange::Add {
            alias: TaskId::new("probe")?,
            definition: measurement()?,
        }],
    )?;
    fixture.respond(dispatch, "Measure", Some(proposal))?;
    fixture.process()?;
    let probe = fixture
        .runtime
        .tick(1)?
        .pop()
        .ok_or("missing measurement")?;
    let second = TaskId::new(probe.node().as_str())?;
    if failures {
        let code = if mode == Comparison::DifferentFailures {
            "overloaded"
        } else {
            "timeout"
        };
        fail(&fixture, code, "Second measurement failed", 12)?;
    }
    let response = if mode == Comparison::SameBytes {
        "The slow path includes client setup"
    } else {
        "Warm request took 700 milliseconds"
    };
    fixture.respond(probe, response, None)?;
    let before = check.row(&fixture)?;
    let first = &check.evidence;
    let results = [first, &second].map(|id| {
        let task = before.tasks.get(id).ok_or("missing producer")?;
        assert_eq!(
            task.state,
            if failures {
                TaskState::Failed
            } else {
                TaskState::Completed
            }
        );
        task.effective_result().ok_or("missing result")
    });
    let [a, b] = results;
    let (a, b) = (a?, b?);
    if failures {
        assert!(a.outputs.is_empty() && b.outputs.is_empty());
    } else {
        let a = a
            .outputs
            .get("model_response")
            .ok_or("missing first publication")?;
        let b = b
            .outputs
            .get("model_response")
            .ok_or("missing second publication")?;
        assert_ne!(a.identity(), b.identity());
        assert_eq!(a.digest() == b.digest(), mode == Comparison::SameBytes);
    }
    let dispatch = check.launch(&fixture)?;
    let mut changes = Vec::new();
    for (alias, src) in [
        ("setup", first),
        (
            "warm",
            if matches!(
                mode,
                Comparison::RepeatedOutcome | Comparison::SameViaOutput
            ) {
                first
            } else {
                &second
            },
        ),
    ] {
        let definition = if mode == Comparison::DifferentOutputs
            || mode == Comparison::SameViaOutput && alias == "warm"
        {
            summary(src)?
        } else {
            let mut reader = task("Summarize", "Read the concise report.")?;
            use_outcome(&mut reader, src);
            reader
        };
        changes.push(TaskChange::Add {
            alias: TaskId::new(alias)?,
            definition,
        });
    }
    let mut proposal = check.proposal(&fixture, &dispatch, "investigate", changes)?;
    *proposal.get_mut("evidence").ok_or("missing citations")? = json!([first, second]);
    fixture.respond(dispatch, "Process each measurement", Some(proposal))?;
    fixture.process()?;
    let policy = check.policy(&fixture)?;
    let last = policy.decisions.front().ok_or("missing decision")?;
    assert_eq!((policy.rounds, policy.streak), (2, 2));
    if matches!(
        mode,
        Comparison::RepeatedOutcome
            | Comparison::SameViaOutput
            | Comparison::SameBytes
            | Comparison::RewordedFailure
    ) {
        assert_eq!(last.disposition, "refused", "{last:?}");
        assert!(last.tasks.is_empty() && last.reason.contains("already tried"));
        assert!(fixture.runtime.tick(2)?.is_empty());
    } else {
        assert_eq!(last.disposition, "investigate", "{last:?}");
        assert_eq!(last.tasks.len(), 2);
        let started = fixture.runtime.tick(2)?;
        assert_eq!(started.len(), 2);
        let row = check.row(&fixture)?;
        for id in &last.tasks {
            let start = row
                .tasks
                .get(id)
                .and_then(|task| task.frozen.as_ref())
                .ok_or("reader did not start")?;
            if let Some(TaskInputBinding::SettledOutcome { task }) =
                start.definition.inputs.get("failure")
            {
                let original = before.tasks.get(task).ok_or("missing producer")?;
                assert_eq!(
                    start.inputs.get("failure"),
                    Some(&TaskInputValue::Json {
                        value: json!({"task":task,"state": original.state, "result":original.effective_result()}),
                    })
                );
            }
        }
        for reader in started {
            fixture.respond(reader, "Comparison", None)?;
        }
    }
    Ok(())
}

#[test]
fn two_future_readers_need_distinct_evidence_before_a_batch_can_proceed() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let check = Review::prepare(&fixture, 5, 4)?;
    let dispatch = check.launch(&fixture)?;
    let producer = TaskId::new("probe")?;
    let mut reader = task("Read", "Read the trace")?;
    use_outcome(&mut reader, &producer);
    let proposal = check.proposal(
        &fixture,
        &dispatch,
        "investigate",
        vec![
            TaskChange::Add {
                alias: producer.clone(),
                definition: measurement()?,
            },
            TaskChange::Add {
                alias: TaskId::new("reader")?,
                definition: reader,
            },
            TaskChange::Add {
                alias: TaskId::new("again")?,
                definition: summary(&producer)?,
            },
        ],
    )?;
    fixture.respond(dispatch, "Measure", Some(proposal))?;
    fixture.process()?;
    let policy = check.policy(&fixture)?;
    let decision = policy.decisions.front().ok_or("missing decision")?;
    assert_eq!(decision.disposition, "refused");
    assert!(
        decision.reason.contains("until their inputs settle"),
        "{decision:?}"
    );
    assert!(decision.tasks.is_empty());
    assert_eq!(check.row(&fixture)?.admitted_tasks, 2);
    Ok(())
}

#[test]
fn a_reader_of_future_output_uses_its_frozen_publication_after_restart() -> TestResult {
    for repeat in [true, false] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let check = Review::prepare(&fixture, 5, 4)?;
        let dispatch = check.launch(&fixture)?;
        let producer = TaskId::new("probe")?;
        let proposal = check.proposal(
            &fixture,
            &dispatch,
            "investigate",
            vec![
                TaskChange::Add {
                    alias: producer.clone(),
                    definition: measurement()?,
                },
                TaskChange::Add {
                    alias: TaskId::new("reader")?,
                    definition: summary(&producer)?,
                },
            ],
        )?;
        fixture.respond(dispatch, "Measure", Some(proposal))?;
        fixture.process()?;
        let probe = fixture
            .runtime
            .tick(1)?
            .pop()
            .ok_or("missing measurement")?;
        let measured = TaskId::new(probe.node().as_str())?;
        fixture.respond(probe, "Warm measurement", None)?;
        let reader = fixture.runtime.tick(1)?.pop().ok_or("missing reader")?;
        fixture.respond(reader, "Review", None)?;
        drop(fixture);
        let fixture = super::reopen(root.path())?;
        let dispatch = check.launch(&fixture)?;
        let mut reader = task("Read", "Read the report")?;
        use_outcome(
            &mut reader,
            if repeat { &measured } else { &check.evidence },
        );
        let mut proposal = check.proposal(
            &fixture,
            &dispatch,
            "investigate",
            vec![TaskChange::Add {
                alias: TaskId::new("alternative")?,
                definition: reader,
            }],
        )?;
        *proposal.get_mut("evidence").ok_or("missing citations")? =
            json!([check.evidence, measured]);
        fixture.respond(dispatch, "Read", Some(proposal))?;
        fixture.process()?;
        let policy = check.policy(&fixture)?;
        let decision = policy.decisions.front().ok_or("missing disposition")?;
        if repeat {
            assert_eq!(decision.disposition, "refused");
            assert!(decision.reason.contains("already tried"), "{decision:?}");
        } else {
            assert_eq!(decision.disposition, "investigate", "{decision:?}");
        }
        assert_eq!((policy.rounds, policy.streak), (2, 2));
    }
    Ok(())
}
