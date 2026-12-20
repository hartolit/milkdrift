//! A task limit edit must leave the workflow's artifact account usable.
use super::{
    InvocationAllowance, TestResult,
    addition_reads::report,
    context, process_executor,
    read_faults::{ReadFaults, fixture},
    request, runtime_and_store, task_store,
};
use milkdrift_blueprint::{NewTask, TaskBatch, TaskChange, TaskId};
use milkdrift_capability::{
    ArtifactReference, CancellationAcknowledgement, CancellationRequest, CapabilityRequirement,
    InvocationEventKind, InvocationTerminal, SideEffectClass, TerminalStatus,
};
use milkdrift_control::{ControlError, TaskControlService};
use milkdrift_persistence::{
    ArtifactPublicationId, ArtifactStore, BeginArtifactPublication, PersistenceError,
    WorkflowReader, WorkflowStore,
};
use milkdrift_redb_store::RedbStore;
use milkdrift_runtime::{
    DeterministicExecutor, ExecutionDispatch, ExecutorError, ManualClock, PreparedExecution,
    ResolvedCapability, RuntimeError, SequentialIdGenerator, TaskExecutor, TaskRuntime,
    WorkflowState,
};
use milkdrift_workspace::{
    ArtifactId, ArtifactMetadata, ArtifactOwner, ArtifactProvenance, ArtifactRetention,
    ArtifactSensitivity, CausalReference, ContentDigest, MediaType, WorkspaceBudget,
    WorkspaceUsage,
};
use std::sync::Arc;

struct Publisher {
    executor: DeterministicExecutor,
    store: Arc<RedbStore>,
}

impl Publisher {
    fn publish(&self, dispatch: &ExecutionDispatch) -> TestResult {
        let name = dispatch.node().as_str();
        let bytes = name.as_bytes();
        let size = u64::try_from(bytes.len())?;
        let digest = ContentDigest::for_bytes(bytes);
        let metadata = ArtifactMetadata::new(
            milkdrift_workspace::ArtifactReference::new(
                ArtifactId::new(name)?,
                digest,
                MediaType::new("text/plain")?,
                size,
            ),
            ArtifactSensitivity::Public,
            ArtifactRetention::WhileReferenced,
            ArtifactProvenance::new(
                CausalReference::Invocation {
                    invocation: dispatch.request().invocation().clone(),
                },
                Vec::new(),
            )?,
        )?;
        let begin = BeginArtifactPublication::new(
            ArtifactPublicationId::new(format!("publish-{name}"))?,
            dispatch.run().clone(),
            metadata,
            dispatch
                .task_artifact_budget()
                .ok_or("missing budget")?
                .clone(),
            self.store
                .artifact_usage(&ArtifactOwner::from(dispatch.run()))?,
        )?
        .with_task_output_limit(
            dispatch
                .task_output_bytes()
                .ok_or("missing output credit")?,
        )?;
        self.store.begin_publication(&begin)?;
        self.store.write_chunk(begin.publication(), 0, bytes)?;
        self.store.commit_publication(begin.publication())?;
        let reference =
            ArtifactReference::new(name, digest.to_hex(), Some("text/plain".into()), Some(size))?;
        self.executor.set_script(
            dispatch.request().operation().clone(),
            vec![
                InvocationEventKind::Output {
                    name: "report".into(),
                    reference: reference.clone(),
                },
                InvocationEventKind::Terminal {
                    terminal: InvocationTerminal::new(
                        TerminalStatus::Success,
                        vec![reference],
                        None,
                        None,
                        SideEffectClass::None,
                    )?,
                },
            ],
        )?;
        Ok(())
    }
}

impl TaskExecutor for Publisher {
    fn resolve(
        &self,
        requirement: &CapabilityRequirement,
        now: u64,
    ) -> Result<ResolvedCapability, ExecutorError> {
        self.executor.resolve(requirement, now)
    }

