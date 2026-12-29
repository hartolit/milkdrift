//! Exercise the same catalog and workflow transactions used by the daemon.
#[path = "methods/capacity.rs"]
mod capacity;
use super::{commit, config, retention};
use milkdrift_authority::ActorRef;
use milkdrift_blueprint::{
    DependencyPredicate, NewTask, TaskId, TaskInputBinding, TaskInputValue, WorkflowId,
    method::{self, MethodCall, MethodExport, MethodTemplate, ParameterKind},
};
use milkdrift_capability::{CapabilityId, CapabilityRequirement, OperationId};
use milkdrift_persistence::{
    PersistenceError, StorageFailureClass, WorkflowCommit, WorkflowCommitOutcome,
    WorkflowInputBinding, WorkflowReader, WorkflowStorageLimits, WorkflowStore,
    method::{
        MAX_METHOD_USES, MAX_METHODS, MethodActivation, MethodMutation, MethodOperation,
        MethodRecord, MethodStore, MethodUse,
    },
};
use milkdrift_redb_store::RedbStore;
use serde_json::json;
use std::collections::BTreeMap;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn source(id: &str, generation: u64) -> TestResult<MethodRecord> {
    let capability = CapabilityRequirement::new(OperationId::new("measure.read")?)
        .exact(CapabilityId::new("local")?);
    let nested = id == "compare";
    let alias = TaskId::new(if nested { "review" } else { "read" })?;
    let task = NewTask {
        alias: alias.clone(),
        definition: serde_json::from_value(json!({
            "title": id, "instructions": format!("Check {id}, revision {generation}."), "capability": capability,
            "outputs": {"trace": {"max_bytes":2048,"media_type":"text/plain"}},
            "required":false,
            "inputs":{"case":{"kind":"supplied","name":"fixture"}}
        }))?,
    };
    Ok(MethodRecord {
        id: id.into(),
        generation,
        owner: ActorRef::new("editor")?,
        generations: BTreeMap::from([(alias.clone(), 4)]),
        template: MethodTemplate {
            name: id.into(),
            parameters: BTreeMap::from([("fixture".into(), ParameterKind::LateText)]),
            instructions: BTreeMap::new(),
            tasks: vec![task],
            apply_instructions: BTreeMap::new(),
            calls: if nested {
                vec![call("clock")?]
            } else {
                Vec::new()
            },
            exports: BTreeMap::from([(
                "evidence".into(),
                MethodExport {
                    task: alias,
                    output: "trace".into(),
                },
            )]),
        },
    })
}

fn call(id: &str) -> TestResult<MethodCall> {
    Ok(MethodCall {
        alias: TaskId::new("nested")?,
        method_id: id.into(),
        bindings: BTreeMap::from([("fixture".into(), "fixture".into())]),
    })
}

fn operation(
    key: &str,
    id: &str,
    generation: u64,
    workflow_generation: Option<u64>,
) -> TestResult<MethodOperation> {
    Ok(MethodOperation {
        actor: ActorRef::new(if workflow_generation.is_some() {
            "alice"
        } else {
            "editor"
        })?,
        key: key.into(),
        canonical_request: serde_json::to_vec(&(key, id, generation))?,
        id: id.into(),
        generation,
        workflow: workflow_generation
            .map(|_| WorkflowId::new("brief"))
            .transpose()?,
        workflow_generation,
    })
}

fn save(store: &RedbStore, id: &str, generation: u64) -> TestResult<MethodOperation> {
    let request = operation(&format!("save:{id}:{generation}"), id, generation, None)?;
    Ok(store.mutate_method(
        store.method_catalog()?.revision,
        request,
        MethodMutation::Save(source(id, generation)?),
    )?)
}

