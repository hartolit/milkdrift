//! Inspection walks the chain in append order. Every terminal fact proves
//! its source and child links. Counting the checked bytes in both directions
//! also catches extra links that no fact claimed.

use super::{
    CONTROL_FIELDS, Change, Decision, Projection, add, admissions, assessment, charge, digest,
    head, invalid, operations, rows,
};
use crate::{
    error,
    schema::{TASK_ADMISSIONS, TASK_DECISIONS, TASK_ROWS, TASK_WORKFLOWS},
};
use milkdrift_blueprint::WorkflowId;
use milkdrift_persistence::{PersistenceError, WorkflowSnapshot};
use redb::{ReadTransaction, ReadableTable};
use serde_json::Value;
use std::collections::BTreeSet;

pub(in crate::task) fn check_owner(
    read: &ReadTransaction,
    key: &str,
) -> Result<(), PersistenceError> {
    let (length, rest) = key.split_once(':').ok_or_else(invalid)?;
    let count = length.parse::<usize>().map_err(|_| invalid())?;
    let (id, _) = rest.split_at_checked(count).ok_or_else(invalid)?;
    let workflow = WorkflowId::new(id).map_err(|_| invalid())?;
    if !key.starts_with(&rows::prefix(&workflow))
        || read
            .open_table(TASK_WORKFLOWS)
            .map_err(error::redb)?
            .get(id)
            .map_err(error::redb)?
            .is_none()
    {
        return Err(invalid());
    }
    Ok(())
}

pub(in crate::task) fn check_owners(read: &ReadTransaction) -> Result<(), PersistenceError> {
    for definition in [TASK_DECISIONS, TASK_ADMISSIONS] {
        let table = read.open_table(definition).map_err(error::redb)?;
        for item in table.iter().map_err(error::redb)? {
            let (key, _) = item.map_err(error::redb)?;
            check_owner(read, key.value())?;
        }
    }
    Ok(())
}

