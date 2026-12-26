//! Every new use pays for withdrawal before it can pin any workflow inputs.
//! The store may already be full at adoption. Only the uses waiting in that
//! snapshot can spend a separate, nontransferable withdrawal allowance.
#[cfg(test)]
mod tests;
use super::{ACCOUNT, Closed, Table, Uses, add, bounds, charge, error, invalid, json};
use milkdrift_persistence::{
    PersistenceError,
    method::{
        MAX_METHOD_HISTORY_BYTES, MAX_METHOD_OPERATIONS, MAX_METHOD_USES,
        MAX_METHOD_WITHDRAWAL_REQUEST_BYTES, METHOD_WITHDRAWAL_BYTES, MethodOperation,
    },
};
use redb::{ReadableTable, ReadableTableMetadata};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// At most 128 use-ID / request-key pairs. The ID is safe ASCII and the
// request key can double under escaping. This also covers the field name,
// separators and delimiters for the first entry.
const CLOSURE_BYTES: u64 = 128 + 2 * crate::task::MAX_IDENTITY_BYTES as u64 + 64;

// The receipt independently proves which uses must pay ordinary charges.
// Without it a rewritten account could give a new use the older allowance.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Withdrawal {
    Reserved,
    Adopted,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Receipt<T> {
    #[serde(flatten)]
    pub(super) operation: T,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) withdrawal: Option<Withdrawal>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct History {
    // These counters charge ordinary history. Each adopted withdrawal
    // also advances the visible revision and has an exact receipt below.
    pub(super) revision: u64,
    pub(super) operations: u64,
    pub(super) bytes: u64,
    pub(super) closed: BTreeMap<String, Closed>,
    // Absent in physical 46 and 47, and when there is no use to protect.
    // A key mapped to None is still waiting.
    // Withdrawal replaces the reservation with its immutable receipt key.
    // Activation removes it. No online command adds a protected identity.
    #[serde(skip_serializing_if = "Option::is_none")]
    adopted: Option<BTreeMap<String, Option<String>>>,
}

impl History {
    pub(super) fn has_reservations(&self) -> bool {
        self.adopted.is_some()
    }

    pub(super) fn load(
        table: &impl ReadableTable<&'static str, &'static [u8]>,
    ) -> Result<Self, PersistenceError> {
        if table.is_empty().map_err(error::redb)? {
            return Ok(Self::default());
        }
        let row = table
            .get(ACCOUNT)
            .map_err(error::redb)?
            .ok_or_else(invalid)?;
        let mut saved: Self = json::decode(row.value(), "method history")?;
        if saved.operations == 0 || saved.closed.len() as u64 > saved.operations {
            return Err(invalid());
        }
        saved
            .check(table.len().map_err(error::redb)?, row.value())
            .map_err(|_| invalid())?;
        Ok(saved)
    }

