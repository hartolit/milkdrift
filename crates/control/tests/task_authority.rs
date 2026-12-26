//! Ordinary commands preserve the same exact actor, operation and workflow grant boundary.
use milkdrift_authority::{
    ActorRef, AuthorityBudget, AuthorityGrant, AuthorityGrantBuilder, AuthorityOperation,
    CapabilityAuthorityScope, DecisionReasonCode, GrantId, GrantSetEvaluator, PolicyId,
    WorkflowRunScope,
};
use milkdrift_blueprint::{
    TaskBatch, TaskChange, TaskId, TaskInputBinding, TaskInputValue, WorkflowCreate,
};
use milkdrift_capability::{CapabilityDescriptorDocument, SideEffectClass};
use milkdrift_control::{ActorAuthorityContext, AuthorityPreset, ControlError, TaskControlService};
use milkdrift_persistence::{
    PersistenceError, StorageFailureClass, WorkflowCommit, WorkflowInputBinding,
    WorkflowInputPosition, WorkflowReader, WorkflowStore,
};
use milkdrift_redb_store::{
    FaultInjector, FaultPoint, RedbStore, RedbStoreConfig, injected_failure,
};
use milkdrift_runtime::{
    CommandAuthorityClaim, DeterministicExecutor, RuntimeError, SequentialIdGenerator,
    SystemBoundaryClock, TaskRuntime,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
};

#[path = "task_authority/assessment.rs"]
mod assessment;
#[path = "task_authority/closed_lineages.rs"]
mod closed_lineages;
#[path = "task_authority/renewal.rs"]
mod renewal;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn context(grant: &AuthorityGrant) -> TestResult<ActorAuthorityContext> {
    Ok(ActorAuthorityContext::new(
        grant.actor().clone(),
        CommandAuthorityClaim::new(
            grant.identity().clone(),
            grant.revision(),
            grant.digest()?,
            grant.revocation_generation(),
        )?,
    ))
}

fn open(
    root: &Path,
    grants: impl IntoIterator<Item = AuthorityGrant>,
    revocations: BTreeMap<GrantId, u64>,
) -> TestResult<(TaskControlService, Arc<RedbStore>)> {
    let store = Arc::new(RedbStore::open(root)?);
    let (control, _) = service(store.clone(), grants, revocations)?;
    Ok((control, store))
}

fn service(
    store: Arc<RedbStore>,
    grants: impl IntoIterator<Item = AuthorityGrant>,
    revocations: BTreeMap<GrantId, u64>,
) -> TestResult<(TaskControlService, Arc<TaskRuntime>)> {
    let evaluator = Arc::new(GrantSetEvaluator::new(
        PolicyId::new("policy:task-control")?,
        1,
        grants,
        revocations,
    )?);
    let descriptor = CapabilityDescriptorDocument::from_json(include_bytes!(
        "../../capability/tests/fixtures/descriptor-v1.json"
    ))?;
    let clock = Arc::new(SystemBoundaryClock);
    let runtime = Arc::new(TaskRuntime::new(
        store.clone(),
        Arc::new(DeterministicExecutor::new(descriptor.body().clone())),
        evaluator.clone(),
        clock.clone(),
        Arc::new(SequentialIdGenerator::new("control-test", 1)?),
    ));
    let control = TaskControlService::new(runtime.clone(), evaluator, clock, store);
    Ok((control, runtime))
}

fn request() -> TestResult<WorkflowCreate> {
    let capability = milkdrift_capability::CapabilityRequirement::new(
        milkdrift_capability::OperationId::new("model.generate")?,
    );
    Ok(serde_json::from_value(serde_json::json!({
        "title": "Exact scoped task",
        "tasks": [{"alias": "inspect", "definition": {
            "title": "Inspect",
            "instructions": "Inspect the supplied evidence",
            "capability": capability,
            "inputs": {"brief": {"kind": "supplied", "name": "brief"}}
        }}],
        "inputs": {"brief": {"kind": "text", "text": "original"}},
        "finish_when_settled": false
    }))?)
}

