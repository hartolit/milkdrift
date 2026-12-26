mod pending;
mod resume;

use super::*;
use crate::{
    RedbStore,
    fault::FaultInjector,
    offline::{LegacyCopy, private_test_directory},
    schema::{INTERNAL_DOCUMENT_FORMAT_VERSION_KEY, METADATA, SCHEMA_VERSION_KEY, TASK_INPUTS},
    task::conversion::tests::{current_document, limits},
};
use milkdrift_blueprint::{TaskInputValue, WorkflowId};
use milkdrift_persistence::{
    StorageFailureClass, TimestampMillis, WorkflowActivity, WorkflowCommandAcceptance,
    WorkflowCommit, WorkflowReader, WorkflowStore,
};
use serde_json::json;
use std::{path::Path, sync::Arc};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

pub(super) struct Interrupt(pub(super) FaultPoint);

impl FaultInjector for Interrupt {
    fn check(&self, point: FaultPoint) -> Result<(), PersistenceError> {
        if point == self.0 {
            return Err(PersistenceError::Corruption(
                "injected conversion interruption".into(),
            ));
        }
        Ok(())
    }
}

fn source_tasks() -> TestResult<BTreeMap<TaskId, Value>> {
    let mut tasks = BTreeMap::from([
        (
            TaskId::new("held")?,
            json!({"id":"held", "legacy_planner":true}),
        ),
        (
            TaskId::new("planner")?,
            json!({"id":"planner","frozen":{"accepted_generation":1}}),
        ),
    ]);
    // The planner is the only row on the second page.
    for index in 0..199 {
        let id = TaskId::new(format!("ordinary-{index:03}"))?;
        tasks.insert(id.clone(), json!({"id": id}));
    }
    Ok(tasks)
}

fn insert_workflow(store: &RedbStore, index: u8, task_rows: BTreeMap<TaskId, Value>) -> TestResult {
    let key = format!("waiting-{index:02}");
    let snapshot = WorkflowSnapshot {
        load: Some(Default::default()),
        work_index: Some(json!({})),
        workflow: WorkflowId::new(key.clone())?,
        generation: 1,
        title: "Test input upgrade".into(),
        description: String::new(),
        owner_actor: "actor".into(),
        updated_at: TimestampMillis::new(1),
        document: serde_json::json!({"schema_version":5, "limits":limits(), "spending_currency":null, "inputs":{
            "brief":{"kind":"text","text":"observed"}, "optional":{"kind":"absent"}
        }}),
        input_heads: BTreeMap::new(),
        activity: WorkflowActivity {
            task_count: u32::try_from(task_rows.len())?,
            assess: !task_rows.is_empty(),
            ..Default::default()
        },
        entered_invocations: vec![],
        managed_executions: vec![],
        task_bytes: 0,
        unentered_output_bytes: 0,
        open_outputs: BTreeMap::new(),
        reserved_bytes: 0,
        reserved_receipts: 0,
    };
    // Both commands predate the separate input history. The seed strips the
    // current work index when installing the historical envelope below.
    store.commit_workflow(WorkflowCommit {
        project_id: None,
        project_guard: None,
        method_activation: None,
        released_pins: Default::default(),
        lineage_changes: Default::default(),
        expected_generation: None,
        snapshot: snapshot.clone(),
        task_rows,
        input_bindings: vec![],
        command: Some(WorkflowCommandAcceptance {
            actor: "actor".into(),
            key,
            reserved_action: None,
            canonical_request: b"{}".to_vec(),
            result: serde_json::json!({"saved":true}),
        }),
    })?;
    // Keep the command and all rows at their original acceptance generation.
    store.commit_workflow(WorkflowCommit {
        project_id: None,
        project_guard: None,
        method_activation: None,
        released_pins: Default::default(),
        lineage_changes: Default::default(),
        expected_generation: Some(1),
        snapshot: WorkflowSnapshot {
            generation: 2,
            ..snapshot
        },
        task_rows: BTreeMap::new(),
        input_bindings: vec![],
        command: None,
    })?;
    Ok(())
}

