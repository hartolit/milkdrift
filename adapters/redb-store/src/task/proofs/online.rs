//! A commit presents only open obligations. A disappeared proof must close
//! against the same task's terminal dispatch in this transaction. The retained
//! row can still authorize a late publication, but carries no output credit.
use super::{
    Proof, WorkflowSnapshot,
    dispatch::{Dispatch, invalid},
    inventory, key, project, read_proof,
};
use crate::{
    error, json,
    schema::TASK_PROOFS,
    task::{add, bounds, replace, rows},
};
use milkdrift_blueprint::TaskId;
use milkdrift_persistence::PersistenceError;
use redb::{ReadableTable, WriteTransaction};
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

#[derive(Default)]
pub(in crate::task) struct Delta {
    removed: u64,
    added: u64,
}

impl Delta {
    pub(in crate::task) fn charge(self, history: u64) -> Result<u64, PersistenceError> {
        replace(history, self.removed, self.added)
    }

    pub(super) fn store(
        &mut self,
        table: &mut redb::Table<'_, &'static str, &'static [u8]>,
        prior: Option<&Proof>,
        next: &Proof,
    ) -> Result<(), PersistenceError> {
        let expected = prior
            .map(|proof| json::encode(proof, "task invocation proof"))
            .transpose()?;
        let address = next.key.as_str();
        let saved = table.get(address).map_err(error::redb)?;
        if saved.as_ref().map(redb::AccessGuard::value) != expected.as_deref() {
            return Err(error::corruption(
                "task invocation disagrees with prior acceptance",
            ));
        }
        drop(saved);
        if prior == Some(next) {
            return Ok(());
        }
        if prior.is_some_and(|old| {
            old.entered
                && (!next.entered
                    || next.output_limit.is_some() && next.output_limit != old.output_limit)
        }) {
            return Err(bounds("entered output cannot be reopened or repriced"));
        }
        let bytes = json::encode(next, "task invocation proof")?;
        table
            .insert(address, bytes.as_slice())
            .map_err(error::redb)?;
        self.removed = add(self.removed, expected.map_or(0, |row| row.len() as u64))?;
        self.added = add(self.added, bytes.len() as u64)?;
        Ok(())
    }
}

// The compact prior row still records entry and settlement. The immutable
// start, including the invocation and attempt, is checked by rows::commit
// in this same transaction. A newly supplied task cannot stand in for it.
fn require_prior(
    previous: Option<&Value>,
    entered: bool,
    settled: bool,
) -> Result<(), PersistenceError> {
    let document = previous.ok_or_else(invalid)?;
    if document.get("version").is_none()
        || document.pointer("/frozen/entered").and_then(Value::as_bool) != Some(entered)
        || document.get("ended_at").is_some_and(|end| !end.is_null()) != settled
    {
        return Err(invalid());
    }
    Ok(())
}

pub(in crate::task) fn commit(
    write: &WriteTransaction,
    old: Option<&WorkflowSnapshot>,
    next: &WorkflowSnapshot,
    changes: &BTreeMap<TaskId, Value>,
) -> Result<Delta, PersistenceError> {
    if let Some(previous) = old {
        inventory::active(previous)
            .map_err(|_| error::corruption("invalid active task invocation inventory"))?;
    }
    inventory::active(next)?;
    let mut prior = old.map(project).unwrap_or_default();
    let mut updated = project(next);
    let mut observed = BTreeSet::new();
    let mut managed = Cow::Borrowed(next);
    let mut table = write.open_table(TASK_PROOFS).map_err(error::redb)?;
    let run = next.workflow.as_str();
    for (task, document) in changes {
        let Some(dispatch) = Dispatch::from_task(&next.workflow, task, document)? else {
            continue;
        };
        let address = key(run, &dispatch.invocation);
        if dispatch.accepted_generation > next.generation || !observed.insert(address.clone()) {
            return Err(invalid());
        }
        if !dispatch.needs_proof() {
            if prior.contains_key(&address)
                || updated.contains_key(&address)
                || read_proof(&table, run, &dispatch.invocation)?.is_some()
            {
                return Err(invalid());
            }
            continue;
        }
        let previous = old
            .map(|snapshot| rows::prior_document(write, &next.workflow, snapshot.generation, task))
            .transpose()?
            .flatten();
        if let Some(open) = prior.get(&address) {
            require_prior(previous.as_ref(), open.entered, false)?;
            if dispatch.settled {
                if !dispatch.entered
                    && previous
                        .as_ref()
                        .and_then(|row| row.get("state"))
                        .and_then(Value::as_str)
                        == Some("uncertain")
                {
                    return Err(invalid());
                }
                let mut closed = open.clone();
                closed.output_limit = None;
                if let Some(fact) = &mut closed.managed {
                    // The resource owner needs to observe this terminal edge
                    // even though it no longer appears in the active set.
                    fact.settled = true;
                    let augmented = managed.to_mut();
                    if fact.entered {
                        augmented.entered_invocations.push(fact.invocation.clone());
                    }
                    augmented.managed_executions.push(fact.clone());
                }
                if updated.insert(address.clone(), closed).is_some() {
                    return Err(invalid());
                }
            }
        } else if dispatch.settled {
            // An edit can still name a settled task, for example when adopting
            // a correction. It must leave the original proof untouched.
            require_prior(previous.as_ref(), dispatch.entered, true)?;
            let saved = read_proof(&table, run, &dispatch.invocation)?;
            dispatch.require(saved.as_ref())?;
            if updated.contains_key(&address) {
                return Err(invalid());
            }
            continue;
        } else {
            let previously_frozen = previous.as_ref().is_some_and(|row| {
                row.get("version").is_some() && row.pointer("/frozen/entered").is_some()
            });
            if !previously_frozen && dispatch.accepted_generation != next.generation
                || previous.as_ref().is_some_and(|row| {
                    row.pointer("/frozen/entered").and_then(Value::as_bool) == Some(true)
                        || row.get("ended_at").is_some_and(|end| !end.is_null())
                })
            {
                return Err(invalid());
            }
        }
        dispatch.require(updated.get(&address))?;
    }
    let mut delta = Delta::default();
    for (address, proof) in updated {
        let before = prior.remove(&address);
        if before.as_ref() != Some(&proof) && !observed.contains(&address) {
            return Err(invalid());
        }
        delta.store(&mut table, before.as_ref(), &proof)?;
    }
    if !prior.is_empty() {
        return Err(invalid());
    }
    drop(table);
    crate::managed::apply_task_resources(write, old, &managed)?;
    Ok(delta)
}
