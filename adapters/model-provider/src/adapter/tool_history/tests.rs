use super::*;
use milkdrift_capability::ErrorClass;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn call(id: &str, name: &str) -> Value {
    json!({"id": id, "type":"function", "function":{
        "name":name, "arguments":json!({"inputs":{}}).to_string()
    }})
}

fn assistant() -> Value {
    json!({"role":"assistant","content":"","tool_calls":[call("a","process_0")]})
}

fn output(text: &str) -> Value {
    json!({"text": text,"reference":{"identity":"result","media_type":"text/plain",
        "size_bytes":text.len(),"digest":blake3::hash(text.as_bytes()).to_hex().as_str()}})
}

fn reply(id: &str, feedback: &Value) -> Value {
    json!({"role":"tool","tool_call_id":id,"content":feedback.to_string()})
}

#[test]
fn spends_only_the_escaped_bytes_needed_and_protects_the_latest_round() -> TestResult {
    let text = "✓\n\"\\\t".repeat(90);
    let stdout = output(&text);
    let mut success =
        json!({"failure":null,"status":"success","outputs":{"stdout":stdout},"remaining_calls":3});
    let mut failed = json!({"status":"failure","outputs":{"stderr":output(&"compiler error".repeat(50))},
        "failure":InvocationFailure::new(ErrorClass::InvalidRequest,false,"compile","build failed",None)?});
    let wire = json!({"messages":[
        {"role":"user","content":"Build the project."},
        assistant(), reply("a",&failed),
        assistant(), reply("a",&success),
        assistant(), reply("a",&success),
        {"role":"assistant","content":"","tool_calls":[call("a","process_0"),call("b","process_1")]},
        reply("a",&success), reply("b",&failed)
    ]});
    let mut expected = wire.clone();
    *success
        .pointer_mut("/outputs/stdout")
        .ok_or("missing stdout")? =
        json!({"reference":stdout.get("reference"),"omitted_bytes":text.len()});
    *expected
        .pointer_mut("/messages/4")
        .ok_or("missing first success")? = reply("a", &success);
    let saving = serde_json::to_vec(&wire)?.len() - serde_json::to_vec(&expected)?.len();
    assert!(saving > text.len());
    let mut actual = wire.clone();
    fit(&mut actual, 0)?;
    assert_eq!(actual, wire);
    fit(&mut actual, saving)?;
    assert_eq!(actual, expected);

    *expected
        .pointer_mut("/messages/6")
        .ok_or("missing second success")? = reply("a", &success);
    let mut actual = wire.clone();
    fit(&mut actual, saving + 1)?;
    assert_eq!(actual, expected);

    let diagnostic = failed
        .pointer_mut("/outputs/stderr")
        .ok_or("missing stderr")?;
    *diagnostic = json!({"reference":diagnostic.get("reference"),
        "omitted_bytes":diagnostic.pointer("/reference/size_bytes")});
    *expected
        .pointer_mut("/messages/2")
        .ok_or("missing failure")? = reply("a", &failed);
    let mut actual = wire;
    fit(&mut actual, usize::MAX)?;
    assert_eq!(actual, expected);
    Ok(())
}

#[test]
fn unknown_feedback_and_unverified_echoes_are_never_removed() -> TestResult {
    let text = "test output".repeat(100);
    let feedback = json!({"status":"success","failure":null,"outputs":{"stdout":output(&text)}});
    for extra in [
        json!({"remaining_calls": -1}),
        json!({"remaining_calls": "3"}),
        json!({"remaining_calls": 4294967296_u64}),
        json!({"remaining_calls": 1, "other": 1}),
        json!({"other": 3}),
    ] {
        let mut unknown = feedback.clone();
        unknown
            .as_object_mut()
            .ok_or("missing feedback")?
            .extend(extra.as_object().ok_or("missing extra fields")?.clone());
        let original = json!({"messages":[
            assistant(), reply("a",&unknown),
            assistant(), reply("a",&feedback)
        ]});
        let mut actual = original.clone();
        fit(&mut actual, usize::MAX)?;
        assert_eq!(actual, original);
    }
    let mut invalid = feedback.clone();
    *invalid
        .pointer_mut("/outputs/stdout/reference/digest")
        .ok_or("missing digest")? = json!("0".repeat(64));
    let mut invalid_size = feedback.clone();
    *invalid_size
        .pointer_mut("/outputs/stdout/reference/size_bytes")
        .ok_or("missing size")? = json!(1);
    let mut missing = feedback.clone();
    *missing
        .pointer_mut("/outputs/stdout")
        .ok_or("missing stdout")? = json!({"text":text});
    let mut tiny = feedback.clone();
    *tiny
        .pointer_mut("/outputs/stdout")
        .ok_or("missing stdout")? = output("ok");

    let original = json!({"messages":[
        {"role":"user","content":feedback.to_string()},
        {"role":"assistant","tool_calls":[call("a","read_file")]}, reply("a",&feedback),
        assistant(), reply("wrong",&feedback),
        assistant(), reply("a",&invalid),
        assistant(), reply("a",&invalid_size),
        assistant(), reply("a",&missing),
        assistant(), reply("a",&tiny),
        assistant(), {"role":"tool","tool_call_id":"a","content":"broken json"},
        assistant(), reply("a",&feedback)
    ]});
    let mut actual = original.clone();
    fit(&mut actual, usize::MAX)?;
    assert_eq!(actual, original);
    Ok(())
}
