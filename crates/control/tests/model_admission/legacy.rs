//! Conversion holds saved proposals and future replies from frozen or queued planners.
#[path = "legacy/damaged.rs"]
mod damaged;

use super::{
    Fixture, ModelAdmissionStatus, TaskBatch, TaskChange, TaskDefinition, TaskId, TestResult,
    WorkflowId, actor,
};
use milkdrift_blueprint::TaskInputValue;
use milkdrift_persistence::{
    LegacyWorkflowSnapshot, PersistenceError, StoredTaskPage, WorkflowAdmissionSelection,
    WorkflowCommandReceipt, WorkflowCommit, WorkflowImport, WorkflowReader, WorkflowStore,
};
use milkdrift_runtime::WorkflowRecord;
use serde_json::Value;
use std::collections::BTreeMap;

impl Fixture {
    pub(super) fn verify_import(&self, workflow: &WorkflowId) -> TestResult {
        WorkflowRecord::verify_import(
            self.store.as_ref(),
            self.store.workflow(workflow)?.ok_or("missing snapshot")?,
        )?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Source {
    Embedded,
    Addressed,
}

// Runtime must rebuild the index from the rows that now carry the review
// holds. The original task rows are still installed until that check succeeds.
struct Staged<'a>(&'a WorkflowImport);

impl WorkflowReader for Staged<'_> {
    fn workflow_expired_task(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        _task: &TaskId,
    ) -> Result<Option<serde_json::Value>, PersistenceError> {
        assert_eq!(workflow, &self.0.snapshot.workflow);
        assert_eq!(generation, self.0.snapshot.generation);
        Ok(None)
    }

    fn workflow_expired_tasks(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        _after: Option<&TaskId>,
        _limit: u16,
    ) -> Result<StoredTaskPage, PersistenceError> {
        assert_eq!(workflow, &self.0.snapshot.workflow);
        assert_eq!(generation, self.0.snapshot.generation);
        Ok(StoredTaskPage {
            items: Vec::new(),
            next: None,
        })
    }

    fn workflow_tasks(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        after: Option<&TaskId>,
        limit: u16,
    ) -> Result<StoredTaskPage, PersistenceError> {
        assert_eq!(workflow, &self.0.snapshot.workflow);
        assert_eq!(generation, self.0.snapshot.generation);
        assert!(after.is_none() && self.0.task_rows.len() <= usize::from(limit));
        Ok(StoredTaskPage {
            items: self.0.task_rows.clone().into_iter().collect(),
            next: None,
        })
    }

    fn workflow_inputs(
        &self,
        workflow: &WorkflowId,
        generation: u64,
    ) -> Result<BTreeMap<String, TaskInputValue>, PersistenceError> {
        assert_eq!(workflow, &self.0.snapshot.workflow);
        assert_eq!(generation, self.0.snapshot.generation);
        Ok(self.0.inputs.clone())
    }

    fn workflow_closed_lineage(
        &self,
        _: &WorkflowId,
        _: u64,
        _: &TaskId,
    ) -> Result<u32, PersistenceError> {
        Err(PersistenceError::InvalidDocument(
            "closed lineage proofs are unavailable before conversion".into(),
        ))
    }

    fn workflow_admissions(
        &self,
        _: &WorkflowId,
        _: u64,
        _: WorkflowAdmissionSelection<'_>,
    ) -> Result<BTreeMap<TaskId, Value>, PersistenceError> {
        Err(PersistenceError::InvalidDocument(
            "proposals are still embedded".into(),
        ))
    }

    fn workflow_receipt(
        &self,
        _: &str,
        _: &str,
    ) -> Result<Option<WorkflowCommandReceipt>, PersistenceError> {
        Err(PersistenceError::InvalidDocument(
            "index projection cannot issue or recover commands".into(),
        ))
    }
}