fn selection(store: &RedbStore, id: &str) -> TestResult<MethodUse> {
    let catalog = store.method_catalog()?;
    let bindings = BTreeMap::from([(
        "fixture".into(),
        TaskInputBinding::Supplied {
            name: "later".into(),
            optional: false,
        },
    )]);
    let expanded = method::expand(
        "compare",
        |id| catalog.templates.get(id).map(|p| &p.template),
        &bindings,
    )?;
    Ok(MethodUse {
        id: id.into(),
        workflow: WorkflowId::new("brief")?,
        actor: ActorRef::new("alice")?,
        version: 1,
        grant_digest: "grant".into(),
        method_id: "compare".into(),
        bindings,
        prerequisites: Default::default(),
        purpose: "Compare delivery".into(),
        interface: expanded.interface,
        envelope: "reviewed".into(),
        direction: 0,
        automatic: false,
        reviewer: None,
    })
}

fn queue(store: &RedbStore, entry: MethodUse) -> TestResult<MethodOperation> {
    let request = operation(
        &format!("queue:{}:{}", entry.id, entry.version),
        &entry.id,
        entry.version,
        Some(1),
    )?;
    Ok(store.mutate_method(
        store.method_catalog()?.revision,
        request,
        MethodMutation::Queue(entry),
    )?)
}

fn prepare(store: &RedbStore) -> TestResult {
    store.commit_workflow(commit("brief", 1, Some("create"))?)?;
    save(store, "clock", 1)?;
    save(store, "compare", 1)?;
    queue(store, selection(store, "use")?)?;
    Ok(())
}

fn review_origin(store: &RedbStore) -> TestResult<Option<MethodActivation>> {
    Ok(store.method_origin(&WorkflowId::new("brief")?, &TaskId::new("local:review")?)?)
}

fn activation(store: &RedbStore) -> TestResult<WorkflowCommit> {
    let mut request = commit("brief", 2, Some("use"))?;
    let mut catalog = store.method_catalog()?;
    let entry = catalog.queued.remove("use").ok_or("missing use")?;
    let expanded = method::expand(
        &entry.method_id,
        |id| catalog.templates.get(id).map(|p| &p.template),
        &entry.bindings,
    )?;
    let mut aliases = BTreeMap::new();
    for new in expanded.tasks {
        let task = TaskId::new(format!("local:{}", new.alias))?;
        aliases.insert(new.alias, task.clone());
        request.task_rows.insert(task.clone(),json!({
            "id":task,"version":1,"definition":new.definition,"previous_definitions":[],
            "created_at":1,"state":"queued","ended_at":null,"removed":false,"frozen":null,"result":null
        }));
    }
    let exports = BTreeMap::from([(
        "evidence".into(),
        MethodExport {
            task: TaskId::new("local:review")?,
            output: "trace".into(),
        },
    )]);
    request.snapshot.activity.task_count = u32::try_from(aliases.len())?;
    let command = request.command.as_mut().ok_or("command")?;
    command.canonical_request = br#"{"activate":"use"}"#.to_vec();
    command.result = json!({"workflow_id":"brief","generation":2,"aliases":aliases,"method":{"use_id":"use","version":entry.version,"exports":exports}});
    request.method_activation = Some(MethodActivation {
        revision: catalog.revision,
        generation: 2,
        selection: entry,
        sources: catalog.templates,
        aliases,
        exports,
        receipt_key: "use".into(),
    });
    Ok(request)
}

