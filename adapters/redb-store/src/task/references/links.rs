//! A checksummed row alone cannot reveal a missing consumer or receipt key.
//! Each key also commits to the next physical key under the same prefix.
//! A page checks the preceding key and looks one key past its last item.
//! The bare prefix witnesses the first key, even for an empty set.

use super::{Delta, Table, add, invalid};
use crate::{error, schema::frame};
use milkdrift_capability::MAX_DURABLE_REFERENCE_BYTES;
use milkdrift_persistence::{MAX_INTEGRITY_SCAN_CURSOR_KEY_BYTES, PersistenceError};
use redb::{Range, ReadableTable};

struct Link {
    key: String,
    digest: [u8; 32],
    // Only the forward half of an artifact reference retains the full
    // identity. Its 1,024-byte maximum would overflow an integrity cursor
    // if included in a key together with the workflow and task.
    identity: String,
}

fn digest(key: &str, identity: &str, next: &str) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(b"milkdrift.redb.task-reference.v1\0");
    frame(&mut hash, key.as_bytes());
    frame(&mut hash, identity.as_bytes());
    frame(&mut hash, next.as_bytes());
    *hash.finalize().as_bytes()
}

fn address(row: Option<&Link>) -> &str {
    row.map_or("", |row| row.key.as_str())
}

pub(in crate::task) fn charge(key: &str, identity: &str) -> Result<u64, PersistenceError> {
    add(add(key.len() as u64, identity.len() as u64)?, 32)
}

impl Link {
    fn decode(key: &str, bytes: &[u8]) -> Result<Self, PersistenceError> {
        let (digest, identity) = bytes.split_first_chunk::<32>().ok_or_else(invalid)?;
        if key.len() > MAX_INTEGRITY_SCAN_CURSOR_KEY_BYTES
            || identity.len() > MAX_DURABLE_REFERENCE_BYTES
        {
            return Err(invalid());
        }
        Ok(Self {
            key: key.to_owned(),
            digest: *digest,
            identity: std::str::from_utf8(identity)
                .map_err(|_| invalid())?
                .to_owned(),
        })
    }

    fn check(&self, next: Option<&Self>) -> Result<(), PersistenceError> {
        if self.digest != digest(&self.key, &self.identity, address(next)) {
            return Err(invalid());
        }
        Ok(())
    }
}

fn next(
    range: &mut Range<'_, &'static str, &'static [u8]>,
    base: &str,
) -> Result<Option<Link>, PersistenceError> {
    let Some((key, value)) = range.next().transpose().map_err(error::redb)? else {
        return Ok(None);
    };
    if !key.value().starts_with(base) {
        return Ok(None);
    }
    Link::decode(key.value(), value.value()).map(Some)
}

fn preceding(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    base: &str,
    start: &str,
    first: Option<&Link>,
) -> Result<Link, PersistenceError> {
    let (key, bytes) = table
        .range(base..start)
        .map_err(error::redb)?
        .next_back()
        .transpose()
        .map_err(error::redb)?
        .ok_or_else(invalid)?;
    let previous = Link::decode(key.value(), bytes.value())?;
    previous.check(first)?;
    Ok(previous)
}

pub(in crate::task) fn require(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    base: &str,
    key: &str,
    identity: &str,
) -> Result<(), PersistenceError> {
    let mut range = table.range(key..).map_err(error::redb)?;
    let current = next(&mut range, base)?.ok_or_else(invalid)?;
    if current.key != key || current.identity != identity {
        return Err(invalid());
    }
    current.check(next(&mut range, base)?.as_ref())
}

// An absent exact key is useful evidence only when its neighbors still
// agree. A prefix page would also include longer identities starting with
// this task or invocation, which cannot answer the point lookup.
pub(in crate::task) fn lookup(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    base: &str,
    key: &str,
) -> Result<Option<String>, PersistenceError> {
    let mut range = table.range(key..).map_err(error::redb)?;
    let row = next(&mut range, base)?;
    preceding(table, base, key, row.as_ref())?;
    let Some(row) = row.filter(|item| item.key == key) else {
        return Ok(None);
    };
    row.check(next(&mut range, base)?.as_ref())?;
    Ok(Some(row.identity))
}