fn project_fixture(fixture: &Fixture, workflow: &WorkflowId, source: Source) -> TestResult {
    let mut saved = fixture
        .store
        .workflow(workflow)?
        .ok_or("missing snapshot")?;
    let record = fixture
        .runtime
        .workflow(workflow)?
        .ok_or("missing workflow")?;
    // The historical envelope included every entry, including planners
    // whose replies were already available when the owner stopped.
    saved.entered_invocations = record
        .tasks
        .values()
        .filter_map(|task| task.frozen.as_ref())
        .filter(|start| start.entered)
        .map(|start| start.dispatch.request().invocation().clone())
        .collect();
    saved.entered_invocations.sort();
    let generation = saved.generation;
    // The old sources reserved only the stop and remaining execution
    // records. These fixtures have no tools, inputs or progress reports.
    saved.activity.wakes = None;
    saved.load = None;
    saved.reserved_bytes = 0;
    saved.reserved_receipts = 0;
    for task in record
        .tasks
        .values()
        .filter(|task| !task.state.is_settled())
    {
        assert!(!task.stop_requested);
        assert!(task.definition.tools.is_empty() && task.definition.inputs.is_empty());
        saved.reserved_receipts += 1;
        saved.reserved_bytes += 2 * 262_144;
        if let Some(start) = &task.frozen {
            assert!(start.reports.is_empty());
            saved.reserved_bytes -= 2;
        } else {
            saved.reserved_bytes +=
                131_072 + u64::try_from(serde_json::to_vec(&task.definition)?.len())?;
        }
    }
    let historical = (saved.reserved_bytes, saved.reserved_receipts);
    let fields = saved.document.as_object_mut().ok_or("missing metadata")?;
    let retained = fields
        .remove("recent_acceptances")
        .ok_or("missing acceptance history")?;
    fields.remove("account").ok_or("missing current account")?;
    // Historical stores predate the separate generation for format feedback.
    let feedback = fields.remove("feedback_basis");
    fields.insert("inputs".into(), serde_json::to_value(&record.inputs)?);
    let mut projected = match source {
        Source::Embedded => {
            fields.insert("tasks".into(), serde_json::to_value(&*record.tasks)?);
            fields.insert("schema_version".into(), 4.into());
            let pending = record.tasks.values().any(|task| !task.state.is_settled());
            WorkflowRecord::project_legacy(LegacyWorkflowSnapshot {
                workflow: workflow.clone(),
                generation,
                title: saved.title,
                description: saved.description,
                owner_actor: saved.owner_actor,
                updated_at: saved.updated_at,
                document: saved.document,
                entered_invocations: saved.entered_invocations,
                managed_executions: saved.managed_executions,
                artifact_capacity: if pending {
                    record
                        .admitted_tasks
                        .checked_mul(milkdrift_blueprint::MAX_TASK_OUTPUT_BYTES)
                        .ok_or("capacity overflow")?
                } else {
                    0
                },
                reserved_bytes: saved.reserved_bytes,
                reserved_receipts: saved.reserved_receipts,
            })?
        }
        Source::Addressed => {
            fields.insert("schema_version".into(), 5.into());
            saved.work_index = None;
            let rows = fixture
                .store
                .workflow_tasks(workflow, generation, None, 200)?;
            assert!(rows.next.is_none());
            WorkflowRecord::project_addressed(saved, rows.items.into_iter().collect())?
        }
    };
    assert!(!projected.snapshot.activity.assess);
    assert_eq!(projected.snapshot.generation, generation);
    assert!(projected.inputs.is_empty());
    let physical = match source {
        Source::Embedded => 20,
        Source::Addressed => 25,
    };
    let upgrade = WorkflowRecord::upgrade_work_index(
        &Staged(&projected),
        projected.snapshot.clone(),
        physical,
    )?;
    assert_eq!(upgrade.previous, projected.snapshot.work_index);
    assert!(upgrade.reserved_bytes > historical.0);
    assert!(upgrade.reserved_receipts > historical.1);
    projected.snapshot.work_index = upgrade.work_index;
    projected.snapshot.load = Some(upgrade.load);
    projected.snapshot.reserved_bytes = upgrade.reserved_bytes;
    projected.snapshot.reserved_receipts = upgrade.reserved_receipts;
    // Install the projection in this disposable store. Only this guarded write
    // advances the generation, so conversion itself must preserve it above.
    let next = generation.checked_add(1).ok_or("generation overflow")?;
    projected.snapshot.entered_invocations =
        projected.snapshot.open_outputs.keys().cloned().collect();
    projected.snapshot.generation = next;
    // The test overlays the verified legacy projection on a live fixture
    // which already has its own receipts. Preserve that existing window.
    let fields = projected
        .snapshot
        .document
        .as_object_mut()
        .ok_or("missing metadata")?;
    assert_eq!(
        fields.insert("schema_version".into(), 8.into()),
        Some(7.into())
    );
    assert!(
        fields
            .insert("recent_acceptances".into(), retained)
            .is_none()
    );
    if let Some(basis) = feedback {
        assert!(fields.insert("feedback_basis".into(), basis).is_none());
    }
    projected
        .snapshot
        .document
        .as_object_mut()
        .ok_or("missing metadata")?
        .insert("generation".into(), next.into());
    fixture.store.commit_workflow(WorkflowCommit {
        method_activation: None,
        project_guard: None,
        project_id: None,
        released_pins: Default::default(),
        lineage_changes: upgrade
            .closed_lineages
            .into_iter()
            .map(|(root, count)| (root, Some(count)))
            .collect(),
        input_bindings: Vec::new(),
        task_rows: projected.task_rows,
        expected_generation: Some(generation),
        snapshot: projected.snapshot,
        command: None,
    })?;
    fixture.verify_import(workflow)
}

