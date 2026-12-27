//! Readiness keeps typed absence separate from empty, but supplied, values.

use std::{borrow::Cow, collections::BTreeMap};

use milkdrift_blueprint::{TaskId, TaskInputBinding, TaskInputValue};
use serde::{Deserialize, Serialize};

use super::{TaskRecord, TaskResult, TaskState, WorkflowTasks};

/// Keep unresolved predicates in diagnostic order. A settled producer cannot
/// lose an output, so its satisfied predicates leave the index. A supplied
/// name can become absent again and must survive even while the task is ready.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Readiness(Vec<Need>);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Need {
    Correction(TaskId),
    // While an edge is open its producer owns the current state. Only
    // terminal blockers have to retain a state after the producer leaves
    // the live index. Earlier indexes repeated the state on every edge.
    Success(TaskId, Option<TaskState>),
    Settlement(TaskId, Option<TaskState>),
    Output(TaskId, String, Option<TaskState>),
    Supplied(String, bool),
}

impl Readiness {
    pub(super) fn inspect(
        tasks: &WorkflowTasks,
        supplied: &BTreeMap<String, TaskInputValue>,
        task: &TaskRecord,
    ) -> Result<Self, String> {
        Self::requirements(tasks, supplied, task, |_| true)
    }

    pub(super) fn indexed(
        tasks: &WorkflowTasks,
        supplied: &BTreeMap<String, TaskInputValue>,
        task: &TaskRecord,
        deferred: impl Fn(&TaskId) -> bool,
    ) -> Result<Self, String> {
        Self::requirements(tasks, supplied, task, |producer| {
            producer.state.is_settled() && !deferred(&producer.id)
        })
    }

    fn requirements(
        tasks: &WorkflowTasks,
        supplied: &BTreeMap<String, TaskInputValue>,
        task: &TaskRecord,
        available: impl Fn(&TaskRecord) -> bool,
    ) -> Result<Self, String> {
        let mut needs = Vec::new();
        if let Some(original) = &task.definition.corrective_of {
            needs.push(Need::Correction(original.clone()));
        }
        for id in &task.definition.dependencies {
            if !tasks.contains_key(id) {
                return Err(format!("dependency {id} is absent"));
            }
            let accepts_settled =
                task.definition.predicate(id) == milkdrift_blueprint::DependencyPredicate::Settled;
            needs.push(if accepts_settled {
                Need::Settlement(id.clone(), None)
            } else {
                Need::Success(id.clone(), None)
            });
        }
        for binding in task.definition.inputs.values() {
            match binding {
                TaskInputBinding::Supplied {
                    name,
                    optional: false,
                } => {
                    needs.push(Need::Supplied(name.clone(), missing(supplied.get(name))));
                }
                TaskInputBinding::TaskOutput {
                    task,
                    output,
                    optional: false,
                } => {
                    if !tasks.contains_key(task) {
                        return Err(format!("producer {task} is absent"));
                    }
                    needs.push(Need::Output(task.clone(), output.clone(), None));
                }
                // Optional outputs and settled outcomes still require the
                // explicit producer dependency checked above.
                TaskInputBinding::Inline { .. }
                | TaskInputBinding::SettledOutcome { .. }
                | TaskInputBinding::Supplied { optional: true, .. }
                | TaskInputBinding::TaskOutput { optional: true, .. } => {}
            }
        }
        let mut readiness = Self(needs);
        readiness.observe(|id| tasks.get(id).filter(|task| available(task)));
        Ok(readiness)
    }

    pub(super) fn required_outputs(&self) -> impl Iterator<Item = (&TaskId, &str)> {
        self.0.iter().filter_map(|need| match need {
            Need::Output(id, name, _) => Some((id, name.as_str())),
            _ => None,
        })
    }

    pub(super) fn waiting_on(&self) -> impl Iterator<Item = &TaskId> {
        self.0.iter().filter_map(|need| match need {
            Need::Correction(id)
            | Need::Success(id, None)
            | Need::Settlement(id, None)
            | Need::Output(id, _, None) => Some(id),
            _ => None,
        })
    }

