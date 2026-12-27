//! A pending planner and a frozen task can survive on the same workflow
//! as a late peer observation. Only pre-44 planners need new review holds.
use super::*;
use crate::offline::ConversionOperation;
use milkdrift_persistence::{WorkflowIndexUpgrade, WorkflowWakeReason as Wake, WorkflowWakeTimes};
use std::fs;

fn reviewed() -> TestResult<Value> {
    let mut document = current_document()?;
    let fields = document.as_object_mut().ok_or("missing workflow")?;
    fields.insert("schema_version".into(), json!(8));
    fields.insert(
        "steering".into(),
        json!({"direction":"redirect", "protected":[], "carried":[]}),
    );
    fields.insert(
        "recent_acceptances".into(),
        json!([{"actor":"actor","key":"create","generation":1}]),
    );
    Ok(document)
}

fn historical_index(pending: bool) -> Value {
    let candidates: &[&str] = if pending { &["plan"] } else { &[] };
    let check = if pending { "a" } else { "b" };
    json!([{"live":{"draft":{"stage":{"frozen":{"peer_due":0}}}}, "pending":candidates},check.repeat(64)])
}

fn pending_source(root: &Path, physical: u64) -> TestResult<(WorkflowSnapshot, Value)> {
    let store = RedbStore::open(root)?;
    let mut row = task();
    *row.pointer_mut("/frozen/reports").ok_or("reports")? = json!([]);
    row.pointer_mut("/frozen/dispatch")
        .and_then(Value::as_object_mut)
        .ok_or("dispatch")?
        .insert(
            "resolution".into(),
            json!({"peer":"server","descriptor_revision":7}),
        );
    let mut snapshot = create_with_document(&store, &row, &reviewed()?)?;
    row.get_mut("frozen")
        .and_then(Value::as_object_mut)
        .ok_or("frozen")?
        .insert(
            "peer".into(),
            json!({
                "binding":{"peer":"server","caller":"client","request":"request:entered",
                    "request_digest":format!("b3_{}","a".repeat(64)), "invocation":"entered",
                    "deadline_unix_ms":124,"catalog_generation":3,"registration_generation":7},
                "attempts":0,"retry_at":0,"dispute":null,"resolution":null
            }),
        );
    for generation in 3u64..=4 {
        snapshot.generation = generation;
        snapshot.updated_at = TimestampMillis::new(generation);
        let mut task_rows = BTreeMap::new();
        if generation == 4 {
            *row.get_mut("state").ok_or("state")? = "uncertain".into();
            task_rows.insert(TaskId::new("plan")?, json!({"id":"plan"}));
            snapshot.document.as_object_mut().ok_or("workflow")?.insert(
                "admissions".into(),
                json!({
                    "plan":{"status":"pending","expected_generation":1,"receipt_key":null,
                        "response":null,"aliases":{},"reason":null,"repair_allowed":false}
                }),
            );
            snapshot.activity.task_count = 2;
            snapshot.activity.assess = true;
            snapshot.activity.schedule = true;
            snapshot.activity.active_starts = 1;
            snapshot.activity.wakes = Some(WorkflowWakeTimes {
                peer: Some(TimestampMillis::new(0)),
                schedule: Some(TimestampMillis::new(5)),
                deadline: Some(TimestampMillis::new(9)),
            });
            snapshot.work_index = Some(historical_index(true));
        }
        task_rows.insert(TaskId::new("draft")?, row.clone());
        store.commit_workflow(WorkflowCommit {
            project_id: None,
            project_guard: None,
            method_activation: None,
            expected_generation: generation.checked_sub(1),
            snapshot: snapshot.clone(),
            task_rows,
            input_bindings: vec![],
            command: None,
            lineage_changes: Default::default(),
        })?;
    }
    let wake = store
        .workflow_wakes(Wake::Schedule, TimestampMillis::new(5), None, 1)?
        .items
        .pop()
        .ok_or("missing schedule")?;
    store.reschedule_workflow_wake(&wake, Some(TimestampMillis::new(45)))?;
    assert_eq!(
        store.next_workflow_wake(Wake::Assess)?,
        Some(TimestampMillis::new(4))
    );
    let saved = store.workflow(&snapshot.workflow)?.ok_or("lost workflow")?;
    drop(store);
    previous_format(&Database::open(root.join(DATABASE_FILENAME))?, physical)?;
    Ok((saved, row))
}

