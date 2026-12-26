//! Validate edits against the part of the accepted graph they can change.
//! Other open attempts still supply their clocks without bringing their
//! producers into this selection.
use super::{EditGraph, TaskId, TaskRuntime, WorkflowSnapshot, WorkflowTasks};
use crate::RuntimeError;
use milkdrift_blueprint::{
    MAX_CORRECTION_REDIRECTS, MAX_TASK_BATCH_ACTIONS, MAX_WORKFLOW_INPUT_NAME_BYTES, TaskChange,
};
use milkdrift_persistence::WorkflowDependency;
use std::collections::BTreeSet;

// Stopping an unstarted task leaves its old dependencies intact. Even a
// completed task beyond that stop may lead back to a revised producer.
// Follow reverse links by identity until a path is found or ruled out.
#[derive(Default)]
struct Descendants {
    visited: BTreeSet<TaskId>,
    pending: BTreeSet<TaskId>,
}

impl Descendants {
    fn consumers(
        &mut self,
        runtime: &TaskRuntime,
        snapshot: &WorkflowSnapshot,
        source: &TaskId,
    ) -> Result<BTreeSet<TaskId>, RuntimeError> {
        if !self.visited.insert(source.clone()) {
            return Ok(BTreeSet::new());
        }
        self.pending.remove(source);
        let ids = runtime.dependent_ids(
            &snapshot.workflow,
            snapshot.generation,
            snapshot.activity.task_count,
            WorkflowDependency::Task(source),
        )?;
        self.pending.extend(ids.difference(&self.visited).cloned());
        check_count(snapshot, &self.visited, &self.pending)?;
        Ok(ids)
    }

    fn reaches(
        &mut self,
        runtime: &TaskRuntime,
        snapshot: &WorkflowSnapshot,
        target: &TaskId,
    ) -> Result<bool, RuntimeError> {
        while !self.visited.contains(target) && !self.pending.contains(target) {
            let Some(source) = self.pending.pop_first() else {
                return Ok(false);
            };
            self.consumers(runtime, snapshot, &source)?;
        }
        Ok(true)
    }
}

impl TaskRuntime {
    pub(super) fn select_edit(
        &self,
        snapshot: &WorkflowSnapshot,
        rows: &mut WorkflowTasks,
        changes: &[TaskChange],
    ) -> Result<EditGraph, RuntimeError> {
        // Admission owns command errors after the generation check. Only
        // use bounded command fields to select prior rows in the meantime.
        if !(1..=MAX_TASK_BATCH_ACTIONS).contains(&changes.len()) {
            return Ok(EditGraph::default());
        }
        let aliases: BTreeSet<_> = changes
            .iter()
            .filter_map(|change| match change {
                TaskChange::Add { alias, .. } => Some(alias),
                _ => None,
            })
            .collect();
        let mut graph = EditGraph::default();
        let mut origins = BTreeSet::new();
        let mut named = BTreeSet::new();
        let mut inputs = BTreeSet::new();
        let mut changed = BTreeSet::new();
        let mut reparented = BTreeSet::new();
        let mut descendants = Descendants::default();
        for change in changes {
            if let TaskChange::Add { definition, .. } | TaskChange::Revise { definition, .. } =
                change
                && definition.validate().is_ok()
            {
                // Every output and settled-outcome binding also declares
                // its producer as a dependency. Batch aliases resolve later.
                origins.extend(
                    definition
                        .corrective_of
                        .iter()
                        .filter(|id| !aliases.contains(*id))
                        .cloned(),
                );
                named.extend(
                    definition
                        .dependencies
                        .iter()
                        .chain(&definition.corrective_of)
                        .filter(|id| !aliases.contains(*id)),
                );
            }
            match change {
                TaskChange::Revise { task, .. } | TaskChange::Remove { task, .. } => {
                    self.select_if_present(snapshot, rows, task)?;
                    if let Some(old) = rows.get(task).filter(|row| !row.removed) {
                        changed.insert(task.clone());
                        if matches!(change, TaskChange::Remove { .. }) {
                            origins.extend(old.definition.corrective_of.iter().cloned());
                        }
                        if let TaskChange::Revise { definition, .. } = change
                            && definition.corrective_of != old.definition.corrective_of
                        {
                            reparented.insert(task.clone());
                        }
                    }
                }
                TaskChange::AdoptCorrection {
                    task,
                    correction,
                    redirects,
                } => {
                    graph.recount.insert(task.clone());
                    named.insert(task);
                    if !aliases.contains(correction) {
                        named.insert(correction);
                    }
                    if redirects.len() <= MAX_CORRECTION_REDIRECTS {
                        for redirect in redirects {
                            named.insert(&redirect.consumer);
                            descendants.pending.insert(redirect.consumer.clone());
                        }
                    }
                }
                TaskChange::BindInput { name, .. } => {
                    if (1..=MAX_WORKFLOW_INPUT_NAME_BYTES).contains(&name.len()) {
                        inputs.insert(name.as_str());
                    }
                }
                TaskChange::Stop { task } | TaskChange::DismissAdmission { task } => {
                    self.select_if_present(snapshot, rows, task)?;
                }
                TaskChange::Add { .. }
                | TaskChange::SetLimits { .. }
                | TaskChange::Renew { .. }
                | TaskChange::Guide { .. }
                | TaskChange::Continue
                | TaskChange::Resume { .. }
                | TaskChange::Wait { .. }
                | TaskChange::Finish => {}
            }
        }
        graph.subjects = changed.clone();
        for id in named {
            self.select_if_present(snapshot, rows, id)?;
            if rows.get(id).is_some_and(|row| !row.removed) {
                graph.subjects.insert(id.clone());
            }
        }
        descendants.pending.retain(|id| graph.subjects.contains(id));
        for (id, expected) in self.input_consumers(
            &snapshot.workflow,
            snapshot.generation,
            snapshot.activity.task_count,
            &inputs,
        )? {
            self.select_one(snapshot, rows, &id)?;
            rows.get(&id)
                .ok_or_else(inconsistent)?
                .check_consumer(&inputs, &expected)?;
            graph.subjects.insert(id);
        }
        self.select_task_consumers(
            snapshot,
            rows,
            changed,
            reparented,
            &mut graph,
            &mut descendants,
        )?;
        graph.recount.retain(|id| graph.subjects.contains(id));
        origins.extend(graph.recount.iter().cloned());
        graph.settled_origins = self.select_lineages(snapshot, rows, origins)?;
        (graph.subjects, graph.boundary) =
            self.select_ancestors(snapshot, rows, graph.subjects, descendants)?;
        Ok(graph)
    }