#[test]
fn parent_queue_authority_and_exact_replay_protect_references_until_withdrawal() -> TestResult {
    let db = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(db.path()))?;
    prepare(&store)?;
    let initial = store.method_catalog()?;
    for id in ["compare", "clock"] {
        let request = operation("delete", id, 1, None)?;
        assert!(
            store
                .mutate_method(3, request, MethodMutation::Delete(id.into()))
                .is_err()
        );
    }
    let mut cycle = source("clock", 2)?;
    cycle.template.calls.push(call("compare")?);
    assert!(
        store
            .mutate_method(
                3,
                operation("cycle", "clock", 2, None)?,
                MethodMutation::Save(cycle)
            )
            .is_err()
    );
    let mut stolen = operation("stolen", "compare", 2, None)?;
    stolen.actor = ActorRef::new("alice")?;
    let mut revised = source("compare", 2)?;
    revised.owner = stolen.actor.clone();
    assert!(
        store
            .mutate_method(3, stolen, MethodMutation::Save(revised))
            .is_err()
    );
    assert!(
        store
            .commit_workflow(commit("brief", 2, Some("use"))?)
            .is_err()
    );
    assert!(queue(&store, selection(&store, "create")?).is_err());
    let mut replacement = selection(&store, "use")?;
    replacement.version = 2;
    replacement.method_id = "clock".into();
    replacement.interface = method::expand(
        "clock",
        |id| initial.templates.get(id).map(|p| &p.template),
        &replacement.bindings,
    )?
    .interface;
    assert!(matches!(
        store.mutate_method(
            3,
            operation("repair", "use", 2, Some(2))?,
            MethodMutation::Queue(replacement.clone())
        ),
        Err(PersistenceError::MethodConflict)
    ));
    assert_eq!(store.method_catalog()?, initial);
    let repair = queue(&store, replacement.clone())?;
    let delete = operation("delete", "compare", 1, None)?;
    store.mutate_method(4, delete.clone(), MethodMutation::Delete("compare".into()))?;
    store.mutate_method(
        5,
        operation("withdraw", "use", 2, Some(1))?,
        MethodMutation::Withdraw("use".into()),
    )?;
    store.mutate_method(
        6,
        operation("delete-clock", "clock", 1, None)?,
        MethodMutation::Delete("clock".into()),
    )?;
    drop(store);
    let store = RedbStore::open_with_config(config(db.path()))?;
    let current = store.method_catalog()?;
    assert_eq!(current.revision, 7);
    assert!(current.templates.is_empty() && current.queued.is_empty());
    assert_eq!(
        store.mutate_method(3, repair.clone(), MethodMutation::Queue(replacement))?,
        repair
    );
    let mut changed = delete.clone();
    changed.canonical_request = br#"{"changed":true}"#.to_vec();
    assert!(matches!(
        store.mutate_method(4, changed, MethodMutation::Delete("compare".into())),
        Err(PersistenceError::MethodConflict)
    ));
    assert_eq!(
        store.method_operation(&delete.actor, &delete.key)?,
        Some(delete)
    );
    assert!(
        store
            .mutate_method(
                7,
                operation("reuse", "clock", 1, None)?,
                MethodMutation::Save(source("clock", 1)?)
            )
            .is_err()
    );
    assert_eq!(store.method_catalog()?, current);
    Ok(())
}

