//! A later repair reopens the original failure account, even when its
//! earlier sibling is outside the editor's selection.
use super::*;
use milkdrift_blueprint::{NewTask, TaskOutputDeclaration, WorkflowId};
use milkdrift_capability::{
    AdmissionConstraints, CapabilityCategory, CapabilityId, DescriptorBuilder, Locality,
};
use milkdrift_runtime::{TaskSelection, TaskState, WorkflowRecord, WorkflowState};

const ROOTS: u32 = 16;

fn settle_reports(store: Arc<RedbStore>, grant: &AuthorityGrant) -> TestResult<WorkflowRecord> {
    // The deterministic process enters with a bounded allowance and reports
    // success without publishing the output the task requires.
    let fixture = CapabilityDescriptorDocument::from_json(include_bytes!(
        "../../../capability/tests/fixtures/descriptor-v1.json"
    ))?;
    let descriptor = DescriptorBuilder::new(
        CapabilityId::new("reporter")?,
        1,
        CapabilityCategory::Process,
        AdmissionConstraints::new(1, 32)?,
        Locality::Local,
    )
    .operations(fixture.body().operations().clone())
    .build()?;
    let authority = Arc::new(GrantSetEvaluator::new(
        PolicyId::new("policy:task-control")?,
        1,
        [grant.clone()],
        BTreeMap::new(),
    )?);
    let clock = Arc::new(SystemBoundaryClock);
    let runtime = Arc::new(TaskRuntime::new(
        store.clone(),
        Arc::new(DeterministicExecutor::new(descriptor)),
        authority.clone(),
        clock.clone(),
        Arc::new(SequentialIdGenerator::new("reports", 1)?),
    ));
    let control = TaskControlService::new(runtime.clone(), authority, clock, store);
    let editor = context(grant)?;
    let mut create = request()?;
    create.limits.corrective_failures = 2;
    let mut report = create.tasks.pop().ok_or("missing report")?;
    report.definition.required = false;
    report.definition.outputs.insert(
        "report".into(),
        TaskOutputDeclaration {
            required: true,
            media_type: None,
            max_bytes: 4096,
        },
    );
    for i in 0..ROOTS {
        create.tasks.push(NewTask {
            alias: TaskId::new(format!("sample-{i}"))?,
            definition: report.definition.clone(),
        });
    }
    report.definition.corrective_of = Some(TaskId::new("sample-0")?);
    create.tasks.push(report);
    let id = control.create(&editor, "create", create)?.workflow;
    for _ in 0..=ROOTS {
        runtime.execute(runtime.tick(1)?.pop().ok_or("report did not start")?)?;
    }
    let settled = control.workflow(&editor, &id)?.ok_or("missing workflow")?;
    assert!(settled.wait_question.is_none());
    assert_eq!(
        settled.committed_allowance.invocations,
        Some(u64::from(ROOTS) + 1)
    );
    assert!(settled.tasks.values().all(|task| {
        task.state == TaskState::Failed
            && task.reason.as_deref() == Some("required output report was not published")
    }));
    Ok(settled)
}

fn check_closed(store: &RedbStore, id: &WorkflowId, root: &TaskId) -> TestResult {
    let snapshot = store.workflow(id)?.ok_or("lost workflow")?;
    let settled = snapshot
        .work_index
        .as_ref()
        .and_then(|index| index.pointer("/0/settled"))
        .ok_or("missing settlement index")?;
    assert_eq!(settled.get("lineages"), Some(&serde_json::json!({})));
    assert_eq!(settled.get("closed_roots"), Some(&ROOTS.into()));
    assert_eq!(settled.get("closed_failures"), Some(&(ROOTS + 1).into()));
    assert_eq!(
        store.workflow_closed_lineage(id, snapshot.generation, root)?,
        2
    );
    Ok(())
}

