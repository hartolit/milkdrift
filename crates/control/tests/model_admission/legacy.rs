//! Conversion must hold both saved proposals and replies from already frozen planners.
use super::{
    Fixture, ModelAdmissionStatus, TaskBatch, TaskChange, TaskId, TestResult, WorkflowId, actor,
};
use milkdrift_persistence::{LegacyWorkflowSnapshot, WorkflowCommit, WorkflowStore};
use milkdrift_runtime::WorkflowRecord;

fn project_fixture(fixture: &Fixture, workflow: &WorkflowId) -> TestResult {
    let saved = fixture
        .store
        .workflow(workflow)?
        .ok_or("missing snapshot")?;
    let record = fixture
        .runtime
        .workflow(workflow)?
        .ok_or("missing workflow")?;
    // The test store already has this identity. Give the historical fixture the next
    // generation so redb can install the projection through the ordinary guarded writer.
    let generation = saved
        .generation
        .checked_add(1)
        .ok_or("generation overflow")?;
    let mut document = saved.document;
    let fields = document.as_object_mut().ok_or("missing metadata")?;
    fields.insert("tasks".into(), serde_json::to_value(&*record.tasks)?);
    fields.insert("inputs".into(), serde_json::to_value(&record.inputs)?);
    fields.insert("schema_version".into(), 4.into());
    fields.insert("generation".into(), generation.into());
    let pending = record.tasks.values().any(|task| !task.state.is_settled());
    let historical = LegacyWorkflowSnapshot {
        workflow: workflow.clone(),
        generation,
        title: saved.title,
        description: saved.description,
        owner_actor: saved.owner_actor,
        updated_at: saved.updated_at,
        document,
        entered_invocations: saved.entered_invocations,
        managed_executions: saved.managed_executions,
        artifact_capacity: if pending {
            milkdrift_blueprint::MAX_TASK_OUTPUT_BYTES
        } else {
            0
        },
        reserved_bytes: saved.reserved_bytes,
        reserved_receipts: saved.reserved_receipts,
    };
    let projected = WorkflowRecord::project_legacy(historical)?;
    assert!(!projected.snapshot.activity.assess);
    assert_eq!(projected.snapshot.generation, generation);
    fixture.store.commit_workflow(WorkflowCommit {
        input_bindings: Vec::new(),
        task_rows: projected.task_rows,
        expected_generation: Some(saved.generation),
        snapshot: projected.snapshot,
        command: None,
    })?;
    Ok(())
}

#[test]
fn legacy_proposals_need_individual_decisions_even_after_late_delivery_and_restart() -> TestResult {
    for timing in ["frozen", "pending", "repair"] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let (workflow, source, dispatch, mut definition) = fixture.start(true)?;
        definition.actions = None;
        let batch = TaskBatch {
            expected_generation: fixture.generation(&workflow, &source)?,
            changes: vec![TaskChange::Add {
                alias: TaskId::new("research")?,
                definition,
            }],
        };
        if timing == "frozen" {
            project_fixture(&fixture, &workflow)?;
        }
        fixture.respond(dispatch, "research", Some(serde_json::to_value(&batch)?))?;
        if timing == "repair" {
            fixture
                .runtime
                .reject_model_batch(&workflow, &source, "original refusal", true)?;
        }
        let before = fixture.runtime.workflow(&workflow)?.ok_or("no workflow")?;
        if timing != "frozen" {
            project_fixture(&fixture, &workflow)?;
        }
        drop(fixture);
        let fixture = Fixture::open(root.path())?;
        fixture.process()?;
        fixture.process()?;
        let held = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("converted workflow absent")?;
        assert_eq!(held.admissions, before.admissions);
        assert_eq!(held.rejected_responses, before.rejected_responses);
        assert_eq!(held.tasks.len(), 1);
        assert!(
            fixture
                .runtime
                .next_model_response(&workflow, None)?
                .is_none()
        );
        let admission = held.admissions.get(&source).ok_or("no admission")?;
        let task = held.tasks.get(&source).ok_or("no task")?;
        assert!(task.requires_review(admission));
        for repair in [false, true] {
            assert!(
                fixture
                    .runtime
                    .admit_model_batch(&held.owner_actor, &workflow, &source, batch.clone(), repair)
                    .is_err()
            );
        }
        assert!(
            fixture
                .runtime
                .reject_model_batch(&workflow, &source, "late", false)
                .is_err()
        );
        assert!(
            fixture
                .runtime
                .refuse_model_repair(&workflow, &source, "late")
                .is_err()
        );

        let mut reviewed = batch;
        reviewed.expected_generation = held.generation;
        reviewed.changes.push(TaskChange::DismissAdmission {
            task: source.clone(),
        });
        let receipt = fixture
            .control
            .edit(&actor()?, "review", &workflow, reviewed.clone())?;
        assert_eq!(
            receipt,
            fixture
                .control
                .edit(&actor()?, "review", &workflow, reviewed)?
        );
        fixture.process()?;
        let final_state = fixture.runtime.workflow(&workflow)?.ok_or("no review")?;
        assert_eq!(final_state.tasks.len(), 2);
        assert_eq!(final_state.admitted_model_batches, 0);
        let closed = final_state.admissions.get(&source).ok_or("no decision")?;
        assert_eq!(closed.status, ModelAdmissionStatus::Dismissed);
        assert_eq!(closed.response, admission.response);
        assert!(!task.requires_review(closed));
    }
    Ok(())
}
