//! Permission to investigate is local to one check. The same external work
//! cannot be commissioned twice by citing a different check or renaming a gap.
use super::{RuntimeError, WorkflowRecord, invalid};
use crate::tasks::{
    TaskRecord, TaskState, WorkflowTasks,
    assessment::digest,
    inputs::{Outcome, Selection, select_input},
};
use milkdrift_blueprint::{TaskInputBinding as Binding, TaskInputValue as Value, TaskTool};
use milkdrift_persistence::review::{Evidence, Operation};
use std::collections::{BTreeMap, BTreeSet};

// A successful publication is the same evidence through a named output,
// an inline handle or the enclosing outcome. Failures can carry no outputs
// at all. Their class and code survive changes to prose and retry delays.
fn add_outcome(outcome: &Outcome<'_>, inputs: &mut BTreeSet<String>) -> Result<bool, RuntimeError> {
    let terminal = if let Some(result) = &outcome.result {
        let terminal = &result.terminal;
        inputs.extend(
            result
                .outputs
                .values()
                .chain(terminal.outputs())
                .map(|r| r.digest().to_owned()),
        );
        if outcome.state == TaskState::Completed
            && (!result.outputs.is_empty() || !terminal.outputs().is_empty())
        {
            return Ok(false);
        }
        let failure = terminal.failure().map(|f| (f.class(), f.code()));
        Some((terminal.status(), terminal.side_effect(), failure))
    } else {
        None
    };
    inputs.insert(digest(&("outcome", outcome.state, terminal))?);
    Ok(true)
}

fn content(value: &Value) -> Result<Option<String>, RuntimeError> {
    Ok(Some(match value {
        Value::Text { text } | Value::TextFile { text, .. } => {
            blake3::hash(text.as_bytes()).to_hex().to_string()
        }
        Value::Artifact { reference } => reference.digest().to_owned(),
        Value::Json { .. } => digest(value)?,
        Value::Absent => return Ok(None),
    }))
}

fn select(
    task: &TaskRecord,
    tasks: &WorkflowTasks,
    supplied: &BTreeMap<String, Value>,
) -> Result<Evidence, RuntimeError> {
    let mut inputs = BTreeSet::new();
    let mut pending = false;
    let mut required = false;
    let mut settlement = false;
    for (name, binding) in &task.definition.inputs {
        let selected = match &task.frozen {
            Some(start) => {
                let value = start
                    .inputs
                    .get(name)
                    .ok_or_else(|| invalid("missing frozen input"))?;
                Selection::frozen(binding, value)
            }
            None => select_input(tasks, supplied, binding),
        }
        .map_err(invalid)?;
        match selected {
            Selection::Pending => {
                pending = true;
                required |= !matches!(binding, Binding::TaskOutput { optional: true, .. });
                settlement |= matches!(binding, Binding::SettledOutcome { .. });
            }
            Selection::Outcome(outcome) => {
                settlement |= add_outcome(&outcome, &mut inputs)?;
            }
            Selection::Value(value) => {
                if let Some(key) = content(&value)? {
                    inputs.insert(key);
                }
            }
        }
    }
    if pending {
        Ok(Evidence::Pending {
            task: task.id.clone(),
            version: task.version,
            required: required || !inputs.is_empty(),
            may_include_settlement: settlement,
        })
    } else if settlement {
        Ok(Evidence::Settlement(digest(&inputs)?))
    } else if inputs.is_empty() {
        Ok(Evidence::Empty)
    } else {
        Ok(Evidence::Selected(digest(&inputs)?))
    }
}

pub(super) fn distinguish(first: &Evidence, other: &Evidence) -> Result<(), RuntimeError> {
    match (first, other) {
        (Evidence::Empty, Evidence::Pending { required: true, .. })
        | (Evidence::Pending { required: true, .. }, Evidence::Empty)
        | (
            Evidence::Settlement(_),
            Evidence::Pending {
                may_include_settlement: false,
                ..
            },
        )
        | (
            Evidence::Pending {
                may_include_settlement: false,
                ..
            },
            Evidence::Settlement(_),
        ) => Ok(()),
        (Evidence::Pending { .. }, _) | (_, Evidence::Pending { .. }) => Err(invalid(
            "cannot distinguish these operations until their inputs settle. Review the selected evidence before continuing",
        )),
        _ if first == other => Err(invalid(
            "this operation and evidence were already tried. Supply distinct evidence or change the investigation",
        )),
        _ => Ok(()),
    }
}

pub(super) fn observe_start(
    operation: &mut Operation,
    tasks: &WorkflowTasks,
    supplied: &BTreeMap<String, Value>,
) -> Result<(), RuntimeError> {
    if let Evidence::Pending { task, version, .. } = &operation.evidence
        && let Some(reader) = tasks.get(task)
        && reader.version == *version
        && reader.frozen.is_some()
    {
        operation.evidence = select(reader, tasks, supplied)?;
    }
    Ok(())
}

impl WorkflowRecord {
    pub(in crate::tasks::assessment) fn operation_identity(
        &self,
        task: &TaskRecord,
    ) -> Result<Operation, RuntimeError> {
        let definition = &task.definition;
        let direction = self
            .steering
            .as_ref()
            .ok_or_else(|| invalid("missing direction"))?;
        let configured = |capability: &milkdrift_capability::CapabilityRequirement| {
            let id = capability.exact_capability().map(|id| id.as_str());
            let operation = capability.operation().as_str();
            let revision = direction
                .operations
                .iter()
                .find(|op| Some(op.capability.as_str()) == id && op.operation == operation)
                .map(|op| op.generation);
            digest(&(id, operation, revision))
        };
        let capability = if let Some(start) = &task.frozen {
            let selected = start.dispatch.resolution();
            digest(&(
                selected.capability().as_str(),
                selected.operation().as_str(),
                selected.descriptor_revision(),
            ))?
        } else {
            configured(&definition.capability)?
        };
        // A project pins an identity for each claim. Two accepted spellings
        // of the same directory still grant the same effective access.
        let paths = if let Some(binding) = definition.execution.binding() {
            binding
                .paths
                .iter()
                .zip(&binding.scopes)
                .map(|(path, scope)| digest(&(&scope.identity, path.write)))
                .collect::<Result<BTreeSet<_>, _>>()?
        } else {
            definition
                .paths
                .iter()
                .map(digest)
                .collect::<Result<BTreeSet<_>, _>>()?
        };
        let tools = definition
            .tools
            .iter()
            .map(|tool| match tool {
                TaskTool::Process { capability } => configured(capability),
                TaskTool::ReadFile | TaskTool::WriteFile => digest(tool),
            })
            .collect::<Result<BTreeSet<_>, _>>()?;
        let project = definition.execution.binding().map(|binding| {
            (
                &binding.folder.identity,
                &binding.settings.environment,
                binding.access,
            )
        });
        Ok(Operation {
            configuration: digest(&(capability, paths, tools, project))?,
            evidence: select(task, &self.tasks, &self.inputs)?,
        })
    }
}