#[test]
fn reopening_one_closed_root_preserves_its_spending_through_stop_and_replay() -> TestResult {
    let directory = tempfile::tempdir()?;
    let template = editor_grant()?;
    let grant =
        AuthorityGrantBuilder::new(GrantId::new("grant:reports")?, 1, template.actor().clone())
            .resources(template.resources().clone())
            .operations(template.operations().clone())
            .budget(AuthorityBudget {
                invocations: Some(64),
                ..template.budget()
            })
            .build()?;
    let editor = context(&grant)?;
    let settled = settle_reports(Arc::new(RedbStore::open(directory.path())?), &grant)?;
    let id = &settled.id;
    let root = settled
        .tasks
        .values()
        .find_map(|task| task.definition.corrective_of.as_ref())
        .ok_or("missing first repair")?;
    let neighbor = settled
        .tasks
        .values()
        .find(|task| &task.id != root && task.definition.corrective_of.is_none())
        .ok_or("missing independent report")?;
    let mut repair = neighbor.definition.clone();
    repair.corrective_of = Some(root.clone());
    let add = TaskChange::Add {
        alias: TaskId::new("retry")?,
        definition: repair,
    };
    let (batch, receipt) = {
        let store = Arc::new(RedbStore::open(directory.path())?);
        let (control, runtime) = service(store.clone(), [grant.clone()], BTreeMap::new())?;
        runtime.recover()?;
        check_closed(&store, id, root)?;
        let edit = |key, expected_generation, changes| {
            control.edit(
                &editor,
                key,
                id,
                TaskBatch {
                    expected_generation,
                    changes,
                },
            )
        };
        let pause = edit(
            "pause",
            settled.generation,
            vec![TaskChange::Wait {
                question: "Try a different report?".into(),
            }],
        )?;
        let resume = TaskChange::Resume {
            pause_generation: pause.generation,
        };
        let paused = store.workflow(id)?.ok_or("missing pause")?;
        let usage = store.workflow_storage_usage()?;
        // Continue must include the earlier sibling's failure before the
        // batch can release the pause.
        let premature = vec![resume.clone(), add.clone(), TaskChange::Continue];
        assert!(matches!(
            edit("premature", pause.generation, premature),
            Err(ControlError::Runtime(RuntimeError::InvalidCommand(reason)))
                if reason.contains(root.as_str()) && reason.contains("2 failed tasks")
        ));
        assert!(
            store
                .workflow_receipt(editor.actor().as_str(), "premature")?
                .is_none()
        );
        assert_eq!(store.workflow(id)?, Some(paused));
        assert_eq!(store.workflow_storage_usage()?, usage);
        check_closed(&store, id, root)?;

        let batch = TaskBatch {
            expected_generation: pause.generation,
            changes: vec![add],
        };
        let receipt = control.edit(&editor, "retry", id, batch.clone())?;
        control.authorize(&editor, id, AuthorityOperation::InspectRun, "view-repair")?;
        let window = runtime
            .task_window(id, TaskSelection::One(&neighbor.id))?
            .ok_or("missing task window")?;
        assert_eq!(
            window.pause.map(|hold| hold.generation),
            Some(pause.generation)
        );
        assert_eq!(window.capacity.live_tasks, 1);
        assert_eq!(window.capacity.exhausted_lineages, 1);
        assert_eq!(window.capacity.unmet, 0);
        let reason = window
            .header
            .activity
            .wait_question
            .ok_or("lost failure hold")?;
        assert!(reason.contains(root.as_str()) && reason.contains("2 failed tasks"));
        assert_eq!(
            store.workflow_closed_lineage(id, receipt.generation, &neighbor.id)?,
            1
        );
        let resumed = edit("resume", receipt.generation, vec![resume])?;
        assert!(runtime.tick(1)?.is_empty());
        let retry = receipt
            .acceptance
            .result
            .pointer("/aliases/retry")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing repair identity")?;
        let stop = edit(
            "stop",
            resumed.generation,
            vec![TaskChange::Stop {
                task: TaskId::new(retry)?,
            }],
        )?;
        check_closed(&store, id, root)?;
        edit(
            "finish",
            stop.generation,
            vec![TaskChange::Continue, TaskChange::Finish],
        )?;
        (batch, receipt)
    };

    let (control, store) = open(directory.path(), [grant.clone()], BTreeMap::new())?;
    let usage = store.workflow_storage_usage()?;
    assert_eq!(control.edit(&editor, "retry", id, batch.clone())?, receipt);
    let mut changed = batch.clone();
    changed.changes.push(TaskChange::Continue);
    assert!(matches!(
        control.edit(&editor, "retry", id, changed),
        Err(ControlError::Runtime(RuntimeError::Persistence(
            PersistenceError::WorkflowIdempotencyConflict { .. }
        )))
    ));
    let finished = control.workflow(&editor, id)?.ok_or("lost workflow")?;
    assert_eq!(finished.state, WorkflowState::Completed);
    assert_eq!(finished.committed_allowance, settled.committed_allowance);
    assert_eq!(finished.admitted_tasks, settled.admitted_tasks + 1);
    for (task, original) in &settled.tasks {
        assert_eq!(finished.tasks.get(task), Some(original));
    }
    drop(control);
    let revocations = BTreeMap::from([(grant.identity().clone(), 1)]);
    let (revoked, _) = service(store.clone(), [grant], revocations)?;
    assert!(matches!(
        revoked.edit(&editor, "retry", id, batch),
        Err(ControlError::AuthorizationDenied { reasons, .. }) if reasons.contains(&DecisionReasonCode::Revoked)
    ));
    assert_eq!(store.workflow_storage_usage()?, usage);
    check_closed(&store, id, root)
}
