//! Save the following workflow's position before changing the current
//! head. Resuming after the old head instead could keep selecting the
//! same workflow as its successive early settlements leave the queue.
use super::{
    CURSOR, Delta, GLOBAL, PENDING, Selection, Slot, TASK_EXPIRY_QUEUE, generation, invalid, links,
    references, rows, size, split, update,
};
use crate::{error, task::bounds};
use milkdrift_blueprint::WorkflowId;
use milkdrift_persistence::{PersistenceError, TimestampMillis};
use redb::{ReadTransaction, ReadableTable, WriteTransaction};

// At most one unfinished selection for scheduling, deadlines and recovery.
const MAX_PRESERVED: usize = 3;
const PAGE: usize = MAX_PRESERVED + 2;

fn coordinate(suffix: &str) -> Result<(TimestampMillis, WorkflowId), PersistenceError> {
    let (at, id) = split(suffix)?;
    Ok((at, WorkflowId::new(id).map_err(|_| invalid())?))
}

pub(super) fn cursor(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
) -> Result<String, PersistenceError> {
    let value = links::lookup(table, GLOBAL, CURSOR)?.ok_or_else(invalid)?;
    let (_, rotation) = super::revisit::coordinate(&value)?;
    if !rotation.is_empty() {
        coordinate(rotation)?;
    }
    Ok(value)
}

pub(in crate::task) fn oldest(
    read: &ReadTransaction,
) -> Result<Option<TimestampMillis>, PersistenceError> {
    let table = read.open_table(TASK_EXPIRY_QUEUE).map_err(error::redb)?;
    size(&table)?;
    if super::revisit::coordinate(&cursor(&table)?)?.0.is_some() {
        return Ok(Some(TimestampMillis::new(0)));
    }
    let page = links::page(&table, GLOBAL, PENDING, None, 1)?;
    let Some((suffix, _)) = page.first() else {
        return Ok(None);
    };
    super::check_owner(read, &format!("{PENDING}{suffix}"))?;
    Ok(Some(split(suffix)?.0))
}

fn due(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    start: &str,
    cutoff: TimestampMillis,
) -> Result<Vec<String>, PersistenceError> {
    let mut due = Vec::with_capacity(PAGE);
    // The cursor is inclusive. An earlier unpin may have moved this key
    // since the previous turn, in which case resume at its successor.
    let from = (!start.is_empty()).then_some(start);
    if let Some(position) = from
        && let Some(payload) = links::lookup(table, GLOBAL, &format!("{PENDING}{position}"))?
    {
        if !payload.is_empty() {
            return Err(invalid());
        }
        if coordinate(position)?.0 <= cutoff {
            due.push(position.to_owned());
        }
    }
    for (after, stop) in [(from, None), (None, from)] {
        for (suffix, payload) in links::page(table, GLOBAL, PENDING, after, PAGE)? {
            if !payload.is_empty() {
                return Err(invalid());
            }
            if stop.is_some_and(|end| suffix.as_str() >= end) || coordinate(&suffix)?.0 > cutoff {
                break;
            }
            due.push(suffix);
            if due.len() == PAGE {
                return Ok(due);
            }
        }
        if from.is_none() {
            break;
        }
    }
    Ok(due)
}

pub(in crate::task) fn select(
    read: &ReadTransaction,
    cutoff: TimestampMillis,
    preserve: &[(&WorkflowId, u64)],
) -> Result<Option<Selection>, PersistenceError> {
    if preserve.len() > MAX_PRESERVED {
        return Err(bounds(
            "expiry can preserve at most three unfinished selections",
        ));
    }
    let table = read.open_table(TASK_EXPIRY_QUEUE).map_err(error::redb)?;
    size(&table)?;
    let cursor = cursor(&table)?;
    if super::revisit::coordinate(&cursor)?.0.is_some() {
        return Err(invalid());
    }
    let mut due = due(&table, &cursor, cutoff)?.into_iter();
    while let Some(suffix) = due.next() {
        let (ended_at, workflow) = coordinate(&suffix)?;
        let generation = generation(read, &workflow)?;
        let base = rows::prefix(&workflow);
        links::require(&table, &base, &base, &format!("{generation:020}"))?;
        let (at, task) = super::first(&table, &base)?.ok_or_else(invalid)?;
        if at != ended_at {
            return Err(invalid());
        }
        if preserve.contains(&(&workflow, generation)) {
            continue;
        }
        return Ok(Some(Selection {
            workflow,
            generation,
            task,
            ended_at,
            cursor,
            next: due.next().unwrap_or_default(),
        }));
    }
    Ok(None)
}

pub(in crate::task) fn advance(
    write: &WriteTransaction,
    selected: &Selection,
    park: bool,
) -> Result<(), PersistenceError> {
    let workflow = &selected.workflow;
    let task = &selected.task;
    if references::settled_at(write, workflow, task)? != Some(selected.ended_at) {
        return Err(invalid());
    }
    update(
        write,
        workflow,
        Some(selected.generation),
        selected.generation,
        |table, base, delta| {
            let (at, first) = super::first(table, base)?.ok_or_else(invalid)?;
            if at != selected.ended_at || &first != task || cursor(table)? != selected.cursor {
                return Err(invalid());
            }
            if park {
                let slot = Slot::new(base, task, at);
                links::delete(table, base, &slot.pending, "", delta)?;
                links::insert(table, base, &slot.parked, "", delta)?;
            }
            // The sole rotation cursor belongs to the store. A workflow's
            // charge cannot depend on the length of its neighbor's ID.
            if selected.cursor != selected.next {
                let mut metadata = Delta::default();
                links::delete(table, GLOBAL, CURSOR, &selected.cursor, &mut metadata)?;
                links::insert(table, GLOBAL, CURSOR, &selected.next, &mut metadata)?;
            }
            Ok(())
        },
    )?;
    Ok(())
}
