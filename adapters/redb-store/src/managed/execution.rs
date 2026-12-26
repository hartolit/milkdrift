use super::{bump, busy, conflict, invalid, put_record, read_record, uses::locate};
use crate::{error, schema::MANAGED_USES};
use milkdrift_blueprint::MAX_LIVE_WORKFLOW_TASKS;
use milkdrift_capability::ResolvedCapabilitySnapshot;
use milkdrift_capability::managed::{
    MANAGED_BINDING_EXTENSION, MAX_MANAGED_USES, ManagedBinding, ManagedResourceKind,
};
use milkdrift_persistence::{
    PeerExecutionRecord, PersistenceError, WorkflowManagedExecution, WorkflowSnapshot,
    managed::{ManagedExecution, ManagedUse, ManagedUsePhase},
};
use redb::ReadableTable;
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod tests;

pub(super) fn acquire(
    write: &redb::WriteTransaction,
    snapshot: &ResolvedCapabilitySnapshot,
    execution: ManagedExecution,
) -> Result<(), PersistenceError> {
    let Some(extension) = snapshot
        .descriptor_extensions()
        .iter()
        .find(|(k, _)| k.as_str() == MANAGED_BINDING_EXTENSION)
        .map(|(_, v)| v)
    else {
        return Ok(());
    };
    let binding: ManagedBinding =
        serde_json::from_value(extension.value().clone()).map_err(|e| invalid(&e.to_string()))?;
    let usage = ManagedUse::reserve(execution, binding)?;
    let binding = &usage.binding;
    let mut record = read_record(write, binding.installation.as_str())?
        .ok_or_else(|| conflict("managed generation absent"))?;
    let current = record
        .current
        .as_ref()
        .ok_or_else(|| conflict("managed generation not verified"))?;
    if !record.admission_open
        || record.pending.is_some()
        || record.removed
        || record.generation != binding.generation
        || current.recipe.digest != binding.recipe_digest
        || record.uses.len() >= MAX_MANAGED_USES
    {
        return Err(busy("managed generation is busy, unavailable or stale"));
    }
    if let Some(descriptor) = current.capabilities.iter().find(|d| {
        d.identity() == snapshot.capability()
            && d.descriptor_revision() == snapshot.descriptor_revision()
    }) {
        snapshot
            .validate_against(descriptor)
            .map_err(|e| invalid(&e.to_string()))?;
    } else {
        return Err(conflict(
            "managed capability is absent from its exact installed generation",
        ));
    }
    for requirement in &binding.resources {
        if record.uses.iter().any(|usage| {
            matches!(usage.phase, ManagedUsePhase::Fencing { .. })
                && usage
                    .binding
                    .resources
                    .iter()
                    .any(|r| r.resource == requirement.resource)
        }) {
            return Err(busy("resource fencing excludes new accepted use"));
        }
        let r = current
            .resources
            .iter()
            .find(|r| r.name == requirement.resource)
            .ok_or_else(|| conflict("resource absent from generation"))?;
        if r.kind == ManagedResourceKind::Service
            && r.ownership == milkdrift_capability::managed::ResourceOwnership::Owned
            && !record.observation.as_ref().is_some_and(|o| o.running)
        {
            return Err(busy("owned service is stopped"));
        }
    }
    let id = &usage.id;
    if write
        .open_table(MANAGED_USES)
        .map_err(error::redb)?
        .get(id.as_str())
        .map_err(error::redb)?
        .is_some()
    {
        return Err(conflict("duplicate managed use acceptance"));
    }
    if record
        .uses
        .iter()
        .any(|u| u.editing.iter().any(|r| usage.editing.contains(r)))
    {
        return Err(busy("working area already has an exclusive editor"));
    }
    bump(&mut record)?;
    write
        .open_table(MANAGED_USES)
        .map_err(error::redb)?
        .insert(id.as_str(), record.name.as_str())
        .map_err(error::redb)?;
    record.uses.push(usage);
    put_record(write, &record)
}

pub(super) fn entry(write: &redb::WriteTransaction, id: &str) -> Result<(), PersistenceError> {
    let Some((mut record, i)) = locate(write, id)? else {
        return Ok(());
    };
    let u = record
        .uses
        .get_mut(i)
        .ok_or_else(|| invalid("use index has no hold"))?;
    if !record.admission_open
        || record.pending.is_some()
        || u.execution_terminal
        || !matches!(u.phase, ManagedUsePhase::Reserved {})
    {
        return Err(busy(
            "final entry requires an active reservation and open installation",
        ));
    }
    u.entry_committed = true;
    bump(&mut record)?;
    put_record(write, &record)
}
pub(super) fn terminal(write: &redb::WriteTransaction, id: &str) -> Result<(), PersistenceError> {
    let Some((mut record, i)) = locate(write, id)? else {
        return Ok(());
    };
    let u = record
        .uses
        .get_mut(i)
        .ok_or_else(|| invalid("use index has no hold"))?;
    u.execution_terminal = true;
    let stopped_or_never_entered = matches!(u.phase, ManagedUsePhase::Quiescent { .. })
        || (!u.entry_committed && matches!(u.phase, ManagedUsePhase::Reserved {}));
    // Terminal observations never stand in for physical stop. Adapters may prove stop before
    // reporting; uncertainty/reporting loss keeps the use for authorized recovery.
    if stopped_or_never_entered {
        record.uses.remove(i);
        write
            .open_table(MANAGED_USES)
            .map_err(error::redb)?
            .remove(id)
            .map_err(error::redb)?;
    }
    bump(&mut record)?;
    put_record(write, &record)?;
    Ok(())
}