    fn prepare_exact_entry<'a>(
        &'a self,
        dispatch: &ExecutionDispatch,
    ) -> Result<PreparedExecution<'a>, ExecutorError> {
        let prepared = self.executor.prepare_exact_entry(dispatch)?;
        Ok(PreparedExecution::new(
            dispatch,
            prepared.admission_envelope().clone(),
            move |dispatch, reporter| {
                self.publish(dispatch)
                    .map_err(|error| ExecutorError::BoundaryAfterEntry(error.to_string()))?;
                prepared.enter(dispatch, reporter)
            },
        ))
    }

    fn cancel(
        &self,
        request: &CancellationRequest,
    ) -> Result<CancellationAcknowledgement, ExecutorError> {
        self.executor.cancel(request)
    }
}

fn current_budget() -> TestResult<WorkspaceBudget> {
    Ok(WorkspaceBudget::new(262_144, 2_097_152, 8_589_934_592)?)
}

#[test]
fn raising_task_limit_keeps_the_first_publication_budget_and_charges_each_output_once() -> TestResult
{
    publication_after_limit_change(None)
}

#[test]
fn raising_task_limit_preserves_the_smaller_account_created_by_an_earlier_start() -> TestResult {
    publication_after_limit_change(Some(WorkspaceBudget::new(128, 2_097_152, 4_194_304)?))
}

