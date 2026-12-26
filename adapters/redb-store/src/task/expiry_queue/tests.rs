use super::{
    CURSOR, GLOBAL, PENDING, Selection, Slot, TASK_EXPIRY_QUEUE, add, advance, apply, backfill,
    check, check_owner, first, initialize, links, oldest, rearm, rows, select, update, validate,
};
use crate::RedbStore;
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_persistence::{
    TimestampMillis, WorkflowActivity, WorkflowCommit, WorkflowSnapshot, WorkflowStore,
};
use redb::ReadableTable;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const LAST: TimestampMillis = TimestampMillis::new(u64::MAX);

fn seed(store: &RedbStore, id: &str, tasks: &[(&str, u64)]) -> TestResult<WorkflowSnapshot> {
    let workflow = WorkflowId::new(id)?;
    let mut task_rows = BTreeMap::new();
    for &(task, time) in tasks {
        task_rows.insert(
            TaskId::new(task)?,
            json!({"id":task, "state":"stopped", "ended_at":time}),
        );
    }
    store.commit_workflow(WorkflowCommit {
        released_pins: Default::default(),
        project_id: None,
        project_guard: None,
        method_activation: None,
        snapshot: WorkflowSnapshot {
            workflow: workflow.clone(),
            generation: 1,
            title: id.into(),
            description: String::new(),
            owner_actor: "owner".into(),
            updated_at: TimestampMillis::new(tasks.iter().map(|pair| pair.1).max().unwrap_or(1)),
            document: json!({}),
            activity: WorkflowActivity {
                task_count: u32::try_from(tasks.len())?,
                ..Default::default()
            },
            load: None,
            work_index: None,
            input_heads: Default::default(),
            entered_invocations: vec![],
            managed_executions: vec![],
            open_outputs: Default::default(),
            unentered_output_bytes: 0,
            task_bytes: 0,
            reserved_bytes: 0,
            reserved_receipts: 0,
        },
        expected_generation: None,
        command: None,
        input_bindings: vec![],
        lineage_changes: Default::default(),
        task_rows,
    })?;
    store
        .workflow(&workflow)?
        .ok_or_else(|| "missing workflow".into())
}

fn inspect(store: &RedbStore, snapshots: &[&WorkflowSnapshot]) -> TestResult<u64> {
    let read = store.database().begin_read()?;
    validate(&read)?;
    let mut physical = 0;
    for row in read.open_table(TASK_EXPIRY_QUEUE)?.iter()? {
        let (key, value) = row?;
        check_owner(&read, key.value())?;
        if !matches!(key.value(), GLOBAL | CURSOR) {
            physical = add(
                physical,
                add(key.value().len() as u64, value.value().len() as u64)?,
            )?;
        }
    }
    let mut charged = 0;
    for snapshot in snapshots {
        charged = add(charged, check(&read, snapshot)?)?;
    }
    assert_eq!(charged, physical);
    Ok(charged)
}

fn next(store: &RedbStore) -> TestResult<Selection> {
    select(&store.database().begin_read()?, LAST, &[])?.ok_or_else(|| "no expiry turn".into())
}

fn park(store: &RedbStore, selected: &Selection) -> TestResult {
    let write = store.database().begin_write()?;
    advance(&write, selected, true)?;
    write.commit()?;
    Ok(())
}

#[test]
fn unstoreable_evidence_parks_one_task_and_leaves_the_next_workflow_due() -> TestResult {
    use milkdrift_persistence::{MAX_EXPIRED_TASK_BYTES, WorkflowExpiryProjection};

    let root = tempfile::tempdir()?;
    let store = RedbStore::open(root.path())?;
    let full = seed(&store, "full", &[("oversize", 1)])?;
    let other = seed(&store, "other", &[("ordinary", 2)])?;
    let project = |candidate: milkdrift_persistence::WorkflowExpiryCandidate| {
        let payload = if candidate.task.as_str() == "oversize" {
            "x".repeat(MAX_EXPIRED_TASK_BYTES)
        } else {
            String::new()
        };
        Ok(Some(WorkflowExpiryProjection {
            snapshot: candidate.snapshot,
            compact: json!({"generation":2, "payload":payload}),
        }))
    };
    let sample = store.preview_workflow_retention(Some(1), project)?;
    assert_eq!((sample.eligible_tasks, sample.protected_tasks), (1, 1));
    assert_eq!(next(&store)?.workflow, full.workflow);
    assert!(store.collect_due_workflow_task(&[], project)?);
    drop(store);
    let store = RedbStore::open(root.path())?;
    assert_eq!(next(&store)?.workflow, other.workflow);
    assert_eq!(store.workflow(&full.workflow)?.as_ref(), Some(&full));
    inspect(&store, &[&full, &other])?;
    Ok(())
}