fn seed(root: &Path, count: u8, tasks: BTreeMap<TaskId, Value>) -> TestResult {
    let store = RedbStore::open(root)?;
    insert_workflow(&store, 0, tasks)?;
    for index in 1..count {
        insert_workflow(&store, index, BTreeMap::new())?;
    }
    drop(store);
    let db = Database::open(root.join(crate::store::DATABASE_FILENAME))?;
    previous_format(&db, 25)
}

pub(super) fn previous_format(db: &Database, format: u64) -> TestResult {
    let write = db.begin_write()?;
    for table in crate::schema::offline_additions(format) {
        assert!(write.delete_table(table)?);
    }
    for key in [SCHEMA_VERSION_KEY, INTERNAL_DOCUMENT_FORMAT_VERSION_KEY] {
        write.open_table(METADATA)?.insert(key, format)?;
    }
    if matches!(format, 41..=47) {
        // The layout already includes parked entries in the expiry queue.
        write.commit()?;
        return Ok(());
    }
    let read = db.begin_read()?;
    assert!(write.delete_table(crate::schema::TASK_EXPIRY_QUEUE)?);
    if format < 40 {
        assert!(write.delete_table(crate::schema::TASK_EXPIRED)?);
        assert!(write.delete_table(crate::schema::TASK_RETENTION)?);
    } else {
        prior_policy(&write, "initial_thirty_days")?;
    }
    if format < 39 {
        assert!(write.delete_table(crate::schema::TASK_STORAGE_APPROVALS)?);
    }
    if format < 38 {
        assert!(write.delete_table(crate::schema::TASK_CLOSED_LINEAGES)?);
    }
    if format < 35 {
        assert!(write.delete_table(crate::schema::TASK_WAKES)?);
    }
    if format < 31 {
        assert!(write.delete_table(crate::schema::TASK_REFERENCES)?);
        assert!(write.delete_table(crate::schema::TASK_INPUT_PINS)?);
    }
    if format < 30 {
        assert!(write.delete_table(crate::schema::TASK_DECISIONS)?);
        assert!(write.delete_table(crate::schema::TASK_ADMISSIONS)?);
    }
    if format < 29 {
        assert!(write.delete_table(crate::schema::TASK_SETTLEMENTS)?);
    }
    if format == 25 {
        assert!(write.delete_table(TASK_INPUTS)?);
        assert!(write.delete_table(crate::schema::TASK_FACTS)?);
    }
    if format < 37 {
        write
            .open_table(METADATA)?
            .remove(crate::schema::ACTIVE_WORKFLOW_CHECK_KEY)?;
    }
    let mut accounts = write.open_table(TASK_ACCOUNTING)?;
    let mut totals: Accounting = json::decode(
        accounts.get("global")?.ok_or("missing account")?.value(),
        "task accounting",
    )?;
    if format < 37 {
        totals.active = None;
    }
    // Measure the discarded index directly. Reading the tasks here would
    // reject a deliberately missing native claim before conversion runs.
    totals.history_bytes = replace(totals.history_bytes, queue_charge(&read)?, 0)?;
    if format < 40 {
        for row in read.open_table(crate::schema::TASK_EXPIRED)?.iter()? {
            let (key, value) = row?;
            let charge = add(key.value().len() as u64, value.value().len() as u64)?;
            totals.history_bytes = replace(totals.history_bytes, charge, 0)?;
        }
    }
    for row in read.open_table(TASK_WORKFLOWS)?.iter()? {
        let (key, original) = row?;
        let mut snapshot: WorkflowSnapshot = json::decode(original.value(), "task workflow")?;
        let current_counters = rows::reserve::counters(&read, &snapshot)?;
        if format < 38 {
            totals.history_bytes = replace(
                totals.history_bytes,
                super::super::references::lineages::check(&read, &snapshot)?,
                0,
            )?;
        }
        if format < 37 {
            snapshot.load = None;
        }
        if format < 28 {
            assert!(snapshot.work_index.take().is_some());
        }
        let counters = if format >= 36 {
            rows::reserve::counters(&read, &snapshot)?
        } else {
            0
        };
        totals.reserved_bytes = replace(totals.reserved_bytes, current_counters, counters)?;
        let bytes = json::encode(&snapshot, "task workflow")?;
        write
            .open_table(TASK_WORKFLOWS)?
            .insert(key.value(), bytes.as_slice())?;
        totals.history_bytes = replace(
            totals.history_bytes,
            original.value().len() as u64,
            bytes.len() as u64,
        )?;
        if format >= 35 {
            continue;
        }
        let wakes = super::super::wakes::check(&read, &snapshot)?;
        totals.active_starts = 0;
        totals.history_bytes = replace(totals.history_bytes, wakes, 0)?;
        if format >= 31 {
            continue;
        }
        let references = super::super::references::check(&read, &snapshot)?;
        let pins = super::super::inputs::pins::check(&read, &snapshot.workflow)?;
        totals.history_bytes = replace(totals.history_bytes, add(references, pins)?, 0)?;
        totals.reserved_bytes = replace(
            totals.reserved_bytes,
            rows::reserve::inventory(&read, &snapshot)?,
            0,
        )?;
        if format == 30 {
            continue;
        }
        let decisions = super::super::decisions::check(&read, &snapshot)?;
        totals.history_bytes = replace(totals.history_bytes, decisions, 0)?;
        if format == 29 {
            continue;
        }
        let releases = read.open_table(crate::schema::TASK_SETTLEMENTS)?;
        let bytes = releases.get(key.value())?.ok_or("missing release index")?;
        totals.history_bytes = replace(totals.history_bytes, bytes.value().len() as u64, 0)?;
    }
    accounts.insert(
        "global",
        json::encode(&totals, "task accounting")?.as_slice(),
    )?;
    drop(accounts);
    write.commit()?;
    Ok(())
}

