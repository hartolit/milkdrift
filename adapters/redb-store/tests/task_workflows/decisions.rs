use super::{check_charges, commit, config, failures};
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_persistence::{
    PersistenceError,
    WorkflowAdmissionSelection::{One, Page},
    WorkflowCommit, WorkflowCommitOutcome, WorkflowReader, WorkflowStorageLimits, WorkflowStore,
};
use milkdrift_redb_store::RedbStore;
use redb::{Database, ReadableTable, TableDefinition};
use serde_json::{Value, json};
use std::path::Path;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
type Table = TableDefinition<'static, &'static str, &'static [u8]>;
const DECISIONS: Table = Table::new("milkdrift.v2.tasks.decisions");
const ADMISSIONS: Table = Table::new("milkdrift.v2.tasks.admissions");
const ACCEPT: &str = "model:actions:brief:source";
const REPAIR: &str = "model:repair:brief:review";

fn explanation(enrolled: u64, generation: u64) -> Value {
    let action = if enrolled == generation {
        "enroll"
    } else {
        "redirect"
    };
    json!({"generation":generation, "actor":"alice", "action":action,
           "reason":format!("Investigate sample {generation}"), "superseded":{}})
}

pub(super) fn steering(enrolled: u64, generation: u64) -> Value {
    let changes = (generation.saturating_sub(7).max(enrolled)..=generation)
        .map(|current| explanation(enrolled, current))
        .collect::<Vec<_>>();
    json!({
        "version":generation,"survivors":{}, "changes":changes,
        "operations":[{"capability":"review","operation":"model.generate","generation":3,
                       "allow_tools":false,"allow_writes":false}],
        "checks":[], "approvals":{}, "objective":format!("Inspect sample {generation}"),
        "reason":"Check recorded observations", "carried":[], "bindings":[], "protected":[],
        "stopped":false, "dissent":null
    })
}

fn direction_change(generation: u64) -> TestResult<WorkflowCommit> {
    let mut request = commit("brief", generation, Some(&format!("edit-{generation}")))?;
    let recent: Vec<_> = (generation.saturating_sub(7).max(1)..=generation)
        .map(|sequence| json!({"actor":"alice","key":format!("edit-{sequence}"),"generation":sequence}))
        .collect();
    request.snapshot.document = json!({
        "schema_version":8, "recent_acceptances":recent
    });
    if generation >= 2 {
        request
            .snapshot
            .document
            .as_object_mut()
            .ok_or("workflow")?
            .insert("steering".into(), steering(2, generation));
    }
    request.snapshot.work_index = Some(json!({}));
    request.snapshot.load = Some(Default::default());
    Ok(request)
}

fn assessment(generation: u64) -> TestResult<WorkflowCommit> {
    let launch = generation.is_multiple_of(2);
    let mut request = direction_change(generation)?;
    request.snapshot.document = direction_change(1)?.snapshot.document;
    let mut entries = Vec::new();
    for completed in (3..=generation)
        .rev()
        .filter(|n| !n.is_multiple_of(2))
        .take(8)
    {
        entries.push(json!({
            "generation":completed, "source":format!("review-{completed}"),
            "disposition":"unavailable","tasks":[], "reason":format!("failure at {completed}")
        }));
    }
    let source = launch.then(|| format!("review-{}", generation + 1));
    let fields = request
        .snapshot
        .document
        .as_object_mut()
        .ok_or("workflow")?;
    fields.insert("steering".into(), steering(1, 1));
    fields.insert("feedback_basis".into(), 1.into());
    fields.insert("assessment".into(),json!({
        "objective":{
            "reviewer":"review","enabled":true,"sources":["evidence"],"grant":{"id":"grant"},
            "source":source,"observed":{"evidence":{"version":1}},"round_limit":10,"stall_limit":2,
            "decisions":entries, "epoch":generation
        }
    }));
    request.snapshot.activity.task_count = u32::try_from(1 + generation / 2)?;
    if generation == 1 {
        request
            .task_rows
            .insert(TaskId::new("evidence")?, json!({"id":"evidence"}));
    } else if let Some(task) = source {
        request
            .task_rows
            .insert(TaskId::new(&task)?, json!({"id":task}));
    } else {
        request.command = None;
    }
    Ok(request)
}

#[test]
fn automatic_review_records_only_new_decisions_and_keeps_old_receipts_across_restart() -> TestResult
{
    let root = tempfile::tempdir()?;
    let open = || RedbStore::open_with_config(config(root.path()));
    let store = open()?;
    for generation in 1..=19 {
        store.commit_workflow(assessment(generation)?)?;
    }
    let usage = store.workflow_storage_usage()?;
    let receipt = store
        .workflow_receipt("alice", "edit-2")?
        .ok_or("lost launch")?;
    drop(store);
    check_charges(root.path(), usage)?;
    {
        let db = Database::open(root.path().join("milkdrift.redb"))?;
        let table = db.begin_read()?.open_table(DECISIONS)?;
        for generation in 2u64..=19 {
            let key = format!("5:brief:{generation:020}:");
            let bytes = table.get(key.as_str())?.ok_or("lost decision")?;
            let saved: Value = serde_json::from_slice(bytes.value())?;
            let controls = saved
                .pointer("/payload/change/controls")
                .ok_or("control delta")?;
            assert_eq!(
                controls
                    .get("assessment")
                    .and_then(Value::as_str)
                    .map(str::len),
                Some(64)
            );
            assert!(controls.get("assessment_policy").is_none());
            if generation.is_multiple_of(2) {
                assert!(controls.get("review:objective").is_none());
            } else {
                assert_eq!(saved.pointer("/payload/receipt"), Some(&Value::Null));
                assert_eq!(
                    controls.pointer("/review:objective/reason"),
                    Some(&json!(format!("failure at {generation}")))
                );
            }
        }
    }
    let store = open()?;
    assert!(failures(&store)?.is_empty());
    let saved = store
        .workflow(&WorkflowId::new("brief")?)?
        .ok_or("workflow")?;
    assert_eq!(saved.document, assessment(19)?.snapshot.document);
    assert_eq!(
        saved
            .document
            .pointer("/assessment/objective/decisions/7/generation"),
        Some(&json!(5))
    );
    assert_eq!(
        store.commit_workflow(assessment(2)?)?,
        WorkflowCommitOutcome::Replay(receipt)
    );
    assert_eq!(store.workflow_storage_usage()?, usage);
    Ok(())
}