#[test]
fn rotation_survives_reopen_in_front_of_a_continually_rearmed_neighbor() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open(root.path())?;
    assert!(oldest(&store.database().begin_read()?)?.is_none());
    let busy = seed(&store, "w", &[("r:1", 2), ("r", 2), ("early", 1)])?;
    let other = seed(&store, "w:1", &[("slow", 10)])?;
    let last = seed(&store, "end", &[("final", 11)])?;
    let snapshots = [&busy, &other, &last];
    let charge = inspect(&store, &snapshots)?;
    let selected = next(&store)?;
    assert_eq!(selected.workflow, busy.workflow);
    assert_eq!(selected.task.as_str(), "early");
    park(&store, &selected)?;
    assert!(park(&store, &selected).is_err());
    assert_eq!(
        oldest(&store.database().begin_read()?)?,
        Some(TimestampMillis::new(2))
    );
    drop(store);

    let store = RedbStore::open(root.path())?;
    let write = store.database().begin_write()?;
    rearm(&write, &busy.workflow, 1, &selected.task)?;
    write.commit()?;
    assert_eq!(
        oldest(&store.database().begin_read()?)?,
        Some(TimestampMillis::new(1))
    );
    for (workflow, task) in [
        (&other.workflow, "slow"),
        (&last.workflow, "final"),
        (&busy.workflow, "early"),
        (&busy.workflow, "r"),
        (&busy.workflow, "r:1"),
    ] {
        let item = next(&store)?;
        assert_eq!(&item.workflow, workflow);
        assert_eq!(item.task.as_str(), task);
        park(&store, &item)?;
        assert_eq!(inspect(&store, &snapshots)?, charge);
    }
    let read = store.database().begin_read()?;
    assert!(oldest(&read)?.is_none());
    assert!(select(&read, LAST, &[])?.is_none());
    Ok(())
}

#[test]
fn partial_selections_skip_only_their_own_generation_and_respect_the_cutoff() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open(root.path())?;
    let a = seed(&store, "a", &[("a", 0)])?;
    let b = seed(&store, "b", &[("b", 0)])?;
    let c = seed(&store, "c", &[("c", 1)])?;
    let d = seed(&store, "d", &[("d", u64::MAX)])?;
    let read = store.database().begin_read()?;
    let held = [(&a.workflow, 1), (&b.workflow, 1), (&c.workflow, 1)];
    assert!(select(&read, LAST, &[(&a.workflow, 1); 4]).is_err());
    assert!(select(&read, TimestampMillis::new(1), &held)?.is_none());
    let item = select(&read, LAST, &held)?.ok_or("lost final deadline")?;
    assert_eq!(item.workflow, d.workflow);
    assert_eq!(item.ended_at, LAST);
    let stale = select(&read, TimestampMillis::new(0), &[(&a.workflow, 2)])?
        .ok_or("obsolete selection blocked this generation")?;
    assert_eq!(stale.workflow, a.workflow);
    park(&store, &item)?;
    let current = store.database().begin_read()?;
    assert!(select(&current, LAST, &held)?.is_none());
    assert_eq!(next(&store)?.workflow, a.workflow);
    Ok(())
}

