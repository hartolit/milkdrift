//! A point lookup can detect a broken wake, but cannot prove a range is
//! empty. Each ordered key witnesses the preceding key. The first wraps
//! to the last, so removing the final key also breaks a checked link.

use super::{Table, invalid};
use crate::{error, schema::frame};
use milkdrift_persistence::PersistenceError;
use redb::ReadableTable;
use std::ops::Bound::{Excluded, Included, Unbounded};

// All six reason prefixes sort before the reverse lookup rows.
const END: &str = "w";
pub(super) const BYTES: usize = 32;

fn digest(previous: &str, key: &str) -> [u8; BYTES] {
    let mut hash = blake3::Hasher::new();
    hash.update(b"milkdrift.redb.task-wake-order.v1\0");
    frame(&mut hash, previous.as_bytes());
    frame(&mut hash, key.as_bytes());
    *hash.finalize().as_bytes()
}

pub(super) fn check(previous: &str, key: &str, value: &[u8]) -> Result<(), PersistenceError> {
    if key.len() > super::super::MAX_IDENTITY_BYTES || value != digest(previous, key) {
        return Err(invalid());
    }
    Ok(())
}

fn address(key: &str) -> Result<String, PersistenceError> {
    if key.is_empty() || key.len() > super::super::MAX_IDENTITY_BYTES {
        return Err(invalid());
    }
    Ok(key.to_owned())
}

// The previous key for a page includes the cursor if it still exists.
// The previous key for a stored row must exclude the row itself.
pub(super) fn previous(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    upper: std::ops::Bound<&str>,
) -> Result<String, PersistenceError> {
    let mut row = table
        .range::<&str>((Unbounded, upper))
        .map_err(error::redb)?
        .next_back()
        .transpose()
        .map_err(error::redb)?;
    if row.is_none() {
        row = table
            .range(..END)
            .map_err(error::redb)?
            .next_back()
            .transpose()
            .map_err(error::redb)?;
    }
    let (key, _) = row.ok_or_else(invalid)?;
    address(key.value())
}

struct Link {
    key: String,
    proof: [u8; BYTES],
}

fn successor(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    lower: std::ops::Bound<&str>,
) -> Result<Option<Link>, PersistenceError> {
    let mut row = table
        .range::<&str>((lower, Excluded(END)))
        .map_err(error::redb)?
        .next()
        .transpose()
        .map_err(error::redb)?;
    if row.is_none() {
        row = table
            .range(..END)
            .map_err(error::redb)?
            .next()
            .transpose()
            .map_err(error::redb)?;
    }
    row.map(|(key, value)| {
        Ok(Link {
            key: address(key.value())?,
            proof: value.value().try_into().map_err(|_| invalid())?,
        })
    })
    .transpose()
}

pub(super) fn close(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    previous: &str,
    end: &str,
) -> Result<(), PersistenceError> {
    let next = successor(table, Included(end))?.ok_or_else(invalid)?;
    check(previous, &next.key, &next.proof)
}

pub(super) fn boundary(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    key: &str,
) -> Result<(), PersistenceError> {
    close(table, &previous(table, Excluded(key))?, key)
}

fn rewire(
    table: &mut Table<'_>,
    next: Link,
    before: &str,
    after: &str,
) -> Result<(), PersistenceError> {
    check(before, &next.key, &next.proof)?;
    table
        .insert(next.key.as_str(), digest(after, &next.key).as_slice())
        .map_err(error::redb)?
        .ok_or_else(invalid)?;
    Ok(())
}

pub(super) fn insert(table: &mut Table<'_>, key: &str) -> Result<(), PersistenceError> {
    let proof = if let Some(next) = successor(table, Included(key))? {
        if next.key == key {
            return Err(invalid());
        }
        let prior = previous(table, Excluded(key))?;
        rewire(table, next, &prior, key)?;
        digest(&prior, key)
    } else {
        digest(key, key)
    };
    if table
        .insert(key, proof.as_slice())
        .map_err(error::redb)?
        .is_some()
    {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn remove(table: &mut Table<'_>, key: &str) -> Result<(), PersistenceError> {
    let prior = previous(table, Excluded(key))?;
    let removed = table
        .remove(key)
        .map_err(error::redb)?
        .ok_or_else(invalid)?;
    check(&prior, key, removed.value())?;
    drop(removed);
    if let Some(next) = successor(table, Excluded(key))? {
        rewire(table, next, key, &prior)?;
    }
    Ok(())
}