fn hold(snapshot: &WorkflowSnapshot) -> Result<WorkflowIndexUpgrade, PersistenceError> {
    let mut next = projected(snapshot, Some(historical_index(false)));
    next.previous = Some(historical_index(true));
    for name in ["draft", "plan"] {
        next.hold_planners
            .insert(TaskId::new(name).map_err(|_| error::corruption("task id"))?);
    }
    next.reserved_bytes = 5;
    Ok(next)
}

#[test]
fn physical_43_parks_pending_and_future_plans_while_preserving_peer_lookup_and_delayed_schedule()
-> TestResult {
    let root = private_test_directory()?;
    let scratch = private_test_directory()?;
    let destination = &scratch.path().join("converted");
    let (saved, remote) = pending_source(root.path(), 43)?;
    let path = root.path().join(DATABASE_FILENAME);
    let source = fs::read(&path)?;
    assert!(matches!(
        RedbStore::open(root.path()),
        Err(PersistenceError::UnsupportedVersion {
            found: 43,
            supported: 49,
            ..
        })
    ));
    let mut config = RedbStoreConfig::new(root.path());
    config.faults = Arc::new(Interrupt(FaultPoint::AfterWorkIndexCommit));
    let prepare = ConversionOperation::Prepare { destination };
    let mut held = remote.clone();
    held.as_object_mut()
        .ok_or("missing planner")?
        .insert("legacy_planner".into(), true.into());
    let convert = |operation| {
        LegacyCopy::convert_tasks(
            &config,
            scratch.path(),
            operation,
            |_| Err(error::corruption("unexpected inline projection")),
            |_, _| Err(error::corruption("unexpected input projection")),
            |_, snapshot, physical| {
                assert_eq!(physical, 43);
                assert_eq!(snapshot, saved);
                hold(&snapshot)
            },
            |reader, snapshot| {
                assert_eq!(snapshot.document, saved.document);
                assert_eq!(snapshot.work_index, Some(historical_index(false)));
                assert_eq!(snapshot.generation, 4);
                assert!(!snapshot.activity.assess);
                assert_eq!(snapshot.open_outputs, saved.open_outputs);
                let rows = reader.workflow_tasks(&saved.workflow, 4, None, 2)?;
                assert_eq!(rows.items.first().map(|(_, value)| value), Some(&held));
                assert_eq!(
                    rows.items.last().map(|(_, value)| value),
                    Some(&json!({"id":"plan","legacy_planner":true}))
                );
                Ok(())
            },
        )
    };
    assert!(
        matches!(convert(prepare), Err(PersistenceError::Corruption(message)) if message=="injected conversion interruption")
    );
    let prepared = convert(prepare)?;
    let active = convert(ConversionOperation::Activate {
        destination,
        source_digest: &prepared.source_database_blake3,
        destination_digest: &prepared.destination_database_blake3,
    })?;
    assert!(active.activated);
    assert_eq!(fs::read(path)?, source);
    let store = RedbStore::open(destination)?;
    assert_eq!(
        store.next_workflow_wake(Wake::Schedule)?,
        Some(TimestampMillis::new(45))
    );
    assert_eq!(
        store.next_workflow_wake(Wake::Peer)?,
        Some(TimestampMillis::new(0))
    );
    assert_eq!(
        store.next_workflow_wake(Wake::Deadline)?,
        Some(TimestampMillis::new(9))
    );
    assert_eq!(store.next_workflow_wake(Wake::Assess)?, None);
    super::resume::check_replay(&store)?;
    let mut snapshot = store.workflow(&saved.workflow)?.ok_or("workflow")?;
    snapshot.generation = 5;
    let usage = store.workflow_storage_usage()?;
    let rejected = store.commit_workflow(WorkflowCommit {
        project_id: None,
        project_guard: None,
        method_activation: None,
        expected_generation: Some(4),
        snapshot,
        task_rows: BTreeMap::from([(TaskId::new("draft")?, remote)]),
        input_bindings: vec![],
        command: None,
        lineage_changes: Default::default(),
    });
    assert!(
        matches!(rejected, Err(PersistenceError::Bounds{reason,..}) if reason.contains("individual review"))
    );
    assert_eq!(store.workflow_storage_usage()?, usage);
    Ok(())
}

