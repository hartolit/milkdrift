use super::{observe, reserve};
use crate::{
    RedbStore,
    artifact::domain::{validate_or_initialize_workspace_domain, workspace_domain_in_transaction},
    schema::WORKSPACE_USAGE,
    task::{proofs, rows},
};
use milkdrift_blueprint::{MAX_LIVE_WORKFLOW_TASKS, MAX_TASK_OUTPUT_BYTES, TaskId, WorkflowId};
use milkdrift_capability::InvocationId;
use milkdrift_persistence::{
    ArtifactPublicationId, ArtifactStore, BeginArtifactPublication, PersistenceError,
    StorageFailureClass, TimestampMillis, WorkflowActivity, WorkflowCommit, WorkflowSnapshot,
    WorkflowStore,
};
use milkdrift_workspace::{
    ArtifactId, ArtifactMetadata, ArtifactOwner, ArtifactProvenance, ArtifactReference,
    ArtifactRetention, ArtifactSensitivity, CausalId, CausalReference, ContentDigest, MediaType,
    RunId, WorkspaceBudget, WorkspaceUsage,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn snapshot() -> TestResult<WorkflowSnapshot> {
    Ok(WorkflowSnapshot {
        workflow: WorkflowId::new("brief")?,
        generation: 2,
        title: "Brief".into(),
        description: String::new(),
        owner_actor: "actor".into(),
        updated_at: TimestampMillis::new(2),
        document: json!({}),
        activity: WorkflowActivity {
            task_count: 1,
            active_starts: 1,
            ..Default::default()
        },
        load: None,
        work_index: None,
        input_heads: Default::default(),
        entered_invocations: Vec::new(),
        managed_executions: Vec::new(),
        open_outputs: Default::default(),
        unentered_output_bytes: MAX_TASK_OUTPUT_BYTES,
        task_bytes: 0,
        reserved_bytes: 0,
        reserved_receipts: 1,
    })
}

fn dispatch(generation: u64, budget: &WorkspaceBudget, state: &str) -> Value {
    let task = format!("task-{generation}");
    let settled = matches!(state, "completed" | "stopped" | "failed");
    json!({
        "id":task, "version":1, "definition":{}, "previous_definitions":[],
        "state":state, "ended_at":settled.then_some(10), "result":null,
        "frozen":{
            "accepted_generation":generation, "definition":{}, "inputs":{},
            "entered":settled || state == "uncertain", "reports":[],
            "dispatch":{
                "run":"brief", "node":task, "attempt":format!("attempt-{task}"),
                "request":{"invocation":format!("invoke-{task}")},
                "entry_authorization":{}, "task_artifact_budget":budget
            }
        }
    })
}

fn start(budget: &WorkspaceBudget) -> TestResult<BTreeMap<TaskId, Value>> {
    Ok(BTreeMap::from([(
        TaskId::new("task-2")?,
        dispatch(2, budget, "running"),
    )]))
}

#[test]
fn each_entered_producer_occupies_a_live_slot_regardless_of_its_output_size() -> TestResult {
    let mut work = snapshot()?;
    work.activity.task_count = rows::MAX_RETAINED_TASK_ROWS;
    work.activity.active_starts = 2;
    for name in ["first", "second"] {
        let id = InvocationId::new(name)?;
        work.entered_invocations.push(id.clone());
        work.open_outputs.insert(id, 1);
    }
    let unentered = u64::from(MAX_LIVE_WORKFLOW_TASKS - 2) * MAX_TASK_OUTPUT_BYTES;
    work.unentered_output_bytes = unentered;
    proofs::active(&work)?;
    rows::require_size(&work)?;

    // Both groups fit individually. Even a partial extra reservation
    // needs another task's output slots.
    for excess in [1, MAX_TASK_OUTPUT_BYTES] {
        work.unentered_output_bytes = unentered + excess;
        assert!(matches!(
            proofs::active(&work),
            Err(PersistenceError::Bounds { reason, .. }) if reason.contains("live tasks")
        ));
    }
    work.unentered_output_bytes = 0;
    proofs::active(&work)?;
    Ok(())
}

#[test]
fn live_and_retained_limits_refuse_independently_before_the_first_start() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open(root.path())?;
    let mut first = snapshot()?;
    first.generation = 1;
    first.activity.active_starts = 0;
    let workflow = first.workflow.clone();
    store.commit_workflow(WorkflowCommit {
        project_id: None,
        project_guard: None,
        method_activation: None,
        released_pins: Default::default(),
        lineage_changes: Default::default(),
        expected_generation: None,
        snapshot: first,
        task_rows: BTreeMap::from([(
            TaskId::new("waiting")?,
            json!({"id":"waiting","state":"queued"}),
        )]),
        input_bindings: Vec::new(),
        command: None,
    })?;
    let before = store.workflow(&workflow)?;
    let usage = store.workflow_storage_usage()?;
    let full = u64::from(MAX_LIVE_WORKFLOW_TASKS) * MAX_TASK_OUTPUT_BYTES;
    for (count, unentered, refusal) in [
        (1, full + 1, "live tasks"),
        (1, u64::MAX, "live tasks"),
        (
            rows::MAX_RETAINED_TASK_ROWS + 1,
            MAX_TASK_OUTPUT_BYTES,
            "retained task rows",
        ),
    ] {
        let mut next = snapshot()?;
        next.activity.active_starts = 0;
        next.activity.task_count = count;
        next.unentered_output_bytes = unentered;
        let result = store.commit_workflow(WorkflowCommit {
            project_id: None,
            project_guard: None,
            method_activation: None,
            released_pins: Default::default(),
            lineage_changes: Default::default(),
            expected_generation: Some(1),
            snapshot: next,
            task_rows: BTreeMap::new(),
            input_bindings: Vec::new(),
            command: None,
        });
        assert!(matches!(
            result,
            Err(PersistenceError::Bounds { reason, .. }) if reason.contains(refusal)
        ));
        assert_eq!(store.workflow(&workflow)?, before);
        assert_eq!(store.workflow_storage_usage()?, usage);
    }
    Ok(())
}