#[test]
fn creating_future_work_does_not_supply_start_permission_or_widen_workflow_scope() -> TestResult {
    let root = tempfile::tempdir()?;
    let actor = ActorRef::new("human:scoped-editor")?;
    let workflow = TaskRuntime::workflow_identity(actor.as_str(), "allowed")?;
    let template = AuthorityGrantBuilder::new(GrantId::new("grant:editor")?, 1, actor.clone())
        .operations(BTreeSet::from([AuthorityOperation::CreateRun]))
        .build()?;
    let mut resources = template.resources().clone();
    resources.workflow_run = WorkflowRunScope::Workflow {
        workflow: workflow.clone(),
    };
    let grant = AuthorityGrantBuilder::new(template.identity().clone(), 1, actor)
        .operations(BTreeSet::from([
            AuthorityOperation::CreateRun,
            AuthorityOperation::InspectRun,
        ]))
        .resources(resources)
        .budget(AuthorityBudget::default())
        .build()?;
    let context = context(&grant)?;
    let (control, store) = open(root.path(), [grant], BTreeMap::new())?;
    let request = request()?;
    assert!(
        control
            .create(&context, "allowed", request.clone())
            .is_err()
    );
    assert!(
        control
            .create(&context, "another-workflow", request)
            .is_err()
    );
    assert!(store.workflows(None, 10)?.items.is_empty());
    assert!(control.workflow(&context, &workflow)?.is_none());
    let other = TaskRuntime::workflow_identity(context.actor().as_str(), "another-workflow")?;
    assert!(control.workflow(&context, &other).is_err());
    Ok(())
}

fn editor_grant() -> TestResult<AuthorityGrant> {
    let actor = ActorRef::new("human:editor")?;
    let workflow = TaskRuntime::workflow_identity(actor.as_str(), "create")?;
    Ok(AuthorityPreset::Autonomous
        .template(
            GrantId::new("grant:editor")?,
            1,
            actor,
            WorkflowRunScope::Workflow { workflow },
            CapabilityAuthorityScope::allow_any(SideEffectClass::None),
            AuthorityBudget {
                invocations: Some(1),
                concurrency: Some(1),
                ..AuthorityBudget::default()
            },
        )
        .build()?)
}

#[test]
fn a_readable_destination_cannot_expose_another_workflows_receipt() -> TestResult {
    let root = tempfile::tempdir()?;
    let first = editor_grant()?;
    let editor = context(&first)?;
    let id = TaskRuntime::workflow_identity(editor.actor().as_str(), "replace")?;
    let mut resources = first.resources().clone();
    resources.workflow_run = WorkflowRunScope::Workflow {
        workflow: id.clone(),
    };
    let second =
        AuthorityGrantBuilder::new(GrantId::new("grant:elsewhere")?, 1, editor.actor().clone())
            .resources(resources)
            .budget(first.budget())
            .operations(first.operations().clone())
            .build()?;
    let elsewhere = context(&second)?;
    let (control, store) = open(root.path(), [first, second], BTreeMap::new())?;
    let created = control.create(&editor, "create", request()?)?;
    let (batch, bytes) = replacement("accepted")?;
    let saved = control.edit_exact(&editor, "replace", &created.workflow, batch.clone(), &bytes)?;
    let charged = store.workflow_storage_usage()?;
    assert!(control.workflow(&elsewhere, &id)?.is_none());
    for result in [
        control.replay_exact(&elsewhere, "replace", Some(&id), &bytes),
        control.replay_exact(&elsewhere, "replace", None, &bytes),
        control.replay_exact(&editor, "replace", Some(&id), &bytes),
        control
            .edit_exact(&elsewhere, "replace", &id, batch.clone(), &bytes)
            .map(Some),
        control.edit(&elsewhere, "replace", &id, batch).map(Some),
        control
            .create_exact(
                &elsewhere,
                "replace",
                request()?,
                br#"{"request_id":"replace"}"#,
            )
            .map(Some),
        control.create(&elsewhere, "replace", request()?).map(Some),
    ] {
        assert!(matches!(
            result, Err(ControlError::AuthorizationDenied { reasons, .. })
                if reasons.contains(&DecisionReasonCode::WorkflowRunMismatch)
        ));
    }
    assert_eq!(
        control.replay_exact(&editor, "replace", Some(&created.workflow), &bytes)?,
        Some(saved)
    );
    assert_eq!(store.workflow_storage_usage()?, charged);
    Ok(())
}

