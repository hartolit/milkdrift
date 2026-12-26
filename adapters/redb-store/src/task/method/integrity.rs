//! Rebuild history charges and cross-check every live identity against its
//! accepted generations. A nested edit may legitimately block its parent,
//! so reopening checks links without reinterpreting prior approvals.
use super::{
    Closed, History, activation, catalog, charge, check_record, decoded_operation, history, invalid,
};
use crate::{
    error,
    schema::{
        METHOD_ACTIVATIONS, METHOD_CATALOG, METHOD_OPERATIONS, METHOD_ORIGINS, TASK_HEADERS,
        TASK_RECEIPTS, TASK_ROWS,
    },
    task::{add, checked_receipt, headers, receipt_key, retention, rows},
};
use milkdrift_authority::ActorRef;
use milkdrift_blueprint::{
    MAX_TASK_BATCH_ACTIONS, ProjectEnvironment, TaskExecution, TaskId, WorkflowId,
};
use milkdrift_persistence::{
    PersistenceError,
    method::{MethodCatalog, MethodRecord},
};
use redb::{ReadTransaction, ReadableTable, ReadableTableMetadata};
use std::collections::{BTreeMap, BTreeSet};

struct Proof {
    actor: ActorRef,
    workflow: Option<WorkflowId>,
    generations: Vec<u64>,
    protected_withdrawal: Option<u64>,
    reserved: bool,
}

fn receipts(
    read: &ReadTransaction,
    history: &History,
    physical: u64,
    bytes: &mut u64,
) -> Result<BTreeMap<String, Proof>, PersistenceError> {
    let table = read.open_table(METHOD_OPERATIONS).map_err(error::redb)?;
    if table.len().map_err(error::redb)? != add(history.operations, history.spent())? {
        return Err(invalid());
    }
    let heads = read.open_table(TASK_HEADERS).map_err(error::redb)?;
    let mut proofs = BTreeMap::new();
    for row in table.iter().map_err(error::redb)? {
        let (key, value) = row.map_err(error::redb)?;
        let size = charge(key.value(), value.value())?;
        let receipt = decoded_operation(key.value(), value.value())?;
        let op = receipt.operation;
        if physical < 48 && receipt.withdrawal.is_some() {
            return Err(invalid());
        }
        if let (Some(workflow), Some(generation)) = (&op.workflow, op.workflow_generation) {
            let row = heads
                .get(workflow.as_str())
                .map_err(error::redb)?
                .ok_or_else(invalid)?;
            if generation > headers::decode(workflow.as_str(), row.value())?.generation {
                return Err(invalid());
            }
        }
        let protected = history.protected_key(&op.id) == Some(op.key.as_str());
        if protected != (receipt.withdrawal == Some(history::Withdrawal::Adopted)) {
            return Err(invalid());
        }
        if protected {
            history::check_withdrawal(&op, size)?;
        } else {
            *bytes = add(*bytes, size)?;
        }
        let proof = proofs.entry(op.id).or_insert_with(|| Proof {
            actor: op.actor.clone(),
            workflow: op.workflow.clone(),
            generations: Vec::new(),
            protected_withdrawal: None,
            reserved: false,
        });
        if proof.actor != op.actor || proof.workflow != op.workflow {
            return Err(invalid());
        }
        proof.generations.push(op.generation);
        if protected {
            proof.protected_withdrawal = Some(op.generation);
        }
        if receipt.withdrawal == Some(history::Withdrawal::Reserved) {
            if proof.reserved || op.workflow.is_none() || op.generation != 1 {
                return Err(invalid());
            }
            proof.reserved = true;
        }
    }
    Ok(proofs)
}

