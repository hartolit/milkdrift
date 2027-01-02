use super::*;
use milkdrift_capability::ErrorClass;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn call(id: &str, name: &str) -> Value {
    command(id, name, &json!({"inputs":{}}))
}

fn assistant() -> Value {
    json!({"role":"assistant","content":"","tool_calls":[call("a","process_0")]})
}

fn output(text: &str) -> Value {
    json!({"text": text,"reference":{"identity":"result","media_type":"text/plain",
        "size_bytes":text.len(),"digest":blake3::hash(text.as_bytes()).to_hex().as_str()}})
}

fn command(id: &str, name: &str, arguments: &Value) -> Value {
    json!({"id":id, "type":"function", "function":{
        "name":name, "arguments":arguments.to_string()
    }})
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

#[test]
fn omits_only_older_successful_arguments_after_using_verified_output() -> TestResult {
    let script = "✓\n\"\\\t".repeat(90);
    let argv = json!(["/bin/sh", "-c", script]);
    let build = json!({"argv":argv});
    let process = json!({"inputs":{"command":build}});
    let success = json!({"status":"success","failure":null,"outputs":{"stdout":output("ok")}});
    let mut failed = json!({"status":"failure","outputs":{"stderr":output(&script)},
        "failure":InvocationFailure::new(ErrorClass::InvalidRequest,false,"compile","build failed",None)?});
    let older = json!({"role":"assistant","content":"Observations","tool_calls":[
        command("a","process_0",&process), command("b","build_0",&build),
        command("c","process_0",&process), command("d","other_0",&process)
    ]});
    let wire = json!({"messages":[
        {"role":"user","content":script},
        older, reply("a",&failed), reply("b",&success), reply("c",&success), reply("d",&success),
        older, reply("a",&success), reply("b",&success), reply("c",&success), reply("d",&success)
    ]});
    let mut expected = wire.clone();
    let stderr = failed
        .pointer_mut("/outputs/stderr")
        .ok_or("missing diagnostic")?;
    *stderr = json!({"reference":stderr.get("reference"), "omitted_bytes":script.len()});
    *expected
        .pointer_mut("/messages/2")
        .ok_or("missing failure")? = reply("a", &failed);
    let output_saving = wire.to_string().len() - expected.to_string().len();
    let mut actual = wire.clone();
    fit(&mut actual, output_saving)?;
    assert_eq!(actual, expected);

    for (index, arguments) in [(1, build), (2, process)] {
        let shortage = wire.to_string().len() - expected.to_string().len() + 1;
        let text = arguments.to_string();
        let marker = json!({"omitted_argument_bytes":text.len(),
            "blake3":blake3::hash(text.as_bytes()).to_hex().as_str()});
        *expected
            .pointer_mut(&format!(
                "/messages/1/tool_calls/{index}/function/arguments"
            ))
            .ok_or("missing arguments")? = json!(marker.to_string());
        let mut actual = wire.clone();
        fit(&mut actual, shortage)?;
        assert_eq!(actual, expected);
        let mut exact = wire.clone();
        fit(
            &mut exact,
            wire.to_string().len() - expected.to_string().len(),
        )?;
        assert_eq!(exact, expected);
    }
    let mut actual = wire;
    fit(&mut actual, usize::MAX)?;
    assert_eq!(actual, expected);
    Ok(())
}

#[test]
fn keeps_commands_without_unambiguous_success_and_complete_output_evidence() -> TestResult {
    let script = "z".repeat(500);
    let valid = command("a", "process_0", &json!({"inputs":{"value":script}}));
    let success = json!({"status":"success","failure":null,"outputs":{"stdout":output("ok")}});
    let mut unverified = output("ok");
    *unverified
        .pointer_mut("/reference/digest")
        .ok_or("missing digest")? = json!("0".repeat(64));
    let mut duplicate_key = valid.clone();
    *duplicate_key
        .pointer_mut("/function/arguments")
        .ok_or("missing arguments")? = json!(format!(
        r#"{{"inputs":{{}},"inputs":{{"value":"{script}"}}}}"#
    ));
    let latest = assistant();
    let wire = json!({"messages":[
        {"role":"assistant","tool_calls":[valid,valid]}, reply("a",&success), reply("a",&success),
        {"role":"assistant","tool_calls":[valid]}, reply("b",&success),
        {"role":"assistant","tool_calls":[valid]}, reply("a",&json!({"status":"success","failure":null,"outputs":{}})),
        {"role":"assistant","tool_calls":[valid]}, reply("a",&json!({"status":"success","failure":null,
            "outputs":{"stdout":output("ok"),"stderr":unverified}})),
        {"role":"assistant","tool_calls":[valid]}, reply("a",&json!({"status":"success","failure":null,
            "outputs":{"stdout":output("ok")},"unknown":true})),
        {"role":"assistant","tool_calls":[duplicate_key]}, reply("a",&success),
        {"role":"assistant","tool_calls":[command("a","build_0",&json!({"argv":[script]}))]}, reply("a",&success),
        {"role":"assistant","tool_calls":[command("a","build_0",&json!({"argv":["/bin/sh",script],"extra":true}))]}, reply("a",&success),
        {"role":"assistant","tool_calls":[command("a","process_00",&json!({"inputs":{"value":script}}))]}, reply("a",&success),
        latest, reply("a",&success)
    ]});
    let mut actual = wire.clone();
    fit(&mut actual, usize::MAX)?;
    assert_eq!(actual, wire);
    Ok(())
}
