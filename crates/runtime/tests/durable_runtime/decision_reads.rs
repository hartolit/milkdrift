//! One task can have its own proposal and an earlier model that authored it.
use super::{
    ModelAdmissionStatus, ModelFixture, RuntimeError, TaskActionPolicy, TaskBatch, TaskChange,
    TaskId, TestResult, WorkflowId, WorkflowRecord, WorkflowStore, batch, context, model_fixture,
    request,
};
use milkdrift_blueprint::TaskInputValue;
use milkdrift_runtime::TaskSelection;
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn nested_planners(fixture: &ModelFixture) -> TestResult<(WorkflowId, TaskId, TaskId)> {
    let (runtime, control, store, faults) = fixture;
    let actor = context()?;
    let mut create = request()?;
    create.finish_when_settled = false;
    let definition = &mut create
        .tasks
        .first_mut()
        .ok_or("missing planner")?
        .definition;
    definition.inputs.clear();
    definition.actions = Some(TaskActionPolicy {
        automatic_repair: false,
        require_project_check: false,
    });
    let child_definition = definition.clone();
    let id = control.create(&actor, "initial", create)?.workflow;
    runtime.execute(runtime.tick(1)?.pop().ok_or("planner absent")?)?;
    let proposal = runtime
        .next_model_response(&id, None)?
        .ok_or("proposal absent")?;
    let source = proposal.task.id;
    let receipt = runtime.admit_model_batch(
        actor.actor().as_str(),
        &id,
        &source,
        batch(
            proposal.admission.expected_generation,
            TaskChange::Add {
                alias: TaskId::new("child")?,
                definition: child_definition,
            },
        ),
        false,
    )?;
    let child = TaskId::new(
        receipt
            .acceptance
            .result
            .pointer("/aliases/child")
            .and_then(Value::as_str)
            .ok_or("child absent")?,
    )?;
    let start = runtime.tick(1)?.pop().ok_or("child not ready")?;
    assert_eq!(start.node().as_str(), child.as_str());
    runtime.execute(start)?;
    let next = runtime
        .next_model_response(&id, None)?
        .ok_or("child proposal absent")?;
    assert_eq!(next.task.id, child);
    runtime.reject_model_batch(&id, &child, "invalid response", false)?;
    let active = store.workflow(&id)?.ok_or("active snapshot absent")?;
    let mut rejected = next.admission;
    rejected.reason = Some("invalid response".into());
    rejected.status = ModelAdmissionStatus::Rejected;
    assert_eq!(
        active.document.get("admissions"),
        Some(&json!({(child.as_str()): rejected}))
    );
    assert!(faults.take_decision_reads()?.is_empty());
    let window = runtime
        .task_window(&id, TaskSelection::One(&child))?
        .ok_or("child absent")?;
    assert_eq!(window.admissions.get(&child), Some(&rejected));
    assert_eq!(
        window
            .admissions
            .get(&source)
            .ok_or("origin absent")?
            .status,
        ModelAdmissionStatus::Accepted
    );
    assert_eq!(faults.take_decision_reads()?, vec![vec![source.clone()]]);

    control.edit(
        &actor,
        "dismiss",
        &id,
        batch(
            active.generation,
            TaskChange::DismissAdmission {
                task: child.clone(),
            },
        ),
    )?;
    assert!(runtime.next_model_response(&id, None)?.is_none());
    assert!(faults.take_decision_reads()?.is_empty());
    assert_eq!(
        store
            .workflow(&id)?
            .ok_or("workflow absent")?
            .document
            .get("admissions"),
        Some(&json!({}))
    );
    Ok((id, source, child))
}