fn publication_after_limit_change(earlier: Option<WorkspaceBudget>) -> TestResult {
    let root = tempfile::tempdir()?;
    let clock = Arc::new(ManualClock::new(1_000));
    let authority = Arc::new(InvocationAllowance(Some(8)));
    let actor = context()?;
    let expected = earlier.clone().unwrap_or(current_budget()?);
    let (id, owner, accepted, batch, before, usage) = {
        let store = task_store(root.path(), &clock)?;
        let publisher = Arc::new(Publisher {
            executor: process_executor()?,
            store: store.clone(),
        });
        let reader = Arc::new(ReadFaults::new(store.clone()));
        let runtime = Arc::new(TaskRuntime::new(
            reader.clone(),
            publisher.clone(),
            authority.clone(),
            clock.clone(),
            Arc::new(SequentialIdGenerator::new("budget", 1)?),
        ));
        let control = TaskControlService::new(
            runtime.clone(),
            authority.clone(),
            clock.clone(),
            store.clone(),
        );
        let mut create = request()?;
        create.limits.tasks = 8;
        create.limits.concurrent_tasks = 1;
        let definition = &mut create.tasks.first_mut().ok_or("task absent")?.definition;
        definition.inputs.clear();
        definition.outputs.insert("report".into(), report());
        let next = definition.clone();
        let mut tighter = create.limits.clone();
        tighter.tasks = 2;
        let created = control.create(&actor, "initial", create)?;
        let id = created.workflow;
        control.edit(
            &actor,
            "tighten",
            &id,
            TaskBatch {
                expected_generation: created.generation,
                changes: vec![TaskChange::SetLimits { limits: tighter }],
            },
        )?;
        // Simulate just the budget an older scheduler froze. Both publications
        // and every subsequent observation of the account come from redb.
        if let Some(budget) = &earlier {
            reader.next_artifact_budget(budget.clone())?;
        }
        let first = runtime.tick(1)?.pop().ok_or("first start absent")?;
        let owner = ArtifactOwner::from(first.run());
        let budget = first
            .task_artifact_budget()
            .ok_or("first budget absent")?
            .clone();
        let first_bytes = u64::try_from(first.node().as_str().len())?;
        assert_eq!(first.task_output_bytes(), Some(2_097_152));
        runtime.execute(first)?;
        let saved = runtime.workflow(&id)?.ok_or("workflow absent")?;
        assert_eq!(saved.state, WorkflowState::Completed);
        assert_eq!(
            store
                .workflow_artifact_budget(&id, saved.generation)?
                .as_ref(),
            Some(&budget)
        );
        assert_eq!(
            store.artifact_usage(&owner)?,
            WorkspaceUsage::new(1, first_bytes)
        );
        let prior = store.workflow_storage_usage()?;
        assert_eq!(prior.artifact_reserved_bytes, 0);
        let mut limits = saved.limits.clone();
        limits.tasks = 8;
        let mut batch = TaskBatch {
            expected_generation: created.generation,
            changes: vec![
                TaskChange::SetLimits { limits },
                TaskChange::Add {
                    alias: TaskId::new("next")?,
                    definition: next,
                },
            ],
        };
        assert!(matches!(
            control.edit(&actor, "stale", &id, batch.clone()),
            Err(ControlError::Runtime(RuntimeError::InvalidTransition(_)))
        ));
        assert_eq!(store.workflow_storage_usage()?, prior);
        batch.expected_generation = saved.generation;
        if earlier.is_some() {
            // Two new reservations would need all 128 slots. The first
            // publication still owns one even though its producer settled.
            let mut excessive = batch.clone();
            excessive.changes.push(TaskChange::Add {
                alias: TaskId::new("extra")?,
                definition: saved
                    .tasks
                    .values()
                    .next()
                    .ok_or("first producer absent")?
                    .definition
                    .clone(),
            });
            assert!(matches!(
                control.edit(&actor, "over-budget", &id, excessive),
                Err(ControlError::Runtime(RuntimeError::Persistence(
                    PersistenceError::Bounds { .. }
                )))
            ));
            assert!(
                store
                    .workflow_receipt(actor.actor().as_str(), "over-budget")?
                    .is_none()
            );
            assert_eq!(runtime.workflow(&id)?.as_ref(), Some(&saved));
            assert_eq!(store.workflow_storage_usage()?, prior);
        }
        let accepted = control.edit(&actor, "extend", &id, batch.clone())?;
        let charged = store.workflow_storage_usage()?;
        assert_eq!(charged.artifact_reserved_bytes, 2_097_152);
        assert_eq!(
            control.edit(&actor, "extend", &id, batch.clone())?,
            accepted
        );
        assert_eq!(store.workflow_storage_usage()?, charged);
        let second = runtime.tick(1)?.pop().ok_or("second start absent")?;
        assert_eq!(second.task_artifact_budget(), Some(&budget));
        assert_eq!(budget, expected);
        assert_eq!(second.task_output_bytes(), Some(2_097_152));
        let total = first_bytes + u64::try_from(second.node().as_str().len())?;
        runtime.execute(second)?;
        assert_eq!(publisher.executor.entry_count(), 2);
        let before = runtime.workflow(&id)?.ok_or("workflow absent")?;
        assert_eq!(before.state, WorkflowState::Completed);
        assert_eq!(before.committed_allowance.invocations, Some(2));
        assert_eq!(store.artifact_usage(&owner)?, WorkspaceUsage::new(2, total));
        let usage = store.workflow_storage_usage()?;
        assert_eq!(usage.artifact_content_bytes, total);
        assert_eq!(usage.artifact_reserved_bytes, 0);
        assert_eq!(usage.pending_artifact_bytes, 0);
        (id, owner, accepted, batch, before, usage)
    };
    let (runtime, executor, control, store) = runtime_and_store(root.path(), authority, clock, 1)?;
    runtime.recover()?;
    assert_eq!(
        control.edit(&actor, "extend", &id, batch.clone())?,
        accepted
    );
    let mut changed = batch;
    changed.expected_generation = before.generation;
    assert!(matches!(
        control.edit(&actor, "extend", &id, changed),
        Err(ControlError::Runtime(RuntimeError::Persistence(
            PersistenceError::WorkflowIdempotencyConflict { .. }
        )))
    ));
    assert_eq!(runtime.workflow(&id)?.as_ref(), Some(&before));
    assert_eq!(
        store.workflow_artifact_budget(&id, before.generation)?,
        Some(expected)
    );
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert_eq!(
        store.artifact_usage(&owner)?,
        WorkspaceUsage::new(2, usage.artifact_content_bytes)
    );
    assert!(runtime.tick(1)?.is_empty());
    assert_eq!(executor.entry_count(), 0);
    Ok(())
}