#[test]
fn assessment_refuses_an_unapproved_policy_invalid_source_and_an_edited_earlier_reason()
-> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    for generation in 1..=4 {
        store.commit_workflow(assessment(generation)?)?;
    }
    let usage = store.workflow_storage_usage()?;
    for (field, bad) in [
        ("/assessment", Value::Null),
        ("/assessment/objective/grant", json!({"id":"replacement"})),
        ("/assessment/objective/enabled", json!(false)),
        ("/assessment/objective/reviewer", json!("different")),
        ("/assessment/objective/observed", json!({"absent":{}})),
        ("/assessment/objective/decisions/0/generation", json!(4)),
        (
            "/assessment/objective/decisions/0/disposition",
            json!("keep"),
        ),
        (
            "/assessment/objective/decisions/0/source",
            json!("review-3"),
        ),
        (
            "/assessment/objective/decisions/0/tasks",
            json!(["invented"]),
        ),
        (
            "/assessment/objective/decisions/1/reason",
            json!("rewritten"),
        ),
        ("/feedback_basis", json!(5)),
    ] {
        let mut bad_review = assessment(5)?;
        *bad_review
            .snapshot
            .document
            .pointer_mut(field)
            .ok_or("field")? = bad;
        assert!(store.commit_workflow(bad_review).is_err(), "{field}");
    }
    for (path, field, value) in [
        (
            "",
            "detached_reviews",
            json!({"incomplete":false,"balances":{("a".repeat(64)):[1, 1]}}),
        ),
        (
            "/assessment/objective",
            "requirement",
            json!("a".repeat(64)),
        ),
        (
            "/assessment/objective",
            "retired_requirement",
            json!("a".repeat(64)),
        ),
    ] {
        let mut bad_review = assessment(5)?;
        bad_review
            .snapshot
            .document
            .pointer_mut(path)
            .and_then(Value::as_object_mut)
            .ok_or("policy")?
            .insert(field.into(), value);
        assert!(store.commit_workflow(bad_review).is_err(), "{field}");
    }
    assert_eq!(store.workflow_storage_usage()?, usage);
    store.commit_workflow(assessment(5)?)?;
    let mut launch = assessment(6)?;
    *launch
        .snapshot
        .document
        .get_mut("feedback_basis")
        .ok_or("basis")? = 4.into();
    assert!(store.commit_workflow(launch).is_err());
    let mut launch = assessment(6)?;
    launch.command = None;
    assert!(store.commit_workflow(launch).is_err());
    assert!(failures(&store)?.is_empty());
    Ok(())
}

#[test]
fn enrollment_can_remember_an_open_attempt_once_and_manual_entry_needs_no_plan() -> TestResult {
    let root = tempfile::tempdir()?;
    let open = || RedbStore::open_with_config(config(root.path()));
    let store = open()?;
    let mut first = direction_change(1)?;
    super::producer(&mut first, "first", 64)?;
    first.snapshot.load = Some(super::active::occupied(1));
    let open_outputs = first.snapshot.open_outputs.clone();
    store.commit_workflow(first)?;
    let change = |generation, entered: Value| -> TestResult<WorkflowCommit> {
        let mut edit = direction_change(generation)?;
        edit.snapshot.activity.task_count = 1;
        edit.snapshot.load = Some(super::active::occupied(1));
        edit.snapshot.open_outputs = open_outputs.clone();
        edit.snapshot.entered_invocations = open_outputs.keys().cloned().collect();
        edit.snapshot
            .document
            .as_object_mut()
            .ok_or("workflow")?
            .insert(
                "operations".into(),
                json!({"entered":entered,"reserved":{},"truncated":false}),
            );
        Ok(edit)
    };
    let attempt = json!({"configuration":"a".repeat(64),"evidence":"empty"});
    let manual = json!({"configuration":"b".repeat(64),"evidence":{"selected":"c".repeat(64)}});
    let usage = store.workflow_storage_usage()?;
    for bad in [
        json!([attempt, manual]),
        json!([{"configuration":"d".repeat(64),"evidence":{"selected":"wrong"}}]),
        json!([{"configuration":"d".repeat(64),"evidence":{"pending":{
            "task":"task-first","version":1,"required":true,"may_include_settlement":false
        }}}]),
        json!(["e".repeat(64)]),
    ] {
        assert!(store.commit_workflow(change(2, bad)?).is_err());
    }
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert!(store.workflow_receipt("alice", "edit-2")?.is_none());
    store.commit_workflow(change(2, json!([attempt]))?)?;
    let usage = store.workflow_storage_usage()?;
    let mut edit = change(3, json!([attempt, manual]))?;
    assert!(store.commit_workflow(edit.clone()).is_err());
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert!(store.workflow_receipt("alice", "edit-3")?.is_none());
    super::producer(&mut edit, "manual", 64)?;
    edit.snapshot.load = Some(super::active::occupied(2));
    edit.task_rows
        .get_mut(&TaskId::new("task-manual")?)
        .and_then(Value::as_object_mut)
        .ok_or("manual entry")?
        .insert("directions".into(), json!({"1":3}));
    store.commit_workflow(edit.clone())?;
    let receipt = store
        .workflow_receipt("alice", "edit-3")?
        .ok_or("receipt")?;
    let usage = store.workflow_storage_usage()?;
    drop(store);
    let store = open()?;
    assert_eq!(
        store.commit_workflow(edit)?,
        WorkflowCommitOutcome::Replay(receipt)
    );
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert!(failures(&store)?.is_empty());
    Ok(())
}