#[test]
fn obsolete_nested_snapshot_partial_batch_or_missing_receipt_never_consumes_the_queue() -> TestResult
{
    let db = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(db.path()))?;
    prepare(&store)?;
    let mut earlier = activation(&store)?;
    save(&store, "clock", 2)?;
    let usage = store.workflow_storage_usage()?;
    let catalog = store.method_catalog()?;
    assert!(matches!(
        store.commit_workflow(earlier.clone()),
        Err(PersistenceError::MethodConflict)
    ));
    earlier.method_activation.as_mut().ok_or("origin")?.revision = catalog.revision;
    assert!(matches!(
        store.commit_workflow(earlier),
        Err(PersistenceError::MethodConflict)
    ));
    let request = activation(&store)?;
    let review = TaskId::new("local:review")?;
    for case in [
        "missing",
        "extra",
        "alias",
        "command",
        "export",
        "source",
        "instructions",
        "parameter",
        "generation",
    ] {
        let mut bad = request.clone();
        let activation = bad.method_activation.as_mut().ok_or("activation")?;
        match case {
            "missing" => {
                bad.task_rows.remove(&review);
            }
            "extra" => {
                bad.task_rows
                    .insert(TaskId::new("extra")?, json!({"id":"extra"}));
            }
            "alias" => activation.aliases.clear(),
            "command" => bad.command = None,
            "export" => activation.exports.clear(),
            "source" => {
                activation.sources.remove("clock");
            }
            "instructions" => {
                *bad.task_rows
                    .get_mut(&review)
                    .and_then(|row| row.pointer_mut("/definition/instructions"))
                    .ok_or("review instructions")? = json!("stale instructions");
            }
            "parameter" => {
                *bad.task_rows
                    .get_mut(&review)
                    .and_then(|row| row.pointer_mut("/definition/inputs/case/name"))
                    .ok_or("review input")? = json!("unreviewed");
            }
            _ => activation.generation = 3,
        }
        assert!(store.commit_workflow(bad).is_err(), "{case}");
        assert_eq!(store.workflow_storage_usage()?, usage);
        assert_eq!(store.method_catalog()?, catalog);
        assert!(store.workflow_receipt("alice", "use")?.is_none());
        assert!(review_origin(&store)?.is_none());
    }
    let applied = store.commit_workflow(request.clone())?;
    let WorkflowCommitOutcome::Applied(Some(receipt)) = applied else {
        return Err("no receipt".into());
    };
    let usage = store.workflow_storage_usage()?;
    save(&store, "clock", 3)?;
    drop(store);
    let store = RedbStore::open_with_config(config(db.path()))?;
    for task in request.task_rows.keys() {
        assert_eq!(
            store.method_origin(&request.snapshot.workflow, task)?,
            request.method_activation
        );
    }
    assert_eq!(
        store.commit_workflow(request.clone())?,
        WorkflowCommitOutcome::Replay(receipt)
    );
    let mut conflict = request;
    conflict
        .command
        .as_mut()
        .ok_or("command")?
        .canonical_request = b"null".to_vec();
    assert!(matches!(
        store.commit_workflow(conflict),
        Err(PersistenceError::WorkflowIdempotencyConflict { .. })
    ));
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert!(store.method_catalog()?.queued.is_empty());
    Ok(())
}

#[test]
fn ordinary_local_changes_preserve_the_export_and_immutable_origin() -> TestResult {
    let db = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(db.path()))?;
    prepare(&store)?;
    let mut request = activation(&store)?;
    let workflow = request.snapshot.workflow.clone();
    let review = TaskId::new("local:review")?;
    let origin = request.method_activation.clone();
    store.commit_workflow(request.clone())?;
    let mut edit = commit("brief", 3, Some("local"))?;
    edit.snapshot.activity.task_count = 2;
    let mut row = request.task_rows.remove(&review).ok_or("review")?;
    let mut removed = row.clone();
    *removed.get_mut("removed").ok_or("removed")? = true.into();
    edit.task_rows.insert(review.clone(), removed);
    assert!(store.commit_workflow(edit.clone()).is_err());
    *row.get_mut("version").ok_or("version")? = 2.into();
    *row.get_mut("previous_definitions").ok_or("history")? = json!([row.get("definition")]);
    *row.pointer_mut("/definition/instructions")
        .ok_or("instructions")? = "Local wording".into();
    let mut changed = row.clone();
    *changed
        .pointer_mut("/definition/outputs/trace/media_type")
        .ok_or("type")? = "image/png".into();
    edit.task_rows.insert(review.clone(), changed);
    assert!(store.commit_workflow(edit.clone()).is_err());
    edit.task_rows.insert(review.clone(), row.clone());
    store.commit_workflow(edit)?;
    drop(store);
    let store = RedbStore::open_with_config(config(db.path()))?;
    assert_eq!(store.method_origin(&workflow, &review)?, origin);
    assert_eq!(store.workflow_task(&workflow, 3, &review)?, Some(row));
    assert_eq!(
        store.method_catalog()?.templates.get("compare"),
        Some(&source("compare", 1)?)
    );
    Ok(())
}