pub(in crate::task) fn page(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    base: &str,
    prefix: &str,
    after: Option<&str>,
    limit: usize,
) -> Result<Vec<(String, String)>, PersistenceError> {
    let start = format!("{prefix}{}", after.unwrap_or(""));
    let mut range = table.range(start.as_str()..).map_err(error::redb)?;
    let mut current = next(&mut range, base)?;
    preceding(table, base, &start, current.as_ref())?;
    let mut items = Vec::new();
    while let Some(row) = current {
        let Some(suffix) = row.key.strip_prefix(prefix) else {
            break;
        };
        current = next(&mut range, base)?;
        row.check(current.as_ref())?;
        if suffix.is_empty() {
            return Err(invalid());
        }
        if after != Some(suffix) {
            items.push((suffix.to_owned(), row.identity));
            if items.len() == limit {
                break;
            }
        }
    }
    Ok(items)
}

fn put(
    table: &mut Table<'_>,
    key: &str,
    identity: &str,
    successor: &str,
    inserting: bool,
    delta: &mut Delta,
) -> Result<(), PersistenceError> {
    let mut bytes = digest(key, identity, successor).to_vec();
    bytes.extend_from_slice(identity.as_bytes());
    let replaced = table.insert(key, bytes.as_slice()).map_err(error::redb)?;
    match (inserting, replaced) {
        (true, None) => delta.added = add(delta.added, charge(key, identity)?)?,
        // Rewiring and advancing the generation both keep the original width.
        (false, Some(row)) if row.value().len() == bytes.len() => {}
        _ => return Err(invalid()),
    }
    Ok(())
}

// Even a workflow with no references has a generation witness. Replacing
// the whole range with an earlier empty set must not erase a later edge.
pub(in crate::task) fn begin(
    table: &mut Table<'_>,
    base: &str,
    old: Option<u64>,
    generation: u64,
) -> Result<Delta, PersistenceError> {
    let successor = {
        let mut range = table.range(base..).map_err(error::redb)?;
        let head = next(&mut range, base)?;
        match (old, head) {
            (None, None) => None,
            (Some(old), Some(head))
                if head.key == base && head.identity == format!("{old:020}") =>
            {
                let first = next(&mut range, base)?;
                head.check(first.as_ref())?;
                first
            }
            _ => return Err(invalid()),
        }
    };
    let mut delta = Delta::default();
    put(
        table,
        base,
        &format!("{generation:020}"),
        address(successor.as_ref()),
        old.is_none(),
        &mut delta,
    )?;
    Ok(delta)
}

pub(in crate::task) fn insert(
    table: &mut Table<'_>,
    base: &str,
    key: &str,
    identity: &str,
    delta: &mut Delta,
) -> Result<(), PersistenceError> {
    let successor = next(&mut table.range(key..).map_err(error::redb)?, base)?;
    if successor.as_ref().is_some_and(|row| row.key == key) {
        return Err(invalid());
    }
    let previous = preceding(table, base, key, successor.as_ref())?;
    put(
        table,
        key,
        identity,
        address(successor.as_ref()),
        true,
        delta,
    )?;
    put(table, &previous.key, &previous.identity, key, false, delta)
}

pub(in crate::task) fn delete(
    table: &mut Table<'_>,
    base: &str,
    key: &str,
    identity: &str,
    delta: &mut Delta,
) -> Result<(), PersistenceError> {
    let (row, successor) = {
        let mut range = table.range(key..).map_err(error::redb)?;
        (
            next(&mut range, base)?.ok_or_else(invalid)?,
            next(&mut range, base)?,
        )
    };
    if row.key != key || row.identity != identity {
        return Err(invalid());
    }
    row.check(successor.as_ref())?;
    let before = preceding(table, base, key, Some(&row))?;
    if table.remove(key).map_err(error::redb)?.is_none() {
        return Err(invalid());
    }
    delta.removed = add(delta.removed, charge(key, identity)?)?;
    put(
        table,
        &before.key,
        &before.identity,
        address(successor.as_ref()),
        false,
        delta,
    )
}
