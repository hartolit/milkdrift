//! Permission to investigate is local to one check. The same external work
//! cannot be commissioned twice by citing a different check or renaming a gap.
use super::{RuntimeError, TaskId, WorkflowRecord, invalid};
use crate::tasks::{
    TaskRecord, TaskState, WorkflowTasks,
    assessment::{digest, valid_digest},
    inputs::{Outcome, Selection, select_input},
};
use milkdrift_blueprint::{
    TaskDefinition, TaskInputBinding as Binding, TaskInputValue as Value, TaskTool,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

// A digest written before the result comparison does not reveal what was
// selected. Preserve it exactly, but never infer permission from a mismatch.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(in crate::tasks::assessment) enum Operation {
    Earlier(String),
    Compared {
        configuration: String,
        evidence: Evidence,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(in crate::tasks::assessment) enum Evidence {
    Empty,
    Selected(String),
    Settlement(String),
    // A proposed reader can depend on a measurement in the same batch.
    // Its definition coordinates let us complete the comparison when it
    // freezes, but they never distinguish two proposed measurements.
    Pending {
        task: TaskId,
        version: u64,
        required: bool,
        may_include_settlement: bool,
    },
}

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

impl Evidence {
    fn select(
        task: &TaskRecord,
        tasks: &WorkflowTasks,
        supplied: &BTreeMap<String, Value>,
    ) -> Result<Self, RuntimeError> {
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
            Ok(Self::Pending {
                task: task.id.clone(),
                version: task.version,
                required: required || !inputs.is_empty(),
                may_include_settlement: settlement,
            })
        } else if settlement {
            Ok(Self::Settlement(digest(&inputs)?))
        } else if inputs.is_empty() {
            Ok(Self::Empty)
        } else {
            Ok(Self::Selected(digest(&inputs)?))
        }
    }

    fn distinguish(&self, other: &Self) -> Result<(), RuntimeError> {
        match (self, other) {
            (Self::Empty, Self::Pending { required: true, .. })
            | (Self::Pending { required: true, .. }, Self::Empty)
            | (
                Self::Settlement(_),
                Self::Pending {
                    may_include_settlement: false,
                    ..
                },
            )
            | (
                Self::Pending {
                    may_include_settlement: false,
                    ..
                },
                Self::Settlement(_),
            ) => Ok(()),
            (Self::Pending { .. }, _) | (_, Self::Pending { .. }) => Err(invalid(
                "cannot distinguish these operations until their inputs settle. Review the selected evidence before continuing",
            )),
            _ if self == other => Err(invalid(
                "this operation and evidence were already tried. Supply distinct evidence or change the investigation",
            )),
            _ => Ok(()),
        }
    }
}

impl Operation {
    pub(in crate::tasks::assessment) fn valid(&self) -> bool {
        match self {
            Self::Earlier(key) => valid_digest(key),
            Self::Compared {
                configuration,
                evidence,
            } => {
                valid_digest(configuration)
                    && match evidence {
                        Evidence::Empty => true,
                        Evidence::Selected(key) | Evidence::Settlement(key) => valid_digest(key),
                        Evidence::Pending { version, .. } => *version != 0,
                    }
            }
        }
    }

    pub(in crate::tasks::assessment) fn observe_start(
        &mut self,
        tasks: &WorkflowTasks,
        supplied: &BTreeMap<String, Value>,
    ) -> Result<(), RuntimeError> {
        if let Self::Compared { evidence, .. } = self
            && let Evidence::Pending { task, version, .. } = evidence
            && let Some(reader) = tasks.get(task)
            && reader.version == *version
            && reader.frozen.is_some()
        {
            *evidence = Evidence::select(reader, tasks, supplied)?;
        }
        Ok(())
    }

    fn distinguish(&self, other: &Self) -> Result<(), RuntimeError> {
        match (self, other) {
            (Self::Earlier(_), _) | (_, Self::Earlier(_)) => Err(invalid(
                "earlier review history lacks comparable evidence. Inspect those decisions and submit any further work manually",
            )),
            (
                Self::Compared {
                    configuration,
                    evidence,
                },
                Self::Compared {
                    configuration: previous,
                    evidence: prior,
                },
            ) => {
                if configuration == previous {
                    evidence.distinguish(prior)?;
                }
                Ok(())
            }
        }
    }
}

impl WorkflowRecord {
    pub(super) fn check_assessment_inputs(
        &self,
        source: &TaskId,
        definition: &TaskDefinition,
    ) -> Result<(), RuntimeError> {
        let start = self
            .tasks
            .get(source)
            .and_then(|task| task.frozen.as_ref())
            .ok_or_else(|| invalid("missing reviewer start"))?;
        for input in definition.inputs.values() {
            match input {
                Binding::Supplied { .. } => {
                    return Err(invalid(
                        "a review cannot select an unobserved workflow input",
                    ));
                }
                Binding::Inline {
                    value: Value::Artifact { reference },
                } if !start
                    .inputs
                    .values()
                    .any(|value| matches!(value,Value::Artifact{reference:r} if r==reference)) =>
                {
                    return Err(invalid("an artifact was not part of this assessment"));
                }
                Binding::Inline {
                    value:
                        Value::TextFile {
                            source_artifact: Some(_),
                            ..
                        },
                } => return Err(invalid("select a reviewed source for file content")),
                _ => {}
            }
        }
        Ok(())
    }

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
        Ok(Operation::Compared {
            configuration: digest(&(capability, paths, tools, project))?,
            evidence: Evidence::select(task, &self.tasks, &self.inputs)?,
        })
    }

    pub(super) fn new_operations(
        &self,
        reviewed: &[TaskId],
    ) -> Result<Vec<Operation>, RuntimeError> {
        if !reviewed.is_empty() && self.assessment.values().any(|p| p.operations_truncated) {
            return Err(invalid(
                "review operation memory is full. Inspect the entered work and submit further tasks manually",
            ));
        }
        let mut identities = Vec::new();
        for id in reviewed {
            let task = self
                .tasks
                .get(id)
                .ok_or_else(|| invalid("missing proposed operation"))?;
            let identity = self.operation_identity(task)?;
            for prior in self
                .assessment
                .values()
                .flat_map(|p| &p.operations)
                .chain(&identities)
            {
                identity.distinguish(prior)?;
            }
            identities.push(identity);
        }
        Ok(identities)
    }
}
