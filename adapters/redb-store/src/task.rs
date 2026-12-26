//! Atomic runtime snapshots, exact receipts and capacity protected for accepted work.

use milkdrift_blueprint::{TaskId, TaskInputValue, WorkflowId};
use milkdrift_persistence::{
    MAX_WORKFLOW_DOCUMENT_BYTES, MAX_WORKFLOW_REQUEST_BYTES, PersistenceError, SchedulingBudget,
    SchedulingRead, StoredTaskPage, TimestampMillis, WorkflowCommandReceipt, WorkflowCommit,
    WorkflowCommitOutcome, WorkflowDeadline, WorkflowDependency, WorkflowExpiryCandidate,
    WorkflowExpiryProjection, WorkflowLoad, WorkflowPage, WorkflowSettlement, WorkflowSnapshot,
    WorkflowStore, WorkflowWake, WorkflowWakeReason, WorkflowWakes,
};
use redb::{ReadableTable, ReadableTableMetadata};
use serde::{Deserialize, Serialize};

use crate::{
    RedbStore, error, json,
    schema::{METADATA, TASK_ACCOUNTING, TASK_HEADERS, TASK_RECEIPTS, TASK_WORKFLOWS},
};

/// A control action's reserved receipt cannot consume an unbounded request/result body.
const ACTION_RECEIPT_BYTES: u64 = 8192;
const MAX_RECEIPT_RESULT_BYTES: usize = 64 * 1024;
const MAX_IDENTITY_BYTES: usize = 512;
// The decimal actor length and colon disambiguate two independently bounded identities.
pub(crate) const MAX_RECEIPT_KEY_BYTES: usize =
    2 * MAX_IDENTITY_BYTES + MAX_IDENTITY_BYTES.ilog10() as usize + 2;
// One oversized valid snapshot may be returned alone; combining records stays below this target.
const MAX_WORKFLOW_PAGE_BYTES: usize = 4 * 1024 * 1024;

pub(crate) mod actions;
mod active;
pub(crate) mod addressed;
mod capacity;
pub(crate) mod collection;
pub(crate) mod conversion;
mod decisions;
pub(crate) mod expiry_queue;
mod headers;
mod inputs;
pub(crate) mod legacy;
pub(crate) mod management;
pub(crate) mod method;
mod proofs;
mod reader;
use reader::TaskRead;
mod references;
mod retention;
mod rows;
mod scheduling;
mod settlements;
mod wakes;
mod workspace;
pub(crate) use capacity::validate_output_usage;
pub(crate) use capacity::{begin_artifact, commit_artifact, release_artifact};
pub(crate) use inputs::{import_inputs, read_inputs, validate_input_row};
pub(crate) use proofs::managed_in_read;
pub(crate) use rows::managed_project_task;
pub(crate) use rows::validate_fact_owner;
pub(crate) use workspace::publish as check_published_usage;

#[derive(Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Accounting {
    // Older stores have no input table. Preserve their exact envelope for offline inspection.
    #[serde(default, skip_serializing_if = "is_zero")]
    input_count: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    active_starts: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    peer_wakes: u64,
    // Missing only on pre-37 offline sources. Current stores must carry an
    // explicit balance, including when there are no active workflows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    active: Option<WorkflowLoad>,
    history_bytes: u64,
    receipt_bytes: u64,
    receipt_entries: u64,
    reserved_bytes: u64,
    reserved_receipts: u64,
    artifact_reserved_bytes: u64,
    pending_artifact_bytes: u64,
}

