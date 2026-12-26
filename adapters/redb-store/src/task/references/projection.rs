//! Project the evidence in a changed task before storage separates its facts.
//! Readiness and settlement policy remain runtime decisions. A satisfied edge
//! can still require the producer's evidence, even after the consumer starts.

use super::{MAX_TARGETS, Targets, deadline, dependency, invalid};
use crate::task::bounds;
use milkdrift_blueprint::{MAX_TASK_INPUTS, TaskId, TaskInputBinding, TaskInputValue};
use milkdrift_capability::{ArtifactReference, InvocationRequest};
use milkdrift_persistence::{
    PersistenceError, TimestampMillis, WorkflowDeadline, WorkflowDependency,
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeSet;

// Only fields that bear references belong here. In particular, text and
// arbitrary JSON in an input cannot introduce new sources by resembling one.
#[derive(Deserialize)]
struct Definition {
    #[serde(default)]
    dependencies: BTreeSet<TaskId>,
    corrective_of: Option<TaskId>,
    #[serde(default)]
    inputs: std::collections::BTreeMap<String, TaskInputBinding>,
}

#[derive(Deserialize)]
struct Task {
    #[serde(default)]
    removed: bool,
    adopted_correction: Option<TaskId>,
    ended_at: Option<TimestampMillis>,
}

fn input(
    targets: &mut Targets,
    value: &TaskInputValue,
    historical: bool,
) -> Result<(), PersistenceError> {
    let identity = match value {
        TaskInputValue::Artifact { reference } => reference.identity(),
        TaskInputValue::TextFile {
            source_artifact: Some(id),
            ..
        } => id,
        TaskInputValue::Text { .. }
        | TaskInputValue::TextFile {
            source_artifact: None,
            ..
        }
        | TaskInputValue::Absent
        | TaskInputValue::Json { .. } => return Ok(()),
    };
    if historical {
        // Earlier inline inputs pin retained evidence separately. A current
        // artifact lookup must not mistake them for the selected definition.
        let (_, identity) = dependency(WorkflowDependency::Artifact(identity))?;
        targets.insert(format!("h{}", blake3::hash(identity.as_bytes())), identity)
    } else {
        targets.insert_dependency(WorkflowDependency::Artifact(identity))
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Version {
    Historical,
    Removed,
    Unstarted,
    Frozen,
}

fn definition(
    targets: &mut Targets,
    value: &Value,
    version: Version,
) -> Result<(), PersistenceError> {
    if value
        .get("dependencies")
        .and_then(Value::as_array)
        .is_some_and(|ids| ids.len() > 256)
        || value
            .get("inputs")
            .and_then(Value::as_object)
            .is_some_and(|inputs| inputs.len() > MAX_TASK_INPUTS)
    {
        return Err(bounds("task definition exceeds the reference bounds"));
    }
    let definition = Definition::deserialize(value)?;
    let current = matches!(version, Version::Unstarted | Version::Frozen);
    if current {
        for id in definition
            .dependencies
            .iter()
            .chain(&definition.corrective_of)
        {
            targets.insert_dependency(WorkflowDependency::Task(id))?;
        }
    }
    for binding in definition.inputs.values() {
        match binding {
            TaskInputBinding::Inline { value } => {
                input(targets, value, version == Version::Historical)?
            }
            TaskInputBinding::Supplied { name, .. } if version == Version::Unstarted => {
                targets.insert_dependency(WorkflowDependency::Input(name))?;
            }
            TaskInputBinding::TaskOutput { task, .. }
            | TaskInputBinding::SettledOutcome { task }
                if current =>
            {
                targets.insert_dependency(WorkflowDependency::Task(task))?;
            }
            TaskInputBinding::Supplied { .. }
            | TaskInputBinding::TaskOutput { .. }
            | TaskInputBinding::SettledOutcome { .. } => {}
        }
    }
    Ok(())
}

fn artifact(targets: &mut Targets, value: &Value) -> Result<(), PersistenceError> {
    let reference = ArtifactReference::deserialize(value)?;
    targets.insert_dependency(WorkflowDependency::Artifact(reference.identity()))
}

fn terminal(targets: &mut Targets, value: &Value) -> Result<(), PersistenceError> {
    if let Some(outputs) = value.pointer("/terminal/outputs") {
        let outputs = outputs.as_array().ok_or_else(invalid)?;
        if outputs.len() > InvocationRequest::MAX_INPUTS {
            return Err(bounds("too many terminal task artifacts"));
        }
        for output in outputs {
            artifact(targets, output)?;
        }
    }
    Ok(())
}

fn start(targets: &mut Targets, frozen: &Value) -> Result<(), PersistenceError> {
    if let Some(values) = frozen.get("inputs") {
        let values = values.as_object().ok_or_else(invalid)?;
        if values.len() > MAX_TASK_INPUTS {
            return Err(bounds("too many frozen task inputs"));
        }
        for value in values.values() {
            input(targets, &TaskInputValue::deserialize(value)?, false)?;
        }
    }
    // An output can arrive long before a terminal report. Even a failed
    // invocation can have earlier publications absent from its terminal.
    if let Some(reports) = frozen.get("reports") {
        let reports = reports.as_array().ok_or_else(invalid)?;
        if reports.len() > 256 {
            return Err(bounds("too many task reports"));
        }
        for report in reports {
            let kind = report.get("kind").ok_or_else(invalid)?;
            match kind.get("type").and_then(Value::as_str) {
                Some("output") => artifact(targets, kind.get("reference").ok_or_else(invalid)?)?,
                Some("terminal") => terminal(targets, kind)?,
                Some("progress") => {}
                _ => return Err(invalid()),
            }
        }
    }
    Ok(())
}

impl Targets {
    fn insert_dependency(
        &mut self,
        target: WorkflowDependency<'_>,
    ) -> Result<(), PersistenceError> {
        let (key, identity) = dependency(target)?;
        self.insert(key, identity)
    }

    fn insert(&mut self, key: String, identity: &str) -> Result<(), PersistenceError> {
        if self
            .0
            .insert(key, identity.to_owned())
            .is_some_and(|prior| prior != identity)
        {
            return Err(invalid());
        }
        if self.0.len() > MAX_TARGETS {
            return Err(bounds("too many task reference targets"));
        }
        Ok(())
    }

    pub(super) fn project(document: &Value) -> Result<Self, PersistenceError> {
        let task = Task::deserialize(document)?;
        let mut targets = Self::default();
        let frozen = document.get("frozen").filter(|value| !value.is_null());
        if let Some(previous) = document.get("previous_definitions") {
            let previous = previous.as_array().ok_or_else(invalid)?;
            if previous.len() > 128 {
                return Err(bounds("too many task definition versions"));
            }
            for value in previous {
                definition(&mut targets, value, Version::Historical)?;
            }
        }
        if let Some(value) = document.get("definition") {
            let version = if task.removed {
                Version::Removed
            } else if frozen.is_some() {
                Version::Frozen
            } else {
                Version::Unstarted
            };
            definition(&mut targets, value, version)?;
        }
        if !task.removed
            && let Some(id) = &task.adopted_correction
        {
            targets.insert_dependency(WorkflowDependency::Task(id))?;
        }
        if let Some(frozen) = frozen {
            start(&mut targets, frozen)?;
        }
        // A late observation cannot withdraw artifacts from the first report.
        // A status-only resolution introduces no new artifact references.
        for result in [
            document.get("result"),
            document.pointer("/frozen/peer/resolution/result"),
        ]
        .into_iter()
        .flatten()
        .filter(|result| !result.is_null())
        {
            terminal(&mut targets, result)?;
            if let Some(outputs) = result.get("outputs") {
                let outputs = outputs.as_object().ok_or_else(invalid)?;
                if outputs.len() > MAX_TASK_INPUTS {
                    return Err(bounds("too many named task outputs"));
                }
                for output in outputs.values() {
                    artifact(&mut targets, output)?;
                }
            }
        }
        // An uncertain terminal can carry artifacts and a recorded_at time.
        // Only ended_at closes the lease and supplies a settlement time.
        let time = if let Some(end) = task.ended_at {
            Some((WorkflowDeadline::Settled, end))
        } else if let Some(expires) =
            frozen.and_then(|start| start.pointer("/dispatch/lease_expires_at"))
        {
            Some((
                WorkflowDeadline::Lease,
                TimestampMillis::deserialize(expires)?,
            ))
        } else {
            None
        };
        if let Some((kind, time)) = time {
            targets.insert(deadline(kind, time), "")?;
        }
        Ok(targets)
    }
}
