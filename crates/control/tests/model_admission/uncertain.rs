//! Enrollment can keep a task whose preparation could not prove non-entry.
//! Neither carrying it nor holding it resolves that uncertainty.
use super::{
    CapabilityRequirement, Fixture, OperationId, Ordering, TaskBatch, TaskChange, TaskId,
    TestResult, actor,
};
use milkdrift_blueprint::{WorkflowDecision, WorkflowOperation};
use milkdrift_capability::CapabilityId;
use milkdrift_runtime::TaskState;
use serde_json::json;

#[test]
fn enrollment_holds_an_uncertain_preparation() -> TestResult {
    enroll(false)
}

#[test]
fn enrollment_carries_an_uncertain_preparation() -> TestResult {
    enroll(true)
}

fn enroll(carry: bool) -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let owner = actor()?;
    let capability = CapabilityRequirement::new(OperationId::new("model.generate")?)
        .exact(CapabilityId::new("anthropic-primary")?);
    let request = serde_json::from_value(json!({
        "title":"Review a measurement", "finish_when_settled":false,
        "tasks":[{"alias":"probe", "definition":{
            "title":"Capture the trace", "instructions":"Measure the delay.",
            "capability":capability
        }}]
    }))?;
    let workflow = fixture.control.create(&owner, "open", request)?.workflow;
    let dispatch = fixture.runtime.tick(1)?.pop().ok_or("missing probe")?;
    let id = TaskId::new(dispatch.node().as_str())?;
    let selected = dispatch.resolution();
    let decision = WorkflowDecision::Enroll {
        objective: "Investigate the cause of the delay".into(),
        reason: "Keep the original trace under review".into(),
        operations: vec![WorkflowOperation {
            capability: selected.capability().as_str().into(),
            operation: selected.operation().as_str().into(),
            generation: selected.descriptor_revision(),
            allow_tools: false,
            allow_writes: false,
        }],
        checks: vec![],
        carry: if carry { vec![id.clone()] } else { vec![] },
    };
    fixture
        .executor
        .preparation_contested
        .store(true, Ordering::SeqCst);
    fixture.runtime.execute(dispatch)?;
    let prior = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("missing workflow")?;
    let probe = prior.tasks.get(&id).ok_or("missing probe")?;
    assert_eq!(probe.state, TaskState::Uncertain);
    assert!(!probe.stop_requested);
    let start = probe.frozen.as_ref().ok_or("missing frozen start")?;
    assert!(!start.entered && start.reports.is_empty());
    assert!(start.execution_duration.is_some());
    let preview =
        fixture
            .control
            .preview_direction(&owner, &workflow, prior.generation, &decision)?;
    let [impact] = preview.tasks.as_slice() else {
        return Err("expected one affected task".into());
    };
    assert_eq!(impact.task, id);
    assert!(impact.frozen && !impact.entered);
    assert_eq!(impact.permitted, carry);
    let batch = TaskBatch {
        expected_generation: prior.generation,
        changes: vec![TaskChange::Guide {
            decision,
            preview: preview.proof,
        }],
    };
    let receipt = fixture
        .control
        .edit(&owner, "enroll", &workflow, batch.clone())?;
    drop(fixture);

    let fixture = Fixture::open(root.path())?;
    fixture.runtime.recover()?;
    assert_eq!(
        fixture.control.edit(&owner, "enroll", &workflow, batch)?,
        receipt
    );
    assert!(fixture.runtime.tick(1)?.is_empty());
    let saved = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("missing workflow")?;
    let current = saved.tasks.get(&id).ok_or("missing original probe")?;
    assert_eq!(current.state, TaskState::Uncertain);
    assert_eq!(current.stop_requested, !carry);
    assert_eq!(
        saved
            .steering
            .as_ref()
            .ok_or("missing direction")?
            .permits(current),
        carry
    );
    assert_eq!(saved.committed_allowance, prior.committed_allowance);
    let frozen = current.frozen.as_ref().ok_or("lost frozen start")?;
    assert!(!frozen.entered && frozen.reports.is_empty());
    assert_eq!(frozen.dispatch, start.dispatch);
    assert!(frozen.execution_duration.is_some());
    let document = serde_json::to_value(&saved)?;
    let memory = document.get("operations").ok_or("missing comparison")?;
    assert_eq!(memory.get("entered"), Some(&json!([])));
    assert_eq!(
        memory
            .get("reserved")
            .and_then(|r| r.get(id.as_str()))
            .and_then(|r| r.get("version")),
        Some(&json!(probe.version))
    );
    fixture.verify_import(&workflow)?;
    Ok(())
}