// Physical 40 encoded these fields in declaration order. Use the original
// envelope even if the current policy gains new choices.
pub(super) fn prior_policy(write: &redb::WriteTransaction, period: &str) -> TestResult {
    #[derive(serde::Serialize)]
    struct Policy<'a> {
        period: &'a str,
        admissions: u64,
        outputs: u64,
    }
    let policy = Policy {
        period,
        admissions: write.open_table(crate::schema::TASK_ADMISSIONS)?.len()?,
        outputs: write.open_table(crate::schema::TASK_OUTPUT_USAGE)?.len()?,
    };
    let bytes = json::encode(&policy, "workflow retention policy")?;
    write
        .open_table(crate::schema::TASK_RETENTION)?
        .insert("policy", bytes.as_slice())?;
    Ok(())
}

pub(super) fn queue_charge(read: &redb::ReadTransaction) -> TestResult<u64> {
    let mut total = 0;
    for row in read.open_table(crate::schema::TASK_EXPIRY_QUEUE)?.iter()? {
        let (key, value) = row?;
        // Only the global head and rotation cursor are store metadata.
        if !matches!(key.value(), "g" | "gc") {
            total = add(
                total,
                add(key.value().len() as u64, value.value().len() as u64)?,
            )?;
        }
    }
    Ok(total)
}