#[test]
fn physical_44_checks_the_review_without_holding_its_pending_plans() -> TestResult {
    let root = private_test_directory()?;
    let scratch = private_test_directory()?;
    let (saved, remote) = pending_source(root.path(), 44)?;
    let path = root.path().join(DATABASE_FILENAME);
    let source = fs::read(&path)?;
    let config = RedbStoreConfig::new(root.path());
    let (_, count, receipts) = LegacyCopy::inspect_tasks(
        &config,
        scratch.path(),
        |_| Err(error::corruption("unexpected inline projection")),
        |_, _| Err(error::corruption("unexpected input projection")),
        |_, snapshot, physical| {
            assert_eq!(physical, 44);
            assert_eq!(snapshot, saved);
            let mut projection = projected(&snapshot, snapshot.work_index.clone());
            projection.load = snapshot
                .load
                .ok_or_else(|| error::corruption("missing load"))?;
            Ok(projection)
        },
        |reader, snapshot| {
            assert_eq!(snapshot, saved);
            let rows = reader.workflow_tasks(&snapshot.workflow, 4, None, 2)?;
            assert_eq!(rows.items.first().map(|(_, value)| value), Some(&remote));
            assert_eq!(
                rows.items.last().map(|(_, value)| value),
                Some(&json!({"id":"plan"}))
            );
            Ok(())
        },
    )?;
    assert_eq!((count, receipts), (1, 2));
    assert_eq!(fs::read(path)?, source);
    Ok(())
}

#[test]
fn physical_48_resumes_the_record_of_entered_work_without_editing_the_pending_reply() -> TestResult
{
    let root = private_test_directory()?;
    let scratch = private_test_directory()?;
    let destination = &scratch.path().join("converted");
    let (saved, _) = pending_source(root.path(), 48)?;
    let path = root.path().join(DATABASE_FILENAME);
    let source = fs::read(&path)?;
    let mut config = RedbStoreConfig::new(root.path());
    config.faults = Arc::new(Interrupt(FaultPoint::AfterWorkIndexCommit));
    let prepare = ConversionOperation::Prepare { destination };
    let operations = json!({
        "entered":[{"configuration":"d".repeat(64),"evidence":"empty"}],
        "reserved":{}, "truncated":false
    });
    let mut expected = saved.clone();
    expected
        .document
        .as_object_mut()
        .ok_or("workflow")?
        .insert("operations".into(), operations.clone());
    let convert = |operation| {
        LegacyCopy::convert_tasks(
            &config,
            scratch.path(),
            operation,
            |_| Err(error::corruption("unexpected inline projection")),
            |_, _| Err(error::corruption("unexpected input projection")),
            |_, snapshot, physical| {
                assert_eq!(physical, 48);
                assert_eq!(snapshot, saved);
                let mut projection = projected(&snapshot, snapshot.work_index.clone());
                projection.load = snapshot
                    .load
                    .ok_or_else(|| error::corruption("missing load"))?;
                projection.operations = Some(operations.clone());
                Ok(projection)
            },
            |_, snapshot| {
                assert_eq!(snapshot, expected);
                Ok(())
            },
        )
    };
    assert!(
        matches!(convert(prepare), Err(PersistenceError::Corruption(message)) if message=="injected conversion interruption")
    );
    let prepared = convert(prepare)?;
    let active = convert(ConversionOperation::Activate {
        destination,
        source_digest: &prepared.source_database_blake3,
        destination_digest: &prepared.destination_database_blake3,
    })?;
    assert!(active.activated);
    assert_eq!(fs::read(path)?, source);
    let store = RedbStore::open(destination)?;
    assert_eq!(
        store.next_workflow_wake(Wake::Assess)?,
        Some(TimestampMillis::new(4))
    );
    let mut snapshot = saved.clone();
    snapshot.generation = 5;
    let usage = store.workflow_storage_usage()?;
    assert!(
        store
            .commit_workflow(WorkflowCommit {
                project_id: None,
                project_guard: None,
                method_activation: None,
                expected_generation: Some(4),
                snapshot,
                task_rows: BTreeMap::new(),
                input_bindings: vec![],
                command: None,
                lineage_changes: Default::default(),
            })
            .is_err()
    );
    assert_eq!(store.workflow_storage_usage()?, usage);
    assert_eq!(store.workflow(&saved.workflow)?.as_ref(), Some(&expected));
    check_reconstructed_operation(&store, expected)
}

