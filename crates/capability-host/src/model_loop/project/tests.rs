use super::*;
use milkdrift_model::{FinishReason, Usage};
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

#[test]
fn large_reads_drop_whole_earlier_exchanges_and_keep_the_goal_and_latest_result() -> TestResult {
    let goal = message(MessageRole::User, "Keep this exact goal".into(), None)?;
    let task = super::super::ModelTaskRequest::new(
        vec![goal.clone()],
        vec![],
        None,
        None,
        1024,
        false,
        Default::default(),
    )?;
    let mut history = vec![goal, instructions(12)?];
    for id in 0..8 {
        let name = format!("read_{id}");
        let call = ToolCall::new(&name, "inspect_project", BoundedJson::new(json!({}))?)?;
        history.push(
            message(MessageRole::Assistant, String::new(), None)?.with_tool_calls(vec![call])?,
        );
        history.push(message(
            MessageRole::ToolResult,
            format!("data_{id} {}", "x".repeat(12_000)),
            Some(name),
        )?);
    }
    let session = Session {
        used: 8,
        original_messages: 2,
        ..Session::default()
    };
    let next = session.request(&task, history, &tools()?)?;
    let encoded = serde_json::to_string(&next)?;
    assert!(encoded.contains("Keep this exact goal") && encoded.contains("omitted for space"));
    assert!(!encoded.contains("read_0") && !encoded.contains("data_0"));
    assert!(encoded.contains("read_7") && encoded.contains("data_7"));
    for (index, entry) in next.messages().iter().skip(3).enumerate() {
        assert_eq!(
            entry.role(),
            if index % 2 == 0 {
                MessageRole::Assistant
            } else {
                MessageRole::ToolResult
            }
        );
    }
    let huge = vec![
        instructions(1)?,
        message(MessageRole::Assistant, "z".repeat(33_000), None)?,
    ];
    assert!(Session::default().request(&task, huge, &[]).is_err());
    Ok(())
}

fn proposal(actions: &[(&str, Value)]) -> TestResult<ModelResponse> {
    let mut calls = Vec::new();
    for (id, (name, args)) in actions.iter().enumerate() {
        calls.push(ToolCall::new(
            format!("id_{id}"),
            *name,
            BoundedJson::new(args.clone())?,
        )?);
    }
    let plain = calls.is_empty();
    Ok(ModelResponse::new(
        if plain {
            "All checks passed".into()
        } else {
            String::new()
        },
        None,
        calls,
        if plain {
            FinishReason::Stop
        } else {
            FinishReason::ToolCalls
        },
        Usage {
            input_units: None,
            output_units: None,
            cached_input_units: None,
            cost_micros: None,
            currency: None,
        },
        Default::default(),
    )?)
}

fn result(ok: bool) -> String {
    observed(
        ok,
        "test result",
        if ok { "" } else { "expected 12, got 7" },
    )
}

fn observed(ok: bool, stdout: &str, stderr: &str) -> String {
    let report = json!({"success":ok,"exit_code":if ok{0}else{1},"stdout":stdout,"stderr":stderr});
    json!({"status":if ok{TerminalStatus::Success}else{TerminalStatus::Failure},"outputs":{"worker_result":{"reference":{"identity":"worker:1"},"text":report.to_string()}}}).to_string()
}

fn text(message: &Message) -> TestResult<&str> {
    let [ContentPart::Text { text }] = message.parts() else {
        return Err("missing message text".into());
    };
    Ok(text)
}

#[test]
fn check_first_can_succeed_without_an_edit_and_failure_points_to_the_actual_problem() -> TestResult
{
    let prompt = instructions(4)?;
    assert!(text(&prompt)?.contains("may run_checks first"));
    assert!(text(&prompt)?.contains("cannot remove files"));
    assert!(text(&prompt)?.contains("explain the blocker"));
    let check = proposal(&[(CHECK, json!({}))])?;
    let mut session = Session::default();
    let mut attempts = Vec::new();
    session.advance(&check, vec![prompt], 4, |n, _, call| {
        attempts.push((n, call.map(|c| c.name().to_owned())));
        Ok(result(true))
    })?;
    assert_eq!(attempts, vec![(1, Some(CHECK.into()))]);
    assert_eq!(
        session.receipt.as_ref().and_then(|r| r.get("call")),
        Some(&json!(1))
    );

    let problem = "Unexpected entry \"nightwatch\". Leave only the requested files.";
    let progress = "Earlier tests passed.\n".repeat(150);
    let raw = observed(false, &progress, problem);
    let mut session = Session::default();
    let Next::Continue(history) = session.advance(&check, vec![], 3, |_, _, _| Ok(raw.clone()))?
    else {
        return Err("unchecked completion".into());
    };
    let failure = text(history.last().ok_or("missing feedback")?)?;
    assert!(failure.contains("Check 1 failed (exit 1). 2 calls left"));
    assert!(failure.contains("Avoid unrelated edits"));
    assert!(failure.ends_with(&format!("\n{problem}\n{progress}")));
    assert!(session.receipt.is_none());
    Ok(())
}