pub(crate) fn validate_index_owner(
    read: &redb::ReadTransaction,
    key: &str,
) -> Result<(), PersistenceError> {
    decisions::check_owner(read, key)
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl WorkflowStore for RedbStore {
    fn scheduling_snapshot(
        &self,
        id: &WorkflowId,
        budget: &mut SchedulingBudget,
    ) -> Result<SchedulingRead<Option<WorkflowSnapshot>>, PersistenceError> {
        let read = self.database().begin_read().map_err(error::redb)?;
        scheduling::snapshot(&read, id, budget)
    }

    fn scheduling_task(
        &self,
        id: &WorkflowId,
        generation: u64,
        task: &TaskId,
        budget: &mut SchedulingBudget,
    ) -> Result<SchedulingRead<Option<serde_json::Value>>, PersistenceError> {
        let read = self.database().begin_read().map_err(error::redb)?;
        rows::read_one(
            &read,
            id,
            generation,
            task,
            scheduling::Read::Scheduling(budget),
        )
    }

    fn scheduling_page(
        &self,
        id: &WorkflowId,
        generation: u64,
        after: Option<&TaskId>,
        limit: u16,
        budget: &mut SchedulingBudget,
    ) -> Result<SchedulingRead<StoredTaskPage>, PersistenceError> {
        let read = self.database().begin_read().map_err(error::redb)?;
        rows::read_page(
            &read,
            id,
            generation,
            after,
            limit,
            scheduling::Read::Scheduling(budget),
        )
    }

    fn scheduling_inputs(
        &self,
        snapshot: &WorkflowSnapshot,
        after: Option<&str>,
        budget: &mut SchedulingBudget,
    ) -> Result<SchedulingRead<std::collections::BTreeMap<String, TaskInputValue>>, PersistenceError>
    {
        let read = self.database().begin_read().map_err(error::redb)?;
        inputs::read_page(&read, snapshot, after, scheduling::Read::Scheduling(budget))
    }

    fn workflow_wakes(
        &self,
        reason: WorkflowWakeReason,
        through: TimestampMillis,
        after: Option<&(TimestampMillis, WorkflowId)>,
        limit: u16,
    ) -> Result<WorkflowWakes, PersistenceError> {
        wakes::page(
            &self.database().begin_read().map_err(error::redb)?,
            reason,
            through,
            after,
            limit,
        )
    }

    fn next_workflow_wake(
        &self,
        reason: WorkflowWakeReason,
    ) -> Result<Option<TimestampMillis>, PersistenceError> {
        Ok(self
            .workflow_wakes(reason, TimestampMillis::new(u64::MAX), None, 1)?
            .items
            .first()
            .map(|wake| wake.due))
    }

    fn reschedule_workflow_wake(
        &self,
        wake: &WorkflowWake,
        due: Option<TimestampMillis>,
    ) -> Result<(), PersistenceError> {
        wakes::reschedule(self, wake, due)
    }

    fn active_workflow_starts(&self) -> Result<u64, PersistenceError> {
        let read = self.database().begin_read().map_err(error::redb)?;
        Ok(read_accounting(&read)?.active_starts)
    }

    fn workflow_artifact_budget(
        &self,
        workflow: &WorkflowId,
        generation: u64,
    ) -> Result<Option<milkdrift_workspace::WorkspaceBudget>, PersistenceError> {
        let read = self.database().begin_read().map_err(error::redb)?;
        rows::guard(&read, workflow, generation)?;
        workspace::budget(&read, workflow)
    }

    fn workflow_dependents(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        target: WorkflowDependency<'_>,
        after: Option<&TaskId>,
        limit: u16,
    ) -> Result<Vec<TaskId>, PersistenceError> {
        references::dependents(
            &self.database().begin_read().map_err(error::redb)?,
            workflow,
            generation,
            target,
            after,
            limit,
        )
    }

    fn workflow_deadlines(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        selection: WorkflowDeadline,
        after: Option<&(TimestampMillis, TaskId)>,
        limit: u16,
    ) -> Result<Vec<(TimestampMillis, TaskId)>, PersistenceError> {
        references::deadlines(
            &self.database().begin_read().map_err(error::redb)?,
            workflow,
            generation,
            selection,
            after,
            limit,
        )
    }

    fn workflow_settlements(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        after: Option<&TaskId>,
        limit: u16,
    ) -> Result<Vec<WorkflowSettlement>, PersistenceError> {
        settlements::page(
            &self.database().begin_read().map_err(error::redb)?,
            workflow,
            generation,
            after,
            limit,
        )
    }

    fn acknowledge_workflow_settlement(
        &self,
        settlement: &WorkflowSettlement,
    ) -> Result<(), PersistenceError> {
        settlements::acknowledge(self, settlement)
    }

    fn workflow_storage_usage(
        &self,
    ) -> Result<milkdrift_persistence::WorkflowStorageUsage, PersistenceError> {
        Ok(self.workflow_capacity()?.usage)
    }

    fn workflow_pending_releases(
        &self,
        workflow: &WorkflowId,
        generation: u64,
    ) -> Result<u32, PersistenceError> {
        let read = self.database().begin_read().map_err(error::redb)?;
        rows::guard(&read, workflow, generation)?;
        settlements::count(&read, workflow, generation)
    }

    fn workflow_task(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        task: &milkdrift_blueprint::TaskId,
    ) -> Result<Option<serde_json::Value>, PersistenceError> {
        rows::get(
            &self.database().begin_read().map_err(error::redb)?,
            workflow,
            generation,
            task,
        )
    }

    fn workflow_header(
        &self,
        id: &WorkflowId,
    ) -> Result<Option<milkdrift_persistence::WorkflowHeader>, PersistenceError> {
        let read = self.database().begin_read().map_err(error::redb)?;
        let headers = read.open_table(TASK_HEADERS).map_err(error::redb)?;
        headers
            .get(id.as_str())
            .map_err(error::redb)?
            .map(|row| headers::decode(id.as_str(), row.value()))
            .transpose()
    }

    fn workflow_headers(
        &self,
        after: Option<&str>,
        limit: u16,
    ) -> Result<milkdrift_persistence::WorkflowHeaders, PersistenceError> {
        headers::page(
            &self.database().begin_read().map_err(error::redb)?,
            after,
            limit,
        )
    }

    fn workflow(
        &self,
        workflow: &WorkflowId,
    ) -> Result<Option<WorkflowSnapshot>, PersistenceError> {
        let read = self.database().begin_read().map_err(error::redb)?;
        let table = read.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
        table
            .get(workflow.as_str())
            .map_err(error::redb)?
            .map(|bytes| current_snapshot(bytes.value()))
            .transpose()
    }

    fn workflows(&self, after: Option<&str>, limit: u16) -> Result<WorkflowPage, PersistenceError> {
        if limit == 0 || limit > 200 {
            return Err(bounds("workflow page must contain 1..=200 records"));
        }
        if let Some(cursor) = after {
            identity(cursor)?;
        }
        let read = self.database().begin_read().map_err(error::redb)?;
        let table = read.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
        let mut items = Vec::new();
        let mut page_bytes = 0_usize;
        let mut next = None;
        let start = after.unwrap_or("");
        for row in table.range(start..).map_err(error::redb)? {
            let (key, value) = row.map_err(error::redb)?;
            if after.is_some_and(|after| key.value() <= after) {
                continue;
            }
            if items.len() == usize::from(limit)
                || (!items.is_empty()
                    && page_bytes.saturating_add(value.value().len()) > MAX_WORKFLOW_PAGE_BYTES)
            {
                next = items
                    .last()
                    .map(|item: &WorkflowSnapshot| item.workflow.to_string());
                break;
            }
            page_bytes = page_bytes.saturating_add(value.value().len());
            items.push(current_snapshot(value.value())?);
        }
        Ok(WorkflowPage { items, next })
    }

    fn preview_workflow_retention(
        &self,
        period_seconds: Option<u32>,
        project: fn(
            WorkflowExpiryCandidate,
        ) -> Result<Option<WorkflowExpiryProjection>, PersistenceError>,
    ) -> Result<milkdrift_persistence::WorkflowRetentionPreview, PersistenceError> {
        collection::preview::sample(self, period_seconds, project)
    }

    fn next_workflow_expiry(&self) -> Result<Option<TimestampMillis>, PersistenceError> {
        let read = self.database().begin_read().map_err(error::redb)?;
        collection::next(&read)
    }

    fn collect_due_workflow_task(
        &self,
        preserve: &[(&WorkflowId, u64)],
        project: fn(
            WorkflowExpiryCandidate,
        ) -> Result<Option<WorkflowExpiryProjection>, PersistenceError>,
    ) -> Result<bool, PersistenceError> {
        collection::collect(self, collection::Target::Due(preserve), project)
    }

    fn collect_workflow_task(
        &self,
        workflow: &WorkflowId,
        generation: u64,
        task: &TaskId,
        project: fn(
            WorkflowExpiryCandidate,
        ) -> Result<Option<WorkflowExpiryProjection>, PersistenceError>,
    ) -> Result<bool, PersistenceError> {
        collection::collect(
            self,
            collection::Target::Named(workflow, generation, task),
            project,
        )
    }

    fn commit_workflow(
        &self,
        commit: WorkflowCommit,
    ) -> Result<WorkflowCommitOutcome, PersistenceError> {
        let write = self.database().begin_write().map_err(error::redb)?;
        self.publish_workflow(write, commit, None)
    }
}

impl RedbStore {
    fn publish_workflow(
        &self,
        write: redb::WriteTransaction,
        mut commit: WorkflowCommit,
        expiry: Option<(&TaskId, &serde_json::Value)>,
    ) -> Result<WorkflowCommitOutcome, PersistenceError> {
        let receipt_key = commit
            .command
            .as_ref()
            .map(|command| receipt_key(&command.actor, &command.key))
            .transpose()?;
        let mut receipts = write.open_table(TASK_RECEIPTS).map_err(error::redb)?;
        if let Some(key) = &receipt_key
            && let Some(bytes) = receipts.get(key.as_str()).map_err(error::redb)?
        {
            let headers = write.open_table(TASK_HEADERS).map_err(error::redb)?;
            let receipt = checked_receipt(&headers, key, bytes.value())?;
            let request = commit
                .command
                .as_ref()
                .ok_or_else(|| error::corruption("receipt key has no command"))?;
            if receipt.acceptance.canonical_request != request.canonical_request {
                return Err(PersistenceError::WorkflowIdempotencyConflict {
                    actor: request.actor.clone(),
                    key: request.key.clone(),
                });
            }
            return Ok(WorkflowCommitOutcome::Replay(receipt));
        }
        require_work_index(&commit.snapshot)?;
        active::projection(&commit.snapshot)?;
        validate(&commit)?;
        crate::clock::require_clock_in_transaction(&write, self.clock.now()?)?;
        let mut workflows = write.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
        let old_bytes = workflows
            .get(commit.snapshot.workflow.as_str())
            .map_err(error::redb)?
            .map(|value| value.value().to_vec());
        let old: Option<WorkflowSnapshot> =
            old_bytes.as_deref().map(current_snapshot).transpose()?;
        let actual = old.as_ref().map(|snapshot| snapshot.generation);
        if actual != commit.expected_generation {
            return Err(PersistenceError::WorkflowGenerationConflict {
                workflow: commit.snapshot.workflow.clone(),
                expected: commit.expected_generation,
                actual,
            });
        }
        crate::project::guard_workflow(&write, &commit)?;
        if let Some(activation) = &commit.method_activation {
            method::activate(&write, &commit, activation)?;
        } else if let Some(command) = &commit.command {
            method::guard_command(&write, command)?;
        }
        if old
            .as_ref()
            .is_some_and(|old| old.owner_actor != commit.snapshot.owner_actor)
        {
            return Err(PersistenceError::InvalidDocument(
                "workflow owner is immutable".to_owned(),
            ));
        }
        if commit.snapshot.work_index.is_none()
            && old
                .as_ref()
                .is_some_and(|snapshot| snapshot.work_index.is_some())
        {
            return Err(PersistenceError::InvalidDocument(
                "workflow work index cannot be removed".into(),
            ));
        }
        if commit.snapshot.load.is_none() && old.as_ref().is_some_and(|s| s.load.is_some()) {
            return Err(PersistenceError::InvalidDocument(
                "active workflow load cannot be removed".into(),
            ));
        }
        let owner_bytes = actions::claim(
            &write,
            &receipts,
            old.as_ref(),
            &commit,
            receipt_key.as_deref(),
        )?;
        let input_count = commit.input_bindings.len() as u64;
        let (input_bytes, non_text) = inputs::apply(
            &write,
            old.as_ref(),
            &mut commit.snapshot,
            commit.input_bindings,
            receipt_key.as_deref().filter(|_| {
                commit
                    .command
                    .as_ref()
                    .is_some_and(|command| command.reserved_action.is_none())
            }),
        )?;
        let mut pending = settlements::Pending::begin(&write, old.as_ref(), &commit.snapshot)?;
        let previous_releases = pending.len();
        let (mut references, expired) = if let Some((task, compact)) = expiry {
            let prior = old
                .as_ref()
                .ok_or_else(|| bounds("expiry requires an existing workflow"))?;
            (
                retention::expire(&write, prior, &mut commit.snapshot, task, compact)?,
                references::Delta::default(),
            )
        } else {
            (
                references::apply(&write, old.as_ref(), &commit.snapshot, &commit.task_rows)?,
                retention::apply(&write, old.as_ref(), &commit.snapshot, &commit.task_rows)?,
            )
        };
        let mut rearm = references.released();
        rearm.extend(
            commit
                .lineage_changes
                .iter()
                .filter_map(|(id, count)| count.map(|_| id.clone())),
        );
        if let Some(prior) = &old {
            collection::released_pages(prior, &commit.snapshot, &mut rearm)?;
            if prior.document.get("assessment") != commit.snapshot.document.get("assessment") {
                let before = decisions::assessment_pins(prior)?;
                let after = decisions::assessment_pins(&commit.snapshot)?;
                rearm.extend(before.difference(&after).cloned());
            }
        }
        let removed = expiry
            .map(|(task, compact)| {
                let time = compact
                    .get("ended_at")
                    .and_then(serde_json::Value::as_u64)
                    .ok_or_else(|| bounds("missing expired task settlement"))?;
                Ok::<_, PersistenceError>((task, TimestampMillis::new(time)))
            })
            .transpose()?;
        let queue = expiry_queue::apply(
            &write,
            old.as_ref(),
            &commit.snapshot,
            &commit.task_rows,
            &rearm,
            removed,
        )?;
        let proof_changes =
            proofs::commit(&write, old.as_ref(), &commit.snapshot, &commit.task_rows)?;
        if old.as_ref().is_some_and(|prior| {
            prior.unentered_output_bytes < commit.snapshot.unentered_output_bytes
        }) {
            workspace::admit(&write, &commit.snapshot)?;
        }
        workspace::reserve(&write, &commit.snapshot, &commit.task_rows)?;
        let (slots, task_rows) = if expiry.is_none() {
            rows::commit(
                &write,
                old.as_ref(),
                &mut commit.snapshot,
                commit.task_rows,
                &mut pending,
            )?
        } else {
            (rows::reserve::Change::default(), 1)
        };
        method::guard_bindings(&write, &commit.snapshot.workflow, &non_text)?;
        let decision_bytes = decisions::apply(
            &write,
            old.as_ref(),
            &mut commit.snapshot,
            receipt_key.as_deref().zip(commit.command.as_ref()),
        )?;
        let bytes = json::encode(&commit.snapshot, "task workflow")?;
        let receipt = commit.command.map(|acceptance| WorkflowCommandReceipt {
            workflow: commit.snapshot.workflow.clone(),
            generation: commit.snapshot.generation,
            acceptance,
        });
        let receipt_bytes = receipt
            .as_ref()
            .map(|receipt| json::encode(receipt, "task receipt"))
            .transpose()?;
        let old_artifact_reserve = old
            .as_ref()
            .map(|snapshot| capacity::remaining_output(&write, snapshot))
            .transpose()?
            .unwrap_or(0);
        let next_artifact_reserve = capacity::remaining_output(&write, &commit.snapshot)?;
        let mut accounting_table = write.open_table(TASK_ACCOUNTING).map_err(error::redb)?;
        let mut accounting: Accounting = accounting_table
            .get("global")
            .map_err(error::redb)?
            .map(|value| json::decode(value.value(), "task accounting"))
            .transpose()?
            .ok_or_else(|| error::corruption("task accounting is missing"))?;
        let old_load =
            accounting.verified_load(&write.open_table(METADATA).map_err(error::redb)?)?;
        if accounting.receipt_entries != receipts.len().map_err(error::redb)? {
            return Err(error::corruption(
                "task receipt count differs from accounting",
            ));
        }
        accounting.history_bytes = replace(
            accounting.history_bytes,
            old_bytes.as_ref().map_or(0, |bytes| bytes.len() as u64),
            bytes.len() as u64,
        )?;
        accounting.history_bytes = replace(
            accounting.history_bytes,
            old.as_ref().map_or(0, |snapshot| snapshot.task_bytes),
            commit.snapshot.task_bytes,
        )?;
        accounting.history_bytes = references.charge(accounting.history_bytes)?;
        accounting.history_bytes = queue.charge(accounting.history_bytes)?;
        accounting.history_bytes = expired.charge(accounting.history_bytes)?;
        accounting.history_bytes = references::lineages::apply(
            &write,
            old.as_ref(),
            &commit.snapshot,
            commit.lineage_changes.into_iter(),
        )?
        .charge(accounting.history_bytes)?;
        accounting.input_count = add(accounting.input_count, input_count)?;
        accounting.history_bytes =
            add(accounting.history_bytes, add(input_bytes, decision_bytes)?)?;
        accounting.history_bytes = headers::replace(
            &write,
            old.as_ref(),
            &commit.snapshot,
            accounting.history_bytes,
        )?;
        accounting.history_bytes = proof_changes.charge(accounting.history_bytes)?;
        accounting.history_bytes =
            pending.save(&write, accounting.history_bytes, &commit.snapshot)?;
        accounting.replace_load(
            old.as_ref()
                .map(|prior| active::contribution(prior, previous_releases as u64))
                .transpose()?
                .unwrap_or_default(),
            active::contribution(&commit.snapshot, pending.len() as u64)?,
            self.active_limits,
        )?;
        wakes::apply(
            &write,
            old.as_ref(),
            &commit.snapshot,
            previous_releases,
            pending.len(),
            &mut accounting,
        )?;
        accounting.reserved_bytes = replace(
            accounting.reserved_bytes,
            old.as_ref().map_or(0, |old| old.reserved_bytes),
            commit.snapshot.reserved_bytes,
        )?;
        accounting.reserved_bytes = slots.apply(accounting.reserved_bytes)?;
        accounting.reserved_bytes = replace(
            accounting.reserved_bytes,
            old.as_ref()
                .map(rows::reserve::workflow_counters)
                .transpose()?
                .unwrap_or(0),
            rows::reserve::workflow_counters(&commit.snapshot)?,
        )?;
        let prior_slots = accounting.reserved_receipts;
        accounting.reserved_receipts = replace(
            accounting.reserved_receipts,
            old.as_ref()
                .map_or(0, |old| u64::from(old.reserved_receipts)),
            u64::from(commit.snapshot.reserved_receipts),
        )?;
        accounting.artifact_reserved_bytes = replace(
            accounting.artifact_reserved_bytes,
            old_artifact_reserve,
            next_artifact_reserve,
        )?;
        accounting.receipt_bytes = add(
            accounting.receipt_bytes,
            actions::charge(
                owner_bytes,
                receipt_bytes.as_ref().map_or(0, |bytes| bytes.len() as u64),
            )?,
        )?;
        accounting.receipt_entries = add(accounting.receipt_entries, u64::from(receipt.is_some()))?;
        let account = management::for_write(&write, self.workflow_limits)?;
        // A combined edit may release outstanding slots. It must still be
        // admitted as an ordinary request before spending the released space.
        if owner_bytes == 0 && receipt.is_some() && prior_slots > accounting.reserved_receipts {
            require_receipts(&accounting, prior_slots, account)?;
        }
        require_capacity(&write, &accounting, account)?;
        workflows
            .insert(commit.snapshot.workflow.as_str(), bytes.as_slice())
            .map_err(error::redb)?;
        if let (Some(key), Some(bytes)) = (receipt_key, receipt_bytes) {
            receipts
                .insert(key.as_str(), bytes.as_slice())
                .map_err(error::redb)?;
        }
        let accounting_bytes = json::encode(&accounting, "task accounting")?;
        if accounting.active_load()? != old_load {
            accounting.write_load_check(&write)?;
        }
        accounting_table
            .insert("global", accounting_bytes.as_slice())
            .map_err(error::redb)?;
        drop(accounting_table);
        drop(workflows);
        drop(receipts);
        self.faults
            .check(crate::fault::FaultPoint::BeforeCommandCommit)?;
        let sample = self.traffic.as_ref().map(|traffic| traffic.begin_commit());
        write.commit().map_err(error::redb)?;
        if let Some(sample) = sample {
            sample.finish(&commit.snapshot, task_rows, expiry.is_some());
        }
        self.faults
            .check(crate::fault::FaultPoint::AfterCommandCommit)?;
        Ok(WorkflowCommitOutcome::Applied(receipt))
    }
}

fn require_capacity(
    write: &redb::WriteTransaction,
    accounting: &Accounting,
    account: management::Account,
) -> Result<(), PersistenceError> {
    capacity::require_history_capacity(write, accounting, account.limits.history_bytes)?;
    require_receipts(accounting, accounting.reserved_receipts, account)
}

fn require_receipts(
    accounting: &Accounting,
    reserved: u64,
    account: management::Account,
) -> Result<(), PersistenceError> {
    let charges = accounting.receipt_charges(reserved, account)?;
    if charges.charged_bytes > account.limits.receipt_bytes {
        return Err(PersistenceError::Bounds {
            location: "workflow.storage.receipt_bytes",
            reason: "retained requests and protected control receipts fill the byte allowance"
                .into(),
        });
    }
    if charges.charged_entries > u64::from(account.limits.receipt_entries) {
        return Err(PersistenceError::Bounds {
            location: "workflow.storage.receipt_entries",
            reason: "retained requests and protected controls fill the receipt slots".into(),
        });
    }
    Ok(())
}

// A versioned workflow is a runtime record. Unversioned storage fixtures may
// omit the index. An explicit JSON null cannot round-trip through Option<Value>.
fn require_work_index(snapshot: &WorkflowSnapshot) -> Result<(), PersistenceError> {
    if snapshot
        .work_index
        .as_ref()
        .is_some_and(serde_json::Value::is_null)
        || snapshot.work_index.is_none() && snapshot.document.get("schema_version").is_some()
    {
        return Err(PersistenceError::InvalidDocument(
            "missing workflow work index".into(),
        ));
    }
    Ok(())
}

fn current_snapshot(bytes: &[u8]) -> Result<WorkflowSnapshot, PersistenceError> {
    let snapshot = json::decode(bytes, "task workflow")?;
    require_work_index(&snapshot).map_err(|_| error::corruption("missing workflow work index"))?;
    active::projection(&snapshot).map_err(|_| error::corruption("invalid active workflow load"))?;
    proofs::active(&snapshot).map_err(|_| error::corruption("invalid active workflow proofs"))?;
    Ok(snapshot)
}

fn validate(commit: &WorkflowCommit) -> Result<(), PersistenceError> {
    let invocations = &commit.snapshot.entered_invocations;
    let proof_limit = u64::from(rows::MAX_RETAINED_TASK_ROWS)
        .checked_add(commit.snapshot.activity.expired_tasks)
        .ok_or_else(|| bounds("workflow invocation count overflow"))?;
    if u32::try_from(invocations.len())
        .ok()
        .is_none_or(|count| u64::from(count) > proof_limit)
        || invocations
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != invocations.len()
    {
        return Err(bounds(
            "workflow entered invocation evidence must be unique and bounded",
        ));
    }
    let expected = commit
        .expected_generation
        .unwrap_or(0)
        .checked_add(1)
        .ok_or_else(|| bounds("workflow generation exhausted"))?;
    if commit.snapshot.generation != expected {
        return Err(PersistenceError::InvalidDocument(
            "next workflow generation must increment exactly once".to_owned(),
        ));
    }
    identity(&commit.snapshot.owner_actor)?;
    if commit.snapshot.title.is_empty()
        || commit.snapshot.title.len() > 512
        || commit.snapshot.description.len() > 64 * 1024
        || commit.snapshot.activity.state.len() > 64
        || commit
            .snapshot
            .activity
            .wait_question
            .as_ref()
            .is_some_and(|question| question.len() > 4096)
        || commit.snapshot.activity.active_starts > commit.snapshot.activity.task_count
        || serde_json::to_vec(&commit.snapshot.document)?.len() > MAX_WORKFLOW_DOCUMENT_BYTES
    {
        return Err(bounds(
            "workflow document or discovery text exceeds its bound",
        ));
    }
    if let Some(command) = &commit.command {
        identity(&command.actor)?;
        identity(&command.key)?;
        if command.canonical_request.len() > MAX_WORKFLOW_REQUEST_BYTES
            || serde_json::to_vec(&command.result)?.len() > MAX_RECEIPT_RESULT_BYTES
        {
            return Err(bounds(
                "workflow request or compact result exceeds its bound",
            ));
        }
        let request: serde_json::Value = serde_json::from_slice(&command.canonical_request)?;
        if serde_json::to_vec(&request)? != command.canonical_request {
            return Err(PersistenceError::InvalidDocument(
                "workflow request is not canonical JSON".to_owned(),
            ));
        }
    }
    Ok(())
}

/// Entry proof commits with the frozen runtime start and remains addressable after settlement.
/// A task workflow never falls back to the retired journal when its proof is absent.
pub(crate) fn validate_task_invocation_in_transaction(
    write: &redb::WriteTransaction,
    run: &milkdrift_workspace::RunId,
    invocation: &milkdrift_capability::InvocationId,
) -> Result<bool, PersistenceError> {
    Ok(proofs::entry(write, run.as_str(), invocation)?.is_some())
}

fn receipt_key(actor: &str, key: &str) -> Result<String, PersistenceError> {
    identity(actor)?;
    identity(key)?;
    Ok(format!("{}:{actor}{key}", actor.len()))
}

fn identity(value: &str) -> Result<(), PersistenceError> {
    if value.is_empty() || value.len() > MAX_IDENTITY_BYTES || value.chars().any(char::is_control) {
        return Err(bounds(&format!(
            "task identity must contain 1..={MAX_IDENTITY_BYTES} bytes without control characters",
        )));
    }
    Ok(())
}

fn add(left: u64, right: u64) -> Result<u64, PersistenceError> {
    left.checked_add(right)
        .ok_or_else(|| bounds("task storage accounting overflow"))
}

fn replace(total: u64, old: u64, new: u64) -> Result<u64, PersistenceError> {
    add(
        total
            .checked_sub(old)
            .ok_or_else(|| error::corruption("task storage accounting underflow"))?,
        new,
    )
}

fn bounds(reason: &str) -> PersistenceError {
    PersistenceError::Bounds {
        location: "task_storage",
        reason: reason.to_owned(),
    }
}

pub(crate) fn validate_snapshot_row(
    read: &redb::ReadTransaction,
    key: &str,
    bytes: &[u8],
) -> Result<(), PersistenceError> {
    let snapshot = current_snapshot(bytes)?;
    settlements::check(read, &snapshot)?;
    wakes::check(read, &snapshot)?;
    decisions::check(read, &snapshot)?;
    references::check(read, &snapshot)?;
    references::lineages::check(read, &snapshot)?;
    retention::check(read, &snapshot)?;
    expiry_queue::check(read, &snapshot)?;
    inputs::pins::check(read, &snapshot.workflow)?;
    validate_snapshot(read, key, proofs::expand(read, &snapshot)?)
}

fn validate_snapshot(
    read: &redb::ReadTransaction,
    key: &str,
    snapshot: WorkflowSnapshot,
) -> Result<(), PersistenceError> {
    if snapshot.workflow.as_str() != key || snapshot.generation == 0 {
        return Err(error::corruption(
            "task snapshot identity/generation mismatch",
        ));
    }
    let table = read.open_table(TASK_HEADERS).map_err(error::redb)?;
    headers::check(&table, key, Some(&snapshot))?;
    proofs::check(read, &snapshot)?;
    rows::require_size(&snapshot)?;
    rows::check(read, &snapshot)?;
    read_inputs(read, &snapshot)?;
    let expected_generation = snapshot.generation.checked_sub(1).filter(|n| *n != 0);
    validate(&WorkflowCommit {
        project_id: None,
        project_guard: None,
        method_activation: None,
        lineage_changes: Default::default(),
        input_bindings: Vec::new(),
        task_rows: Default::default(),
        expected_generation,
        snapshot,
        command: None,
    })
}

// A replay may predate the current head. Its actor and command key must still
// name that receipt, and the workflow must have reached its generation.
pub(crate) fn checked_receipt(
    headers: &impl ReadableTable<&'static str, &'static [u8]>,
    key: &str,
    bytes: &[u8],
) -> Result<WorkflowCommandReceipt, PersistenceError> {
    let receipt = read_receipt(key, bytes)?;
    let id = receipt.workflow.as_str();
    let saved = headers
        .get(id)
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("receipt lost its workflow"))?;
    if receipt.generation > headers::decode(id, saved.value())?.generation {
        return Err(error::corruption("receipt from an unaccepted generation"));
    }
    Ok(receipt)
}