#[test]
fn selected_planner_recovers_its_origin_but_edits_and_polls_skip_closed_proposals() -> TestResult {
    let root = tempfile::tempdir()?;
    let (id, source, child, before, usage) = {
        let fixture = model_fixture(root.path())?;
        let (id, source, child) = nested_planners(&fixture)?;
        let (runtime, _, store, _) = fixture;
        let before = runtime.workflow(&id)?.ok_or("workflow absent")?;
        (id, source, child, before, store.workflow_storage_usage()?)
    };
    let (runtime, control, store, faults) = model_fixture(root.path())?;
    runtime.recover()?;
    assert!(runtime.next_model_response(&id, None)?.is_none());
    assert!(faults.take_decision_reads()?.is_empty());
    let all: Vec<_> = before.admissions.keys().cloned().collect();
    assert_eq!(all.len(), 2);
    assert_eq!(
        before.admissions.get(&child).ok_or("child absent")?.status,
        ModelAdmissionStatus::Dismissed
    );
    for task in [&source, &child] {
        runtime.reject_model_batch(&id, task, "late rejection", true)?;
        runtime.refuse_model_repair(&id, task, "late refusal")?;
    }
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert_eq!(runtime.workflow(&id)?.as_ref(), Some(&before));
    faults.take_decision_reads()?;
    faults.take_reads()?;
    let selected = runtime
        .task_window(&id, TaskSelection::One(&child))?
        .ok_or("missing child")?;
    assert_eq!(selected.admissions, before.admissions);
    assert_eq!(faults.take_reads()?, BTreeMap::from([(child, 1)]));
    assert_eq!(faults.take_decision_reads()?, vec![all.clone()]);

    let mut after = None;
    for task in &all {
        let selection = TaskSelection::Page {
            after: after.as_ref(),
            limit: 1,
        };
        let rows = runtime
            .task_rows(&id, Some(before.generation), selection)?
            .ok_or("missing page")?;
        assert!(faults.take_decision_reads()?.is_empty());
        let window = runtime
            .task_window(&id, selection)?
            .ok_or("missing window")?;
        assert_eq!(rows.tasks, window.tasks);
        assert_eq!(window.tasks.keys().next(), Some(task));
        assert_eq!(window.admissions.len(), 1);
        assert_eq!(window.admissions.get(task), before.admissions.get(task));
        assert_eq!(faults.take_decision_reads()?, vec![vec![task.clone()]]);
        after = window.next;
    }
    assert!(after.is_none());

    // This batch needs the complete task graph but no closed decision.
    control.edit(
        &context()?,
        "mixed",
        &id,
        TaskBatch {
            expected_generation: before.generation,
            changes: vec![
                TaskChange::BindInput {
                    name: "note".into(),
                    value: TaskInputValue::Absent,
                },
                TaskChange::Finish,
            ],
        },
    )?;
    assert!(faults.take_decision_reads()?.is_empty());
    let snapshot = store.workflow(&id)?.ok_or("snapshot absent")?;
    assert_eq!(snapshot.document.get("admissions"), Some(&json!({})));
    WorkflowRecord::verify_import(store.as_ref(), snapshot)?;
    assert_eq!(
        runtime.workflow(&id)?.ok_or("workflow absent")?.admissions,
        before.admissions
    );
    assert_eq!(faults.take_decision_reads()?, vec![all, vec![]]);
    Ok(())
}

