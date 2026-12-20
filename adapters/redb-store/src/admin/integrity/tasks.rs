use super::ScanContext;
use crate::{
    error, json,
    schema::{
        NATIVE_PATH_CLAIMS, PEER_EXECUTION_TOMBSTONES, PEER_EXECUTIONS, TASK_ACCOUNTING,
        TASK_ACTION_OWNERS, TASK_FACTS, TASK_HEADERS, TASK_INPUTS, TASK_OUTPUT_USAGE,
        TASK_RECEIPTS, WORKSPACE_BUDGETS, WORKSPACE_USAGE,
    },
};
use milkdrift_persistence::PersistenceError;

pub(super) fn scan(context: &mut ScanContext<'_, '_>) -> Result<(), PersistenceError> {
    let read = context.read;
    let headers = read.open_table(TASK_HEADERS).map_err(error::redb)?;
    context.string_bytes(
        0,
        &read.open_table(TASK_RECEIPTS).map_err(error::redb)?,
        "task_receipts",
        |key, bytes| crate::task::checked_receipt(&headers, key, bytes).map(drop),
    )?;
    context.string_bytes(
        1,
        &read.open_table(TASK_ACCOUNTING).map_err(error::redb)?,
        "task_accounting",
        crate::task::validate_accounting_row,
    )?;
    context.string_string(
        2,
        &read.open_table(TASK_ACTION_OWNERS).map_err(error::redb)?,
        "task_action_owners",
        |action, actor| {
            if !action.starts_with("stop:") || actor.is_empty() {
                return Err(error::corruption("mandatory action has invalid owner"));
            }
            let receipts = read.open_table(TASK_RECEIPTS).map_err(error::redb)?;
            let key = format!("{}:{actor}{action}", actor.len());
            if receipts.get(key.as_str()).map_err(error::redb)?.is_none() {
                return Err(error::corruption("mandatory action lost exact receipt"));
            }
            Ok(())
        },
    )?;
    context.string_bytes(
        3,
        &read.open_table(NATIVE_PATH_CLAIMS).map_err(error::redb)?,
        "native_path_claims",
        |key, bytes| {
            let claim: milkdrift_persistence::NativePathClaim =
                json::decode(bytes, "native path claim")?;
            crate::native_paths::validate_claim(key, &claim)
        },
    )?;
    context.string_bytes(
        4,
        &read.open_table(TASK_OUTPUT_USAGE).map_err(error::redb)?,
        "task_output_usage",
        |_, bytes| crate::task::validate_output_usage(bytes),
    )?;
    context.string_bytes(
        super::phase::TASK_INPUTS,
        &read.open_table(TASK_INPUTS).map_err(error::redb)?,
        "task_inputs",
        |key, bytes| crate::task::validate_input_row(read, key, bytes),
    )?;
    context.string_bytes(
        super::phase::TASK_FACTS,
        &read.open_table(TASK_FACTS).map_err(error::redb)?,
        "task_facts",
        |key, _| crate::task::validate_fact_owner(read, key),
    )?;
    for (phase, table, component) in [
        (
            super::phase::TASK_DECISIONS,
            crate::schema::TASK_DECISIONS,
            "task_decisions",
        ),
        (
            super::phase::TASK_ADMISSIONS,
            crate::schema::TASK_ADMISSIONS,
            "task_admissions",
        ),
        (
            super::phase::TASK_REFERENCES,
            crate::schema::TASK_REFERENCES,
            "task_references",
        ),
        (
            super::phase::TASK_INPUT_PINS,
            crate::schema::TASK_INPUT_PINS,
            "task_input_pins",
        ),
        (
            super::phase::TASK_PROOFS,
            crate::schema::TASK_PROOFS,
            "task_proofs",
        ),
    ] {
        context.string_bytes(
            phase,
            &read.open_table(table).map_err(error::redb)?,
            component,
            |key, _| crate::task::validate_index_owner(read, key),
        )?;
    }
    for (phase, table, component) in [
        (12, WORKSPACE_USAGE, "artifact_owner_usage"),
        (13, WORKSPACE_BUDGETS, "artifact_owner_budget"),
    ] {
        context.string_bytes(
            phase,
            &read.open_table(table).map_err(error::redb)?,
            component,
            |key, _| {
                let owner = crate::artifact::owner::domain_owner(key)?;
                crate::artifact::domain::validated_workspace_domain(read, &owner)?
                    .ok_or_else(|| error::corruption("artifact domain is missing"))?;
                Ok(())
            },
        )?;
    }
    Ok(())
}

pub(super) fn scan_peers(context: &mut ScanContext<'_, '_>) -> Result<(), PersistenceError> {
    let read = context.read;
    for (phase, table, component) in [
        (62, PEER_EXECUTIONS, "peer_executions"),
        (63, PEER_EXECUTION_TOMBSTONES, "peer_tombstones"),
    ] {
        context.string_bytes(
            phase,
            &read.open_table(table).map_err(error::redb)?,
            component,
            |key, _| crate::peer::snapshot_in_read_transaction_text(read, key).map(|_| ()),
        )?;
    }
    Ok(())
}
