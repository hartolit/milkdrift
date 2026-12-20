//! Exercise offline verification against real scheduler and reporter commits.
use super::{InvocationAllowance, TestResult, context, replace_task, request, runtime_and_store};
use milkdrift_blueprint::{MAX_TASK_OUTPUT_BYTES, TaskOutputDeclaration, WorkflowCreate};
use milkdrift_capability::{
    ArtifactReference, ErrorClass, InvocationEvent, InvocationEventKind, InvocationFailure,
    InvocationTerminal, OperationId, SideEffectClass, TerminalStatus,
};
use milkdrift_persistence::WorkflowStore;
use milkdrift_runtime::{ManualClock, RuntimeError, TaskState, WorkflowRecord};
use serde_json::{Value, json};
use std::sync::Arc;

fn ready() -> TestResult<WorkflowCreate> {
    let mut create = request()?;
    create
        .tasks
        .first_mut()
        .ok_or("task absent")?
        .definition
        .inputs
        .clear();
    Ok(create)
}

fn failed(status: TerminalStatus) -> TestResult<InvocationEventKind> {
    let failure = InvocationFailure::new(
        ErrorClass::Transport,
        false,
        "interrupted",
        "Connection lost",
        None,
    )?;
    Ok(InvocationEventKind::Terminal {
        terminal: InvocationTerminal::new(
            status,
            Vec::new(),
            Some(failure),
            None,
            SideEffectClass::None,
        )?,
    })
}

#[test]
fn converted_failure_keeps_publications_and_rejects_reordered_or_changed_evidence() -> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, executor, control, store) = runtime_and_store(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1_000)),
        1,
    )?;
    let output = |name: &str| -> TestResult<InvocationEventKind> {
        Ok(InvocationEventKind::Output {
            name: name.into(),
            reference: ArtifactReference::new(
                name,
                blake3::hash(name.as_bytes()).to_hex().to_string(),
                Some("text/plain".into()),
                Some(u64::try_from(name.len())?),
            )?,
        })
    };
    let progress = InvocationEventKind::Progress {
        message: "partial result saved".into(),
        completed_units: None,
        total_units: None,
    };
    executor.set_script(
        OperationId::new("model.generate")?,
        vec![
            output("first")?,
            output("second")?,
            progress.clone(),
            failed(TerminalStatus::Failure)?,
        ],
    )?;
    let id = control.create(&context()?, "failure", ready()?)?.workflow;
    let dispatch = runtime.tick(1)?.pop().ok_or("dispatch absent")?;
    let invocation = dispatch.request().invocation().clone();
    runtime.execute(dispatch)?;
    let record = runtime.workflow(&id)?.ok_or("workflow absent")?;
    let task = record.tasks.values().next().ok_or("task absent")?;
    assert_eq!(task.state, TaskState::Failed);
    let result = task.result.as_ref().ok_or("result absent")?;
    assert_eq!(result.outputs.len(), 2);
    assert!(result.terminal.outputs().is_empty());
    WorkflowRecord::verify_import(
        store.as_ref(),
        store.workflow(&id)?.ok_or("snapshot absent")?,
    )?;

    // Keep storage's generation and accounting valid. Damage one piece of
    // typed task evidence at a time and require the specific runtime refusal.
    let reject = |path: &str, value: Value, reason: &str| -> TestResult {
        let mut row = serde_json::to_value(task)?;
        *row.pointer_mut(path).ok_or("missing field")? = value;
        let snapshot = replace_task(&store, &id, &serde_json::from_value(row)?)?;
        let observed = WorkflowRecord::verify_import(store.as_ref(), snapshot);
        assert!(
            matches!(&observed, Err(RuntimeError::InvalidHistory(message)) if message.contains(reason)),
            "{path}: {observed:?}"
        );
        Ok(())
    };
    reject("/frozen/reports/0/invocation", json!("other"), "in order")?;
    reject("/frozen/reports/1/sequence", json!(1), "in order")?;
    reject(
        "/frozen/reports/1/kind/name",
        json!("first"),
        "named output",
    )?;
    reject(
        "/frozen/reports/0/kind/reference/size_bytes",
        json!(MAX_TASK_OUTPUT_BYTES),
        "output count or byte allowance",
    )?;
    reject(
        "/result/outputs/first/identity",
        json!("other"),
        "named output",
    )?;
    reject(
        "/result/terminal/failure/code",
        json!("other"),
        "result contradicts",
    )?;
    reject("/result/recorded_at", json!(999), "execution clock")?;
    reject("/ended_at", Value::Null, "task times")?;
    reject("/cancellation_sent", json!(true), "cancellation")?;
    reject("/result", Value::Null, "lost its terminal result")?;
    let mut reports = task.frozen.as_ref().ok_or("missing start")?.reports.clone();
    reports.push(InvocationEvent::new(invocation, 5, progress)?);
    reject("/frozen/reports", json!(reports), "in order")?;
    let restored = replace_task(&store, &id, task)?;
    WorkflowRecord::verify_import(store.as_ref(), restored)?;
    assert_eq!(executor.entry_count(), 1);
    Ok(())
}

