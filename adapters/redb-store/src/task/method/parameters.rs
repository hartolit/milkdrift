//! Input-only edits can skip all task bodies. The ordinary reverse links
//! identify unstarted consumers, and the task's origin tells us which
//! current names still supply a text parameter of the accepted method.
use super::{History, Table, bounds, invalid};
use crate::{
    error, json,
    schema::{METHOD_CATALOG, METHOD_ORIGINS, TASK_REFERENCES},
    task::{inputs, references, replace, rows},
};
use milkdrift_blueprint::{TaskDefinition, TaskInputBinding, TaskInputValue, WorkflowId};
use milkdrift_persistence::{PersistenceError, WorkflowDependency, WorkflowSnapshot};
use redb::{ReadableTable, ReadableTableMetadata, WriteTransaction};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Origin {
    key: String,
    pub(super) id: String,
    text: BTreeSet<String>,
}

fn text_required(name: &str) -> PersistenceError {
    bounds(format!(
        "method input {name} requires text or a captured text file"
    ))
}

impl Origin {
    pub(super) fn initial(
        key: &str,
        id: &str,
        selected: &TaskDefinition,
        document: &Value,
    ) -> Result<Self, PersistenceError> {
        let mut text = BTreeSet::new();
        let fields = document
            .pointer("/definition/inputs")
            .and_then(Value::as_object)
            .filter(|fields| fields.len() == selected.inputs.len())
            .ok_or_else(|| bounds("method task requires all selected inputs"))?;
        for (slot, binding) in &selected.inputs {
            // Admission rewrites producer aliases. Consumer parameters must
            // still match the exact binding selected in the queued use.
            if matches!(
                binding,
                TaskInputBinding::Inline { .. } | TaskInputBinding::Supplied { .. }
            ) && fields.get(slot) != Some(&serde_json::to_value(binding)?)
            {
                return Err(bounds("method parameter changed during activation"));
            }
            if let TaskInputBinding::Supplied { name, .. } = binding {
                text.insert(name.clone());
            }
        }
        Ok(Self {
            key: key.into(),
            id: id.into(),
            text,
        })
    }

    pub(super) fn decode(key: &str, bytes: &[u8]) -> Result<Self, PersistenceError> {
        let origin: Self = json::decode(bytes, "method origin")?;
        if origin.key != key {
            return Err(invalid());
        }
        Ok(origin)
    }

    pub(super) fn lookup(
        table: &impl ReadableTable<&'static str, &'static [u8]>,
        key: &str,
    ) -> Result<Option<Self>, PersistenceError> {
        table
            .get(key)
            .map_err(error::redb)?
            .map(|row| Self::decode(key, row.value()))
            .transpose()
    }

    // A local edit can redirect a parameter to another supplied name.
    // Recheck the new value and release the old name in this same commit.
    pub(super) fn revise(
        mut self,
        write: &WriteTransaction,
        links: &mut Table<'_>,
        snapshot: &WorkflowSnapshot,
        document: &Value,
    ) -> Result<(), PersistenceError> {
        if document.get("removed") == Some(&Value::Bool(true)) {
            return Ok(());
        }
        let mut text = BTreeSet::new();
        let original = document
            .pointer("/previous_definitions/0/inputs")
            .and_then(Value::as_object);
        let current = document.pointer("/definition/inputs");
        for (slot, parameter) in original.into_iter().flatten() {
            if let TaskInputBinding::Supplied { .. } = TaskInputBinding::deserialize(parameter)?
                && let Some(binding) = current.and_then(|fields| fields.get(slot))
                && let TaskInputBinding::Supplied { name, .. } =
                    TaskInputBinding::deserialize(binding)?
            {
                if matches!(
                    inputs::current_value(write, snapshot, &name)?,
                    Some(TaskInputValue::Json { .. } | TaskInputValue::Artifact { .. })
                ) {
                    return Err(text_required(&name));
                }
                text.insert(name);
            }
        }
        if text == self.text {
            return Ok(());
        }
        self.text = text;
        let bytes = json::encode(&self, "method origin")?;
        let prior = links
            .insert(self.key.as_str(), bytes.as_slice())
            .map_err(error::redb)?
            .ok_or_else(invalid)?;
        let mut table = write.open_table(METHOD_CATALOG).map_err(error::redb)?;
        let mut history = History::load(&table)?;
        history.bytes = replace(
            history.bytes,
            prior.value().len() as u64,
            bytes.len() as u64,
        )?;
        history.save(&mut table)
    }
}

pub(in crate::task) fn guard_bindings(
    write: &WriteTransaction,
    workflow: &WorkflowId,
    non_text: &BTreeSet<String>,
) -> Result<(), PersistenceError> {
    if non_text.is_empty() {
        return Ok(());
    }
    let origins = write.open_table(METHOD_ORIGINS).map_err(error::redb)?;
    if origins.is_empty().map_err(error::redb)? {
        return Ok(());
    }
    let base = rows::prefix(workflow);
    let links = write.open_table(TASK_REFERENCES).map_err(error::redb)?;
    for name in non_text {
        let mut after = None;
        loop {
            let page = references::dependent_page(
                &links,
                &base,
                WorkflowDependency::Input(name),
                after.as_ref(),
                200,
            )?;
            for task in &page {
                if Origin::lookup(&origins, &format!("{base}{task}"))?
                    .is_some_and(|origin| origin.text.contains(name))
                {
                    return Err(text_required(name));
                }
            }
            if page.len() < 200 {
                break;
            }
            after = page.last().cloned();
        }
    }
    Ok(())
}