fn text(value: &str) -> TaskInputValue {
    TaskInputValue::Text { text: value.into() }
}

fn bind(value: &str) -> TaskChange {
    TaskChange::BindInput {
        name: "brief".into(),
        value: text(value),
    }
}

fn position(generation: u64, ordinal: u16) -> WorkflowInputPosition {
    WorkflowInputPosition {
        generation,
        ordinal,
        cutover: false,
    }
}

fn replacement(first: &str) -> TestResult<(TaskBatch, Vec<u8>)> {
    replacement_batch(vec![
        bind(first),
        TaskChange::Finish,
        bind("final"),
        bind("final"),
    ])
}

fn replacement_batch(changes: Vec<TaskChange>) -> TestResult<(TaskBatch, Vec<u8>)> {
    let batch = TaskBatch {
        expected_generation: 1,
        changes,
    };
    let canonical = serde_json::to_vec(&serde_json::json!({
        "request_id": "replace",
        "expected_generation": batch.expected_generation,
        "changes": batch.changes,
    }))?;
    Ok((batch, canonical))
}

struct InterruptEdit(FaultPoint);

impl FaultInjector for InterruptEdit {
    fn check(&self, point: FaultPoint) -> Result<(), PersistenceError> {
        if point == self.0 {
            return Err(injected_failure(point));
        }
        Ok(())
    }
}

#[test]
fn input_only_edit_recovers_exactly_one_batch_on_either_side_of_commit() -> TestResult {
    let grant = editor_grant()?;
    let editor = context(&grant)?;
    // Only the last value reaches a future task. The larger draft still belongs
    // to both the accepted history and the request used to recover the reply.
    let rebind = |first| replacement_batch(vec![bind(first), bind("final")]);
    let (batch, canonical) = rebind("longer draft")?;
    for point in [
        FaultPoint::BeforeCommandCommit,
        FaultPoint::AfterCommandCommit,
    ] {
        let root = tempfile::tempdir()?;
        let (workflow, before) = {
            let (control, store) = open(root.path(), [grant.clone()], BTreeMap::new())?;
            let created = control.create(&editor, "create", request()?)?;
            (created.workflow, store.workflow_storage_usage()?)
        };
        let id = &workflow;
        {
            let config = RedbStoreConfig::new(root.path())
                .with_fault_injector(Arc::new(InterruptEdit(point)));
            let store = Arc::new(RedbStore::open_with_config(config)?);
            let (control, _) = service(store, [grant.clone()], BTreeMap::new())?;
            assert!(matches!(
                control.edit_exact(&editor, "replace", id, batch.clone(), &canonical),
                Err(ControlError::Runtime(RuntimeError::Persistence(
                    PersistenceError::Storage {
                        class: StorageFailureClass::Unavailable,
                        ..
                    }
                )))
            ));
        }

        let (control, store) = open(root.path(), [grant.clone()], BTreeMap::new())?;
        let recovered = control.replay_exact(&editor, "replace", Some(id), &canonical)?;
        let reopened = store.workflow_storage_usage()?;
        assert_eq!(recovered.is_some(), point == FaultPoint::AfterCommandCommit);
        if recovered.is_none() {
            assert_eq!(reopened, before);
            assert_eq!(store.input_binding(id, position(2, 0))?, None);
            assert_eq!(
                store.workflow_inputs(id, 1)?.get("brief"),
                Some(&text("original"))
            );
        }
        let accepted = control.edit_exact(&editor, "replace", id, batch.clone(), &canonical)?;
        let charged = store.workflow_storage_usage()?;
        if let Some(receipt) = recovered {
            assert_eq!(accepted, receipt);
            assert_eq!(charged, reopened);
        }
        assert_eq!(accepted.generation, 2);
        assert_eq!(charged.receipt_entries, 2);
        assert!(charged.history_bytes > before.history_bytes);
        assert_eq!(charged.reserved_bytes, before.reserved_bytes);
        assert_eq!(charged.reserved_receipts, before.reserved_receipts);
        assert_eq!(
            charged.artifact_reserved_bytes,
            before.artifact_reserved_bytes
        );
        let record = control.workflow(&editor, id)?.ok_or("missing workflow")?;
        assert_eq!(record.decision_generation, 2);
        assert_eq!(record.inputs.get("brief"), Some(&text("final")));
        assert_eq!(
            store.input_binding(id, position(2, 0))?,
            Some(WorkflowInputBinding {
                name: "brief".into(),
                value: text("longer draft")
            })
        );
        let (changed, bytes) = rebind("other draft")?;
        assert!(matches!(
            control.edit_exact(&editor, "replace", id, changed, &bytes),
            Err(ControlError::Runtime(RuntimeError::Persistence(
                PersistenceError::WorkflowIdempotencyConflict { .. }
            )))
        ));
        let revocations = BTreeMap::from([(grant.identity().clone(), 1)]);
        let (revoked, _) = service(store.clone(), [grant.clone()], revocations)?;
        assert!(matches!(
            revoked.edit_exact(&editor, "replace", id, batch.clone(), &canonical),
            Err(ControlError::AuthorizationDenied { reasons, .. })
                if reasons.contains(&DecisionReasonCode::Revoked)
        ));
        assert_eq!(store.workflow_storage_usage()?, charged);
    }
    Ok(())
}

