//! Managed resource acceptance commits atomically with frozen task facts and retains physical fencing.
use super::*;
use milkdrift_capability::{
    CapabilityDescriptor, CapabilityDescriptorDocument, InvocationId, ResolvedCapabilitySnapshot,
    managed::*,
};
use milkdrift_persistence::WorkflowManagedExecution;
use milkdrift_persistence::managed::*;
#[path = "managed/adoption.rs"]
mod adoption;
#[path = "managed/project.rs"]
mod project;
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn digest() -> String {
    format!("b3_{}", "1".repeat(64))
}
fn name(value: &str) -> TestResult<ManagedName> {
    Ok(ManagedName::new(value)?)
}
fn command(store: &RedbStore, key: &str, action: ManagedAction) -> TestResult<ManagedRequest> {
    Ok(ManagedRequest {
        schema_version: milkdrift_capability::managed::MANAGED_SCHEMA_VERSION,
        command: name(key)?,
        installation: name("installation")?,
        expected_version: store
            .managed_installation(&name("installation")?)?
            .map_or(0, |r| r.version),
        action,
    })
}
fn authority(
    request: &ManagedRequest,
    operation: AuthorityOperation,
) -> TestResult<AuthorityDecisionSnapshot> {
    let mut resources = RequestedResourceFacts::empty();
    resources.capability = Some(CapabilityId::new("managed.installation")?);
    resources.capability_operation = Some(OperationId::new(request.operation())?);
    Ok(AuthorityDecisionSnapshot::from_evaluation(
        PolicyId::new("test-managed")?,
        1,
        AuthorityRequest {
            decision: DecisionId::new(format!("decision:{}", request.command))?,
            actor: ActorRef::new("actor-test")?,
            grant: GrantId::new("grant:managed")?,
            grant_revision: 1,
            grant_digest: GrantDigest::new(digest())?,
            revocation_generation: 0,
            operation,
            resources,
            budget: AuthorityBudget::default(),
            evaluated_at: BoundaryTimeMillis::new(10),
            provenance: Default::default(),
        },
        vec![DecisionReasonCode::Allowed],
        AuthorityBudget::default(),
        SideEffectClass::Unknown,
    )?)
}
fn setup(store: &RedbStore) -> TestResult<CapabilityDescriptor> {
    let binding = ManagedBinding {
        installation: name("installation")?,
        generation: 1,
        recipe_digest: digest(),
        resources: vec![ResourceRequirement {
            resource: name("working")?,
            mutation: true,
        }],
    };
    let mut value: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../../crates/capability/tests/fixtures/descriptor-v1.json"
    ))?;
    *value
        .pointer_mut("/descriptor/descriptor_revision")
        .ok_or("missing descriptor revision")? = json!(1);
    value
        .pointer_mut("/descriptor/extensions")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or("missing descriptor extensions")?
        .insert(
            MANAGED_BINDING_EXTENSION.to_owned(),
            serde_json::to_value(binding)?,
        );
    let descriptor = CapabilityDescriptorDocument::from_json(&serde_json::to_vec(&value)?)?
        .body()
        .clone();
    *value
        .pointer_mut("/descriptor/identity")
        .ok_or("missing descriptor identity")? = json!("independent-model");
    *value
        .pointer_mut("/descriptor/extensions")
        .and_then(|extensions| extensions.get_mut(MANAGED_BINDING_EXTENSION))
        .and_then(|binding| binding.get_mut("resources"))
        .ok_or("missing binding resources")? = json!([{"resource":"attached","mutation":false}]);
    let reader = CapabilityDescriptorDocument::from_json(&serde_json::to_vec(&value)?)?
        .body()
        .clone();
    let recipe = RecipeReference {
        name: name("recipe")?,
        digest: digest(),
    };
    let approved = ApprovedSetup {
        protection: None,
        recipe: recipe.clone(),
        mechanism: "test-verified".to_owned(),
        configuration: BoundedJson::new(json!({}))?,
        platform_owner: "test-owner".to_owned(),
        ownership: digest(),
        resources: vec![
            ManagedResourceView {
                name: name("working")?,
                kind: ManagedResourceKind::WorkingArea,
                ownership: ResourceOwnership::Owned,
                identity: "exact-working-volume".to_owned(),
                disposition: DataDisposition::Preserve,
            },
            ManagedResourceView {
                name: name("attached")?,
                kind: ManagedResourceKind::Service,
                ownership: ResourceOwnership::Attached,
                identity: "http://external/v1".to_owned(),
                disposition: DataDisposition::Preserve,
            },
        ],
        capabilities: vec![descriptor.clone(), reader, project::worker(&descriptor)?],
    };
    let request = command(store, "install", ManagedAction::Apply { recipe })?;
    store.begin_managed_change(
        &request,
        &authority(&request, AuthorityOperation::AdministerCapabilities)?,
        &ManagedChange {
            entry_authorization: None,
            identity: digest(),
            candidate: approved,
            generation: 1,
            steps: vec![ManagedStep::Verify],
            removing: false,
            running: false,
        },
    )?;
    store.advance_managed_change(
        &request.installation,
        &digest(),
        0,
        ManagedObservation {
            digest: digest(),
            summary: "test platform verified".to_owned(),
            running: false,
        },
    )?;
    Ok(descriptor)
}
#[test]
fn receipt_replay_rechecks_scope_inside_the_acceptance_transaction() -> TestResult {
    let root = TempDir::new()?;
    let store = RedbStore::open(root.path())?;
    setup(&store)?;
    let receipt = store
        .managed_receipt("actor-test", &name("install")?)?
        .ok_or("receipt missing")?;
    let change = ManagedChange {
        entry_authorization: None,
        identity: digest(),
        candidate: store
            .managed_installation(&name("installation")?)?
            .and_then(|record| record.current)
            .ok_or("setup missing")?,
        generation: 1,
        steps: vec![ManagedStep::Verify],
        removing: false,
        running: false,
    };
    assert_eq!(
        store.begin_managed_change(&receipt.request, &receipt.authorization, &change)?,
        receipt,
    );
    for changed in 0..3 {
        let mut claim = receipt.authorization.request().clone();
        match changed {
            0 => claim.resources.run = Some(RunId::new("different-run")?),
            1 => claim.grant_revision += 1,
            _ => claim.revocation_generation += 1,
        }
        let authorization = AuthorityDecisionSnapshot::from_evaluation(
            PolicyId::new("test-managed")?,
            1,
            claim,
            vec![DecisionReasonCode::Allowed],
            AuthorityBudget::default(),
            SideEffectClass::Unknown,
        )?;
        assert!(
            store
                .begin_managed_change(&receipt.request, &authorization, &change)
                .is_err()
        );
    }
    assert_eq!(
        store.managed_receipt("actor-test", &name("install")?)?,
        Some(receipt)
    );
    Ok(())
}