pub(in crate::task) fn check(
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<u64, PersistenceError> {
    inspect(read, snapshot, None)
}

// Resume must compare exactly the projection made before storage moved
// final decisions. Never treat a later live acceptance as a cutover fact.
pub(in crate::task) fn check_backfill(
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<WorkflowSnapshot, PersistenceError> {
    let mut original = snapshot.clone();
    inspect(read, snapshot, Some(&mut original.document))?;
    Ok(original)
}

fn inspect(
    read: &ReadTransaction,
    snapshot: &WorkflowSnapshot,
    mut restore: Option<&mut Value>,
) -> Result<u64, PersistenceError> {
    let workflow = &snapshot.workflow;
    let base = rows::prefix(workflow);
    let decisions = read.open_table(TASK_DECISIONS).map_err(error::redb)?;
    let index = read.open_table(TASK_ADMISSIONS).map_err(error::redb)?;
    let tasks = read.open_table(TASK_ROWS).map_err(error::redb)?;
    assessment::check_pins(&tasks, snapshot)?;
    operations::check(&tasks, snapshot)?;
    let saved = head(&decisions, workflow, snapshot.generation)?;
    let mut projection = Projection::default();
    let mut closed = BTreeSet::new();
    let mut history_bytes = 0;
    let mut index_bytes = 0;
    let mut previous = None;
    let mut observed = None;
    let mut command = None;
    let physical = read
        .open_table(crate::schema::METADATA)
        .map_err(error::redb)?
        .get(crate::schema::SCHEMA_VERSION_KEY)
        .map_err(error::redb)?
        .ok_or_else(invalid)?
        .value();
    let mut recorded_operations = false;
    for item in decisions.range(base.as_str()..).map_err(error::redb)? {
        let (key, row) = item.map_err(error::redb)?;
        let key = key.value();
        if !key.starts_with(&base) {
            break;
        }
        history_bytes = add(history_bytes, charge(key, row.value())?)?;
        if key == base {
            continue;
        }
        let mut decision = Decision::decode(workflow, snapshot.generation, key, row.value())?;
        if previous.is_none() {
            if !matches!(decision.change, Change::Controls(_)) {
                return Err(invalid());
            }
            observed = decision.observed.then_some(decision.generation);
        }
        if previous != decision.previous
            || decision.observed != (observed == Some(decision.generation))
            || restore.is_some()
                && (!decision.observed || decision.generation != snapshot.generation)
            || command.as_ref().is_some_and(|(generation, receipt)| {
                *generation == decision.generation && *receipt != decision.receipt
            })
        {
            return Err(invalid());
        }
        let hash = digest(row.value());
        if let Change::Controls(fields) = &mut decision.change {
            if physical < 48 && fields.contains_key(super::steering::DELTA)
                || physical < 49 && fields.contains_key(operations::KEY)
            {
                return Err(invalid());
            }
            super::steering::restore(&projection.controls, fields, decision.generation)?;
        }
        match &decision.change {
            Change::Controls(fields) => {
                if previous.is_some() && fields.is_empty() {
                    return Err(invalid());
                }
                super::check_acceptance(
                    &projection.controls,
                    fields,
                    decision.generation,
                    decision.receipt.as_deref(),
                )?;
                for (field, value) in fields {
                    if field == operations::KEY {
                        recorded_operations = true;
                        if value.is_null() {
                            projection.controls.remove(field);
                            continue;
                        }
                        if value
                            .as_str()
                            .is_none_or(|s| blake3::Hash::from_hex(s).is_err())
                        {
                            return Err(invalid());
                        }
                    }
                    if assessment::restore(&mut projection.controls, field, value)? {
                        continue;
                    }
                    if !(CONTROL_FIELDS.contains(&field.as_str())
                        || matches!(
                            field.as_str(),
                            "execution_authority"
                                | "allowance"
                                | "assessment"
                                | "assessment_policy"
                                | operations::KEY
                        ))
                        || projection.controls.get(field) == Some(value)
                    {
                        return Err(invalid());
                    }
                    projection.controls.insert(field.clone(), value.clone());
                }
                admissions::check_receipt(read, &decision, &snapshot.owner_actor, None)?;
            }
            Change::Admission { source, value } => {
                if closed.contains(source) {
                    return Err(invalid());
                }
                let admission = admissions::verify(
                    source,
                    value,
                    projection.admissions.get(source),
                    decision.generation,
                    decision.observed,
                )?;
                admission.require_tasks(&tasks, &base, source)?;
                admissions::check_receipt(
                    read,
                    &decision,
                    &snapshot.owner_actor,
                    Some(&admission),
                )?;
                if admission.closed() {
                    closed.insert(source.clone());
                    projection.admissions.remove(source);
                    index_bytes = add(
                        index_bytes,
                        admissions::check_links(
                            &index,
                            &base,
                            source,
                            &admission,
                            decision.generation,
                            &hash,
                        )?,
                    )?;
                    if let Some(document) = restore.as_deref_mut() {
                        let map = document
                            .get_mut("admissions")
                            .and_then(Value::as_object_mut)
                            .ok_or_else(invalid)?;
                        if map.insert(source.to_string(), value.clone()).is_some() {
                            return Err(invalid());
                        }
                    }
                } else {
                    projection.admissions.insert(source.clone(), value.clone());
                }
            }
        }
        command = Some((decision.generation, decision.receipt));
        previous = Some(hash);
    }
    let mut remaining = index_bytes;
    for item in index.range(base.as_str()..).map_err(error::redb)? {
        let (key, value) = item.map_err(error::redb)?;
        if !key.value().starts_with(&base) {
            break;
        }
        remaining = remaining
            .checked_sub(charge(key.value(), value.value())?)
            .ok_or_else(invalid)?;
    }
    if remaining != 0 {
        return Err(invalid());
    }
    let expected = Projection::at_head(snapshot, saved.as_ref())?;
    // Adoption updates only the head's projection. Recover the inherited
    // list from the original decisions, and bind the reconstructed operation
    // memory to that head until the first subsequent change records it.
    if snapshot.document.pointer("/steering/inherited").is_some() {
        super::inherit(
            projection
                .controls
                .get_mut("steering")
                .ok_or_else(invalid)?,
        )?;
    }
    if !recorded_operations {
        operations::project(&snapshot.document, &mut projection.controls)?;
    }
    match (saved, previous, expected) {
        (None, None, None) => Ok(0),
        (Some(saved), Some(last), Some(expected))
            if saved.owner == snapshot.owner_actor
                && saved.last == last
                && projection == expected
                && saved.current == projection.digest()? =>
        {
            add(history_bytes, index_bytes)
        }
        _ => Err(invalid()),
    }
}