#[test]
fn only_a_new_start_initializes_the_budget_in_its_own_transaction() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open(root.path())?;
    let snapshot = snapshot()?;
    let owner = ArtifactOwner::from(&RunId::new(snapshot.workflow.as_str())?);
    let budget = WorkspaceBudget::new(64, MAX_TASK_OUTPUT_BYTES, MAX_TASK_OUTPUT_BYTES)?;
    let changes = start(&budget)?;
    let write = store.database().begin_write()?;
    reserve(&write, &snapshot, &changes)?;
    assert_eq!(
        workspace_domain_in_transaction(&write, &owner)?,
        Some((budget.clone(), WorkspaceUsage::EMPTY))
    );
    write.abort()?;

    let write = store.database().begin_write()?;
    let later = WorkflowSnapshot {
        generation: 3,
        ..snapshot.clone()
    };
    reserve(&write, &later, &changes)?;
    assert_eq!(workspace_domain_in_transaction(&write, &owner)?, None);
    reserve(&write, &snapshot, &changes)?;
    write.commit()?;

    let larger = WorkspaceBudget::new(128, MAX_TASK_OUTPUT_BYTES, 4_194_304)?;
    let write = store.database().begin_write()?;
    let next = BTreeMap::from([(TaskId::new("task-3")?, dispatch(3, &larger, "running"))]);
    assert!(matches!(
        reserve(&write, &later, &next),
        Err(PersistenceError::ImmutableConflict {
            entity: "workspace_budget",
            ..
        })
    ));
    assert_eq!(
        workspace_domain_in_transaction(&write, &owner)?,
        Some((budget, WorkspaceUsage::EMPTY))
    );
    write.abort()?;
    Ok(())
}

