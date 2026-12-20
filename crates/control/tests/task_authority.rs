//! Ordinary commands preserve the same exact actor, operation and workflow grant boundary.
use milkdrift_authority::{
    ActorRef, AuthorityBudget, AuthorityGrant, AuthorityGrantBuilder, AuthorityOperation,
    CapabilityAuthorityScope, DecisionReasonCode, GrantId, GrantSetEvaluator, PolicyId,
    WorkflowRunScope,
};
use milkdrift_blueprint::{TaskBatch, TaskChange, TaskInputValue, WorkflowCreate};
use milkdrift_capability::{CapabilityDescriptorDocument, SideEffectClass};
use milkdrift_control::{ActorAuthorityContext, AuthorityPreset, ControlError, TaskControlService};
use milkdrift_persistence::{
    PersistenceError, WorkflowInputBinding, WorkflowInputPosition, WorkflowStore,
};
use milkdrift_redb_store::RedbStore;
use milkdrift_runtime::{
    CommandAuthorityClaim, DeterministicExecutor, RuntimeError, SequentialIdGenerator,
    SystemBoundaryClock, TaskRuntime,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
};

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
    let evaluator = Arc::new(GrantSetEvaluator::new(
        PolicyId::new("policy:task-control")?,
        1,
        grants,
        revocations,
    )?);
    let descriptor = CapabilityDescriptorDocument::from_json(include_bytes!(
        "../../capability/tests/fixtures/descriptor-v1.json"
    ))?;
    let store = Arc::new(RedbStore::open(root)?);
    let clock = Arc::new(SystemBoundaryClock);
    let runtime = Arc::new(TaskRuntime::new(
        store.clone(),
        Arc::new(DeterministicExecutor::new(descriptor.body().clone())),
        evaluator.clone(),
        clock.clone(),
        Arc::new(SequentialIdGenerator::new("control-test", 1)?),
    ));
    let control = TaskControlService::new(runtime, evaluator, clock, store.clone());
    Ok((control, store))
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
    let batch = TaskBatch {
        expected_generation: 1,
        changes: vec![
            bind(first),
            TaskChange::Finish,
            bind("final"),
            bind("final"),
        ],
    };
    let canonical = serde_json::to_vec(&serde_json::json!({
        "request_id": "replace",
        "expected_generation": batch.expected_generation,
        "changes": batch.changes,
    }))?;
    Ok((batch, canonical))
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