fn project(
    mut snapshot: WorkflowSnapshot,
    mut task_rows: BTreeMap<TaskId, Value>,
) -> Result<WorkflowImport, PersistenceError> {
    assert!(snapshot.work_index.is_none());
    snapshot.work_index = Some(json!({"tasks": task_rows.len()}));
    let fields = snapshot
        .document
        .as_object_mut()
        .ok_or_else(|| error::corruption("metadata missing"))?;
    assert_eq!(fields.get("schema_version"), Some(&json!(5)));
    let inputs = serde_json::from_value(
        fields
            .remove("inputs")
            .ok_or_else(|| error::corruption("embedded inputs missing"))?,
    )?;
    snapshot.document = current_document()?;
    if snapshot.activity.assess {
        assert_eq!(task_rows.len(), 201);
        let planner = task_rows
            .values_mut()
            .next_back()
            .and_then(Value::as_object_mut)
            .ok_or_else(|| error::corruption("missing planner"))?;
        assert_eq!(planner.get("id"), Some(&json!("planner")));
        planner.insert("legacy_planner".into(), true.into());
        snapshot.activity.assess = false;
    }
    Ok(WorkflowImport {
        snapshot,
        inputs,
        task_rows,
    })
}

fn index(
    _: &dyn WorkflowReader,
    snapshot: WorkflowSnapshot,
    physical: u32,
) -> Result<milkdrift_persistence::WorkflowIndexUpgrade, PersistenceError> {
    assert_eq!(physical, 25);
    Ok(crate::task::conversion::tests::projected(
        &snapshot,
        Some(json!({"tasks": snapshot.activity.task_count})),
    ))
}

fn inspect(
    config: &RedbStoreConfig,
    scratch: &Path,
    project: impl FnMut(
        WorkflowSnapshot,
        BTreeMap<TaskId, Value>,
    ) -> Result<WorkflowImport, PersistenceError>,
    verify: impl FnMut(&dyn WorkflowReader, WorkflowSnapshot) -> Result<(), PersistenceError>,
) -> Result<(String, u64, u64), PersistenceError> {
    LegacyCopy::inspect_tasks(
        config,
        scratch,
        |_| Err(error::corruption("unexpected inline task reader")),
        project,
        index,
        verify,
    )
}

fn check(reader: &dyn WorkflowReader, snapshot: WorkflowSnapshot) -> Result<(), PersistenceError> {
    assert_eq!(snapshot.document, current_document()?);
    assert_eq!(
        snapshot.work_index,
        Some(json!({"tasks":snapshot.activity.task_count}))
    );
    assert_eq!(snapshot.generation, 2);
    assert!(!snapshot.activity.assess);
    let values = reader.workflow_inputs(&snapshot.workflow, snapshot.generation)?;
    assert_eq!(values.get("optional"), Some(&TaskInputValue::Absent));
    assert_eq!(
        values.get("brief"),
        Some(&TaskInputValue::Text {
            text: "observed".into()
        })
    );
    let page = reader.workflow_tasks(&snapshot.workflow, snapshot.generation, None, 200)?;
    if snapshot.workflow.as_str() == "waiting-00" {
        assert_eq!(page.items.len(), 200);
        for (id, task) in page.items {
            if id.as_str() == "held" {
                assert_eq!(task, json!({"id":"held","legacy_planner":true}));
            } else {
                assert_eq!(task, json!({"id":id}));
            }
        }
        let last = reader.workflow_tasks(
            &snapshot.workflow,
            snapshot.generation,
            page.next.as_ref(),
            200,
        )?;
        assert_eq!(last.items.len(), 1);
        assert_eq!(
            last.items.first().map(|(_, task)| task),
            Some(&json!({"id":"planner","frozen":{"accepted_generation":1},"legacy_planner":true}))
        );
        assert!(last.next.is_none());
    } else {
        assert!(page.items.is_empty() && page.next.is_none());
    }
    let receipt = reader
        .workflow_receipt("actor", snapshot.workflow.as_str())?
        .ok_or_else(|| error::corruption("missing upgraded receipt"))?;
    assert_eq!(receipt.workflow, snapshot.workflow);
    assert_eq!(receipt.generation, 1);
    assert_eq!(receipt.acceptance.canonical_request.as_slice(), b"{}");
    assert_eq!(receipt.acceptance.result, json!({"saved":true}));
    Ok(())
}