// The old workflow's checked totals suffice to calculate remaining room.
// No individual artifact records are needed for this reservation check.
fn seed(store: &RedbStore, budget: &WorkspaceBudget, usage: WorkspaceUsage) -> TestResult {
    let run = RunId::new("brief")?;
    let write = store.database().begin_write()?;
    validate_or_initialize_workspace_domain(&write, &run, budget)?;
    let bytes = crate::json::encode(&usage, "workspace usage")?;
    write
        .open_table(WORKSPACE_USAGE)?
        .insert(run.as_str(), bytes.as_slice())?;
    write.commit()?;
    Ok(())
}

fn check_room(
    store: &RedbStore,
    budget: &WorkspaceBudget,
    usage: WorkspaceUsage,
    fits: bool,
) -> TestResult {
    let write = store.database().begin_write()?;
    let result = reserve(&write, &snapshot()?, &start(budget)?);
    if fits {
        result?;
    } else {
        assert!(
            matches!(result, Err(PersistenceError::Bounds { .. })),
            "{usage:?}"
        );
    }
    write.abort()?;
    Ok(())
}

#[test]
fn a_new_start_needs_room_for_its_full_output_count_and_bytes() -> TestResult {
    let budget = WorkspaceBudget::new(128, MAX_TASK_OUTPUT_BYTES, 4_194_304)?;
    for (usage, fits) in [
        (WorkspaceUsage::new(64, 2_097_152), true),
        (WorkspaceUsage::new(65, 2_097_152), false),
        (WorkspaceUsage::new(64, 2_097_153), false),
    ] {
        let root = tempfile::tempdir()?;
        let store = RedbStore::open(root.path())?;
        seed(&store, &budget, usage)?;
        check_room(&store, &budget, usage, fits)?;
    }
    Ok(())
}

fn upload(
    name: &str,
    budget: &WorkspaceBudget,
    usage: WorkspaceUsage,
    producer: CausalReference,
) -> TestResult<BeginArtifactPublication> {
    Ok(BeginArtifactPublication::new(
        ArtifactPublicationId::new(name)?,
        RunId::new("brief")?,
        ArtifactMetadata::new(
            ArtifactReference::new(
                ArtifactId::new(name)?,
                ContentDigest::for_bytes(b"draft"),
                MediaType::new("text/plain")?,
                5,
            ),
            ArtifactSensitivity::Public,
            ArtifactRetention::WhileReferenced,
            ArtifactProvenance::new(producer, Vec::new())?,
        )?,
        budget.clone(),
        usage,
    )?)
}

#[test]
fn a_pending_upload_charges_its_declared_size_and_one_slot_until_abort() -> TestResult {
    let exact = WorkspaceUsage::new(63, MAX_TASK_OUTPUT_BYTES - 5);
    let extra_slot = WorkspaceUsage::new(64, MAX_TASK_OUTPUT_BYTES - 5);
    let extra_byte = WorkspaceUsage::new(63, MAX_TASK_OUTPUT_BYTES - 4);
    for (per_artifact, usage, fits) in [
        (MAX_TASK_OUTPUT_BYTES, exact, true),
        (MAX_TASK_OUTPUT_BYTES, extra_slot, false),
        (MAX_TASK_OUTPUT_BYTES, extra_byte, false),
        (4_194_304, exact, true),
        (4_194_304, extra_byte, false),
    ] {
        let budget = WorkspaceBudget::new(128, per_artifact, 4_194_304)?;
        let root = tempfile::tempdir()?;
        let store = RedbStore::open(root.path())?;
        seed(&store, &budget, usage)?;
        let pending = upload(
            "draft",
            &budget,
            usage,
            CausalReference::External {
                source: CausalId::new("source")?,
            },
        )?;
        store.begin_publication(&pending)?;
        store.write_chunk(pending.publication(), 0, b"dr")?;
        check_room(&store, &budget, usage, fits)?;
        store.abort_publication(pending.publication())?;
        check_room(&store, &budget, usage, true)?;
    }
    Ok(())
}

