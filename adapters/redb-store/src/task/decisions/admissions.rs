//! A task may have two links. Its own terminal decision and the decision
//! which allocated it occupy separate ranges. Both point to the original
//! decision bytes, including the response and local alias map.

use super::{
    Change, Decision, Table, add, address, append, bounds, charge, digest, head, invalid, rows,
};
use crate::{
    error, json,
    schema::{TASK_ADMISSIONS, TASK_DECISIONS, TASK_RECEIPTS},
    task::{MAX_WORKFLOW_PAGE_BYTES, read_receipt, receipt_key},
};
use milkdrift_blueprint::{MAX_TASK_BATCH_ACTIONS, TaskId, WorkflowId};
use milkdrift_persistence::{
    PersistenceError, WorkflowAdmissionSelection, WorkflowCommandAcceptance,
};
use redb::{ReadTransaction, ReadableTable};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn is_closed(value: &Value) -> bool {
    matches!(
        value.get("status").and_then(Value::as_str),
        Some("accepted" | "repaired" | "dismissed")
    )
}

pub(super) struct Admission<'a> {
    source: &'a TaskId,
    value: &'a Value,
    children: BTreeSet<TaskId>,
}

// Runtime interprets the proposal. Storage protects the immutable source
// and the correspondence between an acceptance and its assigned children.
pub(super) fn verify<'a>(
    source: &'a TaskId,
    value: &'a Value,
    previous: Option<&Value>,
    generation: u64,
    observed: bool,
) -> Result<Admission<'a>, PersistenceError> {
    let admission = Admission::parse(source, value, generation)?;
    let status = value.get("status").and_then(Value::as_str);
    if let Some(old) = previous {
        // A refusal of automatic feedback can only close the opportunity.
        // A later snapshot cannot reopen it or erase a prior rejection.
        let feedback = old.get("repair_allowed").and_then(Value::as_bool) == Some(true);
        let valid = match (old.get("status").and_then(Value::as_str), status) {
            (Some("pending"), Some("accepted" | "rejected" | "dismissed"))
            | (Some("rejected"), Some("dismissed")) => true,
            (Some("rejected"), Some("repaired")) => feedback,
            (Some("rejected"), Some("rejected")) => {
                feedback && value.get("repair_allowed").and_then(Value::as_bool) == Some(false)
            }
            _ => false,
        };
        if !valid
            || old.get("response") != value.get("response")
            || old.get("expected_generation") != value.get("expected_generation")
            || admission.closed()
                && (old.get("reason") != value.get("reason")
                    || old.get("repair_allowed") != value.get("repair_allowed"))
        {
            return Err(invalid());
        }
    } else if !observed && status != Some("pending") {
        return Err(invalid());
    }
    Ok(admission)
}

impl<'a> Admission<'a> {
    fn parse(
        source: &'a TaskId,
        value: &'a Value,
        generation: u64,
    ) -> Result<Self, PersistenceError> {
        let aliases = value
            .get("aliases")
            .and_then(Value::as_object)
            .ok_or_else(invalid)?;
        let receipt = value.get("receipt_key").ok_or_else(invalid)?;
        let valid = match value.get("status").and_then(Value::as_str) {
            Some("accepted" | "repaired") => receipt.is_string(),
            Some("pending" | "rejected" | "dismissed") => receipt.is_null() && aliases.is_empty(),
            _ => false,
        };
        if !valid
            || aliases.len() > MAX_TASK_BATCH_ACTIONS
            || value
                .get("expected_generation")
                .and_then(Value::as_u64)
                .is_none_or(|start| !(1..=generation).contains(&start))
        {
            return Err(invalid());
        }
        let mut children = BTreeSet::new();
        for (alias, child) in aliases {
            TaskId::new(alias).map_err(|_| invalid())?;
            let id = TaskId::new(child.as_str().ok_or_else(invalid)?).map_err(|_| invalid())?;
            if id == *source || !children.insert(id) {
                return Err(invalid());
            }
        }
        Ok(Self {
            source,
            value,
            children,
        })
    }

    pub(super) fn closed(&self) -> bool {
        is_closed(self.value)
    }

    pub(super) fn require_tasks(
        &self,
        tasks: &impl ReadableTable<&'static str, &'static [u8]>,
        base: &str,
        source: &TaskId,
    ) -> Result<(), PersistenceError> {
        for task in std::iter::once(source).chain(&self.children) {
            if tasks
                .get(format!("{base}{task}").as_str())
                .map_err(error::redb)?
                .is_none()
            {
                return Err(invalid());
            }
        }
        Ok(())
    }

