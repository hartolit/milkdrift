use super::{MAX_LIVE_WORKFLOW_TASKS, WorkflowManagedExecution, check_task_counts};
use milkdrift_blueprint::TaskId;
use milkdrift_capability::{InvocationId, ResolvedCapabilitySnapshotDocument};

#[test]
fn closing_holds_can_accompany_a_full_live_set_but_only_from_the_prior_generation()
-> Result<(), Box<dyn std::error::Error>> {
    let selection = ResolvedCapabilitySnapshotDocument::from_json(include_bytes!(
        "../../../../../crates/capability/tests/fixtures/resolved-capability-snapshot-v3.json"
    ))?;
    let mut next = Vec::new();
    for id in 0..=MAX_LIVE_WORKFLOW_TASKS {
        next.push(WorkflowManagedExecution {
            task: TaskId::new(format!("task-{id}"))?,
            invocation: InvocationId::new(format!("call-{id}"))?,
            accepted_generation: if id == 0 { 1 } else { 2 },
            selection: selection.body().clone(),
            entered: false,
            settled: id == 0,
        });
    }
    check_task_counts(1, &next)?;
    assert!(check_task_counts(0, &next).is_err());
    assert!(check_task_counts(next.len(), &next).is_err());
    next.first_mut().ok_or("missing closed hold")?.settled = false;
    assert!(check_task_counts(1, &next).is_err());
    Ok(())
}