    pub(super) fn settle(&mut self, producer: &TaskRecord) {
        self.observe(|id| (id == &producer.id).then_some(producer));
    }

    fn observe<'a>(&mut self, lookup: impl Fn(&TaskId) -> Option<&'a TaskRecord>) {
        self.0.retain_mut(|need| match need {
            Need::Correction(id) => lookup(id).is_none_or(|task| !task.state.is_settled()),
            Need::Success(id, state) => {
                if let Some(task) = lookup(id) {
                    *state = Some(task.state);
                }
                *state != Some(TaskState::Completed)
            }
            Need::Settlement(id, state) => {
                if let Some(task) = lookup(id) {
                    *state = Some(task.state);
                }
                !state.is_some_and(TaskState::is_settled)
            }
            Need::Output(id, output, state) => {
                let Some(task) = lookup(id) else {
                    return true;
                };
                *state = Some(task.state);
                task.state != TaskState::Completed
                    || task
                        .effective_result()
                        .is_none_or(|result| !result.outputs.contains_key(output))
            }
            Need::Supplied(..) => true,
        });
    }

    pub(super) fn rebind(&mut self, supplied: &BTreeMap<String, TaskInputValue>) {
        for need in &mut self.0 {
            if let Need::Supplied(name, absent) = need {
                *absent = missing(supplied.get(name));
            }
        }
    }

    pub(super) fn ready(&self) -> bool {
        !self.pending_dependency() && !self.missing_input()
    }

    pub(super) fn missing_input(&self) -> bool {
        self.0
            .iter()
            .any(|need| matches!(need, Need::Supplied(_, true)))
    }

    // Settled blockers and deferred updates remain in the index until the
    // predicate is satisfied. A supplied slot can remain even when present.
    pub(super) fn pending_dependency(&self) -> bool {
        self.0
            .iter()
            .any(|need| !matches!(need, Need::Supplied(..)))
    }

    pub(super) fn reason(&self, live: impl Fn(&TaskId) -> Option<TaskState>) -> Option<String> {
        self.0.iter().find_map(|need| match need {
            Need::Correction(id) => Some(format!(
                "corrected task {id} has not settled; replacement effects cannot enter"
            )),
            Need::Success(id, state) | Need::Settlement(id, state) => {
                let state = state.or_else(|| live(id))?;
                Some(format!("dependency {id} is {state:?}"))
            }
            Need::Output(id, output, Some(TaskState::Completed)) => {
                Some(format!("missing output {id}/{output}"))
            }
            Need::Output(id, output, state) => {
                let state = state.or_else(|| live(id))?;
                Some(format!(
                "required output {id}/{output} needs a successful producer; producer is {state:?}"
                ))
            }
            Need::Supplied(name, absent) => {
                absent.then(|| format!("missing supplied input {name}"))
            }
        })
    }
}

pub(super) fn resolve_inputs(
    tasks: &WorkflowTasks,
    supplied: &BTreeMap<String, TaskInputValue>,
    task: &TaskRecord,
) -> Result<BTreeMap<String, TaskInputValue>, String> {
    if let Some(reason) = Readiness::inspect(tasks, supplied, task)?.reason(|_| None) {
        return Err(reason);
    }
    task.definition
        .inputs
        .iter()
        .map(|(name, binding)| {
            let value = match select_input(tasks, supplied, binding)? {
                Selection::Value(value) => value.into_owned(),
                Selection::Outcome(outcome) => TaskInputValue::Json {
                    value: serde_json::to_value(outcome).map_err(|error| error.to_string())?,
                },
                Selection::Pending => return Err(format!("input {name} has not settled")),
            };
            Ok((name.clone(), value))
        })
        .collect()
}

// Task execution keeps the complete outcome. Assessments compare its evidence
// without treating a different producer identity or recording time as new work.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Outcome<'a> {
    task: TaskId,
    pub(super) state: TaskState,
    pub(super) result: Option<Cow<'a, TaskResult>>,
}

