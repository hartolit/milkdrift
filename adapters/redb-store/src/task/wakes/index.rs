//! Each workflow pays once for a checked reverse lookup and six time-ordered
//! keys. A parked key sorts after every real timestamp, including u64::MAX.
//! Moving a key never changes its width, even on a full store.

use super::{Index, REASONS, Table, add, invalid, links};
use crate::{error, schema::frame};
use milkdrift_blueprint::WorkflowId;
use milkdrift_persistence::{PersistenceError, TimestampMillis, WorkflowWakeReason as Reason};
use redb::ReadableTable;

const PARKED: &str = "____________________";
// Generation, active starts, pending releases, a tag and time per reason, checksum.
pub(super) const INDEX_BYTES: usize = 8 + 4 + 4 + REASONS.len() * 9 + 32;

fn prefix(reason: Reason) -> char {
    match reason {
        Reason::Schedule => 's',
        Reason::Deadline => 'd',
        Reason::Cancel => 'c',
        Reason::Assess => 'a',
        Reason::Release => 'l',
        Reason::Recovery => 'r',
    }
}

fn key(workflow: &WorkflowId, reason: Reason, time: Option<TimestampMillis>) -> String {
    let tag = prefix(reason);
    match time {
        Some(at) => format!("{tag}{:020}{workflow}", at.get()),
        None => format!("{tag}{PARKED}{workflow}"),
    }
}

pub(super) fn check_boundaries(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    reason: Reason,
) -> Result<(), PersistenceError> {
    let tag = prefix(reason);
    links::boundary(table, &tag.to_string())?;
    links::boundary(table, &format!("{tag}{PARKED}"))
}

pub(super) fn range(
    reason: Reason,
    through: TimestampMillis,
    after: Option<&(TimestampMillis, WorkflowId)>,
) -> (String, String) {
    let start = after.map_or_else(
        || prefix(reason).to_string(),
        |(at, workflow)| key(workflow, reason, Some(*at)),
    );
    // Both endpoints are exclusive. A workflow identity contains only
    // safe ASCII, all of which sorts before the final tilde.
    (start, format!("{}{:020}~", prefix(reason), through.get()))
}

pub(super) fn coordinate(
    reason: Reason,
    address: &str,
) -> Result<(TimestampMillis, WorkflowId), PersistenceError> {
    let (digits, id) = address
        .strip_prefix(prefix(reason))
        .and_then(|suffix| suffix.split_at_checked(PARKED.len()))
        .ok_or_else(invalid)?;
    if !digits.bytes().all(|digit| digit.is_ascii_digit()) {
        return Err(invalid());
    }
    let time = TimestampMillis::new(digits.parse().map_err(|_| invalid())?);
    Ok((time, WorkflowId::new(id).map_err(|_| invalid())?))
}

fn take<const N: usize>(input: &mut &[u8]) -> Result<[u8; N], PersistenceError> {
    let (field, rest) = input.split_first_chunk().ok_or_else(invalid)?;
    *input = rest;
    Ok(*field)
}

impl Index {
    fn encode(&self, workflow: &WorkflowId) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(INDEX_BYTES);
        bytes.extend(self.generation.to_be_bytes());
        bytes.extend(self.active.to_be_bytes());
        bytes.extend(self.pending.to_be_bytes());
        for time in self.times {
            bytes.push(u8::from(time.is_some()));
            bytes.extend(time.map_or(0, TimestampMillis::get).to_be_bytes());
        }
        let mut hash = blake3::Hasher::new();
        hash.update(b"milkdrift.redb.task-wakes.v1\0");
        frame(&mut hash, workflow.as_str().as_bytes());
        frame(&mut hash, &bytes);
        bytes.extend(hash.finalize().as_bytes());
        bytes
    }

    pub(super) fn load(
        table: &impl ReadableTable<&'static str, &'static [u8]>,
        workflow: &WorkflowId,
    ) -> Result<Self, PersistenceError> {
        let raw = table
            .get(format!("w{workflow}").as_str())
            .map_err(error::redb)?
            .ok_or_else(invalid)?;
        let mut bytes = raw.value();
        if bytes.len() != INDEX_BYTES {
            return Err(invalid());
        }
        let mut index = Self {
            generation: u64::from_be_bytes(take(&mut bytes)?),
            active: u32::from_be_bytes(take(&mut bytes)?),
            pending: u32::from_be_bytes(take(&mut bytes)?),
            times: [None; REASONS.len()],
        };
        for slot in &mut index.times {
            let [present] = take(&mut bytes)?;
            let millis = u64::from_be_bytes(take(&mut bytes)?);
            *slot = (present == 1).then_some(TimestampMillis::new(millis));
        }
        if index.generation == 0 || index.encode(workflow) != raw.value() {
            return Err(invalid());
        }
        Ok(index)
    }

    // A generation can change without moving any due key. Verify even
    // those unchanged keys before blessing the new reverse lookup.
    pub(super) fn verify_keys(
        &self,
        table: &impl ReadableTable<&'static str, &'static [u8]>,
        workflow: &WorkflowId,
    ) -> Result<u64, PersistenceError> {
        let mut bytes = add(format!("w{workflow}").len() as u64, INDEX_BYTES as u64)?;
        for (reason, at) in REASONS.into_iter().zip(self.times) {
            let address = key(workflow, reason, at);
            let saved = table
                .get(address.as_str())
                .map_err(error::redb)?
                .ok_or_else(invalid)?;
            let previous = links::previous(table, std::ops::Bound::Excluded(address.as_str()))?;
            links::check(&previous, &address, saved.value())?;
            bytes = add(
                bytes,
                add(address.len() as u64, saved.value().len() as u64)?,
            )?;
        }
        Ok(bytes)
    }

    pub(super) fn save(
        &self,
        table: &mut Table<'_>,
        workflow: &WorkflowId,
        old: Option<&Self>,
    ) -> Result<u64, PersistenceError> {
        if let Some(previous) = old {
            previous.verify_keys(table, workflow)?;
        }
        let address = format!("w{workflow}");
        let bytes = self.encode(workflow);
        if table
            .insert(address.as_str(), bytes.as_slice())
            .map_err(error::redb)?
            .is_some()
            != old.is_some()
        {
            return Err(invalid());
        }
        let mut charge = add(address.len() as u64, bytes.len() as u64)?;
        for (reason, at) in REASONS.into_iter().zip(self.times) {
            let address = key(workflow, reason, at);
            charge = add(charge, add(address.len() as u64, links::BYTES as u64)?)?;
            if let Some(previous) = old {
                let before = previous.due(reason);
                if before == at {
                    continue;
                }
                links::remove(table, &key(workflow, reason, before))?;
            }
            links::insert(table, &address)?;
        }
        Ok(charge)
    }
}
