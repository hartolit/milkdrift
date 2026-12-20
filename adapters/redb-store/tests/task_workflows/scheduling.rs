use super::{commit, config, producer};
use milkdrift_blueprint::{TaskId, TaskInputValue, WorkflowId};
use milkdrift_persistence::{
    NativePathClaim, NativePathClaimStore, NativePathRoot, PersistenceError, SchedulingBudget,
    SchedulingRead::{self, Exhausted, Ready},
    StorageFailureClass, WorkflowInputBinding, WorkflowReader, WorkflowStore,
};
use milkdrift_redb_store::RedbStore;
use redb::{Database, ReadTransaction, ReadableTable, TableDefinition};
use serde_json::{Value, json};
use std::collections::BTreeMap;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
type Table = TableDefinition<'static, &'static str, &'static [u8]>;
const SNAPSHOTS: Table = Table::new("milkdrift.v1.tasks.workflows");
const HEADERS: Table = Table::new("milkdrift.v2.tasks.headers");
const INPUTS: Table = Table::new("milkdrift.v2.tasks.inputs");
const TASKS: Table = Table::new("milkdrift.v2.tasks.rows");
const FACTS: Table = Table::new("milkdrift.v2.tasks.facts");
const PROOFS: Table = Table::new("milkdrift.v2.tasks.proofs");
const CLAIMS: Table = Table::new("milkdrift.v1.host.native_path_claims");

fn ready<T>(result: SchedulingRead<T>) -> TestResult<T> {
    match result {
        Ready(value) => Ok(value),
        Exhausted => Err("expected the next scheduling row to fit".into()),
    }
}

fn size(read: &ReadTransaction, table: Table, key: &str) -> TestResult<u64> {
    let table = read.open_table(table)?;
    let row = table.get(key)?.ok_or("missing fixture row")?;
    Ok(row.value().len() as u64)
}

// Preserve the length so that the last byte of the allowance alone
// determines whether the damaged row can be decoded.
fn damage(write: &redb::WriteTransaction, table: Table, key: &str) -> TestResult<u64> {
    let mut table = write.open_table(table)?;
    let mut bytes = table
        .get(key)?
        .ok_or("missing fixture row")?
        .value()
        .to_vec();
    *bytes.first_mut().ok_or("empty fixture row")? = b'!';
    table.insert(key, bytes.as_slice())?;
    Ok(bytes.len() as u64)
}

fn damage_error<T>(
    bytes: u64,
    read: impl Fn(&mut SchedulingBudget) -> Result<SchedulingRead<T>, PersistenceError>,
) -> TestResult<PersistenceError> {
    let mut short = SchedulingBudget::new(1, bytes - 1);
    assert!(matches!(read(&mut short)?, Exhausted));
    let mut full = SchedulingBudget::new(1, bytes);
    let Err(error) = read(&mut full) else {
        return Err("a fully charged read failed to detect the damaged row".into());
    };
    assert_eq!(full.bytes(), 0);
    Ok(error)
}

fn check_damage<T>(
    bytes: u64,
    read: impl Fn(&mut SchedulingBudget) -> Result<SchedulingRead<T>, PersistenceError>,
) -> TestResult {
    assert!(matches!(
        damage_error(bytes, read)?,
        PersistenceError::Corruption(_)
    ));
    Ok(())
}

fn binding(name: &str, text: &str) -> WorkflowInputBinding {
    WorkflowInputBinding {
        name: name.into(),
        value: TaskInputValue::Text { text: text.into() },
    }
}