fn read_receipt(key: &str, bytes: &[u8]) -> Result<WorkflowCommandReceipt, PersistenceError> {
    let receipt: WorkflowCommandReceipt = json::decode(bytes, "task receipt")?;
    if receipt_key(&receipt.acceptance.actor, &receipt.acceptance.key)? != key
        || receipt.generation == 0
    {
        return Err(error::corruption("task receipt identity mismatch"));
    }
    let request: serde_json::Value = serde_json::from_slice(&receipt.acceptance.canonical_request)?;
    if serde_json::to_vec(&request)? != receipt.acceptance.canonical_request {
        return Err(error::corruption("task receipt request is not canonical"));
    }
    Ok(receipt)
}

fn read_accounting(read: &redb::ReadTransaction) -> Result<Accounting, PersistenceError> {
    let table = read.open_table(TASK_ACCOUNTING).map_err(error::redb)?;
    let bytes = table
        .get("global")
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("task accounting is missing"))?;
    let totals: Accounting = json::decode(bytes.value(), "task accounting")?;
    totals.verified_load(&read.open_table(METADATA).map_err(error::redb)?)?;
    Ok(totals)
}

pub(crate) fn validate_accounting_row(
    read: &redb::ReadTransaction,
    key: &str,
    bytes: &[u8],
) -> Result<(), PersistenceError> {
    if key != "global" {
        return Err(error::corruption("unknown task accounting identity"));
    }
    let totals: Accounting = json::decode(bytes, "task accounting")?;
    totals
        .verified_load(&read.open_table(METADATA).map_err(error::redb)?)
        .map(drop)
}