// An adopted comparison is bound to the decision head before the first
// post-cutover edit. Give the sound and damaged copies matching checksums,
// head digests and byte counts so only the comparison itself can distinguish them.
fn check_reconstructed_operation(store: &RedbStore, mut prior: WorkflowSnapshot) -> TestResult {
    use milkdrift_persistence::{IntegrityScanRequest, PageSize, StorageAdmin};
    let comparison = |digit: &str| json!({"configuration": digit.repeat(64), "evidence": "empty"});
    for (entered, truncated, valid) in [
        (vec![comparison("e")], false, true),
        (vec![comparison("z")], false, false),
        (vec![comparison("e")], true, true),
        (vec![comparison("e"), comparison("c")], true, false),
    ] {
        let mut next = prior.clone();
        *next.document.get_mut("operations").ok_or("comparison")? =
            json!({"entered": entered, "reserved": {}, "truncated": truncated});
        let write = store.database().begin_write()?;
        crate::task::decisions::adopt(&write, &prior, &next)?;
        let bytes = json::encode(&next, "task workflow")?;
        let previous = write
            .open_table(TASK_WORKFLOWS)?
            .insert(next.workflow.as_str(), bytes.as_slice())?
            .ok_or("workflow")?
            .value()
            .len();
        let mut balances = write.open_table(TASK_ACCOUNTING)?;
        let mut totals: Accounting = json::decode(
            balances.get("global")?.ok_or("missing accounting")?.value(),
            "task accounting",
        )?;
        totals.history_bytes = replace(
            totals.history_bytes,
            u64::try_from(previous)?,
            u64::try_from(bytes.len())?,
        )?;
        balances.insert(
            "global",
            json::encode(&totals, "task accounting")?.as_slice(),
        )?;
        drop(balances);
        write.commit()?;
        assert_eq!(store.workflow(&next.workflow)?.as_ref(), Some(&next));
        let scan = store.scan_integrity(IntegrityScanRequest {
            cursor: None,
            limit: PageSize::new(128)?,
            verify_artifact_content: false,
        })?;
        assert!(scan.next_cursor.is_none());
        if valid {
            assert!(scan.failures.is_empty());
        } else {
            assert!(
                scan.failures
                    .iter()
                    .any(|f| f.component.as_str() == "task_workflow")
            );
        }
        prior = next;
    }
    Ok(())
}

#[test]
fn physical_43_refuses_rewritten_indexes_and_injected_assessment_authority() -> TestResult {
    let root = private_test_directory()?;
    let scratch = private_test_directory()?;
    let (saved, _) = pending_source(root.path(), 43)?;
    let mut paused = saved.clone();
    paused.activity.assess = false;
    assert!(conversion::require_parked(&paused).is_err());
    paused.work_index = Some(historical_index(false));
    conversion::require_parked(&paused)?;
    let path = root.path().join(DATABASE_FILENAME);
    let config = RedbStoreConfig::new(root.path());
    let original = fs::read(&path)?;
    for field in ["pending", "unchanged", "live", "missing"] {
        let result = LegacyCopy::inspect_tasks(
            &config,
            scratch.path(),
            |_| Err(error::corruption("unexpected inline projection")),
            |_, _| Err(error::corruption("unexpected input projection")),
            |_, snapshot, _| {
                let mut next = hold(&snapshot)?;
                match field {
                    "missing" => next.hold_planners.clear(),
                    "pending" => next.hold_planners.retain(|id| id.as_str() == "draft"),
                    "unchanged" => next.work_index = next.previous.clone(),
                    _ => next.work_index = Some(json!([{"live":{}, "pending":[]},"b".repeat(64)])),
                }
                Ok(next)
            },
            |_, _| Ok(()),
        );
        assert!(result.is_err(), "{field}");
        assert_eq!(fs::read(&path)?, original);
    }
    for field in ["assessment", "null", "feedback_basis", "assessment_due"] {
        let mut changed = saved.clone();
        if field == "assessment_due" {
            changed
                .work_index
                .as_mut()
                .and_then(|index| index.get_mut(0))
                .and_then(Value::as_object_mut)
                .ok_or("work index")?
                .insert(field.into(), true.into());
        } else {
            let (field, value) = match field {
                "null" => ("assessment", Value::Null),
                "feedback_basis" => (field, json!(1)),
                _ => (field, json!({"objective":{}})),
            };
            changed
                .document
                .as_object_mut()
                .ok_or("workflow")?
                .insert(field.into(), value);
        }
        let db = Database::open(&path)?;
        let write = db.begin_write()?;
        write.open_table(TASK_WORKFLOWS)?.insert(
            "waiting",
            json::encode(&changed, "task workflow")?.as_slice(),
        )?;
        write.commit()?;
        drop(db);
        let before = fs::read(&path)?;
        let result = inspect(&config, scratch.path(), |_, _| Ok(()));
        assert!(
            matches!(result,Err(PersistenceError::Storage{class:StorageFailureClass::Corruption,message}) if message.contains("historical assessment"))
        );
        assert_eq!(fs::read(&path)?, before);
    }
    Ok(())
}

