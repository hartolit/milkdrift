//! A single observation can wake several checks. Keep the mutable policy
//! state once in the workflow, commit to its bytes in the decision chain,
//! and append only the newly issued dispositions. Inspection reconstructs
//! each recent window from those original records.
use super::{Controls, PersistenceError, TaskId, Value, WorkflowSnapshot, digest, invalid, rows};
use milkdrift_capability::MAX_DURABLE_REFERENCE_BYTES;
use redb::ReadableTable;
use std::collections::BTreeMap;

use milkdrift_persistence::review::{
    self, HISTORY, MAX_CHECKS, MAX_OPERATIONS, MAX_REASON, UNAVAILABLE,
};
const REVIEW: &str = "review:";

fn checks(
    snapshot: &WorkflowSnapshot,
) -> Result<Option<&serde_json::Map<String, Value>>, PersistenceError> {
    let Some(value) = snapshot.document.get("assessment") else {
        return Ok(None);
    };
    if snapshot
        .document
        .get("schema_version")
        .and_then(Value::as_u64)
        != Some(8)
        || !snapshot
            .document
            .get("steering")
            .is_some_and(Value::is_object)
    {
        return Err(invalid());
    }
    value
        .as_object()
        .filter(|entries| (1..=MAX_CHECKS).contains(&entries.len()))
        .map(Some)
        .ok_or_else(invalid)
}

fn id(value: &Value) -> Result<TaskId, PersistenceError> {
    TaskId::new(value.as_str().ok_or_else(invalid)?).map_err(|_| invalid())
}

// Earlier physical formats committed only opaque digests. A newer comparison
// cannot be presented as a decision made by one of those writers.
pub(crate) fn check_earlier_operations(
    snapshot: &WorkflowSnapshot,
) -> Result<(), PersistenceError> {
    let Some(entries) = checks(snapshot)? else {
        return Ok(());
    };
    for policy in entries.values() {
        if policy.get("retired_requirement").is_some()
            || policy.get("operations_truncated").is_some()
        {
            return Err(invalid());
        }
        let operations = policy
            .get("operations")
            .and_then(Value::as_array)
            .filter(|items| items.len() <= MAX_OPERATIONS)
            .ok_or_else(invalid)?;
        for operation in operations {
            let key = operation.as_str().ok_or_else(invalid)?;
            if blake3::Hash::from_hex(key).is_err() || key.bytes().any(|b| b.is_ascii_uppercase()) {
                return Err(invalid());
            }
        }
    }
    Ok(())
}

pub(super) fn check_pins(
    tasks: &impl ReadableTable<&'static str, &'static [u8]>,
    snapshot: &WorkflowSnapshot,
) -> Result<(), PersistenceError> {
    let base = rows::prefix(&snapshot.workflow);
    for task in review::pins(&snapshot.document)? {
        if tasks
            .get(format!("{base}{task}").as_str())
            .map_err(crate::error::redb)?
            .is_none()
        {
            return Err(invalid());
        }
    }
    Ok(())
}

// A launch binds one source through its receipt. A failure can settle the
// same source automatically. Neither transition can skip an earlier round.
pub(super) fn check_sources(
    old: Option<&WorkflowSnapshot>,
    next: &WorkflowSnapshot,
    receipt: bool,
) -> Result<(), PersistenceError> {
    let before = old.map(checks).transpose()?.flatten();
    let after = checks(next)?;
    if before.is_some_and(|map| {
        map.keys()
            .any(|key| after.is_none_or(|entries| !entries.contains_key(key)))
    }) {
        return Err(invalid());
    }
    let Some(entries) = after else {
        return Ok(());
    };
    for (name, policy) in entries {
        let prior = before.and_then(|map| map.get(name));
        if !receipt
            && ["retired_requirement", "requirement"]
                .iter()
                .any(|key| prior.and_then(|p| p.get(key)) != policy.get(key))
        {
            return Err(invalid());
        }
        let previous = prior.and_then(|p| p.get("source")).filter(|v| !v.is_null());
        let current = policy.get("source").filter(|v| !v.is_null());
        let latest = policy.pointer("/decisions/0");
        let new_decision = latest != prior.and_then(|p| p.pointer("/decisions/0"));
        let valid = match (previous, current) {
            (None, None) => !new_decision,
            (None, Some(_)) => receipt && !new_decision,
            (Some(from), Some(to)) => from == to && !new_decision,
            (Some(from), None) => {
                // Disclosure of a reviewer's explanation follows the exact
                // publication accepted for this response. The admission is
                // still in the snapshot here, before moving to its own index.
                let admission = next
                    .document
                    .get("admissions")
                    .and_then(|map| map.get(from.as_str()?));
                let publication = admission
                    .filter(|a| a.get("status").and_then(Value::as_str) == Some("accepted"))
                    .and_then(|a| a.pointer("/response/identity"));
                new_decision
                    && latest.and_then(|v| v.get("source")) == Some(from)
                    && latest.and_then(|v| v.get("response_artifact")) == publication
            }
        };
        if !valid {
            return Err(invalid());
        }
    }
    Ok(())
}

