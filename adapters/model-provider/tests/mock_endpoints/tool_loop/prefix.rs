//! A process loop with room to keep every observed result in the conversation.

use std::sync::Arc;

use milkdrift_runtime::TaskState;
use serde_json::{Value, json};

use super::{Allow, ModelFixture, NoFaults, endpoint, process_tool, sequence, tool};
use crate::{TestResult, effect_stages::complete_response};

fn body(request: &str) -> TestResult<Value> {
    let (_, body) = request
        .split_once("\r\n\r\n")
        .ok_or("missing request body")?;
    assert!(!body.contains("private fragment"));
    Ok(serde_json::from_str(body)?)
}

fn messages(body: &Value) -> TestResult<&[Value]> {
    body.get("messages")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| "missing messages".into())
}

#[test]
fn process_turns_keep_the_prefix_and_append_fresh_feedback() -> TestResult {
    let ids = ["first", "second", "third"];
    let mut call: Value = serde_json::from_str(&tool("process_0", json!({"inputs":{}})))?;
    let mut replies = Vec::new();
    for id in ids {
        *call
            .pointer_mut("/choices/0/message/tool_calls/0/id")
            .ok_or("missing mock call ID")? = json!(id);
        replies.push(call.to_string());
    }
    replies.push(complete_response());
    let (address, server) = sequence(replies, None)?;
    let fixture = ModelFixture::with_task(
        endpoint(&address)?,
        "Run the configured process three times.",
        Arc::new(Allow),
        Arc::new(NoFaults),
        vec![process_tool()?],
        vec![],
        |request| {
            request.limits.tool_calls_per_task = 3;
            Ok(())
        },
    )?;
    let dispatch = fixture.runtime.tick(1)?.pop().ok_or("missing start")?;
    fixture.runtime.execute(dispatch)?;
    let state = fixture.state()?;
    assert_eq!(state.state, TaskState::Completed, "{state:?}");
    let result = state.result.ok_or("missing result")?;
    let usage = result.terminal.usage().ok_or("missing usage")?;
    let nested = usage.nested_work().ok_or("missing nested usage")?;
    assert_eq!(nested.invocations().process(), 3);
    assert_eq!(nested.invocations().model(), 3);

    let requests = server.join().map_err(|_| "fixture server panicked")??;
    let (first, rest) = requests.split_first().ok_or("missing first request")?;
    assert_eq!(rest.len(), ids.len());
    let mut previous = body(first)?;
    let [system, user] = messages(&previous)? else {
        return Err("expected initial system and user messages".into());
    };
    assert_eq!(system.get("role"), Some(&json!("system")));
    assert_eq!(user.get("role"), Some(&json!("user")));
    assert!(user.to_string().contains("captured project evidence"));
    assert_eq!(
        previous.pointer("/tools/0/function/name"),
        Some(&json!("process_0"))
    );

    for ((request, id), remaining) in rest.iter().zip(ids).zip([2, 1, 0]) {
        let current = body(request)?;
        let [old_system, old_user, old_history @ ..] = messages(&previous)? else {
            return Err("missing previous task".into());
        };
        let [system, user, history @ .., assistant, feedback] = messages(&current)? else {
            return Err("missing process turn".into());
        };
        assert_eq!(system, old_system);
        assert_eq!(history, old_history);
        if remaining == 0 {
            // Exhaustion appends a notice to the initial user turn for alternating chat templates.
            assert!(current.get("tools").is_none());
            let parts = user
                .get("content")
                .and_then(Value::as_array)
                .ok_or("missing final task")?;
            let [original, separator, notice] = parts.as_slice() else {
                return Err("expected original task and final notice".into());
            };
            assert_eq!(original.get("text"), old_user.get("content"));
            assert_eq!(separator.get("text"), Some(&json!("\n\n")));
            assert!(
                notice
                    .get("text")
                    .and_then(Value::as_str)
                    .is_some_and(|text| text.contains("No tool calls remain"))
            );
        } else {
            assert_eq!(user, old_user);
            assert_eq!(current.get("tools"), previous.get("tools"));
        }
        assert_eq!(assistant.get("role"), Some(&json!("assistant")));
        assert_eq!(assistant.pointer("/tool_calls/0/id"), Some(&json!(id)));
        assert_eq!(feedback.get("role"), Some(&json!("tool")));
        assert_eq!(feedback.get("tool_call_id"), Some(&json!(id)));
        let text = feedback
            .get("content")
            .and_then(Value::as_str)
            .ok_or("missing feedback")?;
        let observed: Value = serde_json::from_str(text)?;
        assert_eq!(observed.get("remaining_calls"), Some(&json!(remaining)));
        assert_eq!(
            observed.pointer("/outputs/stdout/text"),
            Some(&json!("real process tool result\n"))
        );
        previous = current;
    }
    Ok(())
}
