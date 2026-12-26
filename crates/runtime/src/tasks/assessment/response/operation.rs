//! An operation cannot become new by renaming a task, changing the prose,
//! reordering claims or using a second handle for the same evidence.
use super::{BTreeSet, RuntimeError, TaskId, WorkflowRecord, invalid};
use crate::tasks::assessment::digest;
use milkdrift_blueprint::{TaskDefinition, TaskInputBinding as Binding, TaskInputValue as Value};

fn content(value: &Value) -> Result<String, RuntimeError> {
    match value {
        Value::Text { text } | Value::TextFile { text, .. } => {
            Ok(blake3::hash(text.as_bytes()).to_hex().to_string())
        }
        Value::Artifact { reference } => Ok(reference.digest().to_owned()),
        _ => digest(value),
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
        definition: &TaskDefinition,
    ) -> Result<String, RuntimeError> {
        let mut inputs = BTreeSet::new();
        for input in definition.inputs.values() {
            inputs.insert(match input {
                Binding::Inline { value } => content(value)?,
                Binding::Supplied { name, .. } => self
                    .inputs
                    .get(name)
                    .map_or_else(|| digest(name), content)?,
                Binding::TaskOutput { task, output, .. } => self
                    .tasks
                    .get(task)
                    .and_then(|t| t.effective_result())
                    .and_then(|r| r.outputs.get(output))
                    .map_or_else(
                        || digest(&("future", output)),
                        |r| Ok(r.digest().to_owned()),
                    )?,
                Binding::SettledOutcome { task } => {
                    digest(&("outcome", self.tasks.get(task).map(|t| t.state)))?
                }
            });
        }
        let paths = definition
            .paths
            .iter()
            .map(digest)
            .collect::<Result<BTreeSet<_>, _>>()?;
        let tools = definition
            .tools
            .iter()
            .map(digest)
            .collect::<Result<BTreeSet<_>, _>>()?;
        let capability = &definition.capability;
        let id = capability.exact_capability().map(|id| id.as_str());
        let revision = self
            .steering
            .as_ref()
            .and_then(|s| {
                s.operations.iter().find(|op| {
                    Some(op.capability.as_str()) == id
                        && op.operation == capability.operation().as_str()
                })
            })
            .map(|op| op.generation);
        digest(&(id, capability.operation(), revision, paths, tools, inputs))
    }

    pub(super) fn new_operations(
        &self,
        reviewed: &[TaskId],
    ) -> Result<BTreeSet<String>, RuntimeError> {
        let mut identities = BTreeSet::new();
        for id in reviewed {
            let task = self
                .tasks
                .get(id)
                .ok_or_else(|| invalid("missing proposed operation"))?;
            let identity = self.operation_identity(&task.definition)?;
            if self
                .assessment
                .values()
                .any(|p| p.operations.contains(&identity))
                || !identities.insert(identity)
            {
                return Err(invalid(
                    "this operation and evidence were already tried. Supply distinct evidence or change the investigation",
                ));
            }
        }
        Ok(identities)
    }
}
