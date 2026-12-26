//! Exact invocation evidence for host and artifact transactions.
//! Settling a producer closes its credit without withdrawing its entry proof.
mod dispatch;
mod inventory;
mod online;

pub(super) use dispatch::{check_task, configured_claim};
pub(super) use inventory::{active, compact, expand};
pub(super) use online::{Delta, commit};

use super::{
    WorkflowSnapshot, current_snapshot, headers,
    scheduling::{Read, complete},
};
use crate::{
    error, json,
    schema::{TASK_HEADERS, TASK_PROOFS, TASK_WORKFLOWS},
};
use milkdrift_blueprint::WorkflowId;
use milkdrift_capability::InvocationId;
use milkdrift_persistence::{PersistenceError, SchedulingRead, WorkflowManagedExecution};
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
    complete(select_proof(table, run, invocation, &mut Read::Ordinary)?)
}

fn select_proof(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    run: &str,
    invocation: &InvocationId,
    mode: &mut Read<'_>,
) -> Result<SchedulingRead<Option<Proof>>, PersistenceError> {
    let key = key(run, invocation);
    mode.get(table, &key, 0, |bytes| decode(bytes, &key, invocation))
}

fn decode(bytes: &[u8], key: &str, invocation: &InvocationId) -> Result<Proof, PersistenceError> {
    let proof: Proof = json::decode(bytes, "task invocation proof")?;
    if proof.key != key
        || proof.output_limit == Some(0)
        || proof.managed.as_ref().is_some_and(|fact| {
            fact.invocation != *invocation
                || fact.entered != proof.entered
                || proof.output_limit.is_some() != (fact.entered && !fact.settled)
        })
        || (!proof.entered && (proof.output_limit.is_some() || proof.managed.is_none()))
    {
        return Err(error::corruption(
            "task invocation proof has inconsistent identity or entry",
        ));
    }
    Ok(proof)
}

// An earlier copy of an invocation's row can have a valid checksum and the
// right key. It cannot grant credit or restore a managed hold after settlement.
fn current(
    heads: &impl ReadableTable<&'static str, &'static [u8]>,
    workflows: &impl ReadableTable<&'static str, &'static [u8]>,
    proofs: &impl ReadableTable<&'static str, &'static [u8]>,
    run: &str,
    invocation: &InvocationId,
) -> Result<Option<Proof>, PersistenceError> {
    let row = workflows
        .get(run)
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("task invocation lost its workflow"))?;
    let snapshot = current_snapshot(row.value())?;
    if snapshot.workflow.as_str() != run || snapshot.generation == 0 {
        return Err(error::corruption("invalid task invocation owner"));
    }
    headers::check(heads, run, Some(&snapshot))?;
    let proof = read_proof(proofs, run, invocation)?;
    let managed = proof.as_ref().and_then(|saved| saved.managed.as_ref());
    if proof.as_ref().and_then(|saved| saved.output_limit)
        != snapshot.open_outputs.get(invocation).copied()
        || managed.filter(|fact| !fact.settled)
            != snapshot
                .managed_executions
                .iter()
                .find(|fact| &fact.invocation == invocation)
    {
        return Err(error::corruption(
            "task invocation differs from its outstanding obligations",
        ));
    }
    Ok(proof)
}

pub(crate) fn managed_in_read(
    read: &redb::ReadTransaction,
    workflow: &WorkflowId,
    invocation: &InvocationId,
) -> Result<Option<WorkflowManagedExecution>, PersistenceError> {
    let heads = read.open_table(TASK_HEADERS).map_err(error::redb)?;
    let workflows = read.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
    let table = read.open_table(TASK_PROOFS).map_err(error::redb)?;
    Ok(
        current(&heads, &workflows, &table, workflow.as_str(), invocation)?
            .and_then(|proof| proof.managed),
    )
}

/// A missing workflow can belong to another provenance domain. An existing
/// workflow with no matching entry must never fall through to that domain.
pub(super) fn entry(
    write: &redb::WriteTransaction,
    run: &str,
    invocation: &InvocationId,
) -> Result<Option<Entered>, PersistenceError> {
    let heads = write.open_table(TASK_HEADERS).map_err(error::redb)?;
    let workflows = write.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
    if heads.get(run).map_err(error::redb)?.is_none()
        && workflows.get(run).map_err(error::redb)?.is_none()
    {
        return Ok(None);
    }
    let table = write.open_table(TASK_PROOFS).map_err(error::redb)?;
    let proof = current(&heads, &workflows, &table, run, invocation)?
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

// Only an inline source lacks per-invocation rows. The copier observes
// historical evidence without re-entering the managed resource lifecycle.
pub(super) fn import(
    write: &redb::WriteTransaction,
    snapshot: &WorkflowSnapshot,
    history: u64,
) -> Result<u64, PersistenceError> {
    let mut table = write.open_table(TASK_PROOFS).map_err(error::redb)?;
    let mut delta = Delta::default();
    for proof in project(snapshot).values() {
        delta.store(&mut table, None, proof)?;
    }
    delta.charge(history)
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