#[test]
fn a_review_reservation_must_resolve_at_freeze_and_follow_its_entry() -> TestResult {
    let task = TaskId::new("probe")?;
    let invocation = milkdrift_capability::InvocationId::new("measurement")?;
    let selected = json!({"selected": "c".repeat(64)});
    let settlement = json!({"settlement": "d".repeat(64)});
    let operation = |evidence: &Value| json!({"configuration":"a".repeat(64),"evidence":evidence});
    for (required, outcome, resolved) in [
        (true, false, selected),
        (false, false, json!("empty")),
        (true, true, settlement.clone()),
    ] {
        let root = tempfile::tempdir()?;
        let open = || RedbStore::open_with_config(config(root.path()));
        let store = open()?;
        store.commit_workflow(direction_change(1)?)?;
        let pending = json!({"pending":{"task":task,"version":1,"required":required,
                                       "may_include_settlement":outcome}});
        let change = |generation, evidence: &Value| -> TestResult<WorkflowCommit> {
            let mut change = direction_change(generation)?;
            let snapshot = &mut change.snapshot;
            snapshot.activity.task_count = 1;
            let mut row = super::dispatch::row(
                &snapshot.workflow,
                &task,
                &invocation,
                3,
                generation == 4,
                None,
            );
            let fields = row.as_object_mut().ok_or("row")?;
            fields.insert("directions".into(), json!({"1":2}));
            if generation == 2 {
                fields.insert("state".into(), json!("queued"));
                fields.insert("frozen".into(), Value::Null);
            }
            change.task_rows.insert(task.clone(), row);
            let memory = if generation == 4 {
                snapshot.load = Some(super::active::occupied(1));
                snapshot.entered_invocations.push(invocation.clone());
                snapshot.open_outputs.insert(invocation.clone(), 64);
                json!({"truncated":false,"entered":[operation(evidence)],"reserved":{}})
            } else {
                json!({"truncated":false,"entered":[],
                    "reserved":{"probe":{"version":1,"operation":operation(evidence)}}})
            };
            snapshot
                .document
                .as_object_mut()
                .ok_or("workflow")?
                .insert("operations".into(), memory);
            Ok(change)
        };
        let usage = store.workflow_storage_usage()?;
        for (field, value) in [
            ("/pending/task", json!("other")),
            ("/pending", json!(["probe", 1, required, outcome])),
            ("/pending/version", json!(2)),
            ("/pending/required", json!(0)),
            ("/pending/may_include_settlement", Value::Null),
        ] {
            let mut wrong = pending.clone();
            *wrong.pointer_mut(field).ok_or("pending reader")? = value;
            assert!(
                store.commit_workflow(change(2, &wrong)?).is_err(),
                "{field}"
            );
        }
        assert_eq!(store.workflow_storage_usage()?, usage);
        store.commit_workflow(change(2, &pending)?)?;
        let usage = store.workflow_storage_usage()?;
        let mut invalid = vec![pending.clone(), json!({"selected": "incomplete"})];
        if required {
            invalid.push(json!("empty"));
        }
        if !outcome {
            invalid.push(settlement.clone());
        }
        for wrong in invalid {
            assert!(
                store.commit_workflow(change(3, &wrong)?).is_err(),
                "{wrong}"
            );
        }
        assert_eq!(store.workflow_storage_usage()?, usage);
        store.commit_workflow(change(3, &resolved)?)?;
        drop(store);
        let store = open()?;
        let usage = store.workflow_storage_usage()?;
        let mut missing = change(4, &resolved)?;
        *missing
            .snapshot
            .document
            .pointer_mut("/operations/entered")
            .ok_or("entries")? = json!([]);
        assert!(store.commit_workflow(missing).is_err());
        let other = json!({"selected":"e".repeat(64)});
        assert!(store.commit_workflow(change(4, &other)?).is_err());
        assert_eq!(store.workflow_storage_usage()?, usage);
        store.commit_workflow(change(4, &resolved)?)?;
        drop(store);
        assert!(failures(&open()?)?.is_empty());
    }
    Ok(())
}

#[test]
fn releasing_a_review_reservation_requires_the_corresponding_task_change() -> TestResult {
    let root = tempfile::tempdir()?;
    let open = || RedbStore::open_with_config(config(root.path()));
    let store = open()?;
    store.commit_workflow(direction_change(1)?)?;
    let id = TaskId::new("probe")?;
    let mut reserve = direction_change(2)?;
    let row = json!({
        "id":"probe","version":1,"directions":{"1":2},"state":"queued",
        "definition":{"title":"probe"},"previous_definitions":[],
        "frozen":null,"result":null,"removed":false
    });
    reserve.snapshot.activity.task_count = 1;
    reserve.task_rows.insert(id.clone(), row.clone());
    let operation = json!({"configuration":"a".repeat(64),"evidence":"empty"});
    reserve
        .snapshot
        .document
        .as_object_mut()
        .ok_or("workflow")?
        .insert(
            "operations".into(),
            json!({"truncated":false, "entered":[],
            "reserved":{"probe":{"version":1, "operation":operation}}}),
        );
    let usage = store.workflow_storage_usage()?;
    let mut forged = reserve.clone();
    forged
        .task_rows
        .get_mut(&id)
        .and_then(Value::as_object_mut)
        .ok_or("probe")?
        .insert("inherited_direction".into(), json!([1, 2]));
    assert!(store.commit_workflow(forged).is_err());
    for (path, value) in [
        (
            "/operations",
            json!([[], {"probe":{"version":1,"operation":operation}}, false]),
        ),
        ("/operations/reserved/probe", json!([1, operation])),
        (
            "/operations/reserved/probe/operation",
            json!(["a".repeat(64), "empty"]),
        ),
        (
            "/operations/reserved/probe/operation/evidence",
            json!({"empty":null}),
        ),
        ("/operations/reserved/probe/version", json!(2)),
        (
            "/operations/reserved/probe/operation/configuration",
            json!("A".repeat(64)),
        ),
        (
            "/operations/reserved/probe/operation/evidence",
            json!({"selected":"wrong"}),
        ),
        (
            "/operations/reserved/probe/operation/evidence",
            json!({"unexpected":"b".repeat(64)}),
        ),
        (
            "/operations/reserved/probe/operation",
            json!({"configuration":"a".repeat(64),"evidence":"empty","other":null}),
        ),
        ("/operations/entered", json!([operation])),
        (
            "/operations/reserved",
            json!({"missing":{"version":1,"operation":operation}}),
        ),
        (
            "/operations/entered",
            json!(vec![
                &operation;
                milkdrift_persistence::review::MAX_WORKFLOW_OPERATIONS
            ]),
        ),
    ] {
        let mut invalid = reserve.clone();
        *invalid.snapshot.document.pointer_mut(path).ok_or("field")? = value;
        assert!(store.commit_workflow(invalid).is_err(), "{path}");
    }
    assert_eq!(store.workflow_storage_usage()?, usage);
    let mut rewritten = direction_change(3)?;
    rewritten.snapshot.activity.task_count = 1;
    let reservations = reserve
        .snapshot
        .document
        .get("operations")
        .ok_or("operations")?
        .clone();
    rewritten
        .snapshot
        .document
        .as_object_mut()
        .ok_or("workflow")?
        .insert("operations".into(), reservations.clone());
    store.commit_workflow(reserve)?;
    let usage = store.workflow_storage_usage()?;
    for (field, replacement) in [
        ("configuration", json!("b".repeat(64))),
        ("evidence", json!({"selected": "c".repeat(64)})),
    ] {
        let mut edit = rewritten.clone();
        *edit
            .snapshot
            .document
            .pointer_mut(&format!("/operations/reserved/probe/operation/{field}"))
            .ok_or("reservation field")? = replacement;
        assert!(store.commit_workflow(edit.clone()).is_err());
        edit.task_rows.insert(id.clone(), row.clone());
        assert!(store.commit_workflow(edit).is_err(), "{field}");
    }
    assert_eq!(store.workflow_storage_usage()?, usage);
    drop(store);
    let store = open()?;
    assert!(failures(&store)?.is_empty());
    assert_eq!(
        store
            .workflow(&WorkflowId::new("brief")?)?
            .ok_or("lost workflow")?
            .document
            .get("operations"),
        Some(&reservations)
    );
    let mut release = direction_change(3)?;
    release.snapshot.activity.task_count = 1;
    assert!(store.commit_workflow(release.clone()).is_err());
    release.task_rows.insert(id.clone(), row);
    assert!(store.commit_workflow(release.clone()).is_err());
    let revised = json!({
        "id":"probe","version":2,"directions":{"1":2},"state":"queued",
        "definition":{"title":"different"},"previous_definitions":[{"title":"probe"}],
        "frozen":null,"result":null,"removed":false
    });
    release.task_rows.insert(id.clone(), revised);
    assert!(store.commit_workflow(release.clone()).is_err());
    assert_eq!(store.workflow_storage_usage()?, usage);
    release
        .task_rows
        .get_mut(&id)
        .and_then(|task| task.get_mut("directions"))
        .and_then(Value::as_object_mut)
        .ok_or("proofs")?
        .insert("2".into(), json!(3));
    store.commit_workflow(release)?;
    let usage = store.workflow_storage_usage()?;
    drop(store);
    check_charges(root.path(), usage)?;
    let store = open()?;
    assert!(failures(&store)?.is_empty());
    assert!(
        store
            .workflow(&WorkflowId::new("brief")?)?
            .ok_or("workflow")?
            .document
            .get("operations")
            .is_none()
    );
    Ok(())
}