fn change(store: &RedbStore, workflow: &WorkflowId) -> TestResult<WorkflowCommit> {
    let mut snapshot = store.workflow(workflow)?.unwrap_or(WorkflowSnapshot {
        load: None,
        work_index: None,
        input_heads: Default::default(),
        task_bytes: 0,
        workflow: workflow.clone(),
        generation: 0,
        title: "Managed task fixture".into(),
        description: String::new(),
        owner_actor: "actor-test".into(),
        updated_at: TimestampMillis::new(10),
        document: json!({"fixture":"managed acceptance"}),
        entered_invocations: Vec::new(),
        managed_executions: Vec::new(),
        activity: Default::default(),
        unentered_output_bytes: 0,
        open_outputs: Default::default(),
        reserved_bytes: 65536,
        reserved_receipts: 0,
    });
    let expected_generation = (snapshot.generation > 0).then_some(snapshot.generation);
    snapshot.generation += 1;
    snapshot.task_bytes = 0;
    Ok(WorkflowCommit {
        project_id: None,
        project_guard: None,
        method_activation: None,
        released_pins: Default::default(),
        lineage_changes: Default::default(),
        input_bindings: Vec::new(),
        task_rows: Default::default(),
        expected_generation,
        snapshot,
        command: None,
    })
}