    pub(super) fn require_acceptance(
        &self,
        owner: &str,
        key: &str,
        command: &WorkflowCommandAcceptance,
        workflow: &WorkflowId,
        generation: u64,
    ) -> Result<(), PersistenceError> {
        if let Some(action) = &command.reserved_action
            && (self.value.get("status").and_then(Value::as_str) != Some("dismissed")
                || action != &format!("dismiss:{workflow}:{}", self.source))
        {
            return Err(invalid());
        }
        // A dismissal can be issued by another authorized editor. It has
        // no model key or allocated children of its own.
        if let Some(model_key) = self.value.get("receipt_key").and_then(Value::as_str)
            && (command.actor != owner
                || command.key != model_key
                || receipt_key(owner, model_key)? != key
                || command.result.get("workflow_id").and_then(Value::as_str)
                    != Some(workflow.as_str())
                || command.result.get("generation").and_then(Value::as_u64) != Some(generation)
                || command.result.get("aliases") != self.value.get("aliases")
                || self
                    .value
                    .get("expected_generation")
                    .and_then(Value::as_u64)
                    .is_none_or(|start| start >= generation))
        {
            return Err(invalid());
        }
        Ok(())
    }

    fn keys(&self, base: &str, source: &TaskId) -> impl Iterator<Item = String> {
        std::iter::once(format!("{base}s{source}")).chain(
            self.children
                .iter()
                .map(move |child| format!("{base}c{child}")),
        )
    }
}

