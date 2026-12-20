//! A task page can omit the very work that keeps the workflow waiting.
use super::{Server, TestResult, invoke_mode, negotiation, response, start};
use serde_json::{Value, json};

pub(super) fn window(running: bool) -> Value {
    let active = if running {
        json!({"rows":2,"edges":0,"checks":1,"reservations":1,"bytes":4096000})
    } else {
        json!({"rows":0,"edges":0,"checks":0,"reservations":0,"bytes":0})
    };
    json!({
        "active":active,"live_tasks":u32::from(running),"open_proposals":0,"pending_releases":0,
        "live_limit":4096,"retained_limit":16384,"active_starts":u32::from(running),
        "effective_concurrency":4,"runtime_reserved_bytes":if running { 524288 } else { 0 },
        "reserved_receipts":u32::from(running),"promised_output_bytes":if running { 2097152 } else { 0 },
        "task_bytes":32768,"model_admission_wait":null,"exhausted":[],
        "waits":{"missing_input":0,"dependencies":0,"busy":0,"uncertain":0,"stopping":0,
            "unmet":0,"exhausted_lineages":0}
    })
}

fn endpoint(path: &'static str, value: Value) -> TestResult<Server> {
    Server::with_request_hook(
        vec![negotiation(), response(value)],
        move |index, request| {
            match index {
                0 => assert!(request.starts_with(b"POST /v1/version ")),
                1 => assert!(request.starts_with(format!("GET {path} ").as_bytes())),
                _ => return Err(std::io::Error::other("unexpected extra request")),
            }
            Ok(())
        },
    )
}

fn human(mut server: Server, arguments: &[&str]) -> TestResult<String> {
    let (exit, output, errors) = invoke_mode(&server.endpoint, arguments, false, false)?;
    server.finish()?;
    assert_eq!(exit, 0, "{errors}");
    assert!(errors.is_empty());
    Ok(output)
}

#[test]
fn show_keeps_overlapping_waits_and_charges_outside_the_visible_page() -> TestResult {
    let mut page = start::workflow_page(70, true)?;
    let fields = page.as_object_mut().ok_or("missing page")?;
    fields.insert("state".into(), json!("blocked"));
    fields.insert("rejected_responses".into(), json!(3));
    fields.insert(
        "pause".into(),
        json!({"generation":2,"question":"Review the evidence"}),
    );
    fields.insert("wait_question".into(), json!("Review scope"));
    fields.insert(
        "admissions".into(),
        json!([{"task_id":"first","status":"pending","review_required":true,
            "response_digest":null,"reason":null,"receipt_key":null,"aliases":{}}]),
    );
    let capacity = json!({
        "active":{"rows":13,"edges":17,"checks":26,"reservations":9,"bytes":99999999},
        "live_tasks":9,"open_proposals":3,"pending_releases":2,"live_limit":4096,
        "retained_limit":16384,"active_starts":2,"effective_concurrency":2,
        "runtime_reserved_bytes":8145728,"reserved_receipts":12,"promised_output_bytes":18874368,
        "task_bytes":45231,"model_admission_wait":"off-page\nsource",
        "waits":{"missing_input":2,"dependencies":3,"busy":1,"uncertain":1,
            "stopping":1,"unmet":4,"exhausted_lineages":2},
        "exhausted":["concurrency","rejections","corrective_failures"]
    });
    fields.insert("capacity".into(), capacity.clone());
    let path = "/v1/workflows/review";
    let args = ["workflow", "show", "review"];
    let text = human(endpoint(path, page.clone())?, &args)?;
    for label in [
        "Live tasks + open proposals  9 + 3 of 4096",
        "Live tasks + pending executor releases  9 + 2 of 4096",
        "Retained tasks  70 of 16384",
        "Concurrent starts  2 of 2  Exhausted",
        "Consecutive rejections  3 of 3  Exhausted",
        "Corrective failures per lineage  limit 3  Exhausted",
        "13 rows  17 edges  26 checks  9 reservations  99999999 bytes",
        "Task records  45231 bytes",
        "Protected for runtime  8145728 bytes",
        "Reserved receipt slots  12",
        "Output ceilings for unsettled tasks  18874368 bytes",
        "Tasks missing input  2",
        "Tasks waiting on dependencies  3",
        "Tasks waiting for a busy resource  1",
        "Uncertain outcomes  1",
        "Stops awaiting proof  1",
        "Settled requirements still unmet  4",
        "Correction lineages at their limit  2",
        "Paused at decision 2. Review the evidence",
        "Review scope",
        r"off-page\nsource",
        "Model proposal  pending  Review required",
        "Continue with --cursor next",
    ] {
        assert!(text.contains(label), "missing {label} in {text}");
    }
    assert_eq!(text.matches("Exhausted").count(), 3);
    assert!(!text.contains("off-page\nsource"));
    let (exit, records, errors) = endpoint(path, page)?.invoke(&args, false)?;
    assert_eq!(exit, 0, "{errors}");
    let result = records.first().ok_or("missing workflow")?;
    assert_eq!(result.pointer("/value/capacity"), Some(&capacity));
    assert!(result.pointer("/value/host_capacity").is_none());
    Ok(())
}