fn check_open(
    read: &ReadTransaction,
    current: &MethodCatalog,
    id: &str,
    proof: &Proof,
    generation: u64,
) -> Result<(), PersistenceError> {
    if let Some(workflow) = &proof.workflow {
        let queued = current.queued.get(id).ok_or_else(invalid)?;
        let key = receipt_key(proof.actor.as_str(), id)?;
        if queued.actor != proof.actor
            || &queued.workflow != workflow
            || queued.version != generation
            || !current.templates.contains_key(&queued.method_id)
            || read
                .open_table(TASK_RECEIPTS)
                .map_err(error::redb)?
                .get(key.as_str())
                .map_err(error::redb)?
                .is_some()
        {
            return Err(invalid());
        }
        let tasks = read.open_table(TASK_ROWS).map_err(error::redb)?;
        let base = rows::prefix(workflow);
        for task in queued.prerequisites.keys() {
            if tasks
                .get(format!("{base}{task}").as_str())
                .map_err(error::redb)?
                .is_none()
            {
                return Err(invalid());
            }
        }
    } else {
        let source = current.templates.get(id).ok_or_else(invalid)?;
        if source.id != id
            || source.owner != proof.actor
            || source.generation != generation
            || source
                .template
                .calls
                .iter()
                .any(|call| !current.templates.contains_key(&call.method_id))
        {
            return Err(invalid());
        }
        check_record(source).map_err(|_| invalid())?;
    }
    Ok(())
}

#[derive(Default)]
struct Inventory {
    physical: u64,
    bytes: u64,
    consumed: u64,
    retained: u64,
    links: u64,
}

impl Inventory {
    fn check_use(
        &mut self,
        read: &ReadTransaction,
        id: &str,
        proof: &Proof,
        version: u64,
        generation: u64,
    ) -> Result<(), PersistenceError> {
        self.consumed = add(self.consumed, 1)?;
        let workflow = proof.workflow.as_ref().ok_or_else(invalid)?;
        let key = receipt_key(proof.actor.as_str(), id)?;
        let heads = read.open_table(TASK_HEADERS).map_err(error::redb)?;
        let receipts = read.open_table(TASK_RECEIPTS).map_err(error::redb)?;
        let row = receipts
            .get(key.as_str())
            .map_err(error::redb)?
            .ok_or_else(invalid)?;
        let receipt = checked_receipt(&heads, &key, row.value())?;
        let result = &receipt.acceptance.result;
        if &receipt.workflow != workflow
            || receipt.generation != generation
            || result.pointer("/method/use_id").and_then(|v| v.as_str()) != Some(id)
            || result.pointer("/method/version").and_then(|v| v.as_u64()) != Some(version)
        {
            return Err(invalid());
        }
        let aliases: BTreeMap<TaskId, TaskId> =
            serde_json::from_value(result.get("aliases").ok_or_else(invalid)?.clone())?;
        if aliases.is_empty()
            || aliases.len() > MAX_TASK_BATCH_ACTIONS
            || aliases.values().collect::<BTreeSet<_>>().len() != aliases.len()
        {
            return Err(invalid());
        }
        let row = heads
            .get(workflow.as_str())
            .map_err(error::redb)?
            .ok_or_else(invalid)?;
        let latest = headers::decode(workflow.as_str(), row.value())?.generation;
        let tasks = read.open_table(TASK_ROWS).map_err(error::redb)?;
        let origins = read.open_table(METHOD_ORIGINS).map_err(error::redb)?;
        let before = self.links;
        let base = rows::prefix(workflow);
        for task in aliases.values() {
            let key = format!("{base}{task}");
            let retained = tasks.get(key.as_str()).map_err(error::redb)?.is_some();
            if activation::link(&origins, &key)?.as_deref() != retained.then_some(id) {
                return Err(invalid());
            }
            if retained {
                self.links = add(self.links, 1)?;
                let row = origins
                    .get(key.as_str())
                    .map_err(error::redb)?
                    .ok_or_else(invalid)?;
                self.bytes = add(self.bytes, charge(&key, row.value())?)?;
            } else if retention::get(read, workflow, latest, task)?.is_none() {
                return Err(invalid());
            }
        }
        if before != self.links {
            self.retained = add(self.retained, 1)?;
            let snapshots = read.open_table(METHOD_ACTIVATIONS).map_err(error::redb)?;
            let row = snapshots
                .get(id)
                .map_err(error::redb)?
                .ok_or_else(invalid)?;
            self.bytes = add(self.bytes, charge(id, row.value())?)?;
            let saved = activation::lookup(read, id)?.ok_or_else(invalid)?;
            check_environments(self.physical, &saved.sources)?;
            if saved.selection.actor != proof.actor || &saved.selection.workflow != workflow {
                return Err(invalid());
            }
            activation::verify_expansion(&saved).map_err(|_| invalid())?;
        }
        Ok(())
    }
}