#[test]
fn refused_workflow_receipt_leaves_no_origin_charge_or_partial_activation() -> TestResult {
    let db = tempfile::tempdir()?;
    let limits = WorkflowStorageLimits {
        receipt_entries: 3,
        ..Default::default()
    };
    let store = RedbStore::open_with_config(config(db.path()).with_workflow_limits(limits))?;
    prepare(&store)?;
    let before = store.method_catalog()?;
    let usage = store.workflow_storage_usage()?;
    let request = activation(&store)?;
    assert!(matches!(
        store.commit_workflow(request.clone()),
        Err(PersistenceError::Bounds {
            location: "workflow.storage.receipt_entries",
            ..
        })
    ));
    drop(store);
    let store = RedbStore::open_with_config(config(db.path()))?;
    assert_eq!(store.method_catalog()?, before);
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert!(review_origin(&store)?.is_none());
    assert!(store.workflow_receipt("alice", "use")?.is_none());
    store.commit_workflow(request)?;
    Ok(())
}

#[cfg(feature = "test-admin")]
#[test]
fn injected_losses_before_and_after_commit_reopen_with_one_expansion_and_receipt() -> TestResult {
    use milkdrift_redb_store::FaultPoint;
    for point in [
        FaultPoint::BeforeCommandCommit,
        FaultPoint::AfterCommandCommit,
    ] {
        let db = tempfile::tempdir()?;
        let open = || RedbStore::open_with_config(config(db.path()));
        let interrupted = || {
            RedbStore::open_with_config(
                config(db.path())
                    .with_fault_injector(std::sync::Arc::new(super::fault::FailOnce::new(point))),
            )
        };
        let committed = point == FaultPoint::AfterCommandCommit;
        assert!(save(&interrupted()?, "clock", 1).is_err());
        let store = open()?;
        assert_eq!(
            store.method_catalog()?.templates.contains_key("clock"),
            committed
        );
        let receipt = save(&store, "clock", 1)?;
        assert_eq!(
            store.method_operation(&receipt.actor, &receipt.key)?,
            Some(receipt)
        );
        store.commit_workflow(commit("brief", 1, Some("create"))?)?;
        save(&store, "compare", 1)?;
        queue(&store, selection(&store, "use")?)?;
        let request = activation(&store)?;
        let prior = store.workflow_storage_usage()?;
        drop(store);
        assert!(interrupted()?.commit_workflow(request.clone()).is_err());
        let store = open()?;
        assert_eq!(store.method_catalog()?.queued.is_empty(), committed);
        assert_eq!(review_origin(&store)?.is_some(), committed);
        assert_eq!(store.workflow_receipt("alice", "use")?.is_some(), committed);
        assert_eq!(store.workflow_storage_usage()? != prior, committed);
        assert_eq!(
            matches!(
                store.commit_workflow(request.clone())?,
                WorkflowCommitOutcome::Replay(_)
            ),
            committed
        );
        let after = store.workflow_storage_usage()?;
        assert!(matches!(
            store.commit_workflow(request)?,
            WorkflowCommitOutcome::Replay(_)
        ));
        assert_eq!(store.workflow_storage_usage()?, after);
        assert_eq!(
            store
                .workflow(&WorkflowId::new("brief")?)?
                .ok_or("workflow")?
                .activity
                .task_count,
            2
        );
    }
    Ok(())
}

fn non_text(name: &str) -> WorkflowInputBinding {
    WorkflowInputBinding {
        name: name.into(),
        value: TaskInputValue::Json {
            value: json!({"not":"text"}),
        },
    }
}