#[test]
fn guarded_decisions_refuse_missing_misdirected_or_duplicate_history() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = model_fixture(root.path())?;
    let (id, source, child) = nested_planners(&fixture)?;
    let (runtime, _, store, faults) = fixture;
    let snapshot = store.workflow(&id)?.ok_or("snapshot absent")?;
    let original = runtime.workflow(&id)?.ok_or("workflow absent")?;
    let values = serde_json::to_value(&original.admissions)?;
    let rows: BTreeMap<TaskId, Value> = serde_json::from_value(values.clone())?;
    faults.take_decision_reads()?;
    // Old sources keep closed proposals in the envelope until conversion.
    let mut historical = super::super::before_steering(snapshot.clone())?;
    assert!(historical.entered_invocations.is_empty());
    for task in original.tasks.values() {
        let start = task.frozen.as_ref().ok_or("missing planner start")?;
        assert!(start.entered && task.state.is_settled());
        historical
            .entered_invocations
            .push(start.dispatch.request().invocation().clone());
    }
    historical.entered_invocations.sort();
    *historical
        .document
        .get_mut("admissions")
        .ok_or("admissions absent")? = values;
    let upgraded = WorkflowRecord::upgrade_work_index(faults.as_ref(), historical.clone(), 39)?;
    assert_eq!(upgraded.previous, snapshot.work_index);
    assert_eq!(upgraded.work_index, snapshot.work_index);
    // Both planners succeeded. The document 6 owner stored aggregate
    // flags but no counts for these closed roots. Hash its field order.
    let mut previous_layout = historical.clone();
    previous_layout.load = None;
    previous_layout.activity.wakes = None;
    let previous = r#"{"live":{},"settled":{"count":2,"non_stopped":true,"failed":false,"unmet":false,"lineages":{}},"pending":[]}"#;
    let digest =
        blake3::hash(format!(r#"["{id}",{},{previous}]"#, original.decision_generation).as_bytes());
    previous_layout.work_index = Some(json!([
        serde_json::from_str::<Value>(previous)?,
        digest.to_string()
    ]));
    *previous_layout
        .document
        .get_mut("schema_version")
        .ok_or("missing version")? = 6.into();
    assert!(
        WorkflowRecord::upgrade_work_index(faults.as_ref(), previous_layout.clone(), 33).is_err()
    );
    previous_layout
        .document
        .as_object_mut()
        .ok_or("metadata absent")?
        .remove("account")
        .ok_or("account absent")?;
    let result = WorkflowRecord::upgrade_work_index(faults.as_ref(), previous_layout.clone(), 33)?;
    assert_eq!(result.previous, previous_layout.work_index);
    assert_ne!(result.previous, snapshot.work_index);
    assert_eq!(result.work_index, snapshot.work_index);
    assert_eq!(
        result.closed_lineages,
        BTreeMap::from([(source.clone(), 0), (child.clone(), 0)])
    );
    previous_layout.work_index = None;
    assert!(
        WorkflowRecord::upgrade_work_index(faults.as_ref(), previous_layout.clone(), 33).is_err()
    );
    let unindexed = WorkflowRecord::upgrade_work_index(faults.as_ref(), previous_layout, 27)?;
    assert_eq!(unindexed.previous, None);
    assert_eq!(unindexed.work_index, snapshot.work_index);
    assert!(faults.take_decision_reads()?.is_empty());
    historical.entered_invocations.clear();
    assert!(WorkflowRecord::from_snapshot(faults.as_ref(), historical).is_err());

    let mut first = rows.clone();
    let (last, _) = first.pop_last().ok_or("last decision absent")?;
    let head = first.keys().next().ok_or("first decision absent")?.clone();
    faults.next_decisions(first.clone())?;
    let page = runtime
        .task_window(
            &id,
            TaskSelection::Page {
                after: None,
                limit: 2,
            },
        )?
        .ok_or("window absent")?;
    assert_eq!(page.admissions, original.admissions);
    assert_eq!(
        faults.take_decision_reads()?,
        vec![vec![head.clone()], vec![last.clone()]]
    );
    faults.next_decisions(first)?;
    assert_eq!(runtime.workflow(&id)?.as_ref(), Some(&original));
    assert_eq!(
        faults.take_decision_reads()?,
        vec![vec![head], vec![last], vec![]]
    );

    faults.next_decisions(BTreeMap::new())?;
    assert!(matches!(
        runtime.workflow(&id),
        Err(RuntimeError::InvalidHistory(_))
    ));
    for (name, value) in [
        ("status", json!("pending")),
        ("receipt_key", json!("other")),
        ("expected_generation", json!(1)),
        ("aliases", json!({"child": "unrelated"})),
    ] {
        let mut damaged = rows.clone();
        *damaged
            .get_mut(&source)
            .and_then(|entry| entry.get_mut(name))
            .ok_or("field absent")? = value;
        faults.next_decisions(damaged)?;
        assert!(
            matches!(runtime.workflow(&id), Err(RuntimeError::InvalidHistory(_))),
            "{name}"
        );
    }
    for selection in [
        TaskSelection::One(&source),
        TaskSelection::Page {
            after: None,
            limit: 1,
        },
        TaskSelection::Page {
            after: Some(&child),
            limit: 2,
        },
    ] {
        faults.next_decisions(rows.clone())?;
        assert!(matches!(
            runtime.task_window(&id, selection),
            Err(RuntimeError::InvalidHistory(_))
        ));
    }
    assert_eq!(runtime.workflow(&id)?, Some(original));
    Ok(())
}