#[test]
fn legacy_proposals_need_individual_decisions_even_after_late_delivery_and_restart() -> TestResult {
    check_individual_review(Source::Embedded)
}

#[test]
fn addressed_planners_need_review_for_saved_replies_late_replies_and_repairs() -> TestResult {
    check_individual_review(Source::Addressed)
}

fn add_task(expected_generation: u64, definition: TaskDefinition) -> TestResult<TaskBatch> {
    Ok(TaskBatch {
        expected_generation,
        changes: vec![TaskChange::Add {
            alias: TaskId::new("research")?,
            definition,
        }],
    })
}

fn check_individual_review(layout: Source) -> TestResult {
    for timing in ["frozen", "pending", "repair"] {
        let root = tempfile::tempdir()?;
        let fixture = Fixture::open(root.path())?;
        let (workflow, source, dispatch, mut definition) = fixture.start(true)?;
        definition.actions = None;
        let batch = add_task(fixture.generation(&workflow, &source)?, definition)?;
        if timing == "frozen" {
            project_fixture(&fixture, &workflow, layout)?;
        }
        fixture.respond(dispatch, "research", Some(serde_json::to_value(&batch)?))?;
        if timing == "repair" {
            fixture
                .runtime
                .reject_model_batch(&workflow, &source, "original refusal", true)?;
        }
        let before = fixture.runtime.workflow(&workflow)?.ok_or("no workflow")?;
        if timing != "frozen" {
            let candidate = fixture
                .runtime
                .next_model_response(&workflow, None)?
                .ok_or("saved response was not eligible before conversion")?;
            assert_eq!(candidate.task.id, source);
            assert_eq!(candidate.admission.repair_allowed, timing == "repair");
            project_fixture(&fixture, &workflow, layout)?;
        }
        drop(fixture);
        let fixture = Fixture::open(root.path())?;
        fixture.runtime.recover()?;
        fixture.process()?;
        fixture.process()?;
        let held = fixture
            .runtime
            .workflow(&workflow)?
            .ok_or("converted workflow absent")?;
        fixture.verify_import(&workflow)?;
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
            let mut automatic = batch.clone();
            if repair {
                automatic.expected_generation = held.generation;
            }
            assert!(
                fixture
                    .runtime
                    .admit_model_batch(&held.owner_actor, &workflow, &source, automatic, repair)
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
        reviewed.changes.push(TaskChange::DismissAdmission {
            task: source.clone(),
        });
        assert!(
            fixture
                .control
                .edit(&actor()?, "review", &workflow, reviewed.clone())
                .is_err()
        );
        assert_eq!(fixture.runtime.workflow(&workflow)?.as_ref(), Some(&held));
        reviewed.expected_generation = held.generation;
        let receipt = fixture
            .control
            .edit(&actor()?, "review", &workflow, reviewed.clone())?;
        let usage = fixture.store.workflow_storage_usage()?;
        drop(fixture);
        let fixture = Fixture::open(root.path())?;
        fixture.runtime.recover()?;
        assert_eq!(
            receipt,
            fixture
                .control
                .edit(&actor()?, "review", &workflow, reviewed)?
        );
        assert_eq!(fixture.store.workflow_storage_usage()?, usage);
        fixture.process()?;
        let final_state = fixture.runtime.workflow(&workflow)?.ok_or("no review")?;
        fixture.verify_import(&workflow)?;
        assert_eq!(final_state.tasks.len(), 2);
        assert_eq!(final_state.admitted_model_batches, 0);
        let closed = final_state.admissions.get(&source).ok_or("no decision")?;
        assert_eq!(closed.status, ModelAdmissionStatus::Dismissed);
        assert_eq!(closed.response, admission.response);
        assert!(!task.requires_review(closed));
    }
    Ok(())
}

#[test]
fn addressed_cutover_holds_queued_planners_and_keeps_fresh_planners_automatic() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let (workflow, original, dispatch, planner) = fixture.start(true)?;
    let mut work = planner.clone();
    work.actions = None;
    let answer = |dispatch: super::ExecutionDispatch| -> TestResult<TaskId> {
        let task = TaskId::new(dispatch.node().as_str())?;
        let batch = add_task(fixture.generation(&workflow, &task)?, work.clone())?;
        fixture.respond(dispatch, "research", Some(serde_json::to_value(batch)?))?;
        Ok(task)
    };
    let enqueue = |key: &str| -> TestResult {
        let header = fixture
            .store
            .workflow_header(&workflow)?
            .ok_or("missing header")?;
        fixture.control.edit(
            &actor()?,
            key,
            &workflow,
            add_task(header.generation, planner.clone())?,
        )?;
        Ok(())
    };
    // The addressed store may already contain an individually held reply.
    answer(dispatch)?;
    project_fixture(&fixture, &workflow, Source::Embedded)?;
    enqueue("old-planner")?;
    project_fixture(&fixture, &workflow, Source::Addressed)?;
    let queued = answer(
        fixture
            .runtime
            .tick(1)?
            .pop()
            .ok_or("queued planner did not start")?,
    )?;
    assert!(
        fixture
            .runtime
            .next_model_response(&workflow, None)?
            .is_none()
    );
    fixture.process()?;
    let held = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("missing workflow")?;
    assert_eq!(held.tasks.len(), 2);
    for source in [&original, &queued] {
        let task = held.tasks.get(source).ok_or("missing planner")?;
        let admission = held.admissions.get(source).ok_or("missing proposal")?;
        assert_eq!(admission.status, ModelAdmissionStatus::Pending);
        assert!(task.requires_review(admission));
    }

    enqueue("fresh-planner")?;
    let fresh = answer(
        fixture
            .runtime
            .tick(1)?
            .pop()
            .ok_or("fresh planner did not start")?,
    )?;
    assert_eq!(
        fixture
            .runtime
            .next_model_response(&workflow, None)?
            .ok_or("fresh proposal was skipped")?
            .task
            .id,
        fresh
    );
    fixture.process()?;
    let accepted = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("missing workflow")?;
    assert_eq!(accepted.tasks.len(), 4);
    assert_eq!(accepted.admitted_model_batches, 1);
    assert_eq!(
        accepted
            .admissions
            .get(&fresh)
            .ok_or("missing fresh proposal")?
            .status,
        ModelAdmissionStatus::Accepted
    );
    fixture.control.edit(
        &actor()?,
        "dismiss-one",
        &workflow,
        TaskBatch {
            expected_generation: accepted.generation,
            changes: vec![TaskChange::DismissAdmission {
                task: original.clone(),
            }],
        },
    )?;
    drop(fixture);
    let fixture = Fixture::open(root.path())?;
    fixture.runtime.recover()?;
    fixture.process()?;
    fixture.verify_import(&workflow)?;
    let reopened = fixture
        .runtime
        .workflow(&workflow)?
        .ok_or("missing workflow")?;
    assert_eq!(
        reopened
            .admissions
            .get(&original)
            .ok_or("missing original proposal")?
            .status,
        ModelAdmissionStatus::Dismissed
    );
    assert_eq!(
        reopened.admissions.get(&queued),
        held.admissions.get(&queued)
    );
    assert_eq!(
        reopened.admissions.get(&fresh),
        accepted.admissions.get(&fresh)
    );
    assert_eq!(reopened.tasks.len(), 4);
    assert_eq!(reopened.admitted_model_batches, 1);
    Ok(())
}

