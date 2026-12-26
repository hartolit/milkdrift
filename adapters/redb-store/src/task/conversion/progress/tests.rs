use super::{
    Accounting, BTreeMap, Database, Phase, Progress, TASK_WORKFLOWS, TaskInputValue,
    WorkflowSnapshot, has_progress,
};
use crate::{
    json,
    schema::{TASK_INPUTS, TASK_ROWS},
    task::{
        conversion::{stored_task_digest, task_digest, tests::current_document},
        headers, import_inputs, proofs, rows, validate_snapshot,
    },
};
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_persistence::{TimestampMillis, WorkflowActivity};
use serde_json::Value;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn tasks(text: &str) -> TestResult<BTreeMap<TaskId, Value>> {
    Ok(BTreeMap::from([(
        TaskId::new("one")?,
        serde_json::json!({"id":"one","text":text}),
    )]))
}

fn inputs(text: &str) -> BTreeMap<String, TaskInputValue> {
    BTreeMap::from([("summary".into(), TaskInputValue::Text { text: text.into() })])
}

fn project(db: &Database, pass: &mut Progress, key: &str) -> TestResult<WorkflowSnapshot> {
    let mut totals = Accounting::default();
    assert!(!pass.restore(db, key, &mut totals, &mut 0)?);
    let mut snapshot = WorkflowSnapshot {
        workflow: WorkflowId::new(key)?,
        load: None,
        work_index: None,
        input_heads: Default::default(),
        generation: 2,
        title: "before".into(),
        description: String::new(),
        owner_actor: "actor".into(),
        updated_at: TimestampMillis::new(1),
        document: current_document()?,
        entered_invocations: vec![],
        managed_executions: vec![],
        activity: WorkflowActivity {
            task_count: 1,
            ..Default::default()
        },
        task_bytes: 0,
        unentered_output_bytes: 0,
        open_outputs: Default::default(),
        reserved_bytes: 0,
        reserved_receipts: 0,
    };
    let write = db.begin_write()?;
    // The projected rows still belong to the stopped physical generation.
    // Checking a resumed prefix must use the same historical evidence rules.
    write
        .open_table(crate::schema::METADATA)?
        .insert(crate::schema::SCHEMA_VERSION_KEY, 26)?;
    drop(write.open_table(crate::schema::WORKSPACE_BUDGETS)?);
    drop(write.open_table(crate::schema::WORKSPACE_USAGE)?);
    let rows = tasks("old")?;
    let expected = task_digest(&rows)?;
    rows::apply(&write, None, &mut snapshot, rows)?;
    let inputs = inputs("old");
    import_inputs(&write, &mut snapshot, &inputs)?;
    headers::replace(&write, None, &snapshot, 0)?;
    proofs::import(&write, &snapshot, 0)?;
    let bytes = json::encode(&snapshot, "task workflow")?;
    write
        .open_table(TASK_WORKFLOWS)?
        .insert(key, bytes.as_slice())?;
    totals.history_bytes = 700;
    pass.record(
        &write,
        key,
        &bytes,
        &totals,
        42,
        super::Source::Projection((expected, &inputs)),
    )?;
    write.commit()?;
    Ok(snapshot)
}

#[test]
fn retry_checks_both_snapshots_and_restores_each_account_once() -> TestResult {
    let root = tempfile::tempdir()?;
    let file = root.path().join("stage");
    let db = Database::create(&file)?;
    assert!(!has_progress(&db.begin_read()?)?);
    let mut pass = Progress::load(&db, Phase::Projection)?;
    let mut snapshot = project(&db, &mut pass, "a")?;
    pass.finish()?;

    let mut totals = Accounting::default();
    let mut output = 0;
    let mut index = Progress::load(&db, Phase::Index)?;
    assert!(!index.restore(&db, "a", &mut totals, &mut output)?);
    let before_index = json::encode(&snapshot, "task workflow")?;
    snapshot.reserved_bytes = 9000;
    snapshot.reserved_receipts = 2;
    snapshot.work_index = Some(serde_json::json!({"ready":["one"]}));
    snapshot.load = Some(Default::default());
    totals.active = snapshot.load;
    let bytes = json::encode(&snapshot, "task workflow")?;
    let write = db.begin_write()?;
    write
        .open_table(TASK_WORKFLOWS)?
        .insert("a", bytes.as_slice())?;
    crate::task::decisions::backfill(&write, &mut snapshot)?;
    crate::task::references::backfill(&write, &db.begin_read()?, &snapshot)?;
    let pins = crate::task::retention::backfill(&write, &db.begin_read()?, &snapshot)?;
    crate::task::expiry_queue::initialize(&write)?;
    let queue = crate::task::expiry_queue::backfill(&write, &db.begin_read()?, &snapshot)?;
    crate::task::references::lineages::apply(&write, None, &snapshot, std::iter::empty())?;
    crate::task::inputs::pins::backfill(&write, &db.begin_read()?, &snapshot.workflow)?;
    let pending = crate::task::settlements::backfill(&write, &db.begin_read()?, &snapshot)?;
    totals.history_bytes = crate::task::add(crate::task::add(731, pending)?, pins)?;
    totals.history_bytes = crate::task::add(totals.history_bytes, queue)?;
    crate::task::wakes::backfill(&write, &snapshot, &mut totals)?;
    let history = totals.history_bytes;
    index.record(
        &write,
        "a",
        &bytes,
        &totals,
        0,
        super::Source::Index(&before_index),
    )?;
    write.commit()?;
    drop(db);

    let db = Database::open(&file)?;
    assert!(has_progress(&db.begin_read()?)?);
    let mut resumed = Progress::load(&db, Phase::Projection)?;
    assert!(resumed.restore(&db, "a", &mut totals, &mut output)?);
    assert_eq!((totals.history_bytes, output), (700, 42));
    resumed.finish()?;
    let mut resumed = Progress::load(&db, Phase::Index)?;
    assert!(resumed.restore(&db, "a", &mut totals, &mut output)?);
    assert_eq!((totals.history_bytes, output), (history, 0));
    resumed.finish()?;

    snapshot.reserved_receipts = 1;
    let changed = json::encode(&snapshot, "task workflow")?;
    let write = db.begin_write()?;
    write
        .open_table(TASK_WORKFLOWS)?
        .insert("a", changed.as_slice())?;
    write.commit()?;
    for phase in [Phase::Projection, Phase::Index] {
        assert!(
            Progress::load(&db, phase)?
                .restore(&db, "a", &mut totals, &mut output)
                .is_err()
        );
    }
    snapshot.reserved_receipts = 2;
    snapshot.work_index = Some(serde_json::json!({"ready":["two"]}));
    let changed = json::encode(&snapshot, "task workflow")?;
    let write = db.begin_write()?;
    write
        .open_table(TASK_WORKFLOWS)?
        .insert("a", changed.as_slice())?;
    write.commit()?;
    let mut index = Progress::load(&db, Phase::Index)?;
    assert!(index.restore(&db, "a", &mut totals, &mut output).is_err());

    let write = db.begin_write()?;
    Progress::clear(&write)?;
    write.commit()?;
    assert!(!has_progress(&db.begin_read()?)?);
    Ok(())
}