#[test]
fn snapshot_current_inputs_and_missing_points_share_one_turn() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let id = WorkflowId::new("brief")?;
    let mut create = commit("brief", 1, Some("create"))?;
    create.input_bindings = vec![binding("a", "old"), binding("b", "second")];
    store.commit_workflow(create)?;
    let old = store.workflow(&id)?.ok_or("no workflow")?;
    let mut edit = commit("brief", 2, Some("edit"))?;
    edit.input_bindings = vec![binding("a", "intermediate"), binding("a", "current")];
    store.commit_workflow(edit)?;
    let ordinary = store.workflow(&id)?.ok_or("missing updated workflow")?;
    let missing = TaskId::new("missing")?;
    drop(store);

    // Measure the actual latest rows. The first name has the later address.
    let (snapshot, header, first, second) = {
        let db = Database::open(root.path().join("milkdrift.redb"))?;
        let read = db.begin_read()?;
        (
            size(&read, SNAPSHOTS, "brief")?,
            size(&read, HEADERS, "brief")?,
            size(&read, INPUTS, "5:brief:00000000000000000002:00001")?,
            size(&read, INPUTS, "5:brief:00000000000000000001:00001")?,
        )
    };
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut short = SchedulingBudget::new(1, snapshot - 1);
    assert!(matches!(
        store.scheduling_snapshot(&id, &mut short)?,
        Exhausted
    ));
    let mut turn = SchedulingBudget::new(3, snapshot + 2 * header + first);
    let mut selected =
        ready(store.scheduling_snapshot(&id, &mut turn)?)?.ok_or("missing snapshot")?;
    assert_eq!(selected, ordinary);
    selected.document = Value::Null;
    assert!(ready(store.scheduling_task(&id, 2, &missing, &mut turn)?)?.is_none());
    assert_eq!((turn.rows(), turn.bytes()), (1, header + first));
    let inputs = ready(store.scheduling_inputs(&selected, None, &mut turn)?)?;
    assert_eq!(
        inputs,
        BTreeMap::from([("a".into(), binding("a", "current").value)])
    );
    assert_eq!((turn.rows(), turn.bytes()), (0, 0));
    let unknown = WorkflowId::new("missing")?;
    assert!(matches!(
        store.scheduling_snapshot(&unknown, &mut turn)?,
        Exhausted
    ));
    let mut empty = SchedulingBudget::new(1, 0);
    assert!(ready(store.scheduling_snapshot(&unknown, &mut empty)?)?.is_none());
    assert_eq!(empty.rows(), 0);

    let mut short = SchedulingBudget::new(1, header + second - 1);
    assert!(matches!(
        store.scheduling_inputs(&selected, Some("a"), &mut short)?,
        Exhausted
    ));
    let mut next = SchedulingBudget::new(1, header + second);
    let rest = ready(store.scheduling_inputs(&selected, Some("a"), &mut next)?)?;
    assert_eq!(
        rest,
        BTreeMap::from([("b".into(), binding("b", "second").value)])
    );
    assert_eq!((next.rows(), next.bytes()), (0, 0));

    let mut budget = SchedulingBudget::new(4, 4 * header + first + second);
    assert!(matches!(
        store.scheduling_inputs(&old, None, &mut budget),
        Err(PersistenceError::WorkflowGenerationConflict {
            actual: Some(2),
            ..
        })
    ));
    assert!(matches!(
        store.scheduling_task(&id, 1, &missing, &mut budget),
        Err(PersistenceError::WorkflowGenerationConflict {
            actual: Some(2),
            ..
        })
    ));
    assert!(matches!(
        store.scheduling_page(&id, 1, None, 1, &mut budget),
        Err(PersistenceError::WorkflowGenerationConflict {
            actual: Some(2),
            ..
        })
    ));
    let wrong = *selected.input_heads.get("b").ok_or("missing second head")?;
    selected.input_heads.insert("a".into(), wrong);
    assert!(matches!(
        store.scheduling_inputs(&selected, None, &mut budget),
        Err(PersistenceError::Storage {
            class: StorageFailureClass::Corruption,
            ..
        })
    ));
    Ok(())
}