    pub(super) fn check_queue(&mut self, waiting: &Uses) -> Result<(), PersistenceError> {
        let adopted = self
            .adopted
            .get_or_insert_with(|| waiting.keys().map(|id| (id.clone(), None)).collect());
        if adopted.iter().any(|(id, key)| {
            self.closed.contains_key(id) || waiting.contains_key(id) != key.is_none()
        }) {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn spent(&self) -> u64 {
        self.adopted
            .iter()
            .flat_map(|uses| uses.values())
            .flatten()
            .count() as u64
    }

    pub(super) fn protected_key(&self, id: &str) -> Option<&str> {
        self.adopted.as_ref()?.get(id)?.as_deref()
    }

    pub(super) fn is_adopted(&self, id: &str) -> bool {
        self.adopted
            .as_ref()
            .is_some_and(|uses| uses.contains_key(id))
    }

    pub(super) fn withdraw(&mut self, op: &MethodOperation) -> Result<(), PersistenceError> {
        if op.canonical_request.len() > MAX_METHOD_WITHDRAWAL_REQUEST_BYTES {
            return Err(bounds("withdrawal request exceeds its reserved byte limit"));
        }
        if let Some(key) = self.adopted.as_mut().and_then(|uses| uses.get_mut(&op.id)) {
            *key = Some(op.key.clone());
        } else {
            self.closed.insert(op.id.clone(), Closed::Removed);
        }
        Ok(())
    }

    pub(super) fn activate(&mut self, id: &str, generation: u64) -> Result<(), PersistenceError> {
        if let Some(uses) = &mut self.adopted {
            uses.remove(id);
        }
        self.revision = add(self.revision, 1)?;
        self.closed
            .insert(id.to_owned(), Closed::Activated { generation });
        Ok(())
    }

    fn check(&mut self, rows: u64, bytes: &[u8]) -> Result<(), PersistenceError> {
        let queued = rows.checked_sub(2).ok_or_else(invalid)?;
        if queued > MAX_METHOD_USES as u64 {
            return Err(invalid());
        }
        let mut ordinary = charge(ACCOUNT, bytes)?;
        let reserved = match self.adopted.as_ref() {
            None => 0,
            Some(uses) if uses.is_empty() => queued,
            Some(uses) => {
                let slots = uses.len() as u64;
                if slots > MAX_METHOD_USES as u64 {
                    return Err(invalid());
                }
                let pending = slots.checked_sub(self.spent()).ok_or_else(invalid)?;
                // Charge exactly the old account to ordinary history, even
                // if it occupied the last byte before the first withdrawal.
                let saved = self.adopted.take();
                let base = json::encode(self, "method history");
                self.adopted = saved;
                let base = charge(ACCOUNT, &base?)?;
                let extra = ordinary.checked_sub(base).ok_or_else(invalid)?;
                if extra > slots.checked_mul(CLOSURE_BYTES).ok_or_else(invalid)? {
                    return Err(invalid());
                }
                ordinary = base;
                queued.checked_sub(pending).ok_or_else(invalid)?
            }
        };
        if add(self.operations, reserved)? > MAX_METHOD_OPERATIONS as u64 {
            return Err(PersistenceError::Bounds {
                location: "method.receipt_entries",
                reason: "no unreserved method receipt slots remain".into(),
            });
        }
        let held = reserved
            .checked_mul(METHOD_WITHDRAWAL_BYTES)
            .ok_or_else(invalid)?;
        if add(add(self.bytes, ordinary)?, held)? > MAX_METHOD_HISTORY_BYTES {
            return Err(PersistenceError::Bounds {
                location: "method.history_bytes",
                reason: "receipts, retained copies and withdrawals fill method history".into(),
            });
        }
        Ok(())
    }

    pub(super) fn save(&mut self, table: &mut Table<'_>) -> Result<(), PersistenceError> {
        // The very first save has written the library but no account yet.
        if table.len().map_err(error::redb)? <= 2
            && self.adopted.as_ref().is_some_and(BTreeMap::is_empty)
        {
            self.adopted = None;
        }
        let bytes = json::encode(self, "method history")?;
        table
            .insert(ACCOUNT, bytes.as_slice())
            .map_err(error::redb)?;
        self.check(table.len().map_err(error::redb)?, &bytes)
    }

    pub(super) fn operation(
        &mut self,
        table: &mut Table<'_>,
        op: &MethodOperation,
        key: &str,
        new_use: bool,
    ) -> Result<(), PersistenceError> {
        let withdrawal = if new_use {
            Some(Withdrawal::Reserved)
        } else if self.protected_key(&op.id) == Some(op.key.as_str()) {
            Some(Withdrawal::Adopted)
        } else {
            None
        };
        let bytes = json::encode(
            &Receipt {
                operation: op,
                withdrawal,
            },
            "method operation",
        )?;
        if withdrawal == Some(Withdrawal::Adopted) {
            check_withdrawal(op, charge(key, &bytes)?)?;
            insert(table, key, &bytes)
        } else {
            self.operations = add(self.operations, 1)?;
            self.revision = add(self.revision, 1)?;
            self.append(table, key, &bytes)
        }
    }

    pub(super) fn append(
        &mut self,
        table: &mut Table<'_>,
        key: &str,
        bytes: &[u8],
    ) -> Result<(), PersistenceError> {
        self.bytes = add(self.bytes, charge(key, bytes)?)?;
        insert(table, key, bytes)
    }
}

pub(super) fn check_withdrawal(op: &MethodOperation, size: u64) -> Result<(), PersistenceError> {
    if op.workflow.is_none()
        || op.canonical_request.len() > MAX_METHOD_WITHDRAWAL_REQUEST_BYTES
        || add(size, CLOSURE_BYTES)? > METHOD_WITHDRAWAL_BYTES
    {
        return Err(invalid());
    }
    Ok(())
}

fn insert(table: &mut Table<'_>, key: &str, bytes: &[u8]) -> Result<(), PersistenceError> {
    if table.insert(key, bytes).map_err(error::redb)?.is_some() {
        return Err(invalid());
    }
    Ok(())
}