#[test]
fn late_parameters_recheck_real_consumers_including_local_redirections() -> TestResult {
    let db = tempfile::tempdir()?;
    let open = || RedbStore::open_with_config(config(db.path()));
    let store = open()?;
    prepare(&store)?;
    let mut launch = activation(&store)?;
    let workflow = launch.snapshot.workflow.clone();
    store.commit_workflow(launch.clone())?;
    let mut bind = commit("brief", 3, Some("bind"))?;
    bind.snapshot.activity.task_count = 2;
    bind.input_bindings.push(non_text("later"));
    let usage = store.workflow_storage_usage()?;
    assert!(matches!(
        store.commit_workflow(bind.clone()),
        Err(PersistenceError::Bounds {
            location: "method",
            ..
        })
    ));
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert!(store.workflow_receipt("alice", "bind")?.is_none());
    bind.input_bindings = vec![
        non_text("other"),
        WorkflowInputBinding {
            name: "later".into(),
            value: TaskInputValue::text_file("sample.txt".into(), "input".into())?,
        },
    ];
    store.commit_workflow(bind)?;
    let mut edit = commit("brief", 4, Some("redirect"))?;
    edit.snapshot.activity.task_count = 2;
    for (id, mut task) in std::mem::take(&mut launch.task_rows) {
        *task.get_mut("version").ok_or("version")? = 2.into();
        *task.get_mut("previous_definitions").ok_or("definitions")? =
            json!([task.get("definition")]);
        *task
            .pointer_mut("/definition/inputs/case/name")
            .ok_or("parameter")? = "other".into();
        edit.task_rows.insert(id, task);
    }
    assert!(store.commit_workflow(edit.clone()).is_err());
    for task in edit.task_rows.values_mut() {
        *task
            .pointer_mut("/definition/inputs/case/name")
            .ok_or("parameter")? = "new-source".into();
    }
    edit.input_bindings.push(non_text("later"));
    store.commit_workflow(edit)?;
    drop(store);
    let store = open()?;
    let mut invalid = commit("brief", 5, Some("wrong"))?;
    invalid.snapshot.activity.task_count = 2;
    invalid.input_bindings.push(non_text("new-source"));
    assert!(store.commit_workflow(invalid).is_err());
    assert_eq!(
        store.workflow_inputs(&workflow, 4)?.get("later"),
        Some(&non_text("later").value)
    );
    assert_eq!(review_origin(&store)?, launch.method_activation);
    Ok(())
}

#[test]
fn queued_prerequisites_park_until_the_last_consumer_releases_them() -> TestResult {
    let db = tempfile::tempdir()?;
    let open = || RedbStore::open_with_config(retention::aged(db.path()));
    let store = open()?;
    store.commit_workflow(retention::create([retention::stopped("evidence", &[])])?)?;
    save(&store, "clock", 1)?;
    save(&store, "compare", 1)?;
    let mut use_entry = selection(&store, "first")?;
    use_entry
        .prerequisites
        .insert(TaskId::new("evidence")?, DependencyPredicate::Settled);
    queue(&store, use_entry.clone())?;
    use_entry.id = "second".into();
    queue(&store, use_entry.clone())?;
    assert!(store.collect_due_workflow_task(&[], retention::unexpected)?);
    assert!(store.next_workflow_expiry()?.is_none());
    drop(store);
    let store = open()?;
    store.mutate_method(
        4,
        operation("withdraw", "first", 1, Some(1))?,
        MethodMutation::Withdraw("first".into()),
    )?;
    assert!(store.next_workflow_expiry()?.is_none());
    let mut replacement = use_entry.clone();
    replacement.version = 2;
    replacement.prerequisites.clear();
    queue(&store, replacement)?;
    assert!(store.next_workflow_expiry()?.is_some());
    assert!(store.collect_due_workflow_task(&[], retention::project)?);
    assert_eq!(
        store
            .workflow(&use_entry.workflow)?
            .ok_or("workflow")?
            .activity
            .expired_tasks,
        1
    );
    use_entry.version = 3;
    assert!(
        store
            .mutate_method(
                6,
                operation("stale", "second", 3, Some(2))?,
                MethodMutation::Queue(use_entry)
            )
            .is_err()
    );
    assert_eq!(store.method_catalog()?.revision, 6);
    Ok(())
}

