//! Each collection generation owns one compact record. A checked link by
//! task names that generation and its digest. Keep the attempt used for
//! cleanup and the invocation used for publication unavailable to later
//! starts. The witnesses also protect negative lookups from missing keys.

use super::{TaskId, WorkflowId, WorkflowSnapshot, add, bounds, invalid, references, rows};
use crate::{
    error,
    schema::{TASK_EXPIRED, TASK_HEADERS, TASK_ROWS},
    task::{headers, references::links},
};
use milkdrift_capability::InvocationId;
use milkdrift_persistence::{
    AttemptId, MAX_EXPIRED_TASK_BYTES, MAX_WORKFLOW_DOCUMENT_BYTES, PersistenceError,
    StoredTaskPage,
};
use redb::{ReadTransaction, ReadableTable, Table, WriteTransaction};
use serde_json::Value;

pub(super) fn base(workflow: &WorkflowId) -> String {
    format!("{}l", rows::prefix(workflow))
}

fn record(workflow: &WorkflowId, generation: u64) -> String {
    format!("{}g{generation:020}", rows::prefix(workflow))
}

fn meter(base: &str, count: u64, bytes: u64) -> String {
    format!("{base}b{count:020}{bytes:020}")
}

// Both quantities belong in the key. Restoring an older meter alone
// cannot change the charge without contradicting its preceding witness.
pub(super) fn balance(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    base: &str,
    count: u64,
) -> Result<u64, PersistenceError> {
    let rows = links::page(table, base, &format!("{base}b"), None, 2)?;
    match rows.as_slice() {
        [] if count == 0 => Ok(0),
        [(digits, identity)] if count != 0 && identity.is_empty() => {
            let (_, bytes) = digits.split_at_checked(20).ok_or_else(invalid)?;
            let bytes = bytes.parse::<u64>().map_err(|_| invalid())?;
            if digits != &format!("{count:020}{bytes:020}")
                || !(count..=MAX_WORKFLOW_DOCUMENT_BYTES as u64).contains(&bytes)
            {
                return Err(invalid());
            }
            Ok(bytes)
        }
        _ => Err(invalid()),
    }
}

pub(in crate::task) fn require_available(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    workflow: &WorkflowId,
    task: &str,
) -> Result<(), PersistenceError> {
    let base = base(workflow);
    if links::lookup(table, &base, &format!("{base}t{task}"))?.is_some() {
        return Err(bounds(
            "a task outside retained history cannot be reused or referenced",
        ));
    }
    Ok(())
}

fn start_keys(base: &str, compact: &Value) -> Result<Option<[String; 2]>, PersistenceError> {
    compact
        .get("start")
        .filter(|value| !value.is_null())
        .map(|start| {
            let id = |key| start.get(key).and_then(Value::as_str).ok_or_else(invalid);
            let invocation = InvocationId::new(id("invocation")?).map_err(|_| invalid())?;
            let attempt = AttemptId::new(id("attempt")?).map_err(|_| invalid())?;
            Ok([format!("{base}i{invocation}"), format!("{base}p{attempt}")])
        })
        .transpose()
}

pub(super) fn check_start(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    base: &str,
    document: &Value,
) -> Result<(), PersistenceError> {
    for (path, kind) in [
        ("/frozen/dispatch/request/invocation", 'i'),
        ("/frozen/dispatch/attempt", 'p'),
    ] {
        if let Some(id) = document.pointer(path).and_then(Value::as_str)
            && links::lookup(table, base, &format!("{base}{kind}{id}"))?.is_some()
        {
            return Err(bounds(
                "an expired task's invocation or attempt cannot be reused",
            ));
        }
    }
    Ok(())
}

pub(in crate::task) fn expired_invocation(
    write: &WriteTransaction,
    workflow: &WorkflowId,
    invocation: &InvocationId,
) -> Result<bool, PersistenceError> {
    let headers = write.open_table(TASK_HEADERS).map_err(error::redb)?;
    let row = headers
        .get(workflow.as_str())
        .map_err(error::redb)?
        .ok_or_else(invalid)?;
    let header = headers::decode(workflow.as_str(), row.value())?;
    let table = write.open_table(TASK_EXPIRED).map_err(error::redb)?;
    let base = base(workflow);
    links::require(&table, &base, &base, &format!("{:020}", header.generation))?;
    Ok(links::lookup(&table, &base, &format!("{base}i{invocation}"))?.is_some())
}

fn field(document: &Value, name: &str) -> Result<u64, PersistenceError> {
    document
        .get(name)
        .and_then(Value::as_u64)
        .ok_or_else(invalid)
}