#[test]
fn accepted_review_explanations_keep_the_original_publication_after_admission_is_archived()
-> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    store.commit_workflow(assessment(1)?)?;
    let mut launch = assessment(2)?;
    launch
        .snapshot
        .document
        .as_object_mut()
        .ok_or("workflow")?
        .insert(
            "admissions".into(),
            json!({"review-3":proposal(2,"pending")}),
        );
    store.commit_workflow(launch)?;
    let usage = store.workflow_storage_usage()?;
    let mut review = assessment(3)?;
    review.command = direction_change(3)?.command;
    review.command.as_mut().ok_or("receipt")?.result =
        json!({"workflow_id":"brief","generation":3,"aliases":{}});
    let mut acceptance = proposal(2, "pending");
    *acceptance.get_mut("status").ok_or("status")? = "accepted".into();
    *acceptance.get_mut("receipt_key").ok_or("key")? = "edit-3".into();
    review
        .snapshot
        .document
        .as_object_mut()
        .ok_or("workflow")?
        .insert("admissions".into(), json!({"review-3":acceptance}));
    let path = "/assessment/objective/decisions/0";
    *review
        .snapshot
        .document
        .pointer_mut(path)
        .ok_or("review")?
        .get_mut("disposition")
        .ok_or("disposition")? = "keep".into();
    assert!(store.commit_workflow(review.clone()).is_err());
    review
        .snapshot
        .document
        .pointer_mut(path)
        .and_then(Value::as_object_mut)
        .ok_or("review")?
        .insert("response_artifact".into(), "another-publication".into());
    assert!(store.commit_workflow(review.clone()).is_err());
    assert_eq!(store.workflow_storage_usage()?, usage);
    *review
        .snapshot
        .document
        .pointer_mut("/assessment/objective/decisions/0/response_artifact")
        .ok_or("publication")? = "reply-2".into();
    store.commit_workflow(review.clone())?;
    drop(store);
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert!(failures(&store)?.is_empty());
    let saved = store
        .workflow(&review.snapshot.workflow)?
        .ok_or("workflow")?;
    assert_eq!(saved.document.get("admissions"), Some(&json!({})));
    assert_eq!(
        saved.document.pointer(path),
        review.snapshot.document.pointer(path)
    );
    assert_eq!(
        store.workflow_admissions(&saved.workflow, 3, One(&TaskId::new("review-3")?))?,
        [(TaskId::new("review-3")?, acceptance)].into()
    );
    Ok(())
}

#[test]
fn a_manual_workflow_starts_its_recent_list_without_rewriting_past_decisions() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut old = direction_change(1)?;
    old.snapshot.document = json!({"schema_version":7, "pause":{"question":"Continue?"}});
    store.commit_workflow(old.clone())?;
    let original = store
        .workflow_receipt("alice", "edit-1")?
        .ok_or("lost old receipt")?;
    let mut progress = direction_change(2)?;
    progress.snapshot.document = old.snapshot.document.clone();
    progress.command = None;
    store.commit_workflow(progress)?;
    let mut manual = direction_change(3)?;
    let third = json!({"actor":"alice","key":"edit-3","generation":3});
    manual.snapshot.document = json!({
        "schema_version":8, "pause":null, "recent_acceptances":[third]
    });
    store.commit_workflow(manual)?;
    let mut enrolled = direction_change(4)?;
    enrolled.snapshot.document = json!({
        "schema_version":8, "pause":null, "steering":steering(4,4),
        "recent_acceptances":[third, {"actor":"alice","key":"edit-4","generation":4}]
    });
    store.commit_workflow(enrolled.clone())?;
    let usage = store.workflow_storage_usage()?;
    drop(store);
    check_charges(root.path(), usage)?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert!(failures(&store)?.is_empty());
    assert_eq!(
        store
            .workflow(&old.snapshot.workflow)?
            .ok_or("missing workflow")?
            .document,
        enrolled.snapshot.document
    );
    assert_eq!(
        store.commit_workflow(old)?,
        WorkflowCommitOutcome::Replay(original)
    );
    Ok(())
}

