//! A checksummed live row commits to the exact addresses and canonical values of
//! its immutable records. Updating a clock or a stop flag cannot replace them.
use super::{Row, TaskId, WorkflowId, add, bounds, error, facts, prefix};
use milkdrift_persistence::{MAX_WORKFLOW_DOCUMENT_BYTES, PersistenceError};
use redb::ReadableTable;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

mod steps;

type Records = BTreeMap<String, Vec<u8>>;

#[derive(Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Inventory {
    pub(super) bytes: u64,
    digest: String,
}

fn address(workflow: &WorkflowId, task: &TaskId) -> String {
    format!("{}{}:{task}", prefix(workflow), task.as_str().len())
}

// Inspect the reopened copy before activation. Each version of the definition
// and the accepted dispatch can select a project. Opaque inputs never do.
pub(in crate::task) fn require_unattached(
    read: &redb::ReadTransaction,
) -> Result<(), PersistenceError> {
    let table = read
        .open_table(crate::schema::TASK_FACTS)
        .map_err(error::redb)?;
    for row in table.iter().map_err(error::redb)? {
        let (key, bytes) = row.map_err(error::redb)?;
        let pointers: &[&str] = if key.value().ends_with('s') {
            &["/dispatch/project_binding/settings/environment/kind"]
        } else if matches!(
            key.value().as_bytes(),
            [.., b'd', b'0'..=b'9', b'0'..=b'9', b'0'..=b'9']
        ) {
            &[
                "/execution/settings/environment/kind",
                "/execution/binding/settings/environment/kind",
            ]
        } else {
            continue;
        };
        if bytes.value().len() > MAX_WORKFLOW_DOCUMENT_BYTES {
            return Err(error::corruption("oversized retained task fact"));
        }
        let fact: Value = serde_json::from_slice(bytes.value())
            .map_err(|_| error::corruption("invalid retained task fact"))?;
        if pointers
            .iter()
            .any(|path| fact.pointer(path).and_then(Value::as_str) == Some("podman"))
        {
            return Err(error::corruption(
                "unexpected historical Podman task selection",
            ));
        }
    }
    Ok(())
}

fn inventory(base: &str, records: &Records) -> Result<Option<Inventory>, PersistenceError> {
    if records.is_empty() {
        return Ok(None);
    }
    let mut hash = blake3::Hasher::new();
    hash.update(b"milkdrift.redb.task-facts.v1\0");
    hash.update(base.as_bytes());
    let mut bytes = 0;
    for (suffix, value) in records {
        hash.update(&(suffix.len() as u64).to_be_bytes());
        hash.update(suffix.as_bytes());
        hash.update(&(value.len() as u64).to_be_bytes());
        hash.update(value);
        bytes = add(bytes, value.len() as u64)?;
    }
    Ok(Some(Inventory {
        bytes,
        digest: hash.finalize().to_hex().to_string(),
    }))
}

fn retained(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    base: &str,
    expected: Option<&Inventory>,
) -> Result<Records, PersistenceError> {
    let invalid = || error::corruption("task fact inventory differs from the live row");
    let mut remaining = expected.map_or(0, |item| item.bytes);
    if remaining > MAX_WORKFLOW_DOCUMENT_BYTES as u64 {
        return Err(invalid());
    }
    let mut records = Records::new();
    for entry in table.range(base..).map_err(error::redb)? {
        let (key, value) = entry.map_err(error::redb)?;
        let Some(suffix) = key.value().strip_prefix(base) else {
            break;
        };
        if records.len() >= facts::MAX_FACTS || suffix.len() > 4 || value.value().is_empty() {
            return Err(invalid());
        }
        remaining = remaining
            .checked_sub(value.value().len() as u64)
            .ok_or_else(invalid)?;
        records.insert(suffix.to_owned(), value.value().to_vec());
    }
    if remaining != 0 || inventory(base, &records)?.as_ref() != expected {
        return Err(invalid());
    }
    Ok(records)
}

pub(super) fn restore(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    saved: &mut Row,
) -> Result<(), PersistenceError> {
    let base = address(&saved.workflow, &saved.task);
    let records = retained(table, &base, saved.facts.as_ref())?;
    join(saved, records)
}

// Remove exactly the inventory checked under this writer, including a
// preparation decision that a later entry replaced in the live projection.
pub(super) fn remove(
    table: &mut redb::Table<'_, &'static str, &'static [u8]>,
    saved: &mut Row,
) -> Result<(), PersistenceError> {
    let base = address(&saved.workflow, &saved.task);
    let records = retained(table, &base, saved.facts.as_ref())?;
    for suffix in records.keys() {
        let key = format!("{base}{suffix}");
        if table.remove(key.as_str()).map_err(error::redb)?.is_none() {
            return Err(error::corruption("task fact disappeared during collection"));
        }
    }
    join(saved, records)
}

fn join(saved: &mut Row, records: Records) -> Result<(), PersistenceError> {
    let values = records
        .into_iter()
        .map(|(suffix, bytes)| {
            let value: Value = serde_json::from_slice(&bytes)
                .map_err(|_| error::corruption("invalid retained task fact"))?;
            Ok((suffix, value))
        })
        .collect::<Result<_, PersistenceError>>()?;
    facts::join(&mut saved.document, values)?;
    super::peer::validate(saved)
        .map_err(|_| error::corruption("peer evidence differs from its entered task"))
}

pub(super) fn append(
    table: &mut redb::Table<'_, &'static str, &'static [u8]>,
    prior: Option<&Row>,
    next: &mut Row,
) -> Result<(), PersistenceError> {
    let base = address(&next.workflow, &next.task);
    let old = retained(table, &base, prior.and_then(|row| row.facts.as_ref()))?;
    let mut records = facts::split(&mut next.document)?
        .into_iter()
        .map(|(suffix, value)| Ok((suffix, serde_json::to_vec(&value)?)))
        .collect::<Result<Records, PersistenceError>>()?;
    steps::check(prior, next, &old, &records)?;
    // Before entry the dispatch carries the preparation decision. Final entry
    // replaces that field in the projection, never the accepted evidence.
    if records.contains_key("e")
        && let Some(preparation) = old.get("p")
    {
        records.insert("p".into(), preparation.clone());
    }
    for (suffix, bytes) in &old {
        if records.get(suffix) != Some(bytes) {
            return Err(bounds(
                "an accepted task fact cannot be removed or replaced",
            ));
        }
    }
    for (suffix, bytes) in &records {
        if old.contains_key(suffix) {
            continue;
        }
        if old.contains_key("s") && suffix.starts_with('d')
            || old.contains_key("t")
            || old.contains_key("e") && suffix == "p"
        {
            return Err(bounds("task history cannot extend a closed sequence"));
        }
        let key = format!("{base}{suffix}");
        if table
            .insert(key.as_str(), bytes.as_slice())
            .map_err(error::redb)?
            .is_some()
        {
            return Err(error::corruption("task fact address already occupied"));
        }
    }
    next.facts = inventory(&base, &records)?;
    Ok(())
}