#[test]
fn malformed_artifact_account_leaves_the_task_queued_without_extra_charges() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, executor, control, store), reader) = fixture(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1_000)),
        1,
    )?;
    let mut create = request()?;
    create
        .tasks
        .first_mut()
        .ok_or("task absent")?
        .definition
        .inputs
        .clear();
    let id = control.create(&context()?, "initial", create)?.workflow;
    let saved = runtime.workflow(&id)?.ok_or("workflow absent")?;
    let charged = store.workflow_storage_usage()?;
    // Each shape is legal for general artifact storage, but could never
    // have been issued to one of this scheduler's task invocations.
    for budget in [
        WorkspaceBudget::new(127, 2_097_152, 4_194_304)?,
        WorkspaceBudget::new(128, 1_048_576, 4_194_304)?,
        WorkspaceBudget::new(128, 2_097_152, 4_194_305)?,
        WorkspaceBudget::new(128, 2_097_152, 6_291_456)?,
        WorkspaceBudget::new(262_208, 2_097_152, 8_592_031_744)?,
    ] {
        reader.next_artifact_budget(budget)?;
        assert!(matches!(
            runtime.tick(1),
            Err(RuntimeError::InvalidHistory(_))
        ));
        assert_eq!(runtime.workflow(&id)?.as_ref(), Some(&saved));
        assert_eq!(store.workflow_storage_usage()?, charged);
        assert_eq!(store.workflow_artifact_budget(&id, saved.generation)?, None);
    }
    assert_eq!(executor.entry_count(), 0);
    let dispatch = runtime.tick(1)?.pop().ok_or("queued task lost")?;
    assert_eq!(dispatch.task_artifact_budget(), Some(&current_budget()?));
    runtime.execute(dispatch)?;
    assert_eq!(executor.entry_count(), 1);
    Ok(())
}

#[test]
fn unpublished_open_starts_must_agree_before_another_start() -> TestResult {
    let root = tempfile::tempdir()?;
    let ((runtime, executor, control, store), reader) = fixture(
        root.path(),
        Arc::new(InvocationAllowance(Some(8))),
        Arc::new(ManualClock::new(1_000)),
        4,
    )?;
    let mut create = request()?;
    let definition = &mut create.tasks.first_mut().ok_or("task absent")?.definition;
    definition.inputs.clear();
    let ready = definition.clone();
    for alias in ["second", "third"] {
        create.tasks.push(NewTask {
            alias: TaskId::new(alias)?,
            definition: ready.clone(),
        });
    }
    let id = control.create(&context()?, "initial", create)?.workflow;
    let budget = WorkspaceBudget::new(256, 2_097_152, 8_388_608)?;
    reader.next_artifact_budget(budget.clone())?;
    let first = runtime.tick(1)?.pop().ok_or("first start absent")?;
    let owner = ArtifactOwner::from(first.run());
    assert_eq!(first.task_artifact_budget(), Some(&budget));
    let frozen = store.workflow(&id)?.ok_or("first start absent")?;
    assert_eq!(
        store
            .workflow_artifact_budget(&id, frozen.generation)?
            .as_ref(),
        Some(&budget)
    );
    let second = runtime.tick(1)?.pop().ok_or("second start absent")?;
    assert_eq!(second.task_artifact_budget(), Some(&budget));
    let saved = runtime.workflow(&id)?.ok_or("workflow absent")?;
    assert_eq!(
        store
            .workflow_artifact_budget(&id, saved.generation)?
            .as_ref(),
        Some(&budget)
    );
    let charged = store.workflow_storage_usage()?;
    let mut task = saved
        .tasks
        .get(&TaskId::new(first.node().as_str())?)
        .ok_or("missing first task")?
        .clone();
    task.frozen.as_mut().ok_or("missing start")?.dispatch =
        first.clone().for_task(current_budget()?, Vec::new());
    reader.replace_on_read(&id, &task)?;
    assert!(matches!(
        runtime.tick(1),
        Err(RuntimeError::InvalidHistory(_))
    ));
    reader.clear()?;
    assert_eq!(runtime.workflow(&id)?.as_ref(), Some(&saved));
    assert_eq!(store.workflow_storage_usage()?, charged);
    assert_eq!(executor.entry_count(), 0);

    // Neither task published anything. A late publication can still arrive
    // after settlement, so new work must keep the original account.
    runtime.execute(first)?;
    runtime.execute(second)?;
    let settled = store.workflow(&id)?.ok_or("workflow absent")?;
    assert_eq!(
        store
            .workflow_artifact_budget(&id, settled.generation)?
            .as_ref(),
        Some(&budget)
    );
    assert_eq!(store.artifact_usage(&owner)?, WorkspaceUsage::EMPTY);
    let third = runtime.tick(1)?.pop().ok_or("third start absent")?;
    assert_eq!(third.task_artifact_budget(), Some(&budget));
    runtime.execute(third)?;
    assert_eq!(executor.entry_count(), 3);
    Ok(())
}