#[test]
fn steering_decisions_survive_restart_and_recent_eviction_keeps_exact_receipts() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    for generation in 1..=10 {
        store.commit_workflow(direction_change(generation)?)?;
    }
    let original = store
        .workflow_receipt("alice", "edit-1")?
        .ok_or("lost first edit")?;
    let mut progress = direction_change(11)?;
    progress.command = None;
    progress.snapshot.document = direction_change(10)?.snapshot.document;
    store.commit_workflow(progress.clone())?;
    let usage = store.workflow_storage_usage()?;
    drop(store);
    check_charges(root.path(), usage)?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert!(failures(&store)?.is_empty());
    let saved = store
        .workflow(&progress.snapshot.workflow)?
        .ok_or("missing workflow")?;
    assert_eq!(saved.document, progress.snapshot.document);
    assert_eq!(
        saved.document.pointer("/recent_acceptances/0/generation"),
        Some(&json!(3))
    );
    assert_eq!(
        store.commit_workflow(direction_change(1)?)?,
        WorkflowCommitOutcome::Replay(original)
    );
    let mut conflict = direction_change(1)?;
    conflict
        .command
        .as_mut()
        .ok_or("first command")?
        .canonical_request = b"{}".to_vec();
    assert!(matches!(
        store.commit_workflow(conflict),
        Err(PersistenceError::WorkflowIdempotencyConflict { .. })
    ));
    assert_eq!(store.workflow_storage_usage()?, usage);
    drop(store);
    let db = Database::open(root.path().join("milkdrift.redb"))?;
    {
        let table = db.begin_read()?.open_table(DECISIONS)?;
        for generation in 2u64..=10 {
            let key = format!("5:brief:{generation:020}:");
            let bytes = table.get(key.as_str())?.ok_or("lost decision")?;
            let saved: Value = serde_json::from_slice(bytes.value())?;
            let controls = saved
                .pointer("/payload/change/controls")
                .ok_or("controls")?;
            if generation == 2 {
                assert_eq!(controls.get("steering"), Some(&steering(2, 2)));
                assert!(controls.get("steering_edit").is_none());
            } else {
                assert!(controls.get("steering").is_none());
                assert_eq!(
                    controls.get("steering_edit"),
                    Some(&json!({
                        "version":generation, "changes":explanation(2,generation),
                        "objective":format!("Inspect sample {generation}")
                    }))
                );
            }
        }
    }
    let write = db.begin_write()?;
    // The first decision remains essential even after it leaves the recent window.
    assert!(
        write
            .open_table(DECISIONS)?
            .remove("5:brief:00000000000000000001:")?
            .is_some()
    );
    write.commit()?;
    drop(db);
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert!(!failures(&store)?.is_empty());
    Ok(())
}

#[test]
fn direct_changes_bind_each_recent_acceptance_to_its_actor_generation_and_key() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let first = direction_change(1)?;
    store.commit_workflow(first.clone())?;
    let usage = store.workflow_storage_usage()?;
    for (field, bad) in [
        ("/schema_version", json!(7)),
        ("/steering", Value::Null),
        ("/recent_acceptances", json!([])),
        ("/recent_acceptances/0/key", json!("rewrite")),
        ("/recent_acceptances/1/actor", json!("bob")),
        ("/recent_acceptances/1/generation", json!(1)),
        ("/recent_acceptances/1/key", json!("edit-1")),
    ] {
        let mut request = direction_change(2)?;
        *request
            .snapshot
            .document
            .pointer_mut(field)
            .ok_or("missing control field")? = bad;
        assert!(store.commit_workflow(request).is_err(), "{field}");
    }
    let mut unapproved = direction_change(2)?;
    unapproved.command = None;
    assert!(store.commit_workflow(unapproved.clone()).is_err());
    *unapproved
        .snapshot
        .document
        .get_mut("recent_acceptances")
        .ok_or("missing window")? = first
        .snapshot
        .document
        .get("recent_acceptances")
        .ok_or("first edit")?
        .clone();
    assert!(store.commit_workflow(unapproved).is_err());
    let mut removed = direction_change(2)?;
    removed.snapshot.document = json!({"schema_version":7});
    assert!(store.commit_workflow(removed).is_err());
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert!(store.workflow_receipt("alice", "edit-2")?.is_none());
    store.commit_workflow(direction_change(2)?)?;
    assert!(failures(&store)?.is_empty());
    Ok(())
}

fn proposal(start: u64, status: &str) -> Value {
    let (receipt, aliases) = match status {
        "accepted" => (Some(ACCEPT), json!({"check":"review", "write":"notes"})),
        "repaired" => (Some(REPAIR), json!({"feedback":"retry"})),
        _ => (None, json!({})),
    };
    let rejected = matches!(status, "rejected" | "repaired");
    json!({
        "status":status, "expected_generation":start,
        "response":{"identity":format!("reply-{start}"),"digest":"a".repeat(64),
            "media_type":"application/json","size_bytes":128},
        "reason":rejected.then_some("missing input"), "repair_allowed":rejected,
        "receipt_key":receipt, "aliases":aliases
    })
}