#[test]
fn inspection_keeps_the_pause_and_policy_hold_without_offering_an_unauthorized_resume() -> TestResult
{
    let mut page = start::workflow_page(256, false)?;
    let fields = page.as_object_mut().ok_or("missing page")?;
    fields.insert("can_edit".into(), json!(false));
    fields.insert(
        "pause".into(),
        json!({"generation":2,"question":"Check the report"}),
    );
    fields.insert("wait_question".into(), json!("Check resource availability"));
    fields.insert("admitted_model_batches".into(), json!(32));
    *page
        .pointer_mut("/capacity/exhausted")
        .ok_or("missing exhausted")? = json!(["admissions", "model_batches"]);
    let text = human(
        endpoint("/v1/workflows/review", page)?,
        &["workflow", "show", "review"],
    )?;
    assert!(text.contains("Paused at decision 2. Check the report"));
    assert!(text.contains("Policy hold"));
    assert!(text.contains("Check resource availability"));
    assert!(!text.contains("milkdrift workflow resume"));
    assert!(!text.contains("Workflow waits"));
    assert!(text.contains("Task admissions  256 used  256 current limit  256 approved  Exhausted"));
    assert!(text.contains("Model batches  32 used  32 current limit  32 approved  Exhausted"));
    Ok(())
}

#[test]
fn capacity_reports_the_fresh_daemon_sample_including_protected_charges() -> TestResult {
    let mut session = start::choices()?;
    let host = json!({
        "active":{"rows":43,"edges":327,"checks":512,"reservations":32,"bytes":4294967300_u64},
        "active_limits":{"rows":40,"edges":900,"checks":512,"reservations":50,"bytes":8589934592_u64},
        "history_bytes":{"charged":750000,"protected":580000,"limit":1000000},
        "receipt_bytes":{"charged":262140,"protected":32768,"limit":262144},
        "receipt_entries":{"charged":256,"protected":4,"limit":256},
        "exhausted":["rows","checks","receipt_entries"]
    });
    session
        .as_object_mut()
        .ok_or("missing session")?
        .insert("host_capacity".into(), host.clone());
    let args = ["workflow", "capacity"];
    let text = human(endpoint("/v1/session", session.clone())?, &args)?;
    for label in [
        "Active rows  43 of 40  Exhausted",
        "Dependency edges  327 of 900",
        "Checks  512 of 512  Exhausted",
        "Execution reservations including pending releases  32 of 50",
        "Active bytes  4294967300 of 8589934592",
        "History bytes  750000 charged of 1000000  (includes 580000 protected)",
        "Receipt bytes  262140 charged of 262144  (includes 32768 protected)",
        "Receipt slots  256 charged of 256  (includes 4 protected)  Exhausted",
        "Receipts can retain submitted text",
    ] {
        assert!(text.contains(label), "missing {label} in {text}");
    }
    assert_eq!(text.matches("Exhausted").count(), 3);
    let (exit, records, errors) = endpoint("/v1/session", session)?.invoke(&args, false)?;
    assert_eq!(exit, 0, "{errors}");
    let record = records.first().ok_or("missing capacity")?;
    assert_eq!(record.get("type"), Some(&json!("workflow.capacity")));
    assert_eq!(record.get("value"), Some(&host));
    Ok(())
}

#[test]
fn capacity_does_not_invent_zeroes_or_probe_other_routes_when_absent() -> TestResult {
    let mut session = start::choices()?;
    session
        .as_object_mut()
        .ok_or("missing session")?
        .remove("host_capacity");
    let args = ["workflow", "capacity"];
    let text = human(endpoint("/v1/session", session.clone())?, &args)?;
    assert!(text.contains("unavailable for this session"));
    assert!(!text.contains("Active rows"));
    let (exit, records, errors) = endpoint("/v1/session", session)?.invoke(&args, false)?;
    assert_eq!(exit, 0, "{errors}");
    assert_eq!(
        records.first().and_then(|r| r.get("value")),
        Some(&Value::Null)
    );
    Ok(())
}

#[test]
fn show_refuses_a_page_without_its_required_wait_counts() -> TestResult {
    let mut page = start::workflow_page(1, false)?;
    page.get_mut("capacity")
        .and_then(Value::as_object_mut)
        .ok_or("missing capacity")?
        .remove("waits")
        .ok_or("missing waits")?;
    let (exit, records, errors) =
        endpoint("/v1/workflows/review", page)?.invoke(&["workflow", "show", "review"], false)?;
    assert_eq!(exit, 9, "{records:?} {errors}");
    let result = records.first().ok_or("missing failure")?;
    assert_eq!(
        result.pointer("/error/classification"),
        Some(&json!("internal_client"))
    );
    assert_eq!(result.get("value"), Some(&Value::Null));
    Ok(())
}