#[test]
fn physical_26_rechecks_the_split_rows_after_adding_the_frozen_hold() -> TestResult {
    let root = private_test_directory()?;
    let scratch = private_test_directory()?;
    seed(root.path())?;
    let path = root.path().join(DATABASE_FILENAME);
    let source = fs::read(&path)?;
    let mut config = RedbStoreConfig::new(root.path());
    config.faults = Arc::new(Interrupt(FaultPoint::AfterWorkIndexCommit));
    let destination = &scratch.path().join("converted");
    let mut held = task();
    held.as_object_mut()
        .ok_or("missing planner")?
        .insert("legacy_planner".into(), true.into());
    let convert = || {
        LegacyCopy::convert_tasks(
            &config,
            scratch.path(),
            ConversionOperation::Prepare { destination },
            |_| Err(error::corruption("unexpected inline projection")),
            |_, _| Err(error::corruption("unexpected input projection")),
            |reader, snapshot, physical| {
                assert_eq!(physical, 26);
                let mut next = index(reader, snapshot, physical)?;
                next.hold_planners
                    .insert(TaskId::new("draft").map_err(|_| error::corruption("task id"))?);
                Ok(next)
            },
            |reader, snapshot| {
                let rows = reader.workflow_tasks(&snapshot.workflow, 2, None, 1)?;
                assert_eq!(rows.items.first().map(|(_, row)| row), Some(&held));
                Ok(())
            },
        )
    };
    assert!(
        matches!(convert(), Err(PersistenceError::Corruption(message)) if message=="injected conversion interruption")
    );
    assert_eq!(convert()?.workflows_checked, 1);
    assert_eq!(fs::read(path)?, source);
    Ok(())
}

#[test]
fn conversion_refuses_a_contradictory_or_already_recorded_hold() -> TestResult {
    let scratch = private_test_directory()?;
    for flag in [true, false] {
        let root = private_test_directory()?;
        let path = root.path().join(DATABASE_FILENAME);
        let mut row = task();
        row.as_object_mut()
            .ok_or("missing task")?
            .insert("legacy_planner".into(), flag.into());
        create_with_document(&RedbStore::open(root.path())?, &row, &current_document()?)?;
        previous_format(&Database::open(&path)?, 43)?;
        let source = fs::read(&path)?;
        let result = LegacyCopy::inspect_tasks(
            &RedbStoreConfig::new(root.path()),
            scratch.path(),
            |_| Err(error::corruption("unexpected inline projection")),
            |_, _| Err(error::corruption("unexpected input projection")),
            |_, snapshot, _| {
                let mut next = projected(&snapshot, snapshot.work_index.clone());
                next.hold_planners
                    .insert(TaskId::new("draft").map_err(|_| error::corruption("task id"))?);
                Ok(next)
            },
            |_, _| Ok(()),
        );
        assert!(
            matches!(result,Err(PersistenceError::Storage{class:StorageFailureClass::Corruption,message}) if message.contains("already has a review flag"))
        );
        assert_eq!(fs::read(path)?, source);
    }
    Ok(())
}

