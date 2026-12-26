//! A closed root can become active again even if its last failed task was
//! optional. Keep an explicit zero for roots that spent nothing. The count
//! belongs in the ordered key so the preceding link also witnesses its
//! value. Restoring an older, individually valid row cannot refund a failure.

use super::{Delta, add, links, rows};
use crate::{
    error,
    schema::{TASK_CLOSED_LINEAGES, TASK_ROWS},
};
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_persistence::{PersistenceError, WorkflowSnapshot};
use redb::{ReadTransaction, ReadableTable, WriteTransaction};

fn invalid() -> PersistenceError {
    error::corruption("closed lineage proof differs from its guarded workflow")
}

// Task identities can contain colons or end in digits. A length-prefixed
// identity gives every root its own disjoint range, including for zero.
fn prefix(base: &str, root: &TaskId) -> String {
    format!("{base}{}:{root}", root.as_str().len())
}

fn count(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    base: &str,
    address: &str,
) -> Result<Option<u32>, PersistenceError> {
    let rows = links::page(table, base, address, None, 2)?;
    match rows.as_slice() {
        [] => Ok(None),
        [(digits, identity)] if identity.is_empty() => {
            let failures = digits.parse::<u32>().map_err(|_| invalid())?;
            if digits != &format!("{failures:010}") || failures > rows::MAX_RETAINED_TASK_ROWS {
                return Err(invalid());
            }
            Ok(Some(failures))
        }
        _ => Err(invalid()),
    }
}

pub(in crate::task) fn read(
    read: &ReadTransaction,
    workflow: &WorkflowId,
    generation: u64,
    root: &TaskId,
) -> Result<u32, PersistenceError> {
    rows::guard(read, workflow, generation)?;
    let base = rows::prefix(workflow);
    let table = read.open_table(TASK_CLOSED_LINEAGES).map_err(error::redb)?;
    links::require(&table, &base, &base, &format!("{generation:020}"))?;
    count(&table, &base, &prefix(&base, root))?.ok_or_else(invalid)
}

// A collected root cannot have another retained correction. Check its
// exact original contribution before its last detailed evidence goes.
pub(in crate::task) fn require_closed(
    write: &WriteTransaction,
    old: &WorkflowSnapshot,
    root: &TaskId,
    failed: bool,
) -> Result<(), PersistenceError> {
    let base = rows::prefix(&old.workflow);
    let table = write
        .open_table(TASK_CLOSED_LINEAGES)
        .map_err(error::redb)?;
    links::require(&table, &base, &base, &format!("{:020}", old.generation))?;
    if count(&table, &base, &prefix(&base, root))? != Some(u32::from(failed)) {
        return Err(invalid());
    }
    Ok(())
}

#[derive(Default, PartialEq, Eq)]
struct Totals {
    roots: u64,
    failures: u64,
}

impl Totals {
    fn from_index(snapshot: &WorkflowSnapshot) -> Result<Self, PersistenceError> {
        let settled = snapshot
            .work_index
            .as_ref()
            .and_then(|v| v.pointer("/0/settled"));
        let lifetime = add(
            u64::from(snapshot.activity.task_count),
            snapshot.activity.expired_tasks,
        )?;
        let field = |name: &str| match settled.and_then(|v| v.get(name)) {
            None => Ok(0),
            Some(value) => value
                .as_u64()
                .filter(|&n| n <= lifetime)
                .ok_or_else(invalid),
        };
        let roots = field("closed_roots")?;
        let failures = field("closed_failures")?;
        if roots == 0 && failures != 0
            || field("expired")? != snapshot.activity.expired_tasks
            || roots < snapshot.activity.expired_tasks
        {
            return Err(invalid());
        }
        Ok(Self { roots, failures })
    }

    fn include(&mut self, failures: u32) -> Result<(), PersistenceError> {
        self.roots = self.roots.checked_add(1).ok_or_else(invalid)?;
        self.failures = self
            .failures
            .checked_add(u64::from(failures))
            .ok_or_else(invalid)?;
        Ok(())
    }
}