#[test]
fn addressed_upgrade_checks_values_receipts_and_each_interruption_without_changing_the_source()
-> TestResult {
    let root = tempfile::tempdir()?;
    let scratch = private_test_directory()?;
    seed(root.path(), 1, source_tasks()?)?;
    let path = root.path().join(crate::store::DATABASE_FILENAME);
    let before = std::fs::read(&path)?;
    assert!(RedbStore::open(root.path()).is_err());
    for point in [
        FaultPoint::BeforeTaskProjectionCommit,
        FaultPoint::AfterTaskProjectionCommit,
        FaultPoint::BeforeTaskFormatCommit,
        FaultPoint::AfterTaskFormatCommit,
    ] {
        let mut config = RedbStoreConfig::new(root.path());
        config.faults = Arc::new(Interrupt(point));
        assert!(matches!(inspect(&config, scratch.path(), project, check),
            Err(PersistenceError::Corruption(message)) if message == "injected conversion interruption"));
        assert_eq!(std::fs::read(&path)?, before);
    }
    let mut config = RedbStoreConfig::new(root.path());
    let (digest, workflows, receipts) = inspect(&config, scratch.path(), project, check)?;
    assert_eq!((workflows, receipts), (1, 1));
    assert_eq!(digest, blake3::hash(&before).to_hex().as_str());
    config.workflow_limits.history_bytes = 1;
    assert!(matches!(
        inspect(&config, scratch.path(), project, check),
        Err(PersistenceError::Bounds { .. })
    ));
    assert_eq!(std::fs::read(&path)?, before);
    assert_eq!(std::fs::read_dir(scratch.path())?.count(), 0);
    Ok(())
}

#[test]
fn projection_cannot_rewrite_an_accepted_fact_or_leave_automatic_admission_enabled() -> TestResult {
    let root = tempfile::tempdir()?;
    let scratch = private_test_directory()?;
    seed(root.path(), 1, source_tasks()?)?;
    let path = root.path().join(crate::store::DATABASE_FILENAME);
    let before = std::fs::read(&path)?;
    let config = RedbStoreConfig::new(root.path());
    let refuse = |expected: &str, change: &dyn Fn(&mut WorkflowImport)| {
        let result = inspect(
            &config,
            scratch.path(),
            |old, tasks| {
                let mut projected = project(old, tasks)?;
                change(&mut projected);
                Ok(projected)
            },
            check,
        );
        assert!(matches!(result, Err(PersistenceError::Storage {
            class: StorageFailureClass::Corruption, message
        }) if message == expected));
    };
    let workflow = "conversion changed original workflow evidence";
    refuse(workflow, &|p| {
        p.inputs.remove("brief");
    });
    refuse(workflow, &|p| p.snapshot.activity.assess = true);
    refuse(workflow, &|p| p.snapshot.activity.expired_tasks = 1);
    refuse(workflow, &|p| p.snapshot.activity.schedule = true);
    refuse(workflow, &|p| {
        if let Some(fields) = p.snapshot.document.as_object_mut() {
            fields.insert("account".into(), Value::Null);
        }
    });
    refuse(workflow, &|p| p.snapshot.task_bytes = 0);
    refuse("projected work index differs from staged rows", &|p| {
        p.snapshot.work_index = Some(json!({"tasks":200}));
    });
    let task = "conversion changed original task evidence";
    let held = TaskId::new("held")?;
    let planner = TaskId::new("planner")?;
    let extra = TaskId::new("extra")?;
    refuse(task, &|p| {
        p.task_rows.remove(&planner);
    });
    refuse(task, &|p| {
        p.task_rows.insert(extra.clone(), json!({"id":"extra"}));
    });
    refuse(task, &|p| {
        p.task_rows.remove(&planner);
        p.task_rows.insert(extra.clone(), json!({"id":"extra"}));
    });
    refuse(task, &|p| {
        p.task_rows.insert(held.clone(), json!({"id":"held"}));
    });
    refuse(task, &|p| {
        p.task_rows.insert(
            planner.clone(),
            json!({
                "id":"planner","legacy_planner":true,"frozen":{"accepted_generation":2}
            }),
        );
    });
    assert_eq!(std::fs::read(&path)?, before);
    assert_eq!(std::fs::read_dir(scratch.path())?.count(), 0);
    Ok(())
}