// The proof writer appends terminal transitions to the next live set so
// that each closing hold still reaches its installation. Only a previously
// accepted selection can close in this transaction.
fn check_task_counts(
    previous: usize,
    next: &[WorkflowManagedExecution],
) -> Result<(), PersistenceError> {
    let excess = || invalid("managed task acceptance count exceeds its bound");
    let mut live = usize::try_from(MAX_LIVE_WORKFLOW_TASKS).map_err(|_| excess())?;
    if previous > live {
        return Err(excess());
    }
    let mut closing = previous;
    for fact in next {
        let slots = if fact.settled {
            &mut closing
        } else {
            &mut live
        };
        *slots = slots.checked_sub(1).ok_or_else(excess)?;
    }
    Ok(())
}

pub(crate) fn apply_task_resources(
    write: &redb::WriteTransaction,
    old: Option<&WorkflowSnapshot>,
    next: &WorkflowSnapshot,
) -> Result<(), PersistenceError> {
    let previous = old.map_or(&[][..], |snapshot| snapshot.managed_executions.as_slice());
    if previous.is_empty() && next.managed_executions.is_empty() {
        return Ok(());
    }
    check_task_counts(previous.len(), &next.managed_executions)?;
    let mut remaining: BTreeMap<_, _> = previous
        .iter()
        .map(|fact| (&fact.invocation, fact))
        .collect();
    let entered: BTreeSet<_> = next.entered_invocations.iter().collect();
    let mut identities = BTreeSet::new();
    let mut tasks = BTreeSet::new();
    for fact in &next.managed_executions {
        if !identities.insert(&fact.invocation)
            || !tasks.insert(&fact.task)
            || fact.accepted_generation == 0
            || fact.accepted_generation > next.generation
            || !fact
                .selection
                .descriptor_extensions()
                .keys()
                .any(|key| key.as_str() == MANAGED_BINDING_EXTENSION)
            || fact.entered != entered.contains(&fact.invocation)
        {
            return Err(invalid(
                "managed task acceptance contradicts its bounded frozen entry",
            ));
        }
        let prior = remaining.remove(&fact.invocation);
        if let Some(prior) = prior {
            if prior.task != fact.task
                || prior.accepted_generation != fact.accepted_generation
                || prior.selection != fact.selection
                || (prior.entered && !fact.entered)
                || (prior.settled && (!fact.settled || prior.entered != fact.entered))
            {
                return Err(invalid(
                    "managed task frozen selection and history are immutable",
                ));
            }
        } else {
            if fact.entered || fact.settled || fact.accepted_generation != next.generation {
                return Err(invalid(
                    "managed task requires fresh no-entry acceptance before entry or settlement",
                ));
            }
            acquire(
                write,
                &fact.selection,
                ManagedExecution::Task {
                    workflow: next.workflow.clone(),
                    task: fact.task.clone(),
                    invocation: fact.invocation.clone(),
                    accepted_generation: fact.accepted_generation,
                },
            )?;
        }
        let id = milkdrift_persistence::managed::managed_use_id(&fact.invocation);
        if fact.entered && prior.is_some_and(|prior| !prior.entered) {
            entry(write, &id)?;
        }
        if fact.settled && prior.is_some_and(|prior| !prior.settled) {
            terminal(write, &id)?;
        }
    }
    if !remaining.is_empty() {
        return Err(invalid("managed task acceptance cannot be removed"));
    }
    Ok(())
}

// The active-use set is bounded globally by installations and per-installation admission. Avoid
// scanning execution history; the exact runtime index key below locates its one accepted hold.
pub(crate) fn accept_serving_resources(
    write: &redb::WriteTransaction,
    record: &PeerExecutionRecord,
) -> Result<(), PersistenceError> {
    acquire(
        write,
        &record.request.selection,
        ManagedExecution::Serving {
            execution: record.execution.clone(),
            invocation: record.managed_invocation()?,
        },
    )
}
pub(crate) fn enter_serving_resources(
    write: &redb::WriteTransaction,
    record: &PeerExecutionRecord,
) -> Result<(), PersistenceError> {
    entry(
        write,
        &milkdrift_persistence::managed::managed_use_id(&record.managed_invocation()?),
    )
}
pub(crate) fn terminal_serving_resources(
    write: &redb::WriteTransaction,
    record: &PeerExecutionRecord,
) -> Result<(), PersistenceError> {
    terminal(
        write,
        &milkdrift_persistence::managed::managed_use_id(&record.managed_invocation()?),
    )
}