#[test]
fn a_short_page_resumes_before_the_task_whose_history_did_not_fit() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut create = commit("brief", 1, None)?;
    let id = create.snapshot.workflow.clone();
    let a = TaskId::new("a")?;
    let b = TaskId::new("b")?;
    let c = TaskId::new("c")?;
    create.snapshot.activity.task_count = 3;
    create.task_rows.insert(a.clone(), json!({"id":"a"}));
    create.task_rows.insert(
        b.clone(),
        json!({
            "id":"b", "version":1, "previous_definitions":[],
            "definition":{"instructions":"x".repeat(2 * 1024 * 1024)}, "frozen":null, "result":null
        }),
    );
    create.task_rows.insert(c.clone(), json!({"id":"c"}));
    store.commit_workflow(create)?;
    let ordinary = store.workflow_tasks(&id, 1, Some(&a), 2)?;
    assert_eq!(ordinary.items.len(), 1);
    assert_eq!(ordinary.next.as_ref(), Some(&b));
    drop(store);
    let (header, first, compact, expansion) = {
        let db = Database::open(root.path().join("milkdrift.redb"))?;
        let read = db.begin_read()?;
        (
            size(&read, HEADERS, "brief")?,
            size(&read, TASKS, "5:briefa")?,
            size(&read, TASKS, "5:briefb")?,
            2 * size(&read, FACTS, "5:brief1:bd001")? + 1024,
        )
    };
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut one = SchedulingBudget::new(1, header + first + compact + expansion);
    let by_rows = ready(store.scheduling_page(&id, 1, None, 3, &mut one)?)?;
    assert_eq!(by_rows.next.as_ref(), Some(&a));
    assert_eq!((one.rows(), one.bytes()), (0, compact + expansion));
    let mut turn = SchedulingBudget::new(3, header + first + compact);
    let prefix = ready(store.scheduling_page(&id, 1, None, 3, &mut turn)?)?;
    assert_eq!(prefix.items, vec![(a.clone(), json!({"id":"a"}))]);
    assert_eq!(prefix.next.as_ref(), Some(&a));
    assert_eq!(turn.bytes(), 0);
    let exact = header + compact + expansion;
    let mut short = SchedulingBudget::new(2, exact - 1);
    assert!(matches!(
        store.scheduling_page(&id, 1, prefix.next.as_ref(), 2, &mut short)?,
        Exhausted
    ));
    let mut turn = SchedulingBudget::new(1, exact);
    let page = ready(store.scheduling_page(&id, 1, prefix.next.as_ref(), 2, &mut turn)?)?;
    assert_eq!(page.items, ordinary.items);
    assert_eq!(page.next, ordinary.next);
    assert_eq!((turn.rows(), turn.bytes()), (0, 0));
    let mut turn = SchedulingBudget::new(1, exact);
    let last = ready(store.scheduling_page(&id, 1, page.next.as_ref(), 2, &mut turn)?)?;
    assert_eq!(last.items, vec![(c, json!({"id":"c"}))]);
    assert_eq!(last.next, None);
    for limit in [0, 201] {
        assert!(matches!(
            store.scheduling_page(&id, 1, None, limit, &mut turn),
            Err(PersistenceError::Bounds { .. })
        ));
    }
    Ok(())
}

