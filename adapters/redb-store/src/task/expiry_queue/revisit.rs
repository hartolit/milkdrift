//! A release predating the runtime pin delta may have left settled work
//! parked. Revisit those keys once, keeping the original rotation position
//! until the last page commits. Fresh stores never enter this pass.
use super::{
    CURSOR, Delta, GLOBAL, Slot, TASK_EXPIRY_QUEUE, TASK_HEADERS, Table, generation, invalid,
    links, references, rotation, rows, size, split, update,
};
use crate::error;
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_persistence::PersistenceError;
use redb::{ReadTransaction, WriteTransaction};

const INITIAL: &str = "!0:";
const PAGE: usize = 32;

pub(super) fn coordinate(value: &str) -> Result<(Option<&str>, &str), PersistenceError> {
    let Some(rest) = value.strip_prefix('!') else {
        return Ok((None, value));
    };
    let (length, rest) = rest.split_once(':').ok_or_else(invalid)?;
    let len = length.parse::<usize>().map_err(|_| invalid())?;
    if len.to_string() != length {
        return Err(invalid());
    }
    let (id, rotation) = rest.split_at_checked(len).ok_or_else(invalid)?;
    if !id.is_empty() {
        WorkflowId::new(id).map_err(|_| invalid())?;
    }
    Ok((Some(id), rotation))
}

// Conversion compares the exact source position even after installing
// the initial marker. A partially advanced destination cannot substitute.
fn adoption_cursor(read: &ReadTransaction) -> Result<(bool, String), PersistenceError> {
    let table = read.open_table(TASK_EXPIRY_QUEUE).map_err(error::redb)?;
    size(&table)?;
    let value = rotation::cursor(&table)?;
    match value.strip_prefix(INITIAL) {
        Some(prior) => Ok((true, prior.to_owned())),
        None if value.starts_with('!') => Err(invalid()),
        None => Ok((false, value)),
    }
}

pub(crate) fn original_cursor(read: &ReadTransaction) -> Result<String, PersistenceError> {
    adoption_cursor(read).map(|(_, cursor)| cursor)
}

pub(crate) fn check_adoption(
    read: &ReadTransaction,
    expect_revisit: bool,
) -> Result<(), PersistenceError> {
    if adoption_cursor(read)?.0 != expect_revisit {
        return Err(invalid());
    }
    Ok(())
}

fn replace(table: &mut Table<'_>, prior: &str, next: &str) -> Result<(), PersistenceError> {
    let mut metadata = Delta::default();
    links::delete(table, GLOBAL, CURSOR, prior, &mut metadata)?;
    links::insert(table, GLOBAL, CURSOR, next, &mut metadata)
}

pub(crate) fn start_revisit(write: &WriteTransaction) -> Result<(), PersistenceError> {
    let mut table = write.open_table(TASK_EXPIRY_QUEUE).map_err(error::redb)?;
    size(&table)?;
    let before = rotation::cursor(&table)?;
    if before.starts_with('!') {
        return Err(invalid());
    }
    replace(&mut table, &before, &format!("{INITIAL}{before}"))
}

// A turn moves one page of parked keys into the ordinary queue. No
// pending item can park until the last page commits, so we only have
// to remember the workflow. Normal releases can move the same keys.
pub(in crate::task) fn resume(
    read: &ReadTransaction,
    write: &WriteTransaction,
) -> Result<bool, PersistenceError> {
    let before = rotation::cursor(&read.open_table(TASK_EXPIRY_QUEUE).map_err(error::redb)?)?;
    let (Some(from), rotation) = coordinate(&before)? else {
        return Ok(false);
    };
    let headers = read.open_table(TASK_HEADERS).map_err(error::redb)?;
    let mut remaining = headers.range(from..).map_err(error::redb)?;
    let mut next = None;
    if let Some((id, _)) = remaining.next().transpose().map_err(error::redb)? {
        let id = id.value();
        if !from.is_empty() && id != from {
            return Err(invalid());
        }
        let workflow = WorkflowId::new(id).map_err(|_| invalid())?;
        let generation = generation(read, &workflow)?;
        let base = rows::prefix(&workflow);
        let table = read.open_table(TASK_EXPIRY_QUEUE).map_err(error::redb)?;
        let parked = links::page(&table, &base, &format!("{base}p"), None, PAGE + 1)?;
        if !parked.is_empty() {
            update(
                write,
                &workflow,
                Some(generation),
                generation,
                |table, base, delta| {
                    for (suffix, payload) in parked.iter().take(PAGE) {
                        let (at, id) = split(suffix)?;
                        let task = TaskId::new(id).map_err(|_| invalid())?;
                        if !payload.is_empty()
                            || references::settled_at(write, &workflow, &task)? != Some(at)
                        {
                            return Err(invalid());
                        }
                        Slot::new(base, &task, at).schedule(table, base, delta, false)?;
                    }
                    Ok(())
                },
            )?;
        }
        next = if parked.len() > PAGE {
            Some(workflow)
        } else {
            remaining
                .next()
                .transpose()
                .map_err(error::redb)?
                .map(|(key, _)| WorkflowId::new(key.value()).map_err(|_| invalid()))
                .transpose()?
        };
    } else if !from.is_empty() {
        return Err(invalid());
    }
    let after = next.map_or_else(
        || rotation.to_owned(),
        |id| format!("!{}:{id}{rotation}", id.as_str().len()),
    );
    let mut queue = write.open_table(TASK_EXPIRY_QUEUE).map_err(error::redb)?;
    replace(&mut queue, &before, &after)?;
    Ok(true)
}