#[test]
fn a_typed_review_is_frozen_only_for_its_assigned_source_and_cannot_predate_physical_44()
-> TestResult {
    let root = private_test_directory()?;
    let scratch = private_test_directory()?;
    let store = RedbStore::open(root.path())?;
    let mut ordinary = task();
    *ordinary
        .pointer_mut("/frozen/accepted_generation")
        .ok_or("missing start")? = 2.into();
    let mut row = ordinary.clone();
    row.get_mut("frozen")
        .and_then(Value::as_object_mut)
        .ok_or("start")?
        .insert("assessment".into(), true.into());
    assert!(
        matches!(create_with_document(&store, &row, &reviewed()?), Err(err) if err.to_string().contains("review start"))
    );
    let mut workflow = reviewed()?;
    workflow.as_object_mut().ok_or("document")?.insert("assessment".into(),json!({
        "objective":{"reviewer":"review","grant":{},"sources":[],"enabled":true,"round_limit":2,"stall_limit":1,
                     "observed":{},"source":"draft","decisions":[]}
    }));
    assert!(
        matches!(create_with_document(&store, &ordinary, &workflow), Err(err) if err.to_string().contains("review start"))
    );
    let mut snapshot = create_with_document(&store, &row, &workflow)?;
    let task_id = TaskId::new("draft")?;
    assert_eq!(
        store.workflow_task(&snapshot.workflow, 2, &task_id)?,
        Some(row)
    );
    let usage = store.workflow_storage_usage()?;
    snapshot.generation = 3;
    let rejected = store.commit_workflow(WorkflowCommit {
        project_id: None,
        project_guard: None,
        method_activation: None,
        expected_generation: Some(2),
        snapshot: snapshot.clone(),
        task_rows: BTreeMap::from([(task_id, ordinary)]),
        input_bindings: vec![],
        command: None,
        lineage_changes: Default::default(),
    });
    assert!(
        matches!(rejected, Err(PersistenceError::Bounds { reason,.. }) if reason.contains("accepted task fact"))
    );
    assert_eq!(store.workflow_storage_usage()?, usage);
    drop(store);
    snapshot.generation = 2;
    let db = Database::open(root.path().join(DATABASE_FILENAME))?;
    previous_format(&db, 43)?;
    let result = rows::check(&db.begin_read()?, &snapshot);
    assert!(
        matches!(result,Err(PersistenceError::Storage{class:StorageFailureClass::Corruption,message}) if message.contains("historical assessment start"))
    );
    drop(db);
    assert!(
        inspect(
            &RedbStoreConfig::new(root.path()),
            scratch.path(),
            |_, _| Ok(())
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn older_reviews_preserve_opaque_operation_keys_and_refuse_new_comparisons() -> TestResult {
    for physical in 44..=47 {
        for earlier in [true, false] {
            let root = private_test_directory()?;
            let scratch = private_test_directory()?;
            let mut workflow = reviewed()?;
            let operation = if earlier {
                json!("a".repeat(64))
            } else {
                json!({"configuration":"a".repeat(64), "evidence":"empty"})
            };
            workflow.as_object_mut().ok_or("document")?.insert(
                "assessment".into(),
                json!({
                    "objective":{"reviewer":"review","grant":{},"sources":["draft"],"enabled":true,
                    "round_limit":2,"stall_limit":1,"observed":{"draft":{}},"source":null,
                    "decisions":[],"operations":[operation]}
                }),
            );
            let saved = create_with_document(&RedbStore::open(root.path())?, &task(), &workflow)?;
            let path = root.path().join(DATABASE_FILENAME);
            previous_format(&Database::open(&path)?, physical)?;
            let source = fs::read(&path)?;
            let result = inspect(
                &RedbStoreConfig::new(root.path()),
                scratch.path(),
                |_, snapshot| {
                    assert!(earlier);
                    assert_eq!(snapshot, saved);
                    Ok(())
                },
            );
            if earlier {
                let (_, count, receipts) = result?;
                assert_eq!((count, receipts), (1, 2));
            } else {
                assert!(result.is_err());
            }
            assert_eq!(fs::read(path)?, source);
        }
    }
    Ok(())
}