fn row(workflow: &WorkflowId, fact: &WorkflowManagedExecution) -> serde_json::Value {
    dispatch::row(
        workflow,
        &fact.task,
        &fact.invocation,
        fact.accepted_generation,
        fact.entered,
        Some(&fact.selection),
    )
}

fn reservation(
    store: &RedbStore,
    workflow: &WorkflowId,
    suffix: &str,
    descriptor: &CapabilityDescriptor,
) -> TestResult<WorkflowCommit> {
    let mut next = change(store, workflow)?;
    let fact = WorkflowManagedExecution {
        task: TaskId::new(format!("task-{suffix}"))?,
        invocation: InvocationId::new(format!("invocation-{suffix}"))?,
        accepted_generation: next.snapshot.generation,
        selection: ResolvedCapabilitySnapshot::from_descriptor(
            descriptor,
            &OperationId::new("model.generate")?,
        )?,
        entered: false,
        settled: false,
    };
    next.task_rows
        .insert(fact.task.clone(), row(workflow, &fact));
    next.snapshot.activity.task_count += 1;
    next.snapshot.managed_executions.push(fact);
    next.snapshot
        .managed_executions
        .sort_by(|a, b| a.task.cmp(&b.task));
    Ok(next)
}

fn schedule(
    store: &RedbStore,
    workflow: &WorkflowId,
    suffix: &str,
    descriptor: &CapabilityDescriptor,
) -> TestResult<String> {
    store.commit_workflow(reservation(store, workflow, suffix, descriptor)?)?;
    Ok(managed_use_id(&InvocationId::new(format!(
        "invocation-{suffix}"
    ))?))
}

fn enter(
    store: &RedbStore,
    workflow: &WorkflowId,
    suffix: &str,
    id: &str,
    claim: u64,
) -> TestResult {
    let mut next = change(store, workflow)?;
    let invocation = InvocationId::new(format!("invocation-{suffix}"))?;
    let fact = next
        .snapshot
        .managed_executions
        .iter_mut()
        .find(|fact| fact.invocation == invocation)
        .ok_or("accepted task absent")?;
    fact.entered = true;
    next.task_rows
        .insert(fact.task.clone(), row(workflow, fact));
    next.snapshot.unentered_output_bytes = 0;
    next.snapshot.open_outputs.insert(invocation, 1024);
    next.snapshot.entered_invocations = next.snapshot.open_outputs.keys().cloned().collect();
    store.commit_workflow(next)?;
    store.enter_managed_use(id, claim, &format!("mdtask-{id}"))?;
    Ok(())
}
fn settlement(
    store: &RedbStore,
    workflow: &WorkflowId,
    suffix: &str,
) -> TestResult<WorkflowCommit> {
    let mut next = change(store, workflow)?;
    let invocation = InvocationId::new(format!("invocation-{suffix}"))?;
    let facts = &mut next.snapshot.managed_executions;
    let index = facts
        .iter()
        .position(|fact| fact.invocation == invocation)
        .ok_or("accepted task absent")?;
    let fact = facts.remove(index);
    let mut task = row(workflow, &fact);
    dispatch::stop(&mut task)?;
    next.task_rows.insert(fact.task, task);
    next.snapshot.open_outputs.remove(&invocation);
    next.snapshot.entered_invocations = next.snapshot.open_outputs.keys().cloned().collect();
    Ok(next)
}
fn stopped(id: &str) -> QuiescenceEvidence {
    QuiescenceEvidence::PhysicalStop {
        physical_identity: format!("mdtask-{id}"),
        observation_digest: digest(),
        disrupted: false,
    }
}