pub(in crate::task) fn apply(
    write: &WriteTransaction,
    old: Option<&WorkflowSnapshot>,
    next: &WorkflowSnapshot,
    changes: impl ExactSizeIterator<Item = (TaskId, Option<u32>)>,
) -> Result<Delta, PersistenceError> {
    rows::require_count(next)?;
    if u32::try_from(changes.len()).map_or(true, |n| n > next.activity.task_count) {
        return Err(invalid());
    }
    let base = rows::prefix(&next.workflow);
    let mut table = write
        .open_table(TASK_CLOSED_LINEAGES)
        .map_err(error::redb)?;
    let mut delta = links::begin(
        &mut table,
        &base,
        old.map(|s| s.generation),
        next.generation,
    )?;
    let mut retained = old.map(Totals::from_index).transpose()?.unwrap_or_default();
    let mut added = Totals::default();
    let tasks = write.open_table(TASK_ROWS).map_err(error::redb)?;
    for (root, new) in changes {
        if tasks
            .get(format!("{base}{root}").as_str())
            .map_err(error::redb)?
            .is_none()
        {
            return Err(invalid());
        }
        let address = prefix(&base, &root);
        if let Some(prior) = count(&table, &base, &address)? {
            if new == Some(prior) {
                continue;
            }
            retained.roots = retained.roots.checked_sub(1).ok_or_else(invalid)?;
            retained.failures = retained
                .failures
                .checked_sub(u64::from(prior))
                .ok_or_else(invalid)?;
            links::delete(
                &mut table,
                &base,
                &format!("{address}{prior:010}"),
                "",
                &mut delta,
            )?;
        } else if new.is_none() {
            return Err(invalid());
        }
        if let Some(failures) = new {
            added.include(failures)?;
            links::insert(
                &mut table,
                &base,
                &format!("{address}{failures:010}"),
                "",
                &mut delta,
            )?;
        }
    }
    let expected = Totals::from_index(next)?;
    if retained.roots.checked_add(added.roots) != Some(expected.roots)
        || retained.failures.checked_add(added.failures) != Some(expected.failures)
    {
        return Err(invalid());
    }
    Ok(delta)
}

// Only an integrity pass or offline conversion walks this range. Ordinary
// edits check just the addressed roots and the two ends of each changed link.
pub(in crate::task) fn check(
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<u64, PersistenceError> {
    inventory(read, snapshot, None)
}

pub(in crate::task) fn compare(
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
    projected: &std::collections::BTreeMap<TaskId, u32>,
) -> Result<(), PersistenceError> {
    inventory(read, snapshot, Some(projected)).map(drop)
}

fn inventory(
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
    projected: Option<&std::collections::BTreeMap<TaskId, u32>>,
) -> Result<u64, PersistenceError> {
    rows::require_count(snapshot)?;
    let base = rows::prefix(&snapshot.workflow);
    let table = read.open_table(TASK_CLOSED_LINEAGES).map_err(error::redb)?;
    let tasks = read.open_table(TASK_ROWS).map_err(error::redb)?;
    let generation = format!("{:020}", snapshot.generation);
    links::require(&table, &base, &base, &generation)?;
    let mut charge = links::charge(&base, &generation)?;
    let expected = Totals::from_index(snapshot)?;
    // Runtime checks compact counts as it reads each expiry page. Only
    // roots reconstructed from retained detail appear in its projection.
    if projected.is_some_and(|roots| {
        u64::try_from(roots.len()).ok()
            != expected.roots.checked_sub(snapshot.activity.expired_tasks)
    }) {
        return Err(invalid());
    }
    let mut actual = Totals::default();
    for item in table.range(base.as_str()..).map_err(error::redb)? {
        let (key, _) = item.map_err(error::redb)?;
        let Some(suffix) = key.value().strip_prefix(&base) else {
            break;
        };
        if suffix.is_empty() {
            continue;
        }
        if actual.roots >= expected.roots {
            return Err(invalid());
        }
        let (size, after) = suffix.split_once(':').ok_or_else(invalid)?;
        let (task, _) = after
            .split_at_checked(size.parse().map_err(|_| invalid())?)
            .ok_or_else(invalid)?;
        let root = TaskId::new(task).map_err(|_| invalid())?;
        let address = prefix(&base, &root);
        if !key.value().starts_with(&address) {
            return Err(invalid());
        }
        let failures = count(&table, &base, &address)?.ok_or_else(invalid)?;
        if tasks
            .get(format!("{base}{root}").as_str())
            .map_err(error::redb)?
            .is_some()
        {
            if projected.is_some_and(|roots| roots.get(&root) != Some(&failures)) {
                return Err(invalid());
            }
        } else {
            if snapshot.activity.expired_tasks == 0 {
                return Err(invalid());
            }
            let compact =
                crate::task::retention::get(read, &snapshot.workflow, snapshot.generation, &root)?
                    .ok_or_else(invalid)?;
            if failures
                != u32::from(
                    compact.get("state").and_then(serde_json::Value::as_str) == Some("failed"),
                )
            {
                return Err(invalid());
            }
        }
        actual.include(failures)?;
        charge = add(charge, links::charge(key.value(), "")?)?;
    }
    if actual != expected {
        return Err(invalid());
    }
    Ok(charge)
}