#[test]
fn a_short_prior_check_survives_eviction_only_until_a_new_check() -> TestResult {
    let initial = super::super::ModelTaskRequest::new(
        vec![instructions(12)?],
        vec![],
        None,
        None,
        1024,
        false,
        Default::default(),
    )?;
    let check = proposal(&[(CHECK, json!({}))])?;
    let read = proposal(&[("read_file", json!({"path":"planner.rs"}))])?;
    for first in [proposal(&[])?, check.clone()] {
        let mut session = Session::default();
        let mut current = initial.clone();
        let failure = format!("Unexpected entry \"nightwatch\". {}", "雪".repeat(100));
        for n in 1..=7 {
            let action = if n == 1 { &first } else { &read };
            let Next::Continue(history) =
                session.advance(action, current.messages().to_vec(), 12, |index, _, _| {
                    assert_eq!(index, n);
                    Ok(if n == 1 {
                        observed(false, "", &failure)
                    } else {
                        observed(true, &format!("file {n} {}", "x".repeat(11_500)), "")
                    })
                })?
            else {
                return Err("missing recovery".into());
            };
            current = session.request(&current, history, &tools()?)?;
            if n == 2 {
                let encoded = serde_json::to_string(&current)?;
                assert_eq!(encoded.matches("Unexpected entry").count(), 1);
                assert!(!encoded.contains("failure excerpt"));
            }
        }
        let note = text(current.messages().get(1).ok_or("missing omission notice")?)?;
        assert!(note.contains("Check 1 failure excerpt"));
        assert!(note.contains("Unexpected entry \"nightwatch\""));
        assert!(note.ends_with("..."));
        let latest = text(current.messages().last().ok_or("missing latest data")?)?;
        assert!(latest.contains("file 7") && latest.contains(&"x".repeat(11_500)));
        assert!(session.receipt.is_none());

        let Next::Continue(history) =
            session.advance(&check, current.messages().to_vec(), 12, |_, _, _| {
                Ok(result(true))
            })?
        else {
            return Err("missing report".into());
        };
        let final_turn = session.request(&current, history, &tools()?)?;
        assert!(final_turn.tools().is_empty());
        assert!(!serde_json::to_string(&final_turn)?.contains("Unexpected entry"));
        assert!(session.failed_check.is_none());
        assert_eq!(
            session.receipt.as_ref().and_then(|r| r.get("call")),
            Some(&json!(8))
        );
    }
    Ok(())
}

#[test]
fn exhausted_checks_keep_a_bounded_utf8_excerpt_or_explain_missing_output() -> TestResult {
    let mut session = Session::default();
    let check = proposal(&[(CHECK, json!({}))])?;
    let first = observed(false, &format!("bad input {}", "🎨".repeat(80)), "\n");
    let failure = session
        .advance(&check, vec![], 2, |_, _, _| Ok(first.clone()))
        .err()
        .ok_or("unexpected success")?;
    assert!(failure.summary().contains("Call 1 (exit 1). bad input 🎨"));
    assert!(failure.summary().ends_with("..."));
    assert!(failure.summary().len() < 360);
    assert!(session.receipt.is_none());
    let missing = session
        .feedback(&observed(false, "", ""), true, 0)
        .err()
        .ok_or("unexpected success")?;
    assert!(missing.summary().contains("No diagnostic output."));
    Ok(())
}

#[test]
fn quotes_and_escape_sequences_never_enlarge_the_omission_notice() -> TestResult {
    let mut session = Session {
        used: 1,
        ..Session::default()
    };
    let plain = session.omission(&[])?;
    let output = observed(false, "", &"\u{0}\"🎨".repeat(90));
    session.feedback(&output, true, 4)?;
    let note = session.omission(&[])?;
    assert!(text(&note)?.contains("Check 1 failure excerpt"));
    assert!(text(&note)?.ends_with("..."));
    assert!(serde_json::to_vec(&note)?.len() <= serde_json::to_vec(&plain)?.len());
    // The failed exchange itself is still available. Omit only the older calls.
    let retained = message(
        MessageRole::ToolResult,
        "retained".into(),
        Some("call".into()),
    )?;
    assert_eq!(session.omission(&[retained])?, plain);
    Ok(())
}