    // A withdrawn task can retain an earlier origin that no longer belongs
    // in the executable graph. Follow these links only for prospective
    // corrections and accounts that can move during this batch.
    fn select_lineages(
        &self,
        snapshot: &WorkflowSnapshot,
        rows: &mut WorkflowTasks,
        mut pending: BTreeSet<TaskId>,
    ) -> Result<BTreeSet<TaskId>, RuntimeError> {
        let mut visited = BTreeSet::new();
        let mut roots = BTreeSet::new();
        while let Some(id) = pending.pop_first() {
            if !visited.insert(id.clone()) {
                continue;
            }
            self.select_if_present(snapshot, rows, &id)?;
            let Some(task) = rows.get(&id) else {
                // Admission reports absent origins after alias resolution.
                continue;
            };
            if let Some(parent) = &task.definition.corrective_of {
                pending.insert(parent.clone());
            } else if task.state.is_settled() {
                roots.insert(task.id.clone());
            }
            // The prior settled account may already be satisfied.
            if let Some(replacement) = task.adopted_correction.clone() {
                self.select_one(snapshot, rows, &replacement)?;
            }
        }
        Ok(roots)
    }

    fn select_task_consumers(
        &self,
        snapshot: &WorkflowSnapshot,
        rows: &mut WorkflowTasks,
        mut changed: BTreeSet<TaskId>,
        mut reparented: BTreeSet<TaskId>,
        graph: &mut EditGraph,
        descendants: &mut Descendants,
    ) -> Result<(), RuntimeError> {
        // Only direct consumers can lose a producer or a declared output.
        // Moving a correction can instead change the failure account of
        // every descendant. Follow those links first so a descendant also
        // revised by this batch needs only one reverse lookup.
        while let Some(source) = reparented.first().or_else(|| changed.first()).cloned() {
            let moved = reparented.remove(&source);
            if moved {
                graph.recount.insert(source.clone());
            }
            let direct = changed.remove(&source);
            for id in descendants.consumers(self, snapshot, &source)? {
                self.select_one(snapshot, rows, &id)?;
                let task = rows
                    .get(&id)
                    .filter(|task| !task.removed)
                    .ok_or_else(inconsistent)?;
                let child = task.definition.corrective_of.as_ref() == Some(&source);
                if !child
                    && !task.definition.dependencies.contains(&source)
                    && task.adopted_correction.as_ref() != Some(&source)
                {
                    return Err(inconsistent());
                }
                if child && moved {
                    reparented.insert(id.clone());
                }
                if child || direct {
                    graph.subjects.insert(id);
                }
            }
        }
        Ok(())
    }

    fn select_ancestors(
        &self,
        snapshot: &WorkflowSnapshot,
        rows: &mut WorkflowTasks,
        mut pending: BTreeSet<TaskId>,
        mut descendants: Descendants,
    ) -> Result<(BTreeSet<TaskId>, BTreeSet<TaskId>), RuntimeError> {
        let mut expanded = BTreeSet::new();
        let mut boundary = BTreeSet::new();
        while let Some(id) = pending.pop_first() {
            self.select_one(snapshot, rows, &id)?;
            let task = rows
                .get(&id)
                .filter(|task| !task.removed)
                .ok_or_else(inconsistent)?;
            task.definition
                .validate()
                .map_err(|error| RuntimeError::InvalidHistory(error.to_string()))?;
            // A settled producer outside the changed paths can supply
            // its declarations and result directly. Its prior contribution
            // stays in the work index unless the batch changes that account.
            let cut = task.state.is_settled()
                && (!task.definition.dependencies.is_empty()
                    || task.definition.corrective_of.is_some())
                && !descendants.reaches(self, snapshot, &id)?;
            if cut {
                boundary.insert(id.clone());
            }
            expanded.insert(id);
            if !cut {
                pending.extend(task.definition.dependencies.difference(&expanded).cloned());
                pending.extend(
                    task.definition
                        .corrective_of
                        .iter()
                        .filter(|id| !expanded.contains(*id))
                        .cloned(),
                );
            }
            check_count(snapshot, &expanded, &pending)?;
        }
        Ok((expanded, boundary))
    }
}

fn check_count(
    snapshot: &WorkflowSnapshot,
    visited: &BTreeSet<TaskId>,
    pending: &BTreeSet<TaskId>,
) -> Result<(), RuntimeError> {
    if visited
        .len()
        .checked_add(pending.len())
        .and_then(|total| u32::try_from(total).ok())
        .is_none_or(|total| total > snapshot.activity.task_count)
    {
        return Err(inconsistent());
    }
    Ok(())
}

fn inconsistent() -> RuntimeError {
    RuntimeError::InvalidHistory(
        "workflow task links disagree with the guarded task definitions".into(),
    )
}