pub(super) fn check_receipt(
    read: &ReadTransaction,
    decision: &Decision,
    owner: &str,
    admission: Option<&Admission<'_>>,
) -> Result<(), PersistenceError> {
    // At conversion the original decision generation is unknown. A saved
    // acceptance still identifies its exact receipt independently.
    let model_key = admission.and_then(|a| a.value.get("receipt_key")?.as_str());
    let observed = model_key
        .filter(|_| decision.observed)
        .map(|key| receipt_key(owner, key))
        .transpose()?;
    let Some(key) = decision.receipt.as_deref().or(observed.as_deref()) else {
        if !decision.observed && admission.is_some_and(Admission::closed)
            || matches!(&decision.change, Change::Controls(fields) if fields.contains_key("authority_generation"))
        {
            return Err(invalid());
        }
        return Ok(());
    };
    let receipts = read.open_table(TASK_RECEIPTS).map_err(error::redb)?;
    let bytes = receipts
        .get(key)
        .map_err(error::redb)?
        .ok_or_else(invalid)?;
    let receipt = read_receipt(key, bytes.value())?;
    if receipt.workflow != decision.workflow
        || receipt.generation > decision.generation
        || !decision.observed && receipt.generation != decision.generation
    {
        return Err(invalid());
    }
    if let Change::Controls(fields) = &decision.change {
        super::binding::check_approval(fields, owner, decision.generation, &receipt.acceptance)?;
    }
    if let Some(terminal) = admission.filter(|a| a.closed()) {
        terminal.require_acceptance(
            owner,
            key,
            &receipt.acceptance,
            &receipt.workflow,
            receipt.generation,
        )?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    source: TaskId,
    generation: u64,
    digest: String,
}

fn link(source: &TaskId, generation: u64, hash: &str) -> Result<Vec<u8>, PersistenceError> {
    json::encode(
        &Link {
            source: source.clone(),
            generation,
            digest: hash.to_owned(),
        },
        "workflow admission",
    )
}

pub(super) fn insert(
    index: &mut Table<'_>,
    base: &str,
    source: &TaskId,
    value: &Value,
    generation: u64,
    hash: &str,
) -> Result<u64, PersistenceError> {
    let bytes = link(source, generation, hash)?;
    Admission::parse(source, value, generation)?
        .keys(base, source)
        .try_fold(0, |sum, key| add(sum, append(index, &key, &bytes)?))
}

pub(super) fn check_links(
    index: &impl ReadableTable<&'static str, &'static [u8]>,
    base: &str,
    source: &TaskId,
    admission: &Admission<'_>,
    generation: u64,
    hash: &str,
) -> Result<u64, PersistenceError> {
    let expected = link(source, generation, hash)?;
    let mut total = 0;
    for key in admission.keys(base, source) {
        let bytes = index
            .get(key.as_str())
            .map_err(error::redb)?
            .ok_or_else(invalid)?;
        if bytes.value() != expected {
            return Err(invalid());
        }
        total = add(total, charge(&key, bytes.value())?)?;
    }
    Ok(total)
}

fn resolve(
    decisions: &impl ReadableTable<&'static str, &'static [u8]>,
    index: &impl ReadableTable<&'static str, &'static [u8]>,
    workflow: &WorkflowId,
    generation: u64,
    key: &str,
    bytes: &[u8],
) -> Result<Decision, PersistenceError> {
    let link: Link = json::decode(bytes, "workflow admission")?;
    let base = rows::prefix(workflow);
    let position = address(&base, link.generation, Some(&link.source));
    let row = decisions
        .get(position.as_str())
        .map_err(error::redb)?
        .ok_or_else(invalid)?;
    let decision = Decision::decode(workflow, generation, &position, row.value())?;
    let Change::Admission { source, value } = &decision.change else {
        return Err(invalid());
    };
    let admission = Admission::parse(source, value, decision.generation)?;
    if !admission.closed()
        || link.digest != digest(row.value())
        || !admission
            .keys(&base, source)
            .any(|expected| key == expected)
    {
        return Err(invalid());
    }
    check_links(
        index,
        &base,
        source,
        &admission,
        decision.generation,
        &link.digest,
    )?;
    Ok(decision)
}

pub(super) fn lookup(
    index: &Table<'_>,
    decisions: &Table<'_>,
    workflow: &WorkflowId,
    generation: u64,
    source: &TaskId,
) -> Result<Option<Value>, PersistenceError> {
    let key = format!("{}s{source}", rows::prefix(workflow));
    let Some(row) = index.get(key.as_str()).map_err(error::redb)? else {
        return Ok(None);
    };
    let decision = resolve(decisions, index, workflow, generation, &key, row.value())?;
    match decision.change {
        Change::Admission { value, .. } => Ok(Some(value)),
        Change::Controls(_) => Err(invalid()),
    }
}

pub(in crate::task) fn read(
    read: &ReadTransaction,
    workflow: &WorkflowId,
    generation: u64,
    selection: WorkflowAdmissionSelection<'_>,
) -> Result<BTreeMap<TaskId, Value>, PersistenceError> {
    rows::guard(read, workflow, generation)?;
    let base = rows::prefix(workflow);
    let decisions = read.open_table(TASK_DECISIONS).map_err(error::redb)?;
    let index = read.open_table(TASK_ADMISSIONS).map_err(error::redb)?;
    let saved = head(&decisions, workflow, generation)?;
    let fetch = |key: &str, bytes: &[u8]| {
        let decision = resolve(&decisions, &index, workflow, generation, key, bytes)?;
        let Change::Admission { source, value } = &decision.change else {
            return Err(invalid());
        };
        let admission = Admission::parse(source, value, decision.generation)?;
        let owner = &saved.as_ref().ok_or_else(invalid)?.owner;
        check_receipt(read, &decision, owner, Some(&admission))?;
        Ok((source.clone(), value.clone()))
    };
    let mut result = BTreeMap::new();
    match selection {
        WorkflowAdmissionSelection::One(id) => {
            for key in [format!("{base}s{id}"), format!("{base}c{id}")] {
                if let Some(row) = index.get(key.as_str()).map_err(error::redb)? {
                    let (source, value) = fetch(&key, row.value())?;
                    result.insert(source, value);
                }
            }
        }
        WorkflowAdmissionSelection::Page { after, limit } => {
            if !(1..=200).contains(&limit) {
                return Err(bounds("workflow admission page requires 1..=200 sources"));
            }
            let prefix = format!("{base}s");
            let start = format!("{prefix}{}", after.map_or("", TaskId::as_str));
            let mut remaining = MAX_WORKFLOW_PAGE_BYTES;
            for entry in index.range(start.as_str()..).map_err(error::redb)? {
                let (key, bytes) = entry.map_err(error::redb)?;
                let Some(id) = key.value().strip_prefix(&prefix) else {
                    break;
                };
                if after.is_some_and(|task| task.as_str() == id) {
                    continue;
                }
                let (source, value) = fetch(key.value(), bytes.value())?;
                let size = serde_json::to_vec(&value)?.len();
                if !result.is_empty() && size > remaining {
                    break;
                }
                remaining = remaining.saturating_sub(size);
                result.insert(source, value);
                if result.len() == usize::from(limit) {
                    break;
                }
            }
        }
    }
    Ok(result)
}