#[test]
fn only_closed_project_commands_reach_the_image() -> TestResult {
    assert_eq!(tools()?.len(), 5);
    assert_eq!(
        command("apply_patch", &json!({"path":"fresh","new":"one"}))?
            .pointer("/inputs/command/argv"),
        Some(&json!([HELPER, "patch", "fresh", "", "one"]))
    );
    for (name, args, argv) in [
        (
            "inspect_project",
            json!({"paths":["a","b"]}),
            json!([HELPER, "inspect", "a", "b"]),
        ),
        (
            "read_file",
            json!({"path":"lib.rs","symbol":"build","count":7}),
            json!([HELPER, "read", "lib.rs", "@build", "7"]),
        ),
        (
            "apply_patch",
            json!({"path":"b","revision":"1234567890123456","new":"first\nsecond"}),
            json!([HELPER, "replace", "b", "1234567890123456", "first\nsecond"]),
        ),
        ("inspect_changes", json!({}), json!([HELPER, "changes"])),
        (CHECK, json!({}), json!([HELPER, "check"])),
    ] {
        assert_eq!(
            command(name, &args)?.pointer("/inputs/command/argv"),
            Some(&argv)
        );
    }
    for (name, args) in [
        ("process_0", json!({})),
        ("build_0", json!({"argv":["/usr/bin/true"]})),
        (CHECK, json!({"argv":["other"]})),
        ("read_file", json!({"path":"a","line":0})),
        ("read_file", json!({"path":"a","symbol":"b","line":7})),
        (
            "apply_patch",
            json!({"path":"a","old":"a","revision":"x","new":"b"}),
        ),
        ("inspect_project", json!({"paths":vec!["a";9]})),
        ("read_file", json!({"path":"a\0b"})),
    ] {
        assert!(command(name, &args).is_err());
    }
    Ok(())
}

#[test]
fn a_claim_triggers_a_check_and_feedback_then_one_repair_and_retest() -> TestResult {
    let mut session = Session::default();
    let answer = proposal(&[])?;
    let next = session.advance(&answer, vec![], 3, |n, request, call| {
        assert_eq!(n, 1);
        assert!(call.is_none());
        assert_eq!(
            request.pointer("/inputs/command/argv"),
            Some(&json!([HELPER, "check"]))
        );
        Ok(result(false))
    })?;
    let Next::Continue(history) = next else {
        return Err("accepted unchecked completion".into());
    };
    assert!(session.receipt.is_none());
    assert!(serde_json::to_string(&history)?.contains("expected 12, got 7"));
    let fix = proposal(&[("apply_patch", json!({"path":"a","old":"7","new":"12"}))])?;
    let mut entered = Vec::new();
    let next = session.advance(&fix, history, 3, |n, request, _| {
        entered.push((
            n,
            request
                .pointer("/inputs/command/argv/1")
                .cloned()
                .unwrap_or_default(),
        ));
        Ok(result(true))
    })?;
    assert_eq!(entered, vec![(2, json!("patch")), (3, json!("check"))]);
    let Next::Continue(messages) = next else {
        return Err("missing final report".into());
    };
    assert_eq!(
        session.receipt.as_ref().and_then(|r| r.get("call")),
        Some(&json!(3))
    );
    assert!(matches!(
        session.advance(&answer, messages, 3, |_, _, _| Err(rejected("extra call")))?,
        Next::Done
    ));
    Ok(())
}

#[test]
fn neither_an_edit_nor_old_success_can_satisfy_the_final_check() -> TestResult {
    let mut session = Session::default();
    let check = proposal(&[
        (CHECK, json!({})),
        ("apply_patch", json!({"path":"a","old":"","new":"text"})),
        (CHECK, json!({})),
    ])?;
    assert!(
        session
            .advance(&check, vec![], 3, |n, _, _| Ok(result(n != 3)))
            .is_err()
    );
    assert!(session.receipt.is_none());
    let mut forged: Value = serde_json::from_str(&result(true))?;
    assert_eq!(session.used, 0);
    *forged.get_mut("status").ok_or("missing status")? = json!(TerminalStatus::Failure);
    assert!(session.feedback(&forged.to_string(), true, 0).is_err());
    assert!(session.feedback("{}", true, 0).is_err());
    assert!(session.receipt.is_none());
    Ok(())
}

#[test]
fn validates_the_whole_batch_and_preserves_uncertain_entry() -> TestResult {
    let mut session = Session::default();
    let first = ("inspect_project", json!({}));
    for actions in [
        vec![first.clone(), ("process_0", json!({}))],
        vec![
            first.clone(),
            ("build_0", json!({"argv":["/usr/bin/true"]})),
        ],
        vec![first.clone(); 3],
    ] {
        assert!(
            session
                .advance(&proposal(&actions)?, vec![], 3, |_, _, _| Ok(result(true)))
                .is_err()
        );
        assert_eq!(session.used, 0);
    }
    let batch = proposal(&[first, (CHECK, json!({}))])?;
    let error = session
        .advance(&batch, vec![], 3, |_, _, _| {
            Err(AdapterError::external_failure("lost"))
        })
        .err()
        .ok_or("missing error")?;
    assert_eq!(error.kind(), crate::AdapterFailureKind::ExternalFailure);
    assert_eq!(session.used, 1);
    Ok(())
}
