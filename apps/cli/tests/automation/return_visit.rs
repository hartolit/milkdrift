//! Read projected choices through the real terminal without granting an
//! extra request to pick a task, retry a search or infer an approval.
use super::{ProtocolVersion, Server, TestResult, http, invoke_mode, negotiation, response, start};
use serde_json::json;

fn terminal(replies: Vec<String>, args: &[&str], expected: i32) -> TestResult<String> {
    let mut server = Server::new(replies)?;
    let (exit, output, errors) = invoke_mode(&server.endpoint, args, false, false)?;
    server.finish()?;
    assert_eq!(exit, expected, "{errors}");
    if expected == 0 {
        assert!(errors.is_empty());
        Ok(output)
    } else {
        assert!(output.is_empty());
        Ok(errors)
    }
}

#[test]
fn search_continues_across_empty_pages_without_skipping_or_retrying() -> TestResult {
    let args = ["workflow", "list", "--search", "delay", "--cursor", "prior"];
    let empty = json!({"items":[],"next_cursor":"next","truncated":true});
    let text = terminal(vec![negotiation(), response(empty)], &args, 0)?;
    assert!(text.contains("No matches on this page"));
    assert!(text.contains("Continue with --cursor next"));
    assert!(text.contains("same search and project options"));
    let found = json!({"items":[{"id":"review","title":"Explain delay","description":"",
        "generation":2,"state":"completed","created_at":1,"updated_at":2,"task_count":2,"expired_tasks":0}],
        "next_cursor":null,"truncated":false});
    let text = terminal(vec![negotiation(), response(found)], &args, 0)?;
    assert!(text.contains("Retained tasks  2"));
    assert!(text.contains("workflow show review"));
    assert!(!text.contains("--cursor"));
    Ok(())
}

#[test]
fn a_stale_discovery_explains_how_to_retry_without_changed_automation() -> TestResult {
    let args = ["workflow", "list", "--search", "delay"];
    let conflict = http(
        409,
        json!({
            "protocol":ProtocolVersion::CURRENT,"request_id":null,"code":"conflict",
        "message":"private reason","retryable":false,"details":{}
        })
        .to_string(),
    );
    let text = terminal(vec![negotiation(), conflict.clone()], &args, 4)?;
    assert!(text.contains("Retry from the first page"));
    assert!(text.contains("omitting --cursor"));
    assert!(!text.contains("private reason"));
    let (exit, records, errors) =
        Server::new(vec![negotiation(), conflict])?.invoke(&args, false)?;
    assert_eq!(exit, 4);
    assert!(errors.is_empty());
    let detail = records
        .first()
        .and_then(|v| v.pointer("/error/detail"))
        .ok_or("missing error")?;
    assert_eq!(
        detail,
        "exact request, generation or runtime policy conflict"
    );
    Ok(())
}

#[test]
fn ambiguous_result_returns_visible_choices_and_continuation_without_a_guess() -> TestResult {
    let mut page = start::workflow_page(3, true)?;
    *page.pointer_mut("/tasks/0/title").ok_or("missing title")? = json!("Second\nanswer");
    let text = terminal(
        vec![negotiation(), response(start::choices()?), response(page)],
        &["workflow", "result", "review"],
        2,
    )?;
    assert!(text.contains(r"Second\nanswer"));
    assert!(text.contains("milkdrift workflow result review first"));
    assert!(text.contains("workflow show review --cursor next"));
    assert!(text.contains("Choose a result above"));
    assert!(!text.contains("to find the task ID"));
    assert!(text.contains("--from TASK"));
    let text = terminal(
        vec![
            negotiation(),
            response(start::choices()?),
            response(start::workflow_page(3, false)?),
        ],
        &["workflow", "result", "review"],
        2,
    )?;
    assert!(text.contains("workflow show WORKFLOW"));
    assert!(!text.contains("Choose a result above"));
    assert!(!text.contains("workflow result review first"));
    Ok(())
}

#[test]
fn only_a_daemon_offered_answer_has_a_follow_up_command() -> TestResult {
    for offered in [None, Some("final_text")] {
        let value = json!({"text":"Answer\n{}", "text_truncated":false,"text_unavailable":false,
            "follow_up_output":offered,"digest":"combined","artifacts":["answer"],"input_digests":{},
            "outputs":{"final_text":{"artifact_id":"answer","media_type":"text/plain","bytes":6,"available":true}}});
        let text = terminal(
            vec![negotiation(), response(value)],
            &["workflow", "result", "review", "second"],
            0,
        )?;
        assert!(text.starts_with("Answer\n"));
        assert!(text.contains("Use --json"));
        assert_eq!(
            text.contains("adds a task using final_text"),
            offered.is_some()
        );
        assert_eq!(
            text.contains("workflow follow-up review 'QUESTION' --from second"),
            offered.is_some()
        );
    }
    Ok(())
}

#[test]
fn settlement_and_verifier_success_are_distinct_from_approval() -> TestResult {
    for (state, verifier, status) in [
        ("queued", "first", "Verifier  Queued"),
        ("running", "first", "Verifier  Frozen · no entry recorded"),
        ("completed", "first", "Verifier  Completed"),
        ("failed", "first", "Verifier  Failed"),
        ("uncertain", "first", "Verifier  Uncertain"),
        ("completed", "off-page", "Verifier outside this page"),
    ] {
        let mut page = start::workflow_page(2, true)?;
        let task = page
            .pointer_mut("/tasks/0")
            .and_then(|v| v.as_object_mut())
            .ok_or("missing task")?;
        task.insert("state".into(), json!(state));
        let before_entry = matches!(state, "queued" | "running");
        task.insert("entered".into(), json!(!before_entry));
        task.insert("has_result".into(), json!(state == "completed"));
        if before_entry || state == "uncertain" {
            task.insert("ended_at".into(), json!(null));
        }
        if state == "queued" {
            task.insert("started_at".into(), json!(null));
        }
        let fields = page.as_object_mut().ok_or("page")?;
        fields.insert("active_execution_ms".into(), json!(3_600_001));
        fields.insert("review".into(), json!({
            "can_assess":false,"can_withdraw_assessment":false,"can_steer":true,"can_amend":true,"can_attest":false,"is_owner":false,
            "direction":{"version":8,"objective":"Review traces","reason":"Inspect timing",
                "operations":[],"checks":[{"name":"paired","verifier":verifier,"output":"verdict",
                    "positive":"pass","owner_approval":true}],
                "approvals":{},"stopped":false,"changes":[]},
            "recent":[],"held":["first"],"protected":[],"carried":[],"outstanding":[],
            "next_decision":"Review the pause before resuming."
        }));
        let text = terminal(
            vec![negotiation(), response(page)],
            &["workflow", "show", "review"],
            0,
        )?;
        assert!(
            text.lines()
                .take(4)
                .any(|s| s.contains("Next decision  Review the pause"))
        );
        assert!(text.contains("Remaining under current limits  254 tasks  32 model batches  0 ms"));
        assert!(text.contains(status), "{text}");
        assert!(text.contains("No approval recorded."));
        assert!(text.contains(&format!("workflow task review {verifier}")));
        assert_eq!(
            text.contains(&format!("workflow result review {verifier}")),
            state == "completed"
        );
        assert!(!text.contains("Awaiting evidence approval"));
        assert!(!text.contains("Current approval"));
        assert_eq!(
            text.contains("Settled history"),
            matches!(state, "completed" | "failed")
        );
        assert_eq!(text.contains("Held outside"), before_entry);
    }
    Ok(())
}