#[test]
fn a_hold_may_only_be_added_to_a_row_without_the_marker() -> TestResult {
    let root = tempfile::tempdir()?;
    let scratch = private_test_directory()?;
    let mut tasks = source_tasks()?;
    tasks.insert(
        TaskId::new("planner")?,
        json!({
            "id":"planner","legacy_planner":false,"frozen":{"accepted_generation":1}
        }),
    );
    seed(root.path(), 1, tasks)?;
    let config = RedbStoreConfig::new(root.path());
    assert!(matches!(
        inspect(&config, scratch.path(), project, check),
        Err(PersistenceError::Storage { class: StorageFailureClass::Corruption, message })
        if message == "conversion changed original task evidence"
    ));
    Ok(())
}

#[test]
fn only_the_newly_held_row_changes_and_its_bytes_are_charged_once() -> TestResult {
    let root = tempfile::tempdir()?;
    let scratch = private_test_directory()?;
    seed(root.path(), 1, source_tasks()?)?;
    let mut config = RedbStoreConfig::new(root.path());
    let copy = scratch.path().join("guarded");
    drop(LegacyCopy::stage(&config, &copy)?);
    // Keep an independent view of the original encoded rows in the disposable
    // copy. No artifact or invocation charges are present in this fixture.
    let mut used = 0;
    {
        let db = Database::open(copy.join(crate::store::DATABASE_FILENAME))?;
        let source = db.begin_read()?;
        let previous = source.open_table(TASK_ROWS)?;
        let staged = convert(&db, db.begin_read()?, &config, project)?;
        assert_eq!(
            conversion::finish(&db, &config, staged, index, |_| Ok(()))?,
            (1, 1)
        );
        let read = db.begin_read()?;
        used = add(used, queue_charge(&read)?)?;
        for row in read.open_table(TASK_ROWS)?.iter()? {
            let (key, bytes) = row?;
            if key.value().ends_with("planner") {
                let envelope: Value = serde_json::from_slice(bytes.value())?;
                assert_eq!(envelope.pointer("/payload/generation"), Some(&json!(2)));
            } else {
                assert_eq!(
                    previous
                        .get(key.value())?
                        .ok_or("missing original task")?
                        .value(),
                    bytes.value()
                );
            }
            used = add(used, bytes.value().len() as u64)?;
        }
        for table in [
            TASK_WORKFLOWS,
            TASK_HEADERS,
            crate::schema::TASK_SETTLEMENTS,
        ] {
            let bytes = read
                .open_table(table)?
                .get("waiting-00")?
                .ok_or("missing record")?;
            used = add(used, bytes.value().len() as u64)?;
        }
        for definition in [
            TASK_INPUTS,
            crate::schema::TASK_DECISIONS,
            crate::schema::TASK_REFERENCES,
            crate::schema::TASK_INPUT_PINS,
            crate::schema::TASK_WAKES,
            crate::schema::TASK_CLOSED_LINEAGES,
            crate::schema::TASK_EXPIRED,
        ] {
            for row in read.open_table(definition)?.iter()? {
                let (key, bytes) = row?;
                used = add(
                    used,
                    add(key.value().len() as u64, bytes.value().len() as u64)?,
                )?;
            }
        }
        let bytes = read
            .open_table(TASK_ACCOUNTING)?
            .get("global")?
            .ok_or("missing charges")?;
        let totals: Accounting = json::decode(bytes.value(), "task accounting")?;
        assert_eq!(totals.history_bytes, used);
    }
    assert!(RedbStore::open(&copy).is_err());
    config.workflow_limits.history_bytes = used.checked_sub(1).ok_or("empty conversion")?;
    assert!(matches!(
        inspect(&config, scratch.path(), project, check),
        Err(PersistenceError::Bounds { .. })
    ));
    config.workflow_limits.history_bytes = used;
    inspect(&config, scratch.path(), project, check)?;
    Ok(())
}