#[test]
fn repeated_binds_survive_restart_and_only_the_exact_batch_replays() -> TestResult {
    let root = tempfile::tempdir()?;
    let grant = editor_grant()?;
    let editor = context(&grant)?;
    let (batch, canonical) = replacement("draft")?;
    let (accepted, charged) = {
        let (control, store) = open(root.path(), [grant.clone()], BTreeMap::new())?;
        let created = control.create(&editor, "create", request()?)?;
        let before = store.workflow_storage_usage()?;
        let accepted = control.edit_exact(
            &editor,
            "replace",
            &created.workflow,
            batch.clone(),
            &canonical,
        )?;
        assert_eq!(accepted.generation, 2);
        let charged = store.workflow_storage_usage()?;
        assert_eq!(charged.receipt_entries, 2);
        assert!(charged.history_bytes > before.history_bytes);
        assert_eq!(
            charged.artifact_reserved_bytes,
            before.artifact_reserved_bytes
        );
        (accepted, charged)
    };

    let (control, store) = open(root.path(), [grant], BTreeMap::new())?;
    let workflow = &accepted.workflow;
    assert_eq!(
        control.replay_exact(&editor, "replace", Some(workflow), &canonical)?,
        Some(accepted.clone())
    );
    assert_eq!(
        control.edit_exact(&editor, "replace", workflow, batch, &canonical)?,
        accepted
    );
    // The last value still matches, but an intermediate binding belongs to the request too.
    let (changed, bytes) = replacement("other")?;
    assert!(matches!(
        control.edit_exact(&editor, "replace", workflow, changed, &bytes),
        Err(ControlError::Runtime(RuntimeError::Persistence(
            PersistenceError::WorkflowIdempotencyConflict { .. }
        )))
    ));
    let record = control
        .workflow(&editor, workflow)?
        .ok_or("missing workflow")?;
    assert_eq!(record.generation, 2);
    assert!(record.finish_when_settled);
    assert_eq!(
        record.inputs,
        BTreeMap::from([("brief".into(), text("final"))])
    );
    let snapshot = store.workflow(workflow)?.ok_or("missing snapshot")?;
    assert_eq!(
        snapshot.input_heads,
        BTreeMap::from([("brief".into(), position(2, 2))])
    );
    for (address, value) in [
        (position(1, 0), "original"),
        (position(2, 0), "draft"),
        (position(2, 1), "final"),
        (position(2, 2), "final"),
    ] {
        assert_eq!(
            store.input_binding(workflow, address)?,
            Some(WorkflowInputBinding {
                name: "brief".into(),
                value: text(value)
            })
        );
    }
    assert_eq!(store.input_binding(workflow, position(2, 3))?, None);
    assert_eq!(store.input_binding(workflow, position(3, 0))?, None);
    assert_eq!(store.workflow_storage_usage()?, charged);
    Ok(())
}