pub(super) enum Selection<'a> {
    Value(Cow<'a, TaskInputValue>),
    Outcome(Box<Outcome<'a>>),
    Pending,
}

impl<'a> Selection<'a> {
    pub(super) fn frozen(
        binding: &TaskInputBinding,
        value: &'a TaskInputValue,
    ) -> Result<Self, String> {
        if let TaskInputBinding::SettledOutcome { task } = binding {
            if let TaskInputValue::Json { value } = value
                && let Ok(outcome) = Outcome::deserialize(value)
                && &outcome.task == task
                && outcome.state.is_settled()
            {
                return Ok(Self::Outcome(Box::new(outcome)));
            }
            return Err("the frozen outcome is unavailable for comparison".into());
        }
        Ok(Self::Value(Cow::Borrowed(value)))
    }
}

pub(super) fn select_input<'a>(
    tasks: &'a WorkflowTasks,
    supplied: &BTreeMap<String, TaskInputValue>,
    binding: &'a TaskInputBinding,
) -> Result<Selection<'a>, String> {
    let task = match binding {
        TaskInputBinding::Inline { value } => return Ok(Selection::Value(Cow::Borrowed(value))),
        TaskInputBinding::Supplied { name, optional } => {
            let value = supplied_input(supplied.get(name), name, *optional)?;
            return Ok(Selection::Value(Cow::Owned(value)));
        }
        TaskInputBinding::TaskOutput { task, .. } | TaskInputBinding::SettledOutcome { task } => {
            task
        }
    };
    let producer = tasks
        .get(task)
        .ok_or_else(|| format!("producer {task} is absent"))?;
    if !producer.state.is_settled() {
        return Ok(Selection::Pending);
    }
    let result = producer.effective_result();
    if let TaskInputBinding::TaskOutput {
        output, optional, ..
    } = binding
    {
        // A stopped copy may still have a queued reader. Failure, or
        // success without an optional publication, cannot supply a
        // required slot. Keep it unresolved until the reader is revised.
        if !optional && producer.state != TaskState::Completed {
            return Ok(Selection::Pending);
        }
        return match result.and_then(|result| result.outputs.get(output)) {
            Some(reference) => Ok(Selection::Value(Cow::Owned(TaskInputValue::Artifact {
                reference: reference.clone(),
            }))),
            None if *optional => Ok(Selection::Value(Cow::Owned(TaskInputValue::Absent))),
            None => Ok(Selection::Pending),
        };
    }
    Ok(Selection::Outcome(Box::new(Outcome {
        task: task.clone(),
        state: producer.state,
        result: result.map(Cow::Borrowed),
    })))
}

fn missing(value: Option<&TaskInputValue>) -> bool {
    matches!(value, None | Some(TaskInputValue::Absent))
}

fn supplied_input(
    value: Option<&TaskInputValue>,
    name: &str,
    optional: bool,
) -> Result<TaskInputValue, String> {
    if !optional && missing(value) {
        return Err(format!("missing supplied input {name}"));
    }
    Ok(value.cloned().unwrap_or(TaskInputValue::Absent))
}

#[cfg(test)]
mod tests {
    use super::supplied_input;
    use milkdrift_blueprint::TaskInputValue;

    #[test]
    fn required_absence_is_missing_but_empty_text_and_json_null_are_values() {
        for absent in [None, Some(TaskInputValue::Absent)] {
            assert_eq!(
                supplied_input(absent.as_ref(), "brief", false),
                Err("missing supplied input brief".to_owned())
            );
            assert_eq!(
                supplied_input(absent.as_ref(), "brief", true),
                Ok(TaskInputValue::Absent)
            );
        }
        for value in [
            TaskInputValue::Text {
                text: String::new(),
            },
            TaskInputValue::Json {
                value: serde_json::Value::Null,
            },
        ] {
            for optional in [false, true] {
                assert_eq!(
                    supplied_input(Some(&value), "brief", optional),
                    Ok(value.clone())
                );
            }
        }
    }
}