#[test]
fn inspection_detects_a_changed_execution_file_before_returning_counts() -> TestResult {
    let root = tempfile::tempdir()?;
    let scratch = private_test_directory()?;
    seed(root.path(), 1, source_tasks()?)?;
    let relative = Path::new(crate::offline::EXECUTION_DIRECTORY).join("unfinished");
    let original = root.path().join(&relative);
    std::fs::create_dir_all(original.parent().ok_or("missing execution directory")?)?;
    std::fs::write(&original, b"task A")?;
    let config = RedbStoreConfig::new(root.path());
    let mut changed = false;
    let result = inspect(
        &config,
        scratch.path(),
        |snapshot, tasks| {
            // The workflow is projected after staging, before the inspection copy reopens.
            let mut copies = std::fs::read_dir(scratch.path()).map_err(error::io)?;
            let copy = copies
                .next()
                .ok_or_else(|| error::corruption("missing temporary copy"))?
                .map_err(error::io)?
                .path()
                .join("generation")
                .join(&relative);
            assert_eq!(std::fs::read(&copy).map_err(error::io)?, b"task A");
            std::fs::write(copy, b"task B").map_err(error::io)?;
            changed = true;
            project(snapshot, tasks)
        },
        check,
    );
    assert!(changed);
    assert!(
        matches!(
            result,
            Err(PersistenceError::Storage {
                class: StorageFailureClass::Corruption,
                ..
            })
        ),
        "unexpected verification outcome {result:?}"
    );
    assert_eq!(std::fs::read(original)?, b"task A");
    assert_eq!(std::fs::read_dir(scratch.path())?.count(), 0);
    let (_, workflows, receipts) = inspect(&config, scratch.path(), project, check)?;
    assert_eq!((workflows, receipts), (1, 1));
    Ok(())
}

#[test]
fn reopened_workflows_are_checked_across_pages_before_returning_counts() -> TestResult {
    let root = tempfile::tempdir()?;
    let scratch = private_test_directory()?;
    seed(root.path(), 33, source_tasks()?)?;
    let path = root.path().join(crate::store::DATABASE_FILENAME);
    let before = std::fs::read(&path)?;
    let config = RedbStoreConfig::new(root.path());
    let mut verified = Vec::new();
    let refused = inspect(&config, scratch.path(), project, |reader, snapshot| {
        verified.push(snapshot.workflow.to_string());
        check(reader, snapshot)?;
        if verified.len() == 33 {
            assert!(matches!(
                LegacyCopy::stage(&config, &scratch.path().join("contested")),
                Err(PersistenceError::Storage {
                    class: StorageFailureClass::OwnerBusy,
                    ..
                })
            ));
            return Err(PersistenceError::InvalidDocument(
                "rejected last workflow".into(),
            ));
        }
        Ok(())
    });
    assert!(
        matches!(refused, Err(PersistenceError::InvalidDocument(message))
        if message == "rejected last workflow")
    );
    for (index, id) in verified.iter().enumerate() {
        assert_eq!(id, &format!("waiting-{index:02}"));
    }
    assert_eq!(std::fs::read(&path)?, before);
    assert_eq!(std::fs::read_dir(scratch.path())?.count(), 0);

    let mut retried = Vec::new();
    let (_, workflows, receipts) =
        inspect(&config, scratch.path(), project, |reader, snapshot| {
            retried.push(snapshot.workflow.to_string());
            check(reader, snapshot)
        })?;
    assert_eq!((workflows, receipts), (33, 33));
    assert_eq!(retried, verified);
    assert_eq!(std::fs::read(&path)?, before);
    assert_eq!(std::fs::read_dir(scratch.path())?.count(), 0);
    Ok(())
}