fn validate(task: &TaskId, compact: &Value, generation: u64) -> Result<(), PersistenceError> {
    if generation <= 1
        || field(compact, "generation")? != generation
        || compact.get("id").and_then(Value::as_str) != Some(task.as_str())
        || compact.get("reason").and_then(Value::as_str) != Some("retention")
        || field(compact, "version")? == 0
        || field(compact, "ended_at")? > field(compact, "cutoff")?
        || field(compact, "cutoff")? > field(compact, "expired_at")?
        || !matches!(
            compact.get("state").and_then(Value::as_str),
            Some("completed" | "stopped" | "failed")
        )
        || compact
            .get("digest")
            .and_then(Value::as_str)
            .is_none_or(|text| {
                text.len() != 64
                    || !text
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            })
    {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn verify(
    task: &TaskId,
    document: &Value,
    compact: &Value,
    next: &WorkflowSnapshot,
) -> Result<(), PersistenceError> {
    validate(task, compact, next.generation)?;
    let mut hasher = blake3::Hasher::new();
    serde_json::to_writer(&mut hasher, document)?;
    let digest = hasher.finalize().to_string();
    if compact.get("digest").and_then(Value::as_str) != Some(digest.as_str())
        || field(compact, "expired_at")? < next.updated_at.get()
        || ["version", "created_at", "ended_at", "state", "removed"]
            .iter()
            .any(|key| compact.get(*key) != document.get(*key))
        || compact.get("required") != document.pointer("/definition/required")
    {
        return Err(invalid());
    }
    match (
        compact.get("start").filter(|v| !v.is_null()),
        document.get("frozen").filter(|v| !v.is_null()),
    ) {
        (None, None) => Ok(()),
        (Some(start), Some(frozen))
            if start.get("invocation") == frozen.pointer("/dispatch/request/invocation")
                && start.get("attempt") == frozen.pointer("/dispatch/attempt")
                && start.get("entered") == frozen.get("entered")
                && start.get("started_at") == document.get("started_at")
                && start.get("clock").filter(|v| !v.is_null())
                    == frozen.get("execution_duration").filter(|v| !v.is_null())
                && start.get("terminal").filter(|v| !v.is_null())
                    == document.pointer("/result/terminal/status")
                && field(start, "charged_ms")?
                    >= frozen
                        .pointer("/execution_duration/maximum_ms")
                        .and_then(Value::as_u64)
                        .unwrap_or_default()
                && start.get("accepted_generation") == frozen.get("accepted_generation") =>
        {
            Ok(())
        }
        _ => Err(invalid()),
    }
}

pub(super) fn append(
    table: &mut Table<'_, &'static str, &'static [u8]>,
    old: &WorkflowSnapshot,
    task: &TaskId,
    compact: &Value,
    delta: &mut references::Delta,
) -> Result<(), PersistenceError> {
    let bytes = serde_json::to_vec(compact)?;
    if bytes.len() > MAX_EXPIRED_TASK_BYTES {
        return Err(bounds("expired task evidence exceeds its record limit"));
    }
    let base = base(&old.workflow);
    let count = old.activity.expired_tasks;
    let prior = balance(table, &base, count)?;
    let generation = field(compact, "generation")?;
    let address = record(&old.workflow, generation);
    let link = format!("{generation:020}{}", blake3::hash(&bytes));
    let mut growth = references::Delta::default();
    links::insert(table, &base, &format!("{base}t{task}"), &link, &mut growth)?;
    if let Some(keys) = start_keys(&base, compact)? {
        for key in keys {
            links::insert(table, &base, &key, task.as_str(), &mut growth)?;
        }
    }
    if table
        .insert(address.as_str(), bytes.as_slice())
        .map_err(error::redb)?
        .is_some()
    {
        return Err(invalid());
    }
    let added = growth.charge(add(address.len() as u64, bytes.len() as u64)?)?;
    let charge = add(prior, added)?;
    if charge > MAX_WORKFLOW_DOCUMENT_BYTES as u64 {
        return Err(bounds(
            "compact task history has reached the workflow byte limit",
        ));
    }
    delta.include(added)?;
    if count != 0 {
        links::delete(table, &base, &meter(&base, count, prior), "", delta)?;
    }
    links::insert(
        table,
        &base,
        &meter(&base, add(count, 1)?, charge),
        "",
        delta,
    )
}

fn entry_bytes(
    workflow: &WorkflowId,
    task: &TaskId,
    compact: &Value,
    encoded: &[u8],
) -> Result<u64, PersistenceError> {
    let base = base(workflow);
    let generation = field(compact, "generation")?;
    let address = record(workflow, generation);
    let link = format!("{generation:020}{}", blake3::hash(encoded));
    let mut charge = add(address.len() as u64, encoded.len() as u64)?;
    charge = add(charge, links::charge(&format!("{base}t{task}"), &link)?)?;
    if let Some(keys) = start_keys(&base, compact)? {
        for key in keys {
            charge = add(charge, links::charge(&key, task.as_str())?)?;
        }
    }
    Ok(charge)
}

// Compact evidence is permanent. A full account cannot free space on a
// later retry. Park just this task so other due workflows can still run.
pub(in crate::task) fn fits(
    read: &ReadTransaction,
    old: &WorkflowSnapshot,
    task: &TaskId,
    compact: &Value,
) -> Result<bool, PersistenceError> {
    let table = read.open_table(TASK_EXPIRED).map_err(error::redb)?;
    let prior = balance(&table, &base(&old.workflow), old.activity.expired_tasks)?;
    let bytes = serde_json::to_vec(compact)?;
    let added = entry_bytes(&old.workflow, task, compact, &bytes)?;
    Ok(bytes.len() <= MAX_EXPIRED_TASK_BYTES
        && add(prior, added)? <= MAX_WORKFLOW_DOCUMENT_BYTES as u64)
}

fn resolve(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    workflow: &WorkflowId,
    generation: u64,
    task: &TaskId,
    link: &str,
) -> Result<(Value, u64), PersistenceError> {
    let (digits, digest) = link.split_at_checked(20).ok_or_else(invalid)?;
    let at = digits.parse::<u64>().map_err(|_| invalid())?;
    if at > generation || digits != format!("{at:020}") {
        return Err(invalid());
    }
    let address = record(workflow, at);
    let row = table
        .get(address.as_str())
        .map_err(error::redb)?
        .ok_or_else(invalid)?;
    let bytes = row.value();
    if bytes.len() > MAX_EXPIRED_TASK_BYTES || digest != blake3::hash(bytes).to_string() {
        return Err(invalid());
    }
    let document: Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    validate(task, &document, at)?;
    let base = base(workflow);
    let charge = entry_bytes(workflow, task, &document, bytes)?;
    if let Some(keys) = start_keys(&base, &document)? {
        for key in keys {
            links::require(table, &base, &key, task.as_str())?;
        }
    }
    Ok((document, charge))
}

pub(in crate::task) fn get(
    read: &ReadTransaction,
    workflow: &WorkflowId,
    generation: u64,
    task: &TaskId,
) -> Result<Option<Value>, PersistenceError> {
    rows::guard(read, workflow, generation)?;
    let table = read.open_table(TASK_EXPIRED).map_err(error::redb)?;
    let base = base(workflow);
    links::require(&table, &base, &base, &format!("{generation:020}"))?;
    links::lookup(&table, &base, &format!("{base}t{task}"))?
        .map(|link| resolve(&table, workflow, generation, task, &link).map(|row| row.0))
        .transpose()
}

pub(in crate::task) fn page(
    read: &ReadTransaction,
    workflow: &WorkflowId,
    generation: u64,
    after: Option<&TaskId>,
    limit: u16,
) -> Result<StoredTaskPage, PersistenceError> {
    if !(1..=200).contains(&limit) {
        return Err(bounds("expired task page requires 1..=200 records"));
    }
    rows::guard(read, workflow, generation)?;
    let table = read.open_table(TASK_EXPIRED).map_err(error::redb)?;
    let base = base(workflow);
    links::require(&table, &base, &base, &format!("{generation:020}"))?;
    let limit = usize::from(limit);
    let links = links::page(
        &table,
        &base,
        &format!("{base}t"),
        after.map(TaskId::as_str),
        limit.saturating_add(1),
    )?;
    let more = links.len() > limit;
    let mut items = Vec::with_capacity(limit);
    for (id, link) in links.into_iter().take(limit) {
        let task = TaskId::new(id).map_err(|_| invalid())?;
        let (document, _) = resolve(&table, workflow, generation, &task, &link)?;
        items.push((task, document));
    }
    let next = if more {
        Some(items.last().ok_or_else(invalid)?.0.clone())
    } else {
        None
    };
    Ok(StoredTaskPage { items, next })
}

pub(super) fn check(
    read: &ReadTransaction,
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    snapshot: &WorkflowSnapshot,
) -> Result<u64, PersistenceError> {
    let workflow = &snapshot.workflow;
    let generation = snapshot.generation;
    let base = base(workflow);
    let marker = format!("{generation:020}");
    links::require(table, &base, &base, &marker)?;
    let mut overhead = links::charge(&base, &marker)?;
    let count = snapshot.activity.expired_tasks;
    let expected = balance(table, &base, count)?;
    if count != 0 {
        overhead = add(overhead, links::charge(&meter(&base, count, expected), "")?)?;
    }
    let tasks = read.open_table(TASK_ROWS).map_err(error::redb)?;
    let prefix = rows::prefix(workflow);
    let mut after = None;
    let mut remaining = count;
    let mut total = 0;
    loop {
        let page = links::page(table, &base, &format!("{base}t"), after.as_deref(), 200)?;
        if page.is_empty() {
            break;
        }
        for (id, link) in page {
            remaining = remaining.checked_sub(1).ok_or_else(invalid)?;
            let task = TaskId::new(&id).map_err(|_| invalid())?;
            let (document, bytes) = resolve(table, workflow, generation, &task, &link)?;
            total = add(total, bytes)?;
            if total > expected
                || tasks
                    .get(format!("{prefix}{task}").as_str())
                    .map_err(error::redb)?
                    .is_some()
            {
                return Err(invalid());
            }
            let failed = document.get("state").and_then(Value::as_str) == Some("failed");
            if references::lineages::read(read, workflow, generation, &task)? != u32::from(failed) {
                return Err(invalid());
            }
            after = Some(id);
        }
    }
    if remaining != 0 || total != expected {
        return Err(invalid());
    }
    add(overhead, total)
}