#[test]
fn import_requires_the_published_reply_and_the_original_acceptance() -> TestResult {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::open(root.path())?;
    let (workflow, source, dispatch, mut definition) = fixture.start(false)?;
    definition.actions = None;
    let batch = add_task(fixture.generation(&workflow, &source)?, definition)?;
    fixture.respond(dispatch, "research", Some(serde_json::to_value(batch)?))?;
    fixture.verify_import(&workflow)?;
    fixture.process()?;
    fixture.verify_import(&workflow)?;
    let saved = fixture
        .store
        .workflow(&workflow)?
        .ok_or("missing workflow")?;
    let check = |snapshot| WorkflowRecord::verify_import(fixture.store.as_ref(), snapshot);
    for (name, value) in [
        ("expected_generation", 0.into()),
        ("response", serde_json::Value::Null),
        ("receipt_key", "unrelated".into()),
        ("aliases", serde_json::json!({})),
        ("aliases", serde_json::json!({"research": source})),
        ("repair_allowed", true.into()),
    ] {
        let reader = damaged::Admission {
            store: fixture.store.as_ref(),
            source: &source,
            name,
            value,
        };
        assert!(
            WorkflowRecord::verify_import(&reader, saved.clone()).is_err(),
            "accepted damaged {name}"
        );
    }
    let mut damaged = saved.clone();
    damaged
        .document
        .as_object_mut()
        .ok_or("missing metadata")?
        .insert("admitted_model_batches".into(), 0.into());
    assert!(check(damaged).is_err());
    let mut damaged = saved.clone();
    damaged.reserved_receipts = 0;
    assert!(check(damaged).is_err());
    let mut damaged = saved.clone();
    damaged.reserved_bytes = 0;
    assert!(check(damaged).is_err());
    let mut damaged = saved.clone();
    damaged.activity.state = "completed".into();
    damaged
        .document
        .as_object_mut()
        .ok_or("missing metadata")?
        .insert("state".into(), "completed".into());
    assert!(check(damaged).is_err());
    assert_eq!(fixture.store.workflow(&workflow)?, Some(saved));
    Ok(())
}