// The first planner creates a second planner. Its rejected proposal then
// creates feedback. A separate converted planner waits for individual review.
// Only fields checked at the storage boundary are needed in the task rows.
fn change(generation: u64) -> TestResult<WorkflowCommit> {
    let legacy = proposal(1, "pending");
    let admissions = match generation {
        1 => json!({"legacy":legacy,"source":proposal(1,"pending")}),
        2 => json!({"legacy":legacy,"source":proposal(1,"accepted")}),
        3 => json!({"legacy":legacy,"review":proposal(3,"pending")}),
        4 => json!({"legacy":legacy,"review":proposal(3,"rejected")}),
        5 => json!({"legacy":legacy,"review":proposal(3,"repaired")}),
        6 => json!({"legacy":proposal(1,"dismissed")}),
        _ => json!({}),
    };
    let wait = "Check measurements?";
    let edit = match generation {
        2 => Some((
            ACCEPT,
            json!([{"kind":"add","alias":"check"},{"kind":"add","alias":"write"}]),
            json!({"check":"review","write":"notes"}),
        )),
        5 => Some((
            REPAIR,
            json!([{"kind":"add","alias":"feedback"}]),
            json!({"feedback":"retry"}),
        )),
        6 => Some((
            "dismiss",
            json!([{"kind":"dismiss_admission","task":"legacy"}]),
            json!({}),
        )),
        7 => Some(("pause", json!([{"kind":"wait","question":wait}]), json!({}))),
        8 => Some((
            "resume",
            json!([{"kind":"resume","pause_generation":7}]),
            json!({}),
        )),
        _ => None,
    };
    let mut request = commit("brief", generation, edit.as_ref().map(|(key, _, _)| *key))?;
    let pause = (generation == 7).then(|| json!({"generation":7,"question":wait}));
    request.snapshot.document = json!({
        "schema_version":6, "admissions":admissions, "pause":pause,
        "wait_question":(generation == 4).then_some("missing input"),
        "model_admission_wait":(generation == 4).then_some("review"),
        "finish_when_settled":false
    });
    request.snapshot.work_index = Some(json!({}));
    request.snapshot.load = Some(Default::default());
    request.snapshot.activity.task_count = match generation {
        1 => 2,
        2..=4 => 4,
        _ => 5,
    };
    let tasks: &[&str] = match generation {
        1 => &["legacy", "source"],
        2 => &["review", "notes"],
        5 => &["retry"],
        _ => &[],
    };
    for task in tasks {
        request.task_rows.insert(
            TaskId::new(*task)?,
            json!({"id":task,"legacy_planner":*task=="legacy"}),
        );
    }
    if let Some((key, changes, aliases)) = edit {
        let command = request.command.as_mut().ok_or("missing edit")?;
        if key == "dismiss" {
            command.actor = "bob".into();
        }
        command.canonical_request = serde_json::to_vec(&json!({
            "operation":"edit_workflow","workflow":"brief",
            "batch":{"expected_generation":generation-1,"changes":changes}
        }))?;
        command.result = json!({"workflow_id":"brief","generation":generation,"aliases":aliases});
    }
    Ok(request)
}

fn seed(root: &Path, through: u64) -> TestResult<RedbStore> {
    let store = RedbStore::open_with_config(config(root))?;
    for generation in 1..=through {
        store.commit_workflow(change(generation)?)?;
    }
    Ok(store)
}

fn active(store: &RedbStore, id: &WorkflowId) -> TestResult<Value> {
    let workflow = store.workflow(id)?.ok_or("missing workflow")?;
    Ok(workflow
        .document
        .get("admissions")
        .ok_or("missing admissions")?
        .clone())
}

// Physical bytes are independent of the store's running account. Only the
// decision and admission tables in this fixture charge both key and value.
#[test]
fn rejection_cannot_be_undone_and_repair_needs_an_eligible_rejection() -> TestResult {
    for prior in ["pending", "rejected", "ineligible"] {
        let root = tempfile::tempdir()?;
        let store = seed(root.path(), 3)?;
        let mut request = change(4)?;
        let review = request
            .snapshot
            .document
            .pointer_mut("/admissions/review")
            .ok_or("review")?;
        match prior {
            "pending" => *review = proposal(3, "pending"),
            "ineligible" => *review.get_mut("repair_allowed").ok_or("eligibility")? = false.into(),
            _ => {}
        }
        store.commit_workflow(request)?;
        let usage = store.workflow_storage_usage()?;
        let mut next = change(5)?;
        if prior == "rejected" {
            *next
                .snapshot
                .document
                .pointer_mut("/admissions/review")
                .ok_or("review")? = proposal(3, "pending");
        }
        assert!(
            store.commit_workflow(next).is_err(),
            "accepted invalid change from {prior}"
        );
        assert_eq!(store.workflow_storage_usage()?, usage);
        assert!(store.workflow_receipt("alice", REPAIR)?.is_none());
    }
    Ok(())
}

#[test]
fn closed_decisions_page_by_source_and_link_both_generations_of_a_planner() -> TestResult {
    let root = tempfile::tempdir()?;
    let id = WorkflowId::new("brief")?;
    let source = TaskId::new("source")?;
    let review = TaskId::new("review")?;
    let legacy = TaskId::new("legacy")?;
    let store = seed(root.path(), 4)?;
    assert_eq!(
        active(&store, &id)?,
        json!({"legacy":proposal(1,"pending"),"review":proposal(3,"rejected")})
    );
    let first = (source.clone(), proposal(1, "accepted"));
    let second = (review.clone(), proposal(3, "repaired"));
    assert_eq!(
        store.workflow_admissions(&id, 4, One(&review))?,
        [first.clone()].into()
    );
    store.commit_workflow(change(5)?)?;
    assert_eq!(
        active(&store, &id)?,
        json!({"legacy":proposal(1,"pending")})
    );
    assert!(store.workflow_admissions(&id, 5, One(&legacy))?.is_empty());
    store.commit_workflow(change(6)?)?;
    let usage = store.workflow_storage_usage()?;
    drop(store);
    check_charges(root.path(), usage)?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert_eq!(active(&store, &id)?, json!({}));
    assert_eq!(
        store.workflow_admissions(&id, 6, One(&review))?,
        [first.clone(), second.clone()].into()
    );
    assert_eq!(
        store.workflow_admissions(&id, 6, One(&TaskId::new("retry")?))?,
        [second.clone()].into()
    );
    assert!(
        store
            .workflow_admissions(&id, 6, One(&TaskId::new("feedback")?))?
            .is_empty()
    );
    let page = |after, limit| store.workflow_admissions(&id, 6, Page { after, limit });
    assert_eq!(
        page(None, 1)?,
        [(legacy.clone(), proposal(1, "dismissed"))].into()
    );
    assert_eq!(page(Some(&legacy), 1)?, [second].into());
    assert_eq!(page(Some(&review), 200)?, [first].into());
    assert!(page(Some(&source), 1)?.is_empty());
    for limit in [0, 201] {
        assert!(matches!(
            page(None, limit),
            Err(PersistenceError::Bounds { .. })
        ));
    }
    for stale in [
        One(&review),
        Page {
            after: Some(&review),
            limit: 1,
        },
    ] {
        assert!(matches!(
            store.workflow_admissions(&id, 5, stale),
            Err(PersistenceError::WorkflowGenerationConflict { .. })
        ));
    }
    Ok(())
}

