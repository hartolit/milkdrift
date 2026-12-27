//! An intended operation belongs to one task version until entry, revision
//! or proven non-entry. An entered comparison survives that task's expiry.
//! Runtime selects the evidence. Both readers check the same durable shape.
use super::MAX_WORKFLOW_OPERATIONS;
use milkdrift_blueprint::TaskId;
use serde::{Deserialize, Deserializer, Serialize, de::Error};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Comparisons shared by all checks in one workflow.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Operations {
    /// Distinct external attempts in first-entry order.
    pub entered: Vec<Operation>,
    /// Proposed work and preparations for which non-entry is uncertain.
    pub reserved: BTreeMap<TaskId, Reservation>,
    /// Missing comparisons prevent automatic work, even after a release.
    pub truncated: bool,
}

// Both readers start with a workflow JSON document. Bound the collections
// before allocating their typed contents. Serde also accepts positional
// arrays for structs and {"empty":null} for a unit variant. Either would
// silently change an accepted comparison on the next write.
impl TryFrom<&Value> for Operations {
    type Error = serde_json::Error;

    fn try_from(value: &Value) -> Result<Self, Self::Error> {
        let invalid = || Self::Error::custom("invalid review operation memory");
        let fields = value
            .as_object()
            .filter(|map| map.len() == 3)
            .ok_or_else(invalid)?;
        let entered = fields.get("entered").ok_or_else(invalid)?;
        let reserved = fields.get("reserved").ok_or_else(invalid)?;
        let entries = entered.as_array().ok_or_else(invalid)?;
        let claims = reserved.as_object().ok_or_else(invalid)?;
        let comparison = |op: &Value| op.get("evidence").is_some_and(|v| v.get("empty").is_none());
        if entries
            .len()
            .checked_add(claims.len())
            .is_none_or(|n| n > MAX_WORKFLOW_OPERATIONS)
            || !entries.iter().all(comparison)
            || !claims
                .values()
                .all(|claim| claim.get("operation").is_some_and(comparison))
        {
            return Err(invalid());
        }
        let operations = Self {
            entered: Vec::deserialize(entered)?,
            reserved: BTreeMap::deserialize(reserved)?,
            truncated: fields
                .get("truncated")
                .and_then(Value::as_bool)
                .ok_or_else(invalid)?,
        };
        if !operations.valid() {
            return Err(invalid());
        }
        Ok(operations)
    }
}

impl<'de> Deserialize<'de> for Operations {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::try_from(&Value::deserialize(deserializer)?).map_err(D::Error::custom)
    }
}

/// Only this task version can spend or release the reservation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reservation {
    /// Accepted definition version.
    pub version: u64,
    /// Pending evidence must resolve when this definition freezes.
    pub operation: Operation,
}

/// The comparison retained after the task and its inputs leave the detail window.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    /// Digest of the selected capability, paths, tools and project.
    pub configuration: String,
    /// Selected inputs or the exact reader still waiting for them.
    pub evidence: Evidence,
}

/// Pending inputs can narrow to a selection only within their original constraints.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Evidence {
    /// No selected inputs.
    Empty,
    /// Digest of the selected inputs.
    Selected(String),
    /// Digest that also accounts for a terminal outcome.
    Settlement(String),
    /// The reader has yet to freeze its inputs.
    Pending {
        /// Reader that owns this reservation.
        task: TaskId,
        /// Exact definition that can resolve the evidence.
        version: u64,
        /// An empty selection would contradict the bindings.
        required: bool,
        /// A terminal outcome can contribute to the selection.
        may_include_settlement: bool,
    },
}

/// Review identities use the canonical lowercase BLAKE3 encoding.
#[must_use]
pub fn valid_digest(key: &str) -> bool {
    blake3::Hash::from_hex(key).is_ok() && !key.bytes().any(|b| b.is_ascii_uppercase())
}

impl Operation {
    /// Check one comparison, including those preserved in historical per-check windows.
    #[must_use]
    pub fn valid(&self) -> bool {
        valid_digest(&self.configuration)
            && match &self.evidence {
                Evidence::Empty => true,
                Evidence::Selected(key) | Evidence::Settlement(key) => valid_digest(key),
                Evidence::Pending { version, .. } => *version != 0,
            }
    }
}

impl Operations {
    /// A truncated history must remain present even after its last reservation closes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.truncated && self.entered.is_empty() && self.reserved.is_empty()
    }

    /// Number of occupied comparison slots.
    #[must_use]
    pub fn occupied(&self) -> usize {
        self.entered.len() + self.reserved.len()
    }

    fn valid(&self) -> bool {
        let mut distinct = BTreeSet::new();
        self.entered.iter().all(|op| {
            op.valid() && !matches!(op.evidence, Evidence::Pending { .. }) && distinct.insert(op)
        }) && self.reserved.iter().all(|(id, claim)| {
            claim.version != 0
                && claim.operation.valid()
                && match &claim.operation.evidence {
                    Evidence::Pending { task, version, .. } => {
                        task == id && *version == claim.version
                    }
                    _ => true,
                }
        })
    }
}

#[test]
fn pending_and_entered_comparisons_share_one_bounded_history()
-> Result<(), Box<dyn std::error::Error>> {
    use serde_json::json;
    let attempts = (1..MAX_WORKFLOW_OPERATIONS)
        .map(|n| json!({"configuration":format!("{n:064x}"),"evidence":"empty"}))
        .collect::<Vec<_>>();
    let next = json!({"configuration":"b".repeat(64),"evidence":"empty"});
    let mut full = json!({
        "entered":attempts,
        "reserved":{"reader":{"version":2,"operation":{
            "configuration":"c".repeat(64),"evidence":{"pending":{
                "task":"reader","version":2,"required":true,"may_include_settlement":false
            }}
        }}},
        "truncated":false
    });
    let memory = Operations::deserialize(&full)?;
    assert_eq!(memory.occupied(), MAX_WORKFLOW_OPERATIONS);
    assert_eq!(serde_json::to_value(memory)?, full);
    for (field, value) in [
        (
            "/entered/1",
            full.pointer("/entered/0").ok_or("attempt")?.clone(),
        ),
        ("/entered/0/evidence", json!({"empty":null})),
        (
            "/reserved/reader/operation/evidence/pending",
            json!(["reader", 2, true, false]),
        ),
        (
            "/reserved/reader/operation/evidence/pending/version",
            json!(1),
        ),
    ] {
        let mut bad = full.clone();
        *bad.pointer_mut(field).ok_or("field")? = value;
        assert!(Operations::deserialize(&bad).is_err(), "{field}");
    }
    full.get_mut("entered")
        .and_then(Value::as_array_mut)
        .ok_or("attempts")?
        .push(next);
    assert!(Operations::deserialize(&full).is_err());
    Ok(())
}