#[test]
fn a_pending_task_output_uses_its_own_reservation_exactly_once() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open(root.path())?;
    let budget = WorkspaceBudget::new(128, MAX_TASK_OUTPUT_BYTES, 4_194_304)?;
    let invocation = InvocationId::new("invoke-task-1")?;
    let mut producer = dispatch(1, &budget, "running");
    *producer
        .pointer_mut("/frozen/entered")
        .ok_or("missing entry")? = json!(true);
    let mut first = snapshot()?;
    first.generation = 1;
    first.unentered_output_bytes = 0;
    first.entered_invocations.push(invocation.clone());
    first
        .open_outputs
        .insert(invocation.clone(), MAX_TASK_OUTPUT_BYTES);
    store.commit_workflow(WorkflowCommit {
        project_id: None,
        project_guard: None,
        method_activation: None,
        released_pins: Default::default(),
        lineage_changes: Default::default(),
        expected_generation: None,
        snapshot: first.clone(),
        task_rows: BTreeMap::from([(TaskId::new("task-1")?, producer)]),
        input_bindings: Vec::new(),
        command: None,
    })?;
    let pending = upload(
        "draft",
        &budget,
        WorkspaceUsage::EMPTY,
        CausalReference::Invocation { invocation },
    )?
    .with_task_output_limit(MAX_TASK_OUTPUT_BYTES)?;
    store.begin_publication(&pending)?;

    let mut second = first;
    second.generation = 2;
    second.activity.task_count = 2;
    second.activity.active_starts = 2;
    second.unentered_output_bytes = MAX_TASK_OUTPUT_BYTES;
    second.reserved_receipts = 2;
    store.commit_workflow(WorkflowCommit {
        project_id: None,
        project_guard: None,
        method_activation: None,
        released_pins: Default::default(),
        lineage_changes: Default::default(),
        expected_generation: Some(1),
        snapshot: second,
        task_rows: start(&budget)?,
        input_bindings: Vec::new(),
        command: None,
    })?;
    let charges = store.workflow_storage_usage()?;
    assert_eq!(charges.pending_artifact_bytes, 5);
    assert_eq!(charges.artifact_reserved_bytes, 4_194_304 - 5);
    store.write_chunk(pending.publication(), 0, b"draft")?;
    store.commit_publication(pending.publication())?;
    let before = store.workflow_storage_usage()?;
    assert_eq!(before.pending_artifact_bytes, 0);
    assert_eq!(
        before.artifact_reserved_bytes,
        charges.artifact_reserved_bytes
    );
    let extra = upload(
        "extra",
        &budget,
        WorkspaceUsage::new(1, 5),
        CausalReference::External {
            source: CausalId::new("source")?,
        },
    )?;
    assert!(matches!(
        store.begin_publication(&extra),
        Err(PersistenceError::Bounds { .. })
    ));
    assert_eq!(store.workflow_storage_usage()?, before);
    Ok(())
}

#[test]
fn offline_budget_agreement_includes_deferred_and_uncertain_starts_only_while_open() -> TestResult {
    let prior = WorkspaceBudget::new(64, MAX_TASK_OUTPUT_BYTES, MAX_TASK_OUTPUT_BYTES)?;
    let active = WorkspaceBudget::new(128, MAX_TASK_OUTPUT_BYTES, 4_194_304)?;
    let mut budget = None;
    for state in ["completed", "stopped", "failed"] {
        observe(&mut budget, &dispatch(2, &prior, state))?;
        assert_eq!(budget, None);
    }
    observe(&mut budget, &dispatch(3, &active, "running"))?;
    assert_eq!(budget.as_ref(), Some(&active));
    for state in ["running", "queued", "uncertain"] {
        observe(&mut budget, &dispatch(4, &active, state))?;
        assert!(
            matches!(
                observe(&mut budget, &dispatch(5, &prior, state)),
                Err(PersistenceError::Storage {
                    class: StorageFailureClass::Corruption,
                    ..
                })
            ),
            "{state}"
        );
        assert_eq!(budget.as_ref(), Some(&active));
    }
    observe(&mut budget, &dispatch(6, &prior, "completed"))?;
    assert_eq!(budget, Some(active));
    Ok(())
}