#[test]
fn stale_partial_denied_and_revoked_edits_leave_no_binding_or_receipt() -> TestResult {
    let root = tempfile::tempdir()?;
    let grant = editor_grant()?;
    let editor = context(&grant)?;
    let read_only =
        AuthorityGrantBuilder::new(GrantId::new("grant:reader")?, 1, editor.actor().clone())
            .resources(grant.resources().clone())
            .operations(BTreeSet::from([AuthorityOperation::InspectRun]))
            .build()?;
    let reader = context(&read_only)?;
    let (batch, canonical) = replacement("draft")?;
    let next = TaskBatch {
        expected_generation: 2,
        changes: vec![bind("unauthorized")],
    };
    let (snapshot, charged) = {
        let (control, store) = open(root.path(), [grant.clone(), read_only], BTreeMap::new())?;
        let created = control.create(&editor, "create", request()?)?;
        let workflow = &created.workflow;
        control.edit_exact(&editor, "replace", workflow, batch, &canonical)?;
        let snapshot = store.workflow(workflow)?.ok_or("missing snapshot")?;
        let charged = store.workflow_storage_usage()?;
        assert!(matches!(
            control.edit(&reader, "denied", workflow, next.clone()),
            Err(ControlError::AuthorizationDenied { reasons, .. })
                if reasons.contains(&DecisionReasonCode::OperationMismatch)
        ));
        let stale = TaskBatch {
            expected_generation: created.generation,
            changes: vec![bind("stale")],
        };
        assert!(matches!(
            control.edit(&editor, "stale", workflow, stale),
            Err(ControlError::Runtime(RuntimeError::InvalidTransition(_)))
        ));
        let partial = TaskBatch {
            expected_generation: snapshot.generation,
            changes: vec![
                bind("would leak"),
                TaskChange::BindInput {
                    name: String::new(),
                    value: text("invalid"),
                },
            ],
        };
        assert!(matches!(
            control.edit(&editor, "partial", workflow, partial),
            Err(ControlError::Runtime(RuntimeError::InvalidCommand(_)))
        ));
        (snapshot, charged)
    };

    let revocations = BTreeMap::from([(grant.identity().clone(), 1)]);
    let (control, store) = open(root.path(), [grant], revocations)?;
    let workflow = &snapshot.workflow;
    assert!(matches!(
        control.edit(&editor, "revoked", workflow, next),
        Err(ControlError::AuthorizationDenied { reasons, .. })
            if reasons.contains(&DecisionReasonCode::Revoked)
    ));
    assert!(matches!(
        control.replay_exact(&editor, "replace", Some(workflow), &canonical),
        Err(ControlError::AuthorizationDenied { reasons, .. })
            if reasons.contains(&DecisionReasonCode::Revoked)
    ));
    for key in ["denied", "stale", "partial", "revoked"] {
        assert_eq!(store.workflow_receipt(editor.actor().as_str(), key)?, None);
    }
    assert_eq!(store.input_binding(workflow, position(3, 0))?, None);
    assert_eq!(
        store.workflow_inputs(workflow, snapshot.generation)?,
        BTreeMap::from([("brief".into(), text("final"))])
    );
    assert_eq!(store.workflow(workflow)?.as_ref(), Some(&snapshot));
    assert_eq!(store.workflow_storage_usage()?, charged);
    Ok(())
}