fn check_environments(
    physical: u64,
    records: &BTreeMap<String, MethodRecord>,
) -> Result<(), PersistenceError> {
    if physical < 47
        && records
            .values()
            .flat_map(|record| &record.template.tasks)
            .any(|task| {
                let settings = match &task.definition.execution {
                    TaskExecution::Explicit { settings, .. } => settings,
                    TaskExecution::Bound { binding } => &binding.settings,
                    TaskExecution::Standalone | TaskExecution::Project { .. } => return false,
                };
                matches!(settings.environment, ProjectEnvironment::Podman { .. })
            })
    {
        return Err(error::corruption(
            "unexpected historical Podman method selection",
        ));
    }
    Ok(())
}

pub(crate) fn validate(read: &ReadTransaction, physical: u64) -> Result<(), PersistenceError> {
    let table = read.open_table(METHOD_CATALOG).map_err(error::redb)?;
    if physical < 48 && History::load(&table)?.has_reservations() {
        return Err(invalid());
    }
    let (current, history) = catalog(&table)?;
    check_environments(physical, &current.templates)?;
    let mut inventory = Inventory {
        physical,
        ..Inventory::default()
    };
    let proofs = receipts(read, &history, physical, &mut inventory.bytes)?;
    let expected = add(
        add(current.templates.len() as u64, current.queued.len() as u64)?,
        add(history.closed.len() as u64, history.spent())?,
    )?;
    if proofs.len() as u64 != expected {
        return Err(invalid());
    }
    for (id, mut proof) in proofs {
        proof.generations.sort_unstable();
        let latest = proof.generations.last().copied().ok_or_else(invalid)?;
        if history.is_adopted(&id) && proof.reserved
            || current.queued.contains_key(&id) && !history.is_adopted(&id) && !proof.reserved
        {
            return Err(invalid());
        }
        match (history.closed.get(&id), history.protected_key(&id)) {
            (None, None) => check_open(read, &current, &id, &proof, latest)?,
            (Some(Closed::Removed), None) | (None, Some(_)) => {
                // A delete or withdrawal reports the generation it removed.
                proof.generations.pop();
                if proof.generations.last() != Some(&latest)
                    || proof.protected_withdrawal != history.protected_key(&id).map(|_| latest)
                {
                    return Err(invalid());
                }
            }
            (Some(Closed::Activated { generation }), None) => {
                inventory.check_use(read, &id, &proof, latest, *generation)?;
            }
            (Some(_), Some(_)) => return Err(invalid()),
        }
        if !proof.generations.into_iter().eq(1..=latest) {
            return Err(invalid());
        }
    }
    if history.bytes != inventory.bytes
        || history.revision != add(history.operations, inventory.consumed)?
        || read
            .open_table(METHOD_ACTIVATIONS)
            .map_err(error::redb)?
            .len()
            .map_err(error::redb)?
            != inventory.retained
        || read
            .open_table(METHOD_ORIGINS)
            .map_err(error::redb)?
            .len()
            .map_err(error::redb)?
            != inventory.links
    {
        return Err(invalid());
    }
    Ok(())
}