#[test]
fn retry_refuses_an_older_task_generation_with_the_same_document() -> TestResult {
    let root = tempfile::tempdir()?;
    let db = Database::create(root.path().join("stage"))?;
    let mut pass = Progress::load(&db, Phase::Projection)?;
    let snapshot = project(&db, &mut pass, "a")?;
    pass.finish()?;

    let write = db.begin_write()?;
    assert!(write.delete_table(TASK_ROWS)?);
    let mut older = snapshot.clone();
    older.generation = 1;
    rows::apply(&write, None, &mut older, tasks("old")?)?;
    write.commit()?;
    let read = db.begin_read()?;
    assert_eq!(
        stored_task_digest(&read, &snapshot)?,
        task_digest(&tasks("old")?)?
    );
    validate_snapshot(&read, "a", snapshot)?;
    let mut pass = Progress::load(&db, Phase::Projection)?;
    assert!(
        pass.restore(&db, "a", &mut Accounting::default(), &mut 0)
            .is_err()
    );
    Ok(())
}

#[test]
fn retry_refuses_same_size_task_or_input_change_before_restoring_totals() -> TestResult {
    for change_task in [true, false] {
        let root = tempfile::tempdir()?;
        let db = Database::create(root.path().join("stage"))?;
        let mut pass = Progress::load(&db, Phase::Projection)?;
        let snapshot = project(&db, &mut pass, "a")?;
        pass.finish()?;
        let write = db.begin_write()?;
        let mut changed = snapshot.clone();
        if change_task {
            rows::apply(&write, Some(&snapshot), &mut changed, tasks("new")?)?;
        } else {
            assert!(write.delete_table(TASK_INPUTS)?);
            changed.input_heads.clear();
            import_inputs(&write, &mut changed, &inputs("new"))?;
        }
        assert_eq!(changed, snapshot);
        write.commit()?;
        let mut pass = Progress::load(&db, Phase::Projection)?;
        let mut totals = Accounting::default();
        let mut output = 0;
        assert!(pass.restore(&db, "a", &mut totals, &mut output).is_err());
        assert_eq!((totals.history_bytes, output), (0, 0));
    }
    Ok(())
}

#[test]
fn retry_refuses_a_gap_or_extra_workflow_in_the_committed_prefix() -> TestResult {
    let root = tempfile::tempdir()?;
    let db = Database::create(root.path().join("stage"))?;
    let mut pass = Progress::load(&db, Phase::Projection)?;
    project(&db, &mut pass, "a")?;
    pass.finish()?;
    let mut totals = Accounting::default();
    let mut pass = Progress::load(&db, Phase::Projection)?;
    assert!(pass.restore(&db, "a", &mut totals, &mut 0)?);
    project(&db, &mut pass, "b")?;
    pass.finish()?;
    let mut pass = Progress::load(&db, Phase::Projection)?;
    for key in ["a", "b"] {
        assert!(pass.restore(&db, key, &mut totals, &mut 0)?);
    }
    pass.finish()?;
    let mut pass = Progress::load(&db, Phase::Projection)?;
    assert!(pass.restore(&db, "a", &mut totals, &mut 0)?);
    assert!(pass.finish().is_err());

    let write = db.begin_write()?;
    assert!(
        write
            .open_table(Phase::Projection.table())?
            .remove("a")?
            .is_some()
    );
    write.commit()?;
    for first in ["a", "b"] {
        let mut pass = Progress::load(&db, Phase::Projection)?;
        assert!(pass.restore(&db, first, &mut totals, &mut 0).is_err());
    }
    Ok(())
}