#[test]
fn collection_releases_the_shared_snapshot_only_after_its_final_task_but_replay_survives()
-> TestResult {
    let db = tempfile::tempdir()?;
    let open = || RedbStore::open_with_config(retention::aged(db.path()));
    let store = open()?;
    prepare(&store)?;
    let request = activation(&store)?;
    let workflow = request.snapshot.workflow.clone();
    let first = TaskId::new("local:review")?;
    let second = TaskId::new("local:nested:read")?;
    let WorkflowCommitOutcome::Applied(Some(receipt)) = store.commit_workflow(request.clone())?
    else {
        return Err("no receipt".into());
    };
    let mut settlement = commit("brief", 3, None)?;
    settlement.snapshot.activity.task_count = 2;
    settlement.snapshot.document = json!({"generation":3,"admitted_tasks":2});
    settlement.snapshot.work_index =
        Some(json!([{"settled":{"count":2,"closed_roots":2,"closed_failures":0}}]));
    for (task, record) in &request.task_rows {
        let mut row = record.clone();
        *row.get_mut("state").ok_or("state")? = "stopped".into();
        *row.get_mut("ended_at").ok_or("end")? = 10.into();
        settlement.task_rows.insert(task.clone(), row);
        settlement.lineage_changes.insert(task.clone(), Some(0));
    }
    store.commit_workflow(settlement)?;
    assert!(store.collect_workflow_task(&workflow, 3, &first, retention::project)?);
    drop(store);
    let store = open()?;
    assert!(store.method_origin(&workflow, &first)?.is_none());
    assert_eq!(
        store.method_origin(&workflow, &second)?,
        request.method_activation
    );
    assert!(store.collect_workflow_task(&workflow, 4, &second, retention::project)?);
    drop(store);
    let store = open()?;
    assert!(store.method_origin(&workflow, &second)?.is_none());
    assert_eq!(
        store.commit_workflow(request)?,
        WorkflowCommitOutcome::Replay(receipt)
    );
    assert_eq!(
        store
            .workflow(&workflow)?
            .ok_or("workflow")?
            .activity
            .expired_tasks,
        2
    );
    let entry = selection(&store, "use")?;
    assert!(
        store
            .mutate_method(
                4,
                operation("requeue", "use", 1, Some(5))?,
                MethodMutation::Queue(entry)
            )
            .is_err()
    );
    Ok(())
}

#[test]
fn competing_nested_edit_and_activation_publish_one_consistent_generation() -> TestResult {
    let db = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(db.path()))?;
    prepare(&store)?;
    let launch = activation(&store)?;
    let update = operation("revise", "clock", 2, None)?;
    let revised = source("clock", 2)?;
    let start = std::sync::Barrier::new(2);
    let (activated, edited) = std::thread::scope(|scope| {
        let attempt = scope.spawn(|| {
            start.wait();
            store.commit_workflow(launch)
        });
        start.wait();
        let change = store.mutate_method(3, update.clone(), MethodMutation::Save(revised.clone()));
        (attempt.join(), change)
    });
    let generation = match (activated.map_err(|_| "activation worker failed")?, edited) {
        (Ok(WorkflowCommitOutcome::Applied(Some(_))), Err(PersistenceError::MethodConflict)) => {
            store.mutate_method(4, update, MethodMutation::Save(revised))?;
            1
        }
        (Err(PersistenceError::MethodConflict), Ok(_)) => {
            store.commit_workflow(activation(&store)?)?;
            2
        }
        other => {
            return Err(format!("overlapping writes must publish one selection: {other:?}").into());
        }
    };
    drop(store);
    let store = RedbStore::open_with_config(config(db.path()))?;
    assert_eq!(
        review_origin(&store)?
            .ok_or("activation")?
            .sources
            .get("clock"),
        Some(&source("clock", generation)?)
    );
    assert_eq!(
        store.method_catalog()?.templates.get("clock"),
        Some(&source("clock", 2)?)
    );
    Ok(())
}

