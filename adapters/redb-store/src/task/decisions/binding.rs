//! Record the exact new basis and ceiling on each explicit binding. A
//! creation-only workflow retains its existing decision bytes until then.
use super::{Controls, invalid};
use milkdrift_authority::ExecutionAuthorityBasis;
use milkdrift_persistence::{PersistenceError, WorkflowCommandAcceptance, WorkflowSnapshot};
use serde::Deserialize;
use serde_json::Value;

pub(super) fn project(document: &Value, fields: &mut Controls) -> Result<(), PersistenceError> {
    if fields.contains_key("authority_generation") {
        for name in ["execution_authority", "allowance"] {
            fields.insert(
                name.to_owned(),
                document.get(name).ok_or_else(invalid)?.clone(),
            );
        }
    }
    Ok(())
}

pub(super) fn check_change(
    prior: Option<&WorkflowSnapshot>,
    next: &WorkflowSnapshot,
    command: Option<&WorkflowCommandAcceptance>,
) -> Result<(), PersistenceError> {
    let Some(prior) = prior else {
        return if next.document.get("authority_generation").is_none() {
            Ok(())
        } else {
            Err(invalid())
        };
    };
    let old = &prior.document;
    let new = &next.document;
    if old.get("authority_generation") == new.get("authority_generation") {
        if old.get("execution_authority") != new.get("execution_authority")
            || old.get("allowance") != new.get("allowance")
        {
            return Err(invalid());
        }
        return Ok(());
    }
    let command = command.ok_or_else(invalid)?;
    let previous = old.get("execution_authority").ok_or_else(invalid)?;
    let mut fields = Controls::new();
    fields.insert(
        "authority_generation".to_owned(),
        new.get("authority_generation").ok_or_else(invalid)?.clone(),
    );
    project(new, &mut fields)?;
    check_approval(&fields, &next.owner_actor, next.generation, command)?;
    let basis = fields.get("execution_authority").ok_or_else(invalid)?;
    if previous.get("lineage_revision") != basis.get("lineage_revision")
        || command.result.pointer("/renewal/previous_grant") != Some(&reference(previous)?)
    {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn check_approval(
    fields: &Controls,
    owner: &str,
    generation: u64,
    command: &WorkflowCommandAcceptance,
) -> Result<(), PersistenceError> {
    let Some(bound) = fields.get("authority_generation") else {
        return if fields.contains_key("execution_authority") || fields.contains_key("allowance") {
            Err(invalid())
        } else {
            Ok(())
        };
    };
    let basis = fields.get("execution_authority").ok_or_else(invalid)?;
    if bound.as_u64() != Some(generation)
        || command.actor == owner
        || command
            .result
            .pointer("/renewal/actor")
            .and_then(Value::as_str)
            != Some(command.actor.as_str())
        || command.result.pointer("/renewal/request/grant") != Some(&reference(basis)?)
        || basis.get("actor").and_then(Value::as_str) != Some(owner)
    {
        return Err(invalid());
    }
    Ok(())
}

fn reference(value: &Value) -> Result<Value, PersistenceError> {
    let basis = ExecutionAuthorityBasis::deserialize(value).map_err(|_| invalid())?;
    Ok(serde_json::json!({
        "grant_id": basis.grant(), "grant_digest": basis.grant_digest(),
        "grant_revision": basis.grant_revision().to_string(),
        "revocation_generation": basis.revocation_generation().to_string(),
    }))
}