#[test]
fn accepted_holds_keep_schema_three_bytes_and_all_frozen_editing_claims() -> TestResult {
    let root = TempDir::new()?;
    let store = RedbStore::open(root.path())?;
    let descriptor = setup(&store)?;
    let workflow = WorkflowId::new("managed-owner")?;
    let id = schedule(&store, &workflow, "writer", &descriptor)?;
    let mut record = store
        .managed_installation(&name("installation")?)?
        .ok_or("installation missing")?;
    let usage = record.uses.first().ok_or("reservation missing")?;
    assert_eq!(record.schema_version, 3);
    assert_eq!(usage.id, id);
    assert_eq!(usage.editing, [name("working")?]);
    // This final null is covered by the original installation envelope checksum.
    let bytes = serde_json::to_string(usage)?;
    assert!(bytes.ends_with(r#","parent":null}"#));
    assert_eq!(&serde_json::from_str::<ManagedUse>(&bytes)?, usage);
    for (field, value) in [
        ("parent", json!("1".repeat(64))),
        (
            "phase",
            json!({
                "type": "suspended", "child": "2".repeat(64), "evidence": stopped(&id)
            }),
        ),
    ] {
        let mut document = serde_json::to_value(usage)?;
        *document.get_mut(field).ok_or("missing field")? = value;
        assert!(serde_json::from_value::<ManagedUse>(document).is_err());
    }

    let other = ManagedUse::reserve(
        ManagedExecution::Task {
            workflow: workflow.clone(),
            task: TaskId::new("another")?,
            invocation: InvocationId::new("another")?,
            accepted_generation: 1,
        },
        usage.binding.clone(),
    )?;
    for claims in [
        vec![],
        vec![name("attached")?],
        vec![name("working")?, name("working")?],
    ] {
        let mut changed = record.clone();
        changed.uses.first_mut().ok_or("missing hold")?.editing = claims;
        assert!(changed.validate().is_err());
    }
    record.uses.push(other);
    assert!(record.validate().is_err());
    drop(store);
    let store = RedbStore::open(root.path())?;
    assert_eq!(
        serde_json::to_string(&store.managed_use(&id)?.ok_or("lost hold")?)?,
        bytes
    );
    assert!(schedule(&store, &workflow, "another", &descriptor).is_err());
    store.verify_managed_integrity()?;
    Ok(())
}

#[test]
fn task_acceptance_and_resource_hold_commit_or_refuse_together() -> TestResult {
    let root = TempDir::new()?;
    let store = RedbStore::open(root.path())?;
    let descriptor = setup(&store)?;
    let run = WorkflowId::new("parent")?;
    let id = schedule(&store, &run, "first", &descriptor)?;
    let head = store.workflow(&run)?;
    assert!(schedule(&store, &run, "conflict", &descriptor).is_err());
    assert_eq!(store.workflow(&run)?, head);
    let record = store.managed_use(&id)?.ok_or("accepted use missing")?;
    assert!(!record.entry_committed);
    assert!(store.enter_managed_use(&id, 1, "arbitrary").is_err());
    let maintenance = command(&store, "stop", ManagedAction::Stop {})?;
    let current = store
        .managed_installation(&name("installation")?)?
        .ok_or("inventory absent")?;
    assert!(
        store
            .begin_managed_change(
                &maintenance,
                &authority(&maintenance, AuthorityOperation::AdministerCapabilities)?,
                &ManagedChange {
                    entry_authorization: None,
                    identity: format!("b3_{}", "2".repeat(64)),
                    candidate: current.current.ok_or("setup absent")?,
                    generation: 1,
                    steps: vec![ManagedStep::StopService],
                    removing: false,
                    running: false
                }
            )
            .is_err()
    );
    enter(&store, &run, "first", &id, 1)?;
    store.commit_workflow(settlement(&store, &run, "first")?)?;
    let closed = store.workflow(&run)?.ok_or("workflow absent")?;
    assert!(closed.managed_executions.is_empty());
    assert!(closed.entered_invocations.is_empty());
    assert!(closed.open_outputs.is_empty());
    store.verify_managed_integrity()?;
    assert!(
        store.managed_use(&id)?.is_some(),
        "terminal uncertainty is not stop evidence"
    );
    let resolve = command(
        &store,
        "resolve",
        ManagedAction::Resolve {
            use_id: id.clone(),
            expected_claim: 1,
        },
    )?;
    assert!(
        store
            .begin_managed_resolution(
                &resolve,
                &authority(&resolve, AuthorityOperation::InspectCapabilityHealth)?,
            )
            .is_err()
    );
    assert!(
        store
            .managed_receipt("actor-test", &resolve.command)?
            .is_none()
    );
    assert!(store.release_managed_use(&id, 1).is_err());
    let receipt = store.begin_managed_resolution(
        &resolve,
        &authority(&resolve, AuthorityOperation::AdministerCapabilities)?,
    )?;
    assert!(
        store
            .enter_managed_use(&id, 1, &format!("mdtask-{id}"))
            .is_err()
    );
    assert!(schedule(&store, &run, "fencing-conflict", &descriptor).is_err());
    assert!(store.quiesce_managed_use(&id, 1, &stopped(&id)).is_err());
    store.quiesce_managed_use(&id, 2, &stopped(&id))?;
    store.release_managed_use(&id, 2)?;
    assert_eq!(
        store.begin_managed_resolution(
            &resolve,
            &authority(&resolve, AuthorityOperation::AdministerCapabilities)?
        )?,
        receipt
    );
    store.verify_managed_integrity()?;
    schedule(&store, &run, "after-fence", &descriptor)?;
    store.verify_managed_integrity()?;
    Ok(())
}

#[test]
fn unentered_settlement_releases_hold_and_frozen_descriptor_survives_reopen() -> TestResult {
    let root = TempDir::new()?;
    let store = RedbStore::open(root.path())?;
    let descriptor = setup(&store)?;
    let workflow = WorkflowId::new("managed-reopen")?;
    let id = schedule(&store, &workflow, "reserved", &descriptor)?;
    let accepted = store.workflow(&workflow)?.ok_or("workflow absent")?;
    drop(store);
    let store = RedbStore::open(root.path())?;
    assert_eq!(store.workflow(&workflow)?, Some(accepted));
    store.verify_managed_integrity()?;
    assert!(store.managed_use(&id)?.is_some());
    let mut altered = change(&store, &workflow)?;
    altered
        .snapshot
        .managed_executions
        .first_mut()
        .ok_or("managed fact absent")?
        .accepted_generation += 1;
    assert!(store.commit_workflow(altered).is_err());
    store.commit_workflow(settlement(&store, &workflow, "reserved")?)?;
    assert!(
        store.managed_use(&id)?.is_none(),
        "durable never-entered settlement must release reserved editing"
    );
    schedule(&store, &workflow, "replacement", &descriptor)?;
    store.verify_managed_integrity()?;
    Ok(())
}

#[test]
fn mismatched_managed_dispatch_cannot_acquire_or_retire_a_hold() -> TestResult {
    let root = TempDir::new()?;
    let store = RedbStore::open(root.path())?;
    let descriptor = setup(&store)?;
    let workflow = WorkflowId::new("managed")?;
    let task = TaskId::new("task-first")?;
    let reservation = reservation(&store, &workflow, "first", &descriptor)?;
    let original = store.managed_installation(&name("installation")?)?;
    let mut missing = reservation.clone();
    missing.snapshot.activity.task_count = 0;
    missing.task_rows.clear();
    assert!(store.commit_workflow(missing).is_err());
    let mut missing = reservation.clone();
    missing.snapshot.managed_executions.clear();
    assert!(store.commit_workflow(missing).is_err());
    let mut wrong = reservation.clone();
    *wrong
        .task_rows
        .get_mut(&task)
        .and_then(|row| row.pointer_mut("/frozen/dispatch/resolution"))
        .ok_or("selection absent")? = json!(null);
    assert!(store.commit_workflow(wrong).is_err());
    assert_eq!(
        store.managed_installation(&name("installation")?)?,
        original
    );
    assert!(store.workflow(&workflow)?.is_none());
    store.commit_workflow(reservation)?;
    let before = store.workflow(&workflow)?.ok_or("workflow absent")?;
    let held = store.managed_installation(&name("installation")?)?;
    let usage = store.workflow_storage_usage()?;
    let mut discarded = change(&store, &workflow)?;
    discarded.snapshot.managed_executions.clear();
    assert!(store.commit_workflow(discarded).is_err());
    let close = settlement(&store, &workflow, "first")?;
    let mut retained = close.clone();
    let mut settled = before
        .managed_executions
        .first()
        .ok_or("missing selection")?
        .clone();
    settled.settled = true;
    retained.snapshot.managed_executions.push(settled);
    assert!(store.commit_workflow(retained).is_err());
    for (path, replacement) in [
        ("/frozen/dispatch/resolution", json!(null)),
        ("/frozen/entered", json!(true)),
        ("/frozen/accepted_generation", json!(2)),
        ("/frozen/dispatch/request/invocation", json!("other")),
    ] {
        let mut bad = close.clone();
        *bad.task_rows
            .get_mut(&task)
            .and_then(|row| row.pointer_mut(path))
            .ok_or("missing field")? = replacement;
        assert!(store.commit_workflow(bad).is_err(), "accepted {path}");
    }
    assert_eq!(store.managed_installation(&name("installation")?)?, held);
    assert_eq!(store.workflow(&workflow)?, Some(before));
    assert_eq!(store.workflow_storage_usage()?, usage);
    store.commit_workflow(close)?;
    store.verify_managed_integrity()?;
    Ok(())
}

#[test]
fn interrupted_managed_settlement_keeps_the_physical_hold_across_restart() -> TestResult {
    for point in [
        FaultPoint::BeforeCommandCommit,
        FaultPoint::AfterCommandCommit,
    ] {
        let root = TempDir::new()?;
        let store = RedbStore::open(root.path())?;
        let descriptor = setup(&store)?;
        let workflow = WorkflowId::new("managed")?;
        let id = schedule(&store, &workflow, "first", &descriptor)?;
        enter(&store, &workflow, "first", &id, 1)?;
        let close = settlement(&store, &workflow, "first")?;
        let task = TaskId::new("task-first")?;
        let before = store
            .workflow_task(&workflow, 2, &task)?
            .ok_or("missing task")?;
        drop(store);
        let store = RedbStore::open_with_config(
            RedbStoreConfig::new(root.path()).with_fault_injector(Arc::new(FailOnce::new(point))),
        )?;
        assert!(matches!(
            store.commit_workflow(close.clone()),
            Err(PersistenceError::Storage { .. })
        ));
        drop(store);
        let store = RedbStore::open(root.path())?;
        store.verify_managed_integrity()?;
        let applied = point == FaultPoint::AfterCommandCommit;
        let snapshot = store.workflow(&workflow)?.ok_or("workflow absent")?;
        assert_eq!(snapshot.generation, if applied { 3 } else { 2 });
        assert_eq!(snapshot.managed_executions.is_empty(), applied);
        assert_eq!(snapshot.entered_invocations.is_empty(), applied);
        assert_eq!(snapshot.open_outputs.is_empty(), applied);
        assert_eq!(
            store.workflow_storage_usage()?.artifact_reserved_bytes,
            if applied { 0 } else { 1024 }
        );
        let expected = if applied {
            close.task_rows.get(&task)
        } else {
            Some(&before)
        };
        assert_eq!(
            store
                .workflow_task(&workflow, snapshot.generation, &task)?
                .as_ref(),
            expected
        );
        let held = store.managed_use(&id)?.ok_or("lost physical hold")?;
        assert!(held.entry_committed);
        assert_eq!(held.execution_terminal, applied);
        assert!(store.release_managed_use(&id, 1).is_err());
        if !applied {
            store.commit_workflow(close)?;
        }
        assert!(schedule(&store, &workflow, "next", &descriptor).is_err());
        store.quiesce_managed_use(&id, 1, &stopped(&id))?;
        store.release_managed_use(&id, 1)?;
        schedule(&store, &workflow, "next", &descriptor)?;
        store.verify_managed_integrity()?;
    }
    Ok(())
}