#[test]
fn incomplete_or_conflicting_decisions_leave_the_last_acceptance_intact() -> TestResult {
    let root = tempfile::tempdir()?;
    let id = WorkflowId::new("brief")?;
    let store = seed(root.path(), 1)?;
    let before = store.workflow_storage_usage()?;
    let mut missing = change(2)?;
    *missing
        .snapshot
        .document
        .get_mut("admissions")
        .ok_or("admissions")? = json!({"source":proposal(1,"accepted")});
    let mut no_receipt = change(2)?;
    no_receipt.command = None;
    let mut wrong_actor = change(2)?;
    wrong_actor.command.as_mut().ok_or("acceptance")?.actor = "bob".into();
    let mut wrong_key = change(2)?;
    wrong_key.command.as_mut().ok_or("acceptance")?.key = "other".into();
    let mut wrong_result = change(2)?;
    *wrong_result
        .command
        .as_mut()
        .ok_or("acceptance")?
        .result
        .get_mut("aliases")
        .ok_or("aliases")? = json!({});
    let mut missing_child = change(2)?;
    missing_child.task_rows.remove(&TaskId::new("notes")?);
    missing_child.snapshot.activity.task_count = 3;
    for (field, invalid) in [
        ("pending admission", missing),
        ("receipt", no_receipt),
        ("actor", wrong_actor),
        ("key", wrong_key),
        ("aliases", wrong_result),
        ("child", missing_child),
    ] {
        assert!(
            store.commit_workflow(invalid).is_err(),
            "accepted inconsistent {field}"
        );
        assert_eq!(store.workflow_storage_usage()?, before);
        assert!(store.workflow_receipt("alice", ACCEPT)?.is_none());
        assert!(
            store
                .workflow_task(&id, 1, &TaskId::new("review")?)?
                .is_none()
        );
    }

    store.commit_workflow(change(2)?)?;
    let accepted = store.workflow_storage_usage()?;
    let mut altered = proposal(1, "accepted");
    *altered
        .pointer_mut("/response/identity")
        .ok_or("response")? = json!("other");
    for replacement in [proposal(1, "pending"), altered] {
        let mut rewrite = change(3)?;
        rewrite
            .snapshot
            .document
            .get_mut("admissions")
            .and_then(Value::as_object_mut)
            .ok_or("admissions")?
            .insert("source".into(), replacement);
        assert!(store.commit_workflow(rewrite).is_err());
        assert_eq!(store.workflow_storage_usage()?, accepted);
    }
    store.commit_workflow(change(3)?)?;
    store.commit_workflow(change(4)?)?;
    let rejected = store.workflow_storage_usage()?;
    let mut collision = change(5)?;
    *collision
        .snapshot
        .document
        .pointer_mut("/admissions/review/aliases/feedback")
        .ok_or("feedback child")? = json!("notes");
    *collision
        .command
        .as_mut()
        .ok_or("repair")?
        .result
        .pointer_mut("/aliases/feedback")
        .ok_or("feedback result")? = json!("notes");
    assert!(store.commit_workflow(collision).is_err());
    assert_eq!(store.workflow_storage_usage()?, rejected);
    assert!(store.workflow_receipt("alice", REPAIR)?.is_none());
    store.commit_workflow(change(5)?)?;
    Ok(())
}

#[test]
fn a_full_projection_cannot_append_or_charge_closed_decisions_again() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = seed(root.path(), 6)?;
    let initial = store.workflow_storage_usage()?;
    store.commit_workflow(change(7)?)?;
    store.commit_workflow(change(8)?)?;
    let resumed = store.workflow_storage_usage()?;
    assert!(resumed.history_bytes > initial.history_bytes);
    let mut projection = change(9)?;
    *projection
        .snapshot
        .document
        .get_mut("admissions")
        .ok_or("admissions")? = json!({
        "source":proposal(1,"accepted"), "review":proposal(3,"repaired"), "legacy":proposal(1,"dismissed")
    });
    store.commit_workflow(projection)?;
    assert_eq!(store.workflow_storage_usage()?, resumed);
    drop(store);
    check_charges(root.path(), resumed)?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert!(store.workflow_receipt("alice", "dismiss")?.is_none());
    for (generation, actor, key) in [
        (2, "alice", ACCEPT),
        (5, "alice", REPAIR),
        (6, "bob", "dismiss"),
        (7, "alice", "pause"),
        (8, "alice", "resume"),
    ] {
        let receipt = store
            .workflow_receipt(actor, key)?
            .ok_or("missing receipt")?;
        assert_eq!(receipt.generation, generation);
        assert_eq!(
            store.commit_workflow(change(generation)?)?,
            WorkflowCommitOutcome::Replay(receipt)
        );
    }
    assert_eq!(store.workflow_storage_usage()?, resumed);
    assert_eq!(active(&store, &WorkflowId::new("brief")?)?, json!({}));
    Ok(())
}

#[test]
fn one_byte_short_of_closure_capacity_preserves_the_pending_proposal() -> TestResult {
    let reference = tempfile::tempdir()?;
    let store = seed(reference.path(), 1)?;
    let pending = store.workflow_storage_usage()?;
    store.commit_workflow(change(2)?)?;
    let accepted = store.workflow_storage_usage()?;
    drop(store);
    check_charges(reference.path(), accepted)?;
    let exact = accepted.history_bytes + accepted.reserved_bytes;
    let root = tempfile::tempdir()?;
    let settings = |history_bytes| {
        config(root.path()).with_workflow_limits(WorkflowStorageLimits {
            history_bytes,
            ..WorkflowStorageLimits::default()
        })
    };
    let store = RedbStore::open_with_config(settings(exact - 1))?;
    store.commit_workflow(change(1)?)?;
    assert!(matches!(
        store.commit_workflow(change(2)?),
        Err(PersistenceError::Bounds { .. })
    ));
    assert!(store.workflow_receipt("alice", ACCEPT)?.is_none());
    assert_eq!(store.workflow_storage_usage()?, pending);
    drop(store);
    check_charges(root.path(), pending)?;
    let store = RedbStore::open_with_config(settings(exact))?;
    assert_eq!(
        active(&store, &WorkflowId::new("brief")?)?.get("source"),
        Some(&proposal(1, "pending"))
    );
    store.commit_workflow(change(2)?)?;
    assert_eq!(store.workflow_storage_usage()?, accepted);
    Ok(())
}