#[test]
fn unrelated_edits_leave_parked_siblings_in_place_and_only_named_releases_wake() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open(root.path())?;
    let old = seed(&store, "owner", &[("a", 1), ("b", 2)])?;
    let charge = inspect(&store, &[&old])?;
    for _ in 0..2 {
        park(&store, &next(&store)?)?;
    }
    let mut changed = old;
    changed.generation = 2;
    changed.title.push('!');
    store.commit_workflow(WorkflowCommit {
        released_pins: Default::default(),
        project_id: None,
        project_guard: None,
        method_activation: None,
        snapshot: changed.clone(),
        expected_generation: Some(1),
        command: None,
        input_bindings: vec![],
        task_rows: Default::default(),
        lineage_changes: Default::default(),
    })?;
    assert!(oldest(&store.database().begin_read()?)?.is_none());
    assert_eq!(inspect(&store, &[&changed])?, charge);
    let b = TaskId::new("b")?;
    let write = store.database().begin_write()?;
    assert!(rearm(&write, &changed.workflow, 1, &b).is_err());
    write.abort()?;
    let write = store.database().begin_write()?;
    let mut later = changed.clone();
    later.generation = 3;
    let movement = apply(
        &write,
        Some(&changed),
        &later,
        &BTreeMap::new(),
        &BTreeSet::from([b.clone()]),
        None,
    )?;
    assert_eq!(movement.charge(charge)?, charge);
    let base = rows::prefix(&changed.workflow);
    let task = first(&write.open_table(TASK_EXPIRY_QUEUE)?, &base)?;
    assert_eq!(task, Some((TimestampMillis::new(2), b.clone())));
    write.abort()?;
    assert!(oldest(&store.database().begin_read()?)?.is_none());

    let write = store.database().begin_write()?;
    rearm(&write, &changed.workflow, 2, &b)?;
    write.commit()?;
    let selected = next(&store)?;
    assert_eq!(selected.task, b);
    let write = store.database().begin_write()?;
    advance(&write, &selected, false)?;
    let expired = apply(
        &write,
        Some(&changed),
        &later,
        &BTreeMap::new(),
        &BTreeSet::new(),
        Some((&b, selected.ended_at)),
    )?;
    assert!(expired.charge(charge)? < charge);
    assert!(first(&write.open_table(TASK_EXPIRY_QUEUE)?, &base)?.is_none());
    write.abort()?;
    assert_eq!(next(&store)?.task, b);
    assert_eq!(inspect(&store, &[&changed])?, charge);
    Ok(())
}

#[test]
fn adoption_rebuilds_every_settlement_once_with_the_same_charge() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open(root.path())?;
    let empty = seed(&store, "empty", &[])?;
    let saved = seed(&store, "saved", &[("early", 10), ("late", 20)])?;
    let charge = inspect(&store, &[&empty, &saved])?;
    let read = store.database().begin_read()?;
    let write = store.database().begin_write()?;
    assert!(write.delete_table(TASK_EXPIRY_QUEUE)?);
    initialize(&write)?;
    let first = backfill(&write, &read, &empty)?;
    write.commit()?;
    let write = store.database().begin_write()?;
    assert!(initialize(&write).is_err());
    assert!(backfill(&write, &read, &empty).is_err());
    write.abort()?;
    let write = store.database().begin_write()?;
    let second = backfill(&write, &read, &saved)?;
    write.commit()?;
    assert_eq!(add(first, second)?, charge);
    assert_eq!(inspect(&store, &[&empty, &saved])?, charge);
    assert_eq!(next(&store)?.task.as_str(), "early");
    Ok(())
}

#[test]
fn lost_positions_and_damaged_links_never_look_like_a_quiet_queue() -> TestResult {
    for key in [
        GLOBAL.to_owned(),
        CURSOR.to_owned(),
        format!("{PENDING}{:020}brief", 3),
        Slot::new("5:brief", &TaskId::new("task")?, TimestampMillis::new(3)).pending,
    ] {
        for missing in [true, false] {
            let root = tempfile::tempdir()?;
            let store = RedbStore::open(root.path())?;
            let saved = seed(&store, "brief", &[("task", 3)])?;
            let write = store.database().begin_write()?;
            {
                let mut table = write.open_table(TASK_EXPIRY_QUEUE)?;
                if missing {
                    assert!(table.remove(key.as_str())?.is_some());
                } else {
                    assert!(table.insert(key.as_str(), [0_u8; 32].as_slice())?.is_some());
                }
            }
            write.commit()?;
            let read = store.database().begin_read()?;
            assert!(validate(&read).is_err());
            assert!(select(&read, LAST, &[]).is_err());
            assert!(oldest(&read).is_err());
            assert!(check(&read, &saved).is_err());
        }
    }
    Ok(())
}