pub(super) fn project(
    snapshot: &WorkflowSnapshot,
    controls: &mut Controls,
) -> Result<(), PersistenceError> {
    if controls.contains_key("feedback_basis")
        && !matches!(
            snapshot
                .document
                .get("schema_version")
                .and_then(Value::as_u64),
            Some(7 | 8)
        )
    {
        return Err(invalid());
    }
    let detached = snapshot.document.get("detached_reviews");
    let Some(entries) = checks(snapshot)? else {
        if detached.is_some() {
            return Err(invalid());
        }
        return Ok(());
    };
    let mut policies = BTreeMap::new();
    for (name, check) in entries {
        if name.trim().is_empty() || name.len() > 128 {
            return Err(invalid());
        }
        // A terminal or an automatic refusal can advance evidence without
        // a command receipt. It cannot change who or what is authorized.
        let fields = [
            "reviewer",
            "sources",
            "grant",
            "enabled",
            "round_limit",
            "stall_limit",
        ]
        .into_iter()
        .map(|field| check.get(field).ok_or_else(invalid))
        .collect::<Result<Vec<_>, _>>()?;
        policies.insert(name, fields);
        let decisions = check
            .get("decisions")
            .and_then(Value::as_array)
            .filter(|window| window.len() <= HISTORY)
            .ok_or_else(invalid)?;
        if !decisions.is_empty() {
            controls.insert(format!("{REVIEW}{name}"), Value::Array(decisions.clone()));
        }
    }
    // Keep the original digests until a balance moves. Displaced spending
    // can then change only in a command that changes the policy.
    let (state, policy) = if let Some(spent) = detached {
        if spent.as_object().is_none_or(|map| map.len() != 2)
            || spent.get("incomplete").and_then(Value::as_bool).is_none()
            || spent
                .get("balances")
                .and_then(Value::as_object)
                .is_none_or(|map| map.len() > MAX_CHECKS)
        {
            return Err(invalid());
        }
        (
            serde_json::to_vec(&(entries, spent))?,
            serde_json::to_vec(&(policies, spent))?,
        )
    } else {
        (serde_json::to_vec(entries)?, serde_json::to_vec(&policies)?)
    };
    controls.insert("assessment".into(), digest(&state).into());
    controls.insert("assessment_policy".into(), digest(&policy).into());
    Ok(())
}

pub(super) fn check_change(
    prior: &Controls,
    changed: &Controls,
    generation: u64,
    receipt: Option<&str>,
) -> Result<(), PersistenceError> {
    if let Some(basis) = changed.get("feedback_basis")
        && (receipt.is_none() || basis.as_u64() != Some(generation))
    {
        return Err(invalid());
    }
    let update = changed.get("assessment");
    let policy = changed.get("assessment_policy");
    if policy.is_some() && (receipt.is_none() || update.is_none())
        || update.is_some() && !prior.contains_key("assessment_policy") && policy.is_none()
        || [update, policy].into_iter().flatten().any(|digest| {
            digest
                .as_str()
                .is_none_or(|s| blake3::Hash::from_hex(s).is_err())
        })
    {
        return Err(invalid());
    }
    for (key, decision) in changed {
        if key.starts_with(REVIEW) {
            let tasks = decision
                .get("tasks")
                .and_then(Value::as_array)
                .ok_or_else(invalid)?;
            let disposition = decision
                .get("disposition")
                .and_then(Value::as_str)
                .ok_or_else(invalid)?;
            let fields = match decision.get("response_artifact") {
                None => 5,
                Some(Value::String(identity))
                    if receipt.is_some()
                        && (1..=MAX_DURABLE_REFERENCE_BYTES).contains(&identity.len()) =>
                {
                    6
                }
                Some(_) => return Err(invalid()),
            };
            if update.is_none()
                || decision.as_object().is_none_or(|map| map.len() != fields)
                || decision.get("generation").and_then(Value::as_u64) != Some(generation)
                || decision
                    .get("reason")
                    .and_then(Value::as_str)
                    .is_none_or(|reason| reason.len() > MAX_REASON)
                || disposition.is_empty()
                || disposition.len() > 128
                || tasks.len() > milkdrift_blueprint::MAX_TASK_BATCH_ACTIONS
                || receipt.is_none() && (disposition != UNAVAILABLE || !tasks.is_empty())
            {
                return Err(invalid());
            }
            id(decision.get("source").ok_or_else(invalid)?)?;
            for task in tasks {
                id(task)?;
            }
        }
    }
    Ok(())
}

// Replacing a window is legal only when it prepends one decision and
// removes at most the oldest. All earlier entries keep their exact bytes.
pub(super) fn compact(prior: &Controls, changed: &mut Controls) -> Result<(), PersistenceError> {
    for (key, value) in changed {
        if !key.starts_with(REVIEW) {
            continue;
        }
        let (decision, retained) = value
            .as_array()
            .and_then(|list| list.split_first())
            .ok_or_else(invalid)?;
        let previous = prior
            .get(key)
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let prefix = match previous {
            [prefix @ .., _] if previous.len() == HISTORY => prefix,
            _ => previous,
        };
        if retained != prefix {
            return Err(invalid());
        }
        *value = decision.clone();
    }
    Ok(())
}

pub(super) fn restore(
    controls: &mut Controls,
    key: &str,
    decision: &Value,
) -> Result<bool, PersistenceError> {
    if !key.starts_with(REVIEW) {
        return Ok(false);
    }
    if !controls.contains_key(key)
        && controls
            .keys()
            .filter(|name| name.starts_with(REVIEW))
            .count()
            >= MAX_CHECKS
    {
        return Err(invalid());
    }
    let window = controls
        .entry(key.to_owned())
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or_else(invalid)?;
    if window.len() == HISTORY {
        window.pop();
    }
    window.insert(0, decision.clone());
    Ok(true)
}
