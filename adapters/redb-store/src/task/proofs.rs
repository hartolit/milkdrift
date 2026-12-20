//! Exact invocation evidence for host and artifact transactions.
//! Settling a producer closes its credit without withdrawing its entry proof.
use super::{WorkflowSnapshot, bounds, replace};
use crate::{
    error, json,
    schema::{TASK_HEADERS, TASK_PROOFS},
};
use milkdrift_capability::InvocationId;
use milkdrift_persistence::{PersistenceError, WorkflowManagedExecution};
use redb::ReadableTable;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Proof {
    key: String,
    entered: bool,
    output_limit: Option<u64>,
    managed: Option<WorkflowManagedExecution>,
}

pub(super) fn key(run: &str, invocation: &InvocationId) -> String {
    format!("{}:{run}{invocation}", run.len())
}

fn project(snapshot: &WorkflowSnapshot) -> BTreeMap<String, Proof> {
    let run = snapshot.workflow.as_str();
    let mut proofs = BTreeMap::new();
    for invocation in &snapshot.entered_invocations {
        let key = key(run, invocation);
        proofs.insert(
            key.clone(),
            Proof {
                key,
                entered: true,
                output_limit: snapshot.open_outputs.get(invocation).copied(),
                managed: None,
            },
        );
    }
    for accepted in &snapshot.managed_executions {
        let key = key(run, &accepted.invocation);
        proofs
            .entry(key.clone())
            .or_insert_with(|| Proof {
                key,
                ..Proof::default()
            })
            .managed = Some(accepted.clone());
    }
    proofs
}

fn read_proof(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    run: &str,
    invocation: &InvocationId,
) -> Result<Option<Proof>, PersistenceError> {
    let key = key(run, invocation);
    let Some(row) = table.get(key.as_str()).map_err(error::redb)? else {
        return Ok(None);
    };
    let proof: Proof = json::decode(row.value(), "task invocation proof")?;
    if proof.key != key
        || proof
            .managed
            .as_ref()
            .is_some_and(|fact| fact.invocation != *invocation || fact.entered != proof.entered)
        || (!proof.entered && (proof.output_limit.is_some() || proof.managed.is_none()))
    {
        return Err(error::corruption(
            "task invocation proof has inconsistent identity or entry",
        ));
    }
    Ok(Some(proof))
}

pub(crate) fn managed_in_read(
    read: &redb::ReadTransaction,
    workflow: &milkdrift_blueprint::WorkflowId,
    invocation: &InvocationId,
) -> Result<Option<WorkflowManagedExecution>, PersistenceError> {
    let heads = read.open_table(TASK_HEADERS).map_err(error::redb)?;
    if heads.get(workflow.as_str()).map_err(error::redb)?.is_none() {
        return Err(error::corruption("managed task use lost its workflow"));
    }
    let table = read.open_table(TASK_PROOFS).map_err(error::redb)?;
    Ok(read_proof(&table, workflow.as_str(), invocation)?.and_then(|proof| proof.managed))
}

/// A missing workflow can belong to another provenance domain. An existing
/// workflow with no matching entry must never fall through to that domain.
pub(super) fn entry(
    write: &redb::WriteTransaction,
    run: &str,
    invocation: &InvocationId,
) -> Result<Option<Entered>, PersistenceError> {
    if write
        .open_table(TASK_HEADERS)
        .map_err(error::redb)?
        .get(run)
        .map_err(error::redb)?
        .is_none()
    {
        return Ok(None);
    }
    let table = write.open_table(TASK_PROOFS).map_err(error::redb)?;
    let proof = read_proof(&table, run, invocation)?
        .filter(|proof| proof.entered)
        .ok_or_else(|| PersistenceError::NotFound {
            entity: "task_artifact_provenance_invocation",
            identity: invocation.to_string(),
        })?;
    Ok(Some(Entered {
        output_limit: proof.output_limit,
    }))
}

pub(super) struct Entered {
    pub(super) output_limit: Option<u64>,
}

pub(super) fn apply(
    write: &redb::WriteTransaction,
    previous: Option<&WorkflowSnapshot>,
    snapshot: &WorkflowSnapshot,
    mut history: u64,
) -> Result<u64, PersistenceError> {
    let mut table = write.open_table(TASK_PROOFS).map_err(error::redb)?;
    let mut prior = previous.map(project).unwrap_or_default();
    for (key, proof) in project(snapshot) {
        let old = prior.remove(&key);
        if old.as_ref() == Some(&proof) {
            continue;
        }
        if old.as_ref().is_some_and(|old| {
            old.entered
                && (!proof.entered
                    || proof.output_limit.is_some() && proof.output_limit != old.output_limit)
        }) {
            return Err(bounds("entered output cannot be reopened or repriced"));
        }
        let expected = old
            .as_ref()
            .map(|value| json::encode(value, "task invocation proof"))
            .transpose()?;
        let bytes = json::encode(&proof, "task invocation proof")?;
        let replaced = table
            .insert(key.as_str(), bytes.as_slice())
            .map_err(error::redb)?;
        if replaced.as_ref().map(redb::AccessGuard::value) != expected.as_deref() {
            return Err(error::corruption(
                "task invocation disagrees with prior acceptance",
            ));
        }
        history = replace(
            history,
            expected.map_or(0, |row| row.len() as u64),
            bytes.len() as u64,
        )?;
    }
    if !prior.is_empty() {
        return Err(bounds("task invocation proof removed"));
    }
    Ok(history)
}

pub(super) fn check(
    read: &redb::ReadTransaction,
    snapshot: &WorkflowSnapshot,
) -> Result<(), PersistenceError> {
    let table = read.open_table(TASK_PROOFS).map_err(error::redb)?;
    let run = snapshot.workflow.as_str();
    let prefix = format!("{}:{run}", run.len());
    let mut expected = project(snapshot);
    for row in table.range(prefix.as_str()..).map_err(error::redb)? {
        let (key, bytes) = row.map_err(error::redb)?;
        if !key.value().starts_with(&prefix) {
            break;
        }
        let proof = expected
            .remove(key.value())
            .ok_or_else(|| error::corruption("unexpected task invocation proof"))?;
        if json::encode(&proof, "task invocation proof")? != bytes.value() {
            return Err(error::corruption(
                "task invocation proof differs from its accepted record",
            ));
        }
    }
    if !expected.is_empty() {
        return Err(error::corruption("task invocation proof missing"));
    }
    Ok(())
}