pub(crate) fn validate_accounting(
    read: &redb::ReadTransaction,
    physical: u64,
) -> Result<(), PersistenceError> {
    let tasks = read.open_table(TASK_ACCOUNTING).map_err(error::redb)?;
    if tasks.len().map_err(error::redb)? != 1 {
        return Err(error::corruption(
            "task accounting must contain only the global balance",
        ));
    }
    let bytes = tasks
        .get("global")
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("task accounting missing"))?;
    let totals: Accounting = json::decode(bytes.value(), "task accounting")?;
    let metadata = read.open_table(METADATA).map_err(error::redb)?;
    if physical >= 37 {
        totals.verified_load(&metadata)?;
    } else if metadata
        .get(crate::schema::ACTIVE_WORKFLOW_CHECK_KEY)
        .map_err(error::redb)?
        .is_some()
    {
        return Err(error::corruption(
            "unexpected historical active workflow check",
        ));
    }
    if physical >= 26 {
        inputs::validate_input_count(read, totals.input_count)?;
    }
    if physical < 43 && totals.peer_wakes != 0 {
        return Err(error::corruption("unexpected historical peer wake count"));
    }
    if physical >= 35 {
        wakes::validate_count(read, totals.peer_wakes)?;
    }
    if physical >= 39 {
        management::read(
            read,
            milkdrift_persistence::WorkflowStorageLimits::default(),
        )?;
    }
    Ok(())
}

pub(crate) fn initialize_accounting(
    write: &redb::WriteTransaction,
) -> Result<(), PersistenceError> {
    management::initialize(write)?;
    let totals = Accounting {
        active: Some(WorkflowLoad::default()),
        ..Accounting::default()
    };
    totals.write_load_check(write)?;
    let bytes = json::encode(&totals, "task accounting")?;
    write
        .open_table(TASK_ACCOUNTING)
        .map_err(error::redb)?
        .insert("global", bytes.as_slice())
        .map_err(error::redb)?;
    Ok(())
}
