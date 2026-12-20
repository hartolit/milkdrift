//! A mandatory receipt spends one target's slot even when the editor chooses
//! a different retry key. Keep pre-36 stop owners in place for exact replay.
use super::{
    ACTION_RECEIPT_BYTES, TaskId, WorkflowCommandReceipt, WorkflowCommit, WorkflowId,
    WorkflowSnapshot, add, bounds, read_receipt, receipt_key, rows,
};
use crate::{
    error,
    schema::{TASK_ACTION_OWNERS, TASK_RECEIPTS},
};
use milkdrift_persistence::PersistenceError;
use redb::{ReadTransaction, ReadableTable, WriteTransaction};
use serde_json::Value;

fn invalid() -> PersistenceError {
    error::corruption("mandatory action does not match its original receipt")
}

struct Target {
    address: String,
    stop: bool,
    task: TaskId,
}

impl Target {
    fn new(workflow: &WorkflowId, action: &str) -> Option<Self> {
        let (verb, rest) = action.split_once(':')?;
        let stop = match verb {
            "stop" => true,
            "dismiss" => false,
            _ => return None,
        };
        let task = TaskId::new(rest.strip_prefix(workflow.as_str())?.strip_prefix(':')?).ok()?;
        // A colon can also be part of an identity.
        let address = format!("v2:{verb}:{}{task}", rows::prefix(workflow));
        Some(Self {
            address,
            stop,
            task,
        })
    }

    fn changed(
        &self,
        write: &WriteTransaction,
        old: &WorkflowSnapshot,
        commit: &WorkflowCommit,
    ) -> Result<bool, PersistenceError> {
        if self.stop {
            if old.document.get("schema_version").is_none() {
                return Ok(true);
            }
            let prior = rows::prior_document(write, &old.workflow, old.generation, &self.task)?;
            return Ok(prior.as_ref().is_some_and(|row| {
                row.get("stop_requested") == Some(&Value::Bool(false))
                    && matches!(
                        row.get("state").and_then(Value::as_str),
                        Some("queued" | "running" | "uncertain")
                    )
            }) && commit
                .task_rows
                .get(&self.task)
                .and_then(|row| row.get("stop_requested"))
                == Some(&Value::Bool(true)));
        }
        let status = |snapshot: &WorkflowSnapshot, expected: &str| {
            snapshot
                .document
                .get("admissions")
                .and_then(|rows| rows.get(self.task.as_str()))
                .and_then(|row| row.get("status"))
                .and_then(Value::as_str)
                == Some(expected)
        };
        Ok((status(old, "pending") || status(old, "rejected"))
            && status(&commit.snapshot, "dismissed"))
    }
}

pub(super) fn claim(
    write: &WriteTransaction,
    receipts: &impl ReadableTable<&'static str, &'static [u8]>,
    old: Option<&WorkflowSnapshot>,
    commit: &WorkflowCommit,
    key: Option<&str>,
) -> Result<u64, PersistenceError> {
    let Some(action) = commit
        .command
        .as_ref()
        .and_then(|c| c.reserved_action.as_deref())
    else {
        return Ok(0);
    };
    let key = key.ok_or_else(invalid)?;
    let next = &commit.snapshot;
    let target = Target::new(&next.workflow, action)
        .ok_or_else(|| bounds("invalid mandatory action target"))?;
    let old = old
        .filter(|old| old.reserved_receipts > next.reserved_receipts)
        .ok_or_else(|| {
            bounds("mandatory action requires an available bounded control reservation")
        })?;
    if !commit.input_bindings.is_empty() || !target.changed(write, old, commit)? {
        return Err(bounds("mandatory action must change its reserved target"));
    }
    let mut owners = write.open_table(TASK_ACTION_OWNERS).map_err(error::redb)?;
    let spent = || bounds("mandatory action reservation was already consumed");
    if target.stop
        && let Some(actor) = owners.get(action).map_err(error::redb)?
    {
        let previous = owner_receipt(receipts, action, actor.value())?;
        if previous.workflow == next.workflow {
            return Err(spent());
        }
    }
    if owners
        .insert(target.address.as_str(), key)
        .map_err(error::redb)?
        .is_some()
    {
        return Err(spent());
    }
    owner_bytes(&target.address, key)
}

fn owner_bytes(address: &str, key: &str) -> Result<u64, PersistenceError> {
    add(address.len() as u64, key.len() as u64)
}

pub(super) fn charge(owner: u64, receipt: u64) -> Result<u64, PersistenceError> {
    let bytes = add(owner, receipt)?;
    if owner > 0 && bytes > ACTION_RECEIPT_BYTES {
        return Err(bounds(
            "mandatory action exceeds its reserved receipt bytes",
        ));
    }
    Ok(bytes)
}

fn owner_receipt(
    receipts: &impl ReadableTable<&'static str, &'static [u8]>,
    address: &str,
    value: &str,
) -> Result<WorkflowCommandReceipt, PersistenceError> {
    let legacy = address.starts_with("stop:");
    let key = if legacy {
        receipt_key(value, address)?
    } else {
        value.to_owned()
    };
    let bytes = receipts
        .get(key.as_str())
        .map_err(error::redb)?
        .ok_or_else(invalid)?;
    let receipt = read_receipt(&key, bytes.value())?;
    let action = receipt
        .acceptance
        .reserved_action
        .as_deref()
        .ok_or_else(invalid)?;
    let target = Target::new(&receipt.workflow, action).ok_or_else(invalid)?;
    let expected = if legacy {
        action
    } else {
        target.address.as_str()
    };
    if address != expected {
        return Err(invalid());
    }
    Ok(receipt)
}

pub(crate) fn check_owner(
    read: &ReadTransaction,
    address: &str,
    value: &str,
) -> Result<(), PersistenceError> {
    let receipt = owner_receipt(
        &read.open_table(TASK_RECEIPTS).map_err(error::redb)?,
        address,
        value,
    )?;
    if address.starts_with("stop:") {
        let target = Target::new(&receipt.workflow, address).ok_or_else(invalid)?;
        let owners = read.open_table(TASK_ACTION_OWNERS).map_err(error::redb)?;
        if owners
            .get(target.address.as_str())
            .map_err(error::redb)?
            .is_some()
        {
            return Err(invalid());
        }
    }
    Ok(())
}

pub(crate) fn check_receipt(
    read: &ReadTransaction,
    key: &str,
    receipt: &WorkflowCommandReceipt,
) -> Result<u64, PersistenceError> {
    let Some(action) = receipt.acceptance.reserved_action.as_deref() else {
        return Ok(0);
    };
    let target = Target::new(&receipt.workflow, action).ok_or_else(invalid)?;
    let owners = read.open_table(TASK_ACTION_OWNERS).map_err(error::redb)?;
    if let Some(owner) = owners.get(target.address.as_str()).map_err(error::redb)? {
        if owner.value() != key {
            return Err(invalid());
        }
        return owner_bytes(&target.address, key);
    }
    if !target.stop
        || action != receipt.acceptance.key
        || owners
            .get(action)
            .map_err(error::redb)?
            .is_none_or(|actor| actor.value() != receipt.acceptance.actor)
    {
        return Err(invalid());
    }
    Ok(0)
}