#[test]
fn source_preflight_checks_only_the_requested_producer_at_the_observed_generation() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = Arc::new(RedbStore::open(root.path())?);
    let grant = editor_grant()?;
    let editor = context(&grant)?;
    let apply =
        AuthorityGrantBuilder::new(GrantId::new("grant:edit-only")?, 1, editor.actor().clone())
            .resources(grant.resources().clone())
            .operations(BTreeSet::from([AuthorityOperation::Apply]))
            .build()?;
    let edit_only = context(&apply)?;
    let (control, runtime) = service(store.clone(), [grant, apply], BTreeMap::new())?;
    let mut create = request()?;
    let mut other = create.tasks.first().ok_or("missing task")?.clone();
    other.alias = TaskId::new("other")?;
    create.tasks.push(other);
    let created = control.create(&editor, "create", create)?;
    let id = &created.workflow;
    let record = control.workflow(&editor, id)?.ok_or("missing workflow")?;
    let mut tasks = record.tasks.values();
    let producer = tasks.next().ok_or("missing producer")?;
    let neighbor = tasks.next().ok_or("missing neighbor")?;

    // The full edit path still needs its own validation. An unreadable neighbor
    // makes an accidental full read during preflight fail before those checks.
    let mut snapshot = store.workflow(id)?.ok_or("missing snapshot")?;
    snapshot.generation = 2;
    snapshot
        .document
        .as_object_mut()
        .ok_or("missing document")?
        .insert("generation".into(), snapshot.generation.into());
    snapshot.input_heads.clear();
    let mut unreadable = serde_json::to_value(neighbor)?;
    unreadable
        .as_object_mut()
        .ok_or("missing task")?
        .remove("state")
        .ok_or("missing state")?;
    store.commit_workflow(WorkflowCommit {
        method_activation: None,
        project_guard: None,
        project_id: None,
        expected_generation: Some(created.generation),
        snapshot,
        task_rows: BTreeMap::from([(neighbor.id.clone(), unreadable)]),
        released_pins: Default::default(),
        lineage_changes: Default::default(),
        input_bindings: Vec::new(),
        command: None,
    })?;
    assert!(control.workflow(&editor, id).is_err());
    let before = store.workflow_storage_usage()?;
    let mut definition = producer.definition.clone();
    definition.dependencies.insert(producer.id.clone());
    definition.inputs.insert(
        "report".into(),
        TaskInputBinding::TaskOutput {
            task: producer.id.clone(),
            output: "report".into(),
            optional: false,
        },
    );
    let mut batch = TaskBatch {
        expected_generation: created.generation,
        changes: vec![TaskChange::Add {
            alias: TaskId::new("consumer")?,
            definition,
        }],
    };
    assert!(matches!(
        control.edit(&editor, "stale-source", id, batch.clone()),
        Err(ControlError::Runtime(RuntimeError::Persistence(
            PersistenceError::WorkflowGenerationConflict {
                expected: Some(1),
                actual: Some(2),
                ..
            }
        )))
    ));
    batch.expected_generation = 2;
    assert!(matches!(
        control.edit(&edit_only, "denied-source", id, batch.clone()),
        Err(ControlError::AuthorizationDenied { reasons, .. })
            if reasons.contains(&DecisionReasonCode::OperationMismatch)
    ));
    assert!(matches!(
        control.edit(&editor, "unpublished", id, batch),
        Err(ControlError::InvalidContract(message)) if message.contains("selected output is unavailable")
    ));

    // Shutdown stops a source-free command before runtime loads its mutation state.
    runtime.begin_shutdown();
    assert!(matches!(
        control.edit(&editor, "no-source", id, TaskBatch {
            expected_generation: 2,
            changes: vec![bind("new brief")],
        }),
        Err(ControlError::Runtime(RuntimeError::InvalidCommand(message)))
            if message.contains("task edits are closed")
    ));
    assert_eq!(store.workflow_storage_usage()?, before);
    Ok(())
}