#[test]
fn intact_links_cannot_hide_a_duplicate_or_unowned_settlement() -> TestResult {
    for extra in ["first", "extra"] {
        let root = tempfile::tempdir()?;
        let store = RedbStore::open(root.path())?;
        let saved = seed(&store, "brief", &[("first", 3)])?;
        let task = TaskId::new(extra)?;
        let write = store.database().begin_write()?;
        update(&write, &saved.workflow, Some(1), 1, |table, base, delta| {
            let slot = Slot::new(base, &task, TimestampMillis::new(3));
            links::insert(table, base, &slot.parked, "", delta)
        })?;
        write.commit()?;
        assert!(check(&store.database().begin_read()?, &saved).is_err());
    }
    Ok(())
}

#[test]
fn adoption_revisits_parked_pages_once_across_restart_and_restores_rotation() -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open(root.path())?;
    let names = (0..35).map(|id| format!("one-{id}")).collect::<Vec<_>>();
    let tasks = names
        .iter()
        .map(|name| (name.as_str(), 2))
        .collect::<Vec<_>>();
    let first = seed(&store, "a:root", &tasks)?;
    let second = seed(&store, "b", &[("later", 3)])?;
    for _ in 0..36 {
        park(&store, &next(&store)?)?;
    }
    let pending = seed(&store, "c", &[("ready", 5), ("protected", 6)])?;
    let neighbor = seed(&store, "d", &[("next", 7)])?;
    park(&store, &next(&store)?)?;
    assert_eq!(next(&store)?.workflow, neighbor.workflow);
    let snapshots = [&first, &second, &pending, &neighbor];
    let charge = inspect(&store, &snapshots)?;
    let cursor = super::original_cursor(&store.database().begin_read()?)?;
    super::check_adoption(&store.database().begin_read()?, false)?;
    assert!(super::check_adoption(&store.database().begin_read()?, true).is_err());
    let write = store.database().begin_write()?;
    super::start_revisit(&write)?;
    assert!(super::start_revisit(&write).is_err());
    write.commit()?;
    super::check_adoption(&store.database().begin_read()?, true)?;
    assert!(super::check_adoption(&store.database().begin_read()?, false).is_err());
    assert_eq!(
        super::original_cursor(&store.database().begin_read()?)?,
        cursor
    );
    let write = store.database().begin_write()?;
    assert!(super::resume(&store.database().begin_read()?, &write)?);
    write.abort()?;
    assert_eq!(
        super::original_cursor(&store.database().begin_read()?)?,
        cursor
    );
    assert!(store.collect_due_workflow_task(&[], |_| Err(super::invalid()))?);
    assert!(super::original_cursor(&store.database().begin_read()?).is_err());
    for expected in [false, true] {
        assert!(super::check_adoption(&store.database().begin_read()?, expected).is_err());
    }
    assert_eq!(inspect(&store, &snapshots)?, charge);
    drop(store);
    let store = RedbStore::open(root.path())?;
    for _ in 0..4 {
        assert!(store.collect_due_workflow_task(&[], |_| Err(super::invalid()))?);
    }
    assert_eq!(
        super::original_cursor(&store.database().begin_read()?)?,
        cursor
    );
    let mut revisited = BTreeSet::new();
    for _ in 0..39 {
        let selection = next(&store)?;
        assert!(revisited.insert(selection.task.clone()));
        park(&store, &selection)?;
    }
    assert!(oldest(&store.database().begin_read()?)?.is_none());
    assert!(!store.collect_due_workflow_task(&[], |_| Err(super::invalid()))?);
    assert_eq!(inspect(&store, &snapshots)?, charge);
    Ok(())
}