#[test]
fn converted_result_uses_the_declared_output_contract_for_an_observed_success() -> TestResult {
    let root = tempfile::tempdir()?;
    let (runtime, _, control, store) = runtime_and_store(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1_000)),
        1,
    )?;
    let mut create = ready()?;
    let definition = &mut create.tasks.first_mut().ok_or("missing task")?.definition;
    definition.outputs.insert(
        "report".into(),
        TaskOutputDeclaration {
            required: true,
            media_type: None,
            max_bytes: 4096,
        },
    );
    let id = control
        .create(&context()?, "missing-output", create)?
        .workflow;
    runtime.execute(runtime.tick(1)?.pop().ok_or("missing dispatch")?)?;
    let record = runtime.workflow(&id)?.ok_or("missing workflow")?;
    let mut task = record.tasks.values().next().ok_or("missing task")?.clone();
    assert_eq!(task.state, TaskState::Failed);
    assert_eq!(
        task.reason.as_deref(),
        Some("required output report was not published")
    );
    let result = task.result.as_mut().ok_or("missing result")?;
    assert_eq!(result.terminal.status(), TerminalStatus::Success);
    WorkflowRecord::verify_import(
        store.as_ref(),
        store.workflow(&id)?.ok_or("missing snapshot")?,
    )?;

    // A changed terminal and matching result can still contradict the task outcome.
    result.terminal = InvocationTerminal::new(
        TerminalStatus::Cancelled,
        Vec::new(),
        None,
        None,
        SideEffectClass::None,
    )?;
    let start = task.frozen.as_mut().ok_or("missing start")?;
    start.reports = vec![InvocationEvent::new(
        start.dispatch.request().invocation().clone(),
        1,
        InvocationEventKind::Terminal {
            terminal: result.terminal.clone(),
        },
    )?];
    let snapshot = replace_task(&store, &id, &task)?;
    assert!(
        matches!(WorkflowRecord::verify_import(store.as_ref(), snapshot),
        Err(RuntimeError::InvalidHistory(message)) if message.contains("result contradicts"))
    );
    Ok(())
}

#[test]
fn uncertain_terminal_keeps_charging_and_refuses_a_changed_ledger_after_restart() -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let authority = Arc::new(InvocationAllowance(Some(8)));
    let id = {
        let (runtime, executor, control, store) =
            runtime_and_store(root.path(), authority.clone(), clock.clone(), 1)?;
        executor.set_script(
            OperationId::new("model.generate")?,
            vec![failed(TerminalStatus::Uncertain)?],
        )?;
        let id = control.create(&context()?, "uncertain", ready()?)?.workflow;
        let dispatch = runtime.tick(1)?.pop().ok_or("missing dispatch")?;
        WorkflowRecord::verify_import(
            store.as_ref(),
            store.workflow(&id)?.ok_or("missing start")?,
        )?;
        clock.advance(10)?;
        runtime.execute(dispatch)?;
        id
    };
    clock.advance(25)?;
    let (runtime, executor, _, store) = runtime_and_store(root.path(), authority, clock, 1)?;
    runtime.recover()?;
    let record = runtime.workflow(&id)?.ok_or("missing workflow")?;
    let task = record.tasks.values().next().ok_or("missing task")?;
    assert_eq!(task.state, TaskState::Uncertain);
    assert!(task.ended_at.is_none());
    assert_eq!(
        task.result
            .as_ref()
            .ok_or("missing result")?
            .recorded_at
            .get(),
        1_010
    );
    assert_eq!(record.active_execution_ms, 25);
    let saved = store.workflow(&id)?.ok_or("missing snapshot")?;
    WorkflowRecord::verify_import(store.as_ref(), saved.clone())?;
    for (field, value) in [
        ("/active_execution_ms", json!(24)),
        ("/committed_allowance/duration_ms", json!(1)),
        ("/committed_allowance/invocations", Value::Null),
        ("/committed_allowance/invocations", json!(9)),
        ("/committed_allowance/units", json!(1)),
        ("/committed_allowance/concurrency", json!(1)),
        ("/spending_currency", json!("bad")),
    ] {
        let mut bad = saved.clone();
        *bad.document.pointer_mut(field).ok_or("missing account")? = value;
        assert!(
            matches!(
                WorkflowRecord::verify_import(store.as_ref(), bad),
                Err(RuntimeError::InvalidHistory(_))
            ),
            "{field}"
        );
    }
    assert!(runtime.tick(1)?.is_empty());
    assert_eq!(executor.entry_count(), 0);
    Ok(())
}