#[test]
fn task_proofs_and_open_claims_must_fit_and_match_before_returning_a_row() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut create = commit("brief", 1, None)?;
    let id = create.snapshot.workflow.clone();
    producer(&mut create, "one", 1000)?;
    let task = TaskId::new("task-one")?;
    let row = create.task_rows.get_mut(&task).ok_or("missing producer")?;
    let dispatch = row
        .pointer_mut("/frozen/dispatch")
        .and_then(Value::as_object_mut)
        .ok_or("missing dispatch")?;
    dispatch.insert(
        "native_path_claims".into(),
        json!([{"path":root.path(),"write":false}]),
    );
    let expected = row.clone();
    store.claim_native_paths(&NativePathClaim {
        owner: "attempt-task-one".into(),
        roots: vec![NativePathRoot {
            requested: root.path().to_owned(),
            physical: root.path().to_owned(),
            identity: "fixture".into(),
            write: false,
        }],
    })?;
    store.commit_workflow(create)?;
    drop(store);

    let exact = {
        let db = Database::open(root.path().join("milkdrift.redb"))?;
        let read = db.begin_read()?;
        let mut facts = 0;
        for item in read.open_table(FACTS)?.iter()? {
            facts += item?.1.value().len() as u64;
        }
        size(&read, HEADERS, "brief")?
            + size(&read, TASKS, "5:brieftask-one")?
            + 2 * facts
            + 1024
            + size(&read, PROOFS, "5:briefone")?
            + size(&read, CLAIMS, "attempt-task-one")?
    };
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut turn = SchedulingBudget::new(1, exact);
    let selected = ready(store.scheduling_task(&id, 1, &task, &mut turn)?)?;
    assert_eq!(selected, Some(expected));
    assert_eq!((turn.rows(), turn.bytes()), (0, 0));
    drop(store);

    let db = Database::open(root.path().join("milkdrift.redb"))?;
    let write = db.begin_write()?;
    let claim = damage(&write, CLAIMS, "attempt-task-one")?;
    write.commit()?;
    drop(db);
    let store = RedbStore::open_with_config(config(root.path()))?;
    check_damage(exact, |budget| store.scheduling_task(&id, 1, &task, budget))?;
    check_damage(exact, |budget| {
        store.scheduling_page(&id, 1, None, 1, budget)
    })?;
    drop(store);

    let db = Database::open(root.path().join("milkdrift.redb"))?;
    let write = db.begin_write()?;
    damage(&write, PROOFS, "5:briefone")?;
    write.commit()?;
    drop(db);
    let store = RedbStore::open_with_config(config(root.path()))?;
    check_damage(exact - claim, |budget| {
        store.scheduling_task(&id, 1, &task, budget)
    })
}

#[test]
fn each_stage_waits_for_its_allowance_before_decoding_damaged_bytes() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open_with_config(config(root.path()))?;
    let mut create = commit("brief", 1, Some("create"))?;
    let id = create.snapshot.workflow.clone();
    let a = TaskId::new("a")?;
    let b = TaskId::new("b")?;
    create.snapshot.activity.task_count = 2;
    create.task_rows.insert(a.clone(), json!({"id":"a"}));
    create.task_rows.insert(b.clone(), json!({
        "id":"b", "version":1, "previous_definitions":[], "definition":{}, "frozen":null, "result":null
    }));
    create.input_bindings.push(binding("a", "initial"));
    store.commit_workflow(create)?;
    let snapshot = store.workflow(&id)?.ok_or("missing workflow")?;
    let other = WorkflowId::new("other")?;
    store.commit_workflow(commit("other", 1, None)?)?;
    drop(store);

    let db = Database::open(root.path().join("milkdrift.redb"))?;
    let header = size(&db.begin_read()?, HEADERS, "brief")?;
    let compact = size(&db.begin_read()?, TASKS, "5:briefb")?;
    let write = db.begin_write()?;
    let guard = damage(&write, HEADERS, "other")?;
    let envelope = damage(&write, SNAPSHOTS, "brief")?;
    let input = damage(&write, INPUTS, "5:brief:00000000000000000001:00000")?;
    let task = damage(&write, TASKS, "5:briefa")?;
    let fact = damage(&write, FACTS, "5:brief1:bd001")?;
    write.commit()?;
    drop(db);

    let store = RedbStore::open_with_config(config(root.path()))?;
    check_damage(guard, |budget| store.scheduling_task(&other, 1, &a, budget))?;
    check_damage(envelope, |budget| store.scheduling_snapshot(&id, budget))?;
    check_damage(header + input, |budget| {
        store.scheduling_inputs(&snapshot, None, budget)
    })?;
    check_damage(header + task, |budget| {
        store.scheduling_page(&id, 1, None, 1, budget)
    })?;
    // The inventory digest is checked before decoding individual facts.
    let error = damage_error(header + compact + 2 * fact + 1024, |budget| {
        store.scheduling_task(&id, 1, &b, budget)
    })?;
    assert!(matches!(
        error,
        PersistenceError::Storage {
            class: StorageFailureClass::Corruption,
            ..
        }
    ));
    Ok(())
}
