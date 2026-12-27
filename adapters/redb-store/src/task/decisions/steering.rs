//! An enrollment records the reviewed boundary. A later decision only
//! replaces changed fields, appends the latest explanation and adds or
//! clears approvals. Reconstruct the same control projection for integrity
//! checks, including histories that began with full steering snapshots.
use super::{Controls, PersistenceError, TaskId, Value, invalid};
use milkdrift_persistence::review::{Action, RECENT_CHANGES};
use serde::Deserialize;
use serde_json::Map;
use std::collections::BTreeSet;

pub(super) const DELTA: &str = "steering_edit";

fn object(value: &Value) -> Result<&Map<String, Value>, PersistenceError> {
    value.as_object().ok_or_else(invalid)
}

fn ids(value: &Value) -> Result<BTreeSet<TaskId>, PersistenceError> {
    let array = value.as_array().ok_or_else(invalid)?;
    let ids = array
        .iter()
        .map(|id| TaskId::new(id.as_str().ok_or_else(invalid)?).map_err(|_| invalid()))
        .collect::<Result<BTreeSet<_>, _>>()?;
    if ids.len() != array.len()
        || ids.len() > milkdrift_blueprint::MAX_LIVE_WORKFLOW_TASKS as usize
        || serde_json::to_value(&ids)? != *value
    {
        return Err(invalid());
    }
    Ok(ids)
}

// Keep the full list in its historical decision. Its digest identifies
// the source for every version-specific permission on the stopped copy.
pub(in crate::task) fn inherit(steering: &mut Value) -> Result<BTreeSet<TaskId>, PersistenceError> {
    let fields = steering.as_object_mut().ok_or_else(invalid)?;
    let Some(allowed) = fields.remove("allowed") else {
        return Ok(BTreeSet::new());
    };
    let tasks = ids(&allowed)?;
    if fields.contains_key("survivors")
        || fields
            .insert(
                "inherited".into(),
                super::digest(&serde_json::to_vec(&allowed)?).into(),
            )
            .is_some()
    {
        return Err(invalid());
    }
    Ok(tasks)
}

fn apply(before: &Value, edit: &Value, generation: u64) -> Result<Value, PersistenceError> {
    let mut next = object(before)?.clone();
    let fields = object(edit)?;
    // Historical physical 48 decisions could retire inherited IDs. Replay
    // those deltas before checking the final list against the cutover proof.
    if let Some(retired) = fields.get("retired") {
        let retired = ids(retired)?;
        let allowed = next.get_mut("allowed").ok_or_else(invalid)?;
        let mut current = ids(allowed)?;
        if fields.len() != 1 || retired.is_empty() || !retired.is_subset(&current) {
            return Err(invalid());
        }
        current.retain(|id| !retired.contains(id));
        *allowed = serde_json::to_value(current).map_err(|_| invalid())?;
        return Ok(Value::Object(next));
    }
    let change = fields.get("changes").ok_or_else(invalid)?;
    let action =
        Action::deserialize(change.get("action").ok_or_else(invalid)?).map_err(|_| invalid())?;
    if fields.contains_key("allowed")
        || fields.contains_key("inherited")
        || action == Action::Enroll
        || fields.contains_key("version") != (action == Action::Redirect)
        || fields
            .get("version")
            .is_some_and(|v| v.as_u64() != Some(generation))
        || fields.contains_key("survivors") && action != Action::Redirect
    {
        return Err(invalid());
    }
    // A redirect replaces the exact legacy permission set. It may never
    // be enlarged, even if a later definition has the same task identity.
    if action == Action::Redirect {
        next.remove("allowed");
        next.remove("inherited");
        if fields
            .get("survivors")
            .or_else(|| next.get("survivors"))
            .is_none_or(|v| {
                v.as_object().is_none_or(|map| {
                    map.values()
                        .any(|version| version.as_u64().is_none_or(|n| n == 0))
                })
            })
        {
            return Err(invalid());
        }
    }
    for (name, value) in fields {
        match name.as_str() {
            "changes" => {
                let prior = next
                    .get_mut(name)
                    .and_then(Value::as_array_mut)
                    .ok_or_else(invalid)?;
                if prior.len() > RECENT_CHANGES
                    || value.get("generation").and_then(Value::as_u64) != Some(generation)
                {
                    return Err(invalid());
                }
                if prior.len() == RECENT_CHANGES {
                    prior.remove(0);
                }
                prior.push(value.clone());
            }
            "approvals" => {
                let approved = next
                    .get_mut(name)
                    .and_then(Value::as_object_mut)
                    .ok_or_else(invalid)?;
                let approvals = object(value)?;
                if approvals.is_empty() {
                    if approved.is_empty() || !matches!(action, Action::Redirect | Action::Amend) {
                        return Err(invalid());
                    }
                    approved.clear();
                } else {
                    if action != Action::Attest || approvals.len() != 1 {
                        return Err(invalid());
                    }
                    for (check, approval) in approvals {
                        if approval.get("generation").and_then(Value::as_u64) != Some(generation)
                            || approved.insert(check.clone(), approval.clone()).is_some()
                        {
                            return Err(invalid());
                        }
                    }
                }
            }
            _ => {
                if next.get(name) == Some(value) || name != "survivors" && !next.contains_key(name)
                {
                    return Err(invalid());
                }
                next.insert(name.clone(), value.clone());
            }
        }
    }
    Ok(Value::Object(next))
}