#[test]
fn catalog_and_queue_slots_are_bounded_with_replay_at_capacity() -> TestResult {
    let db = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(db.path()))?;
    prepare(&store)?;
    for index in 2..MAX_METHODS {
        save(&store, &format!("extra:{index}"), 1)?;
    }
    let full = store.method_catalog()?;
    assert_eq!(full.templates.len(), MAX_METHODS);
    assert!(matches!(
        store.mutate_method(
            full.revision,
            operation("full", "extra", 1, None)?,
            MethodMutation::Save(source("extra", 1)?)
        ),
        Err(PersistenceError::Storage {
            class: StorageFailureClass::ResourceExhausted,
            ..
        })
    ));
    let mut use_entry = selection(&store, "extra-use")?;
    for index in 1..MAX_METHOD_USES {
        use_entry.id = format!("extra-use:{index}");
        queue(&store, use_entry.clone())?;
    }
    let full = store.method_catalog()?;
    assert_eq!(full.queued.len(), MAX_METHOD_USES);
    use_entry.id = "too-many".into();
    assert!(matches!(
        store.mutate_method(
            full.revision,
            operation("more", "too-many", 1, Some(1))?,
            MethodMutation::Queue(use_entry)
        ),
        Err(PersistenceError::Storage {
            class: StorageFailureClass::ResourceExhausted,
            ..
        })
    ));
    drop(store);
    let store = RedbStore::open_with_config(config(db.path()))?;
    let replay = save(&store, "clock", 1)?;
    assert_eq!(replay.generation, 1);
    assert_eq!(store.method_catalog()?, full);
    assert!(store.method_operation(&replay.actor, "full")?.is_none());
    Ok(())
}

#[test]
fn queue_bytes_can_fill_before_slots_without_losing_an_earlier_use() -> TestResult {
    let db = tempfile::tempdir()?;
    let open = || RedbStore::open_with_config(config(db.path()));
    let store = open()?;
    prepare(&store)?;
    let mut entry = selection(&store, "use")?;
    entry.bindings.insert(
        "fixture".into(),
        TaskInputBinding::Inline {
            value: TaskInputValue::Text {
                text: "x".repeat(milkdrift_blueprint::MAX_TASK_TEXT_BYTES),
            },
        },
    );
    for index in 1..MAX_METHOD_USES {
        entry.id = format!("large:{index}");
        let before = store.method_catalog()?;
        let request = operation(&entry.id, &entry.id, 1, Some(1))?;
        match store.mutate_method(
            before.revision,
            request.clone(),
            MethodMutation::Queue(entry.clone()),
        ) {
            Ok(_) => continue,
            Err(PersistenceError::Storage {
                class: StorageFailureClass::ResourceExhausted,
                ..
            }) => {
                assert!(index > 1);
                drop(store);
                let store = open()?;
                assert_eq!(store.method_catalog()?, before);
                assert!(
                    store
                        .method_operation(&request.actor, &request.key)?
                        .is_none()
                );
                assert_eq!(queue(&store, selection(&store, "use")?)?.generation, 1);
                return Ok(());
            }
            Err(other) => return Err(other.into()),
        }
    }
    Err("queue exceeded the encoded byte allowance".into())
}

#[test]
fn a_missing_origin_source_or_exact_operation_refuses_reopen() -> TestResult {
    for (table, key) in [
        ("milkdrift.v1.methods.origins", "5:brieflocal:review"),
        ("milkdrift.v1.methods.activations", "use"),
        ("milkdrift.v1.methods.operations", "6:editorsave:clock:1"),
        ("milkdrift.v1.methods.catalog", "history"),
    ] {
        let db = tempfile::tempdir()?;
        let store = RedbStore::open_with_config(config(db.path()))?;
        prepare(&store)?;
        store.commit_workflow(activation(&store)?)?;
        drop(store);
        let db_file = redb::Database::open(db.path().join("milkdrift.redb"))?;
        let write = db_file.begin_write()?;
        assert!(
            write
                .open_table(redb::TableDefinition::<&str, &[u8]>::new(table))?
                .remove(key)?
                .is_some()
        );
        write.commit()?;
        drop(db_file);
        assert!(matches!(
            RedbStore::open_with_config(config(db.path())),
            Err(PersistenceError::Storage {
                class: StorageFailureClass::Corruption,
                ..
            })
        ));
    }
    Ok(())
}