#[test]
fn integrity_pages_find_decisions_and_links_outside_every_workflow() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = seed(root.path(), 2)?;
    assert!(failures(&store)?.is_empty());
    drop(store);
    let db = Database::open(root.path().join("milkdrift.redb"))?;
    let write = db.begin_write()?;
    for (table, suffix) in [
        (DECISIONS, ":00000000000000000002:source"),
        (ADMISSIONS, "ssource"),
    ] {
        let mut rows = write.open_table(table)?;
        let bytes = rows
            .get(format!("5:brief{suffix}").as_str())?
            .ok_or("missing source")?
            .value()
            .to_vec();
        rows.insert(format!("5:other{suffix}").as_str(), bytes.as_slice())?;
    }
    write.commit()?;
    drop(db);
    // The global count catches an extra link before the first task read.
    assert!(matches!(
        RedbStore::open_with_config(config(root.path())),
        Err(PersistenceError::Storage {
            class: milkdrift_persistence::StorageFailureClass::Corruption,
            ..
        })
    ));
    // Move the link to an unknown owner while preserving the original count.
    // The paged scan must still identify both records with unknown owners.
    let db = Database::open(root.path().join("milkdrift.redb"))?;
    let write = db.begin_write()?;
    assert!(
        write
            .open_table(ADMISSIONS)?
            .remove("5:briefssource")?
            .is_some()
    );
    write.commit()?;
    drop(db);
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert_eq!(
        failures(&store)?,
        ["task_workflow", "task_decisions", "task_admissions"]
    );
    Ok(())
}

#[test]
fn assigning_a_child_to_another_planner_invalidates_only_the_damaged_links() -> TestResult {
    let root = tempfile::tempdir()?;
    let id = WorkflowId::new("brief")?;
    let store = seed(root.path(), 5)?;
    drop(store);
    let db = Database::open(root.path().join("milkdrift.redb"))?;
    let write = db.begin_write()?;
    {
        let mut links = write.open_table(ADMISSIONS)?;
        let other = links
            .get("5:briefcretry")?
            .ok_or("missing feedback")?
            .value()
            .to_vec();
        assert!(links.insert("5:briefcreview", other.as_slice())?.is_some());
    }
    write.commit()?;
    drop(db);
    let store = RedbStore::open_with_config(config(root.path()))?;
    assert!(!failures(&store)?.is_empty());
    for task in ["source", "review"] {
        assert!(
            store
                .workflow_admissions(&id, 5, One(&TaskId::new(task)?))
                .is_err()
        );
    }
    assert_eq!(
        store.workflow_admissions(&id, 5, One(&TaskId::new("retry")?))?,
        [(TaskId::new("review")?, proposal(3, "repaired"))].into()
    );
    Ok(())
}

#[test]
fn a_resume_cannot_hide_missing_or_transplanted_past_decisions() -> TestResult {
    for transplant in [false, true] {
        let root = tempfile::tempdir()?;
        let store = seed(root.path(), 8)?;
        assert!(failures(&store)?.is_empty());
        drop(store);
        let db = Database::open(root.path().join("milkdrift.redb"))?;
        let write = db.begin_write()?;
        {
            let mut rows = write.open_table(DECISIONS)?;
            let pause_key = "5:brief:00000000000000000007:";
            let pause: Value =
                serde_json::from_slice(rows.remove(pause_key)?.ok_or("missing pause")?.value())?;
            assert_eq!(
                pause.pointer("/payload/change/controls/pause/question"),
                Some(&json!("Check measurements?"))
            );
            assert_eq!(
                pause.pointer("/payload/receipt"),
                Some(&json!("5:alicepause"))
            );
            if transplant {
                let resume = rows
                    .get("5:brief:00000000000000000008:")?
                    .ok_or("missing resume")?
                    .value()
                    .to_vec();
                rows.insert(pause_key, resume.as_slice())?;
            }
        }
        write.commit()?;
        drop(db);
        let store = RedbStore::open_with_config(config(root.path()))?;
        assert!(!failures(&store)?.is_empty());
    }
    Ok(())
}

#[cfg(feature = "test-admin")]
#[test]
fn interrupted_closure_recovers_receipt_child_and_charges_together() -> TestResult {
    use milkdrift_redb_store::FaultPoint::{AfterCommandCommit, BeforeCommandCommit};
    let id = WorkflowId::new("brief")?;
    let child = TaskId::new("review")?;
    for point in [BeforeCommandCommit, AfterCommandCommit] {
        let root = tempfile::tempdir()?;
        let store = seed(root.path(), 1)?;
        let before = store.workflow_storage_usage()?;
        drop(store);
        let store = RedbStore::open_with_config(
            config(root.path())
                .with_fault_injector(std::sync::Arc::new(super::fault::FailOnce::new(point))),
        )?;
        assert!(matches!(
            store.commit_workflow(change(2)?),
            Err(PersistenceError::Storage { .. })
        ));
        drop(store);
        let store = RedbStore::open_with_config(config(root.path()))?;
        let applied = point == AfterCommandCommit;
        let generation = if applied { 2 } else { 1 };
        assert_eq!(active(&store, &id)?.get("source").is_none(), applied);
        assert_eq!(
            store.workflow_task(&id, generation, &child)?.is_some(),
            applied
        );
        assert_eq!(
            store
                .workflow_admissions(&id, generation, One(&child))?
                .len(),
            usize::from(applied)
        );
        let observed = store.workflow_storage_usage()?;
        let existing = store.workflow_receipt("alice", ACCEPT)?;
        assert_eq!(existing.is_some(), applied);
        assert!(store.workflow_receipt("bob", ACCEPT)?.is_none());
        let retry = store.commit_workflow(change(2)?)?;
        if let Some(receipt) = existing {
            assert_eq!(retry, WorkflowCommitOutcome::Replay(receipt));
            assert_eq!(store.workflow_storage_usage()?, observed);
        } else {
            assert_eq!(observed, before);
            assert!(matches!(retry, WorkflowCommitOutcome::Applied(Some(_))));
        }
        let after = store.workflow_storage_usage()?;
        assert_eq!(after.receipt_entries, 1);
        let mut conflict = change(2)?;
        conflict
            .command
            .as_mut()
            .ok_or("acceptance")?
            .canonical_request = br#"{"operation":"different"}"#.to_vec();
        assert!(matches!(
            store.commit_workflow(conflict),
            Err(PersistenceError::WorkflowIdempotencyConflict { .. })
        ));
        assert_eq!(store.workflow_storage_usage()?, after);
        drop(store);
        check_charges(root.path(), after)?;
    }
    Ok(())
}