pub(super) fn compact(
    prior: &Controls,
    changed: &mut Controls,
    generation: u64,
) -> Result<(), PersistenceError> {
    let Some(next) = changed.get("steering") else {
        return Ok(());
    };
    let Some(before) = prior.get("steering") else {
        return if next.get("allowed").is_some() || next.get("inherited").is_some() {
            Err(invalid())
        } else {
            Ok(())
        };
    };
    let previous = object(before)?;
    let mut edit = object(next)?.clone();
    edit.retain(|name, value| previous.get(name) != Some(value));
    if let Some(window) = edit.get_mut("changes") {
        *window = window
            .as_array()
            .and_then(|entries| entries.last())
            .ok_or_else(invalid)?
            .clone();
    }
    if let Some(approvals) = edit.get_mut("approvals") {
        let issued = previous
            .get("approvals")
            .and_then(Value::as_object)
            .ok_or_else(invalid)?;
        approvals
            .as_object_mut()
            .ok_or_else(invalid)?
            .retain(|name, value| issued.get(name) != Some(value));
    }
    let edit = Value::Object(edit);
    if apply(before, &edit, generation)? != *next {
        return Err(invalid());
    }
    changed.remove("steering");
    changed.insert(DELTA.to_owned(), edit);
    Ok(())
}

pub(super) fn restore(
    prior: &Controls,
    changed: &mut Controls,
    generation: u64,
) -> Result<(), PersistenceError> {
    if let Some(update) = changed.remove(DELTA) {
        let previous = prior.get("steering").ok_or_else(invalid)?;
        let next = apply(previous, &update, generation)?;
        if changed.insert("steering".into(), next).is_some() {
            return Err(invalid());
        }
    }
    Ok(())
}

#[test]
fn legacy_ids_are_only_evidence_of_a_prior_acceptance() -> Result<(), Box<dyn std::error::Error>> {
    use serde_json::json;
    let previous = json!({
        "version":2, "allowed":["old"], "operations":["measure"], "checks":["sample"],
        "approvals":{"sample":{"generation":3}},
        "changes":(3..=10).map(|generation|json!({"generation":generation})).collect::<Vec<_>>(),
    });
    let prior = Controls::from([("steering".into(), previous)]);
    let previous = prior.get("steering").ok_or("direction")?;
    let mut cutover = previous.clone();
    assert_eq!(
        inherit(&mut cutover)?,
        BTreeSet::from([TaskId::new("old")?])
    );
    assert_eq!(
        cutover.get("inherited"),
        Some(&json!(super::digest(br#"["old"]"#)))
    );
    assert!(cutover.get("allowed").is_none());
    for allowed in [json!(["old", "old"]), json!(["old", "new"]), json!([null])] {
        assert!(inherit(&mut json!({"allowed":allowed})).is_err());
    }
    let mut revised = prior.clone();
    *revised
        .get_mut("steering")
        .and_then(|s| s.get_mut("allowed"))
        .ok_or("permissions")? = json!([]);
    let mut retirement = Controls::from([(DELTA.into(), json!({"retired":["old"]}))]);
    assert!(compact(&prior, &mut revised.clone(), 11).is_err());
    restore(&prior, &mut retirement, 11)?;
    assert_eq!(retirement, revised);
    let change = json!({"generation":11,"action":"redirect"});
    for edit in [
        json!({"allowed":["new"]}),
        json!({"retired":[]}),
        json!({"retired":["old","old"]}),
        json!({"retired":["unknown"]}),
        json!({"version":11}),
        json!({"changes":{"generation":11,"action":"unknown"}}),
        json!({"changes":change,"version":10,"survivors":{"old":1}}),
        json!({"changes":change,"version":11,"survivors":{"old":0}}),
        json!({"changes":change,"version":11}),
        json!({"changes":{"generation":11,"action":"stop"},"survivors":{"old":1}}),
        json!({"changes":{"generation":11,"action":"attest"},"approvals":{"new":{"generation":10}}}),
    ] {
        assert!(apply(previous, &edit, 11).is_err(), "{edit}");
    }
    let mut next = prior.clone();
    let fields = next
        .get_mut("steering")
        .and_then(Value::as_object_mut)
        .ok_or("direction")?;
    fields.remove("allowed");
    fields.insert("version".into(), 11.into());
    fields.insert("survivors".into(), json!({"old":1}));
    fields.insert("approvals".into(), json!({}));
    let changes = fields
        .get_mut("changes")
        .and_then(Value::as_array_mut)
        .ok_or("changes")?;
    changes.remove(0);
    changes.push(change.clone());
    let mut edited = next.clone();
    compact(&prior, &mut edited, 11)?;
    assert_eq!(
        edited.get(DELTA),
        Some(&json!({
            "version":11, "survivors":{"old":1}, "approvals":{}, "changes":change,
        }))
    );
    restore(&prior, &mut edited, 11)?;
    assert_eq!(edited, next);
    let mut forged = prior.clone();
    *forged
        .get_mut("steering")
        .and_then(|s| s.get_mut("allowed"))
        .ok_or("permissions")? = json!(["old", "new"]);
    assert!(compact(&prior, &mut forged, 11).is_err());
    assert!(compact(&Controls::new(), &mut forged, 11).is_err());
    Ok(())
}
