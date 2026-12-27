//! Stop the child before opening redb. Full verification and task inventory
//! are deliberately outside the timed client commands and restart interval.
use super::{
    Exercise, POLL, Sample, TASK_TIMEOUT, bind, brief, change, client, ready, verify_pages,
    write_private,
};
use crate::growth::cost::Interval;
use milkdrift_blueprint::{MAX_TASK_OUTPUT_BYTES, TaskId, WorkflowId};
use milkdrift_control_protocol::tasks::{WorkflowLoadDto, WorkflowReadDto, WorkflowReceipt};
use milkdrift_evidence::{EvidenceResult, LatencySummary, application::ensure};
use milkdrift_persistence::{
    IntegrityScanRequest, MAX_PAGE_SIZE, PageSize, StorageAdmin, WorkflowDependency, WorkflowLoad,
    WorkflowReader, WorkflowStore, WorkflowWakeReason,
};
use milkdrift_redb_store::RedbStore;
use milkdrift_runtime::{TaskState, WorkflowRecord};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    fs,
    time::{Duration, Instant},
};

pub(super) fn load(value: &WorkflowLoadDto) -> WorkflowLoad {
    WorkflowLoad {
        rows: value.rows,
        edges: value.edges,
        checks: value.checks,
        reservations: value.reservations,
        bytes: value.bytes,
    }
}

impl Exercise<'_> {
    // A terminal report can be visible while its executor still holds a
    // reservation. Cleanup can then change capacity at the same generation.
    pub(super) async fn after_cleanup(
        &self,
        admissions: u32,
        ready: impl Fn(&WorkflowReadDto) -> EvidenceResult<bool>,
    ) -> EvidenceResult<WorkflowReadDto> {
        tokio::time::timeout(TASK_TIMEOUT, async {
            loop {
                let row = self.read(admissions).await?;
                ensure(
                    row.capacity.active_starts == 0,
                    "unexpected active start after the last report",
                )?;
                if ready(&row)? && row.capacity.pending_releases == 0 {
                    return Ok(row);
                }
                tokio::time::sleep(POLL).await;
            }
        })
        .await
        .map_err(|_| {
            format!("did not observe executor cleanup and expected task state at {admissions} admissions")
        })?
    }

    pub(super) async fn checkpoint(
        &mut self,
        row: &WorkflowReadDto,
        samples: &[Sample],
        observations: &mut Vec<Value>,
    ) -> EvidenceResult<WorkflowReceipt> {
        let last = samples.last().ok_or("missing execution sample")?;
        let admissions = last.admissions;
        ensure(
            u64::from(admissions) == row.admitted_tasks,
            "wrong sample boundary",
        )?;
        let started = Instant::now();
        let receipt = change(&self.api, row, vec![bind(brief())]).await?;
        let edit_us = started.elapsed().as_micros();
        let started = Instant::now();
        let saved = self.read(admissions).await?;
        let read_us = started.elapsed().as_micros();
        ensure(
            saved.generation == receipt.generation
                && saved.active_execution_ms == row.active_execution_ms,
            "a same-value input edit changed elapsed spending",
        )?;
        let pages = verify_pages(&self.api, &receipt, row.task_count, &last.task).await?;
        let restart = self.restart(&saved, &receipt, None, samples).await?;
        let observation = json!({
            "phase":"settled","workflow_id":row.id,"admissions":admissions,
            "retained_tasks":row.task_count,"expired_tasks":row.expired_tasks,
            "generation":receipt.generation,"task_pages":pages,"account_revision":row.account.revision,
            "admission_limit":row.account.tasks,"read_us":read_us,"edit_us":edit_us,
            "restart":restart
        });
        write_private(
            &self.root.join(format!("checkpoint-{admissions}.json")),
            &serde_json::to_vec_pretty(&observation)?,
        )?;
        observations.push(observation);
        Ok(receipt)
    }

    pub(super) async fn restart(
        &mut self,
        row: &WorkflowReadDto,
        receipt: &WorkflowReceipt,
        queued: Option<&str>,
        samples: &[Sample],
    ) -> EvidenceResult<Value> {
        ensure(
            row.capacity.active_starts == 0
                && row.capacity.live_tasks == u32::from(queued.is_some()),
            "unexpected live work at the stopped-store checkpoint",
        )?;
        if row.capacity.pending_releases > 0 {
            let released = self
                .after_cleanup(u32::try_from(row.admitted_tasks)?, |_| Ok(true))
                .await?;
            ensure(
                released.generation == row.generation,
                "workflow changed while waiting for executor cleanup",
            )?;
        }
        let previous = self
            .previous
            .as_ref()
            .ok_or("missing preceding publication")?;
        let producer = self.api.task(&self.workflow, &previous.producer).await?;
        self.instance.child.shutdown()?;
        // Only collection may advance the workflow between its latest
        // accepted command and this stopped inventory.
        let expirations = row
            .generation
            .checked_sub(receipt.generation)
            .ok_or("workflow predates the accepted command")?;
        let interval = match (queued, expirations) {
            (None, 0) => Interval::Probes,
            (Some(_), 0) => Interval::Growth,
            (Some(_), count) => Interval::Expiry(count),
            (None, _) => return Err("unexplained changes after probe input edit".into()),
        };
        let trace = self
            .instance
            .cost
            .as_mut()
            .ok_or("missing active cost trace")?
            .checkpoint(interval, row.generation, row.capacity.task_bytes)?;
        let storage = self.inspect(row, queued, samples)?;
        let started = Instant::now();
        self.instance.relaunch(self.binary)?;
        ready(self.instance).await?;
        let recovery = started.elapsed().as_micros();
        self.api = client(self.instance)?;
        let after = self.read(u32::try_from(row.admitted_tasks)?).await?;
        ensure(
            after.generation == row.generation
                && after.capacity.pending_releases == 0
                && after.expired_tasks == row.expired_tasks
                && after.active_execution_ms == row.active_execution_ms
                && after.pause == row.pause
                && after.tasks == row.tasks
                && self.api.workflow_receipt(&receipt.request_id).await? == *receipt
                && self.api.task(&self.workflow, &previous.producer).await? == producer,
            "restart changed spending, pending work, acceptance or published answer",
        )?;
        Ok(json!({"spawn_to_ready_us":recovery,"stopped_store":storage,"cost":trace}))
    }

    fn inspect(
        &self,
        row: &WorkflowReadDto,
        queued: Option<&str>,
        samples: &[Sample],
    ) -> EvidenceResult<Value> {
        let data = self.root.join("daemon-a/data");
        let physical = fs::metadata(data.join("milkdrift.redb"))?.len();
        let store = RedbStore::open(&data)?;
        let workflow = WorkflowId::new(&row.id)?;
        let snapshot = store
            .workflow(&workflow)?
            .ok_or("missing workflow after shutdown")?;
        let capacity = store.workflow_capacity()?;
        let usage = capacity.usage;
        // With only one workflow and no releases outstanding, the daemon
        // and the reopened store should account for precisely the same load.
        usage
            .active
            .require_room(WorkflowLoad::default(), self.active_limits)?;
        ensure(
            snapshot.load == Some(usage.active)
                && usage.active == load(&row.capacity.active)
                && capacity.charged_history_bytes <= capacity.limits.history_bytes
                && capacity.charged_receipt_bytes <= capacity.limits.receipt_bytes
                && capacity.charged_receipt_entries <= u64::from(capacity.limits.receipt_entries),
            "active load disagrees with public reads or commitments exceed configured capacity",
        )?;
        let reservation = if queued.is_some() {
            MAX_TASK_OUTPUT_BYTES
        } else {
            0
        };
        ensure(
            snapshot.generation == row.generation
                && store.workflow_pending_releases(&workflow, row.generation)? == 0
                && snapshot.activity.task_count == row.task_count
                && snapshot.activity.expired_tasks == row.expired_tasks
                && snapshot.task_bytes == row.capacity.task_bytes
                && snapshot.open_outputs.is_empty()
                && snapshot.unentered_output_bytes == reservation
                && usage.artifact_reserved_bytes == reservation
                && usage.pending_artifact_bytes == 0
                && store.active_workflow_starts()? == 0
                && store
                    .next_workflow_wake(WorkflowWakeReason::Schedule)?
                    .is_none()
                && store
                    .next_workflow_wake(WorkflowWakeReason::Deadline)?
                    .is_none(),
            "unexpected pending release, start, wake or output reservation",
        )?;
        let document = serde_json::to_vec(&snapshot.document)?.len();
        let task_bytes = snapshot.task_bytes;
        let index =
            serde_json::to_vec(snapshot.work_index.as_ref().ok_or("missing work index")?)?.len();
        let live_bytes = if let Some(task) = queued {
            let id = TaskId::new(task)?;
            let parent = self.previous.as_ref().ok_or("missing pinned task")?;
            let links = store.workflow_dependents(
                &workflow,
                row.generation,
                WorkflowDependency::Task(&TaskId::new(&parent.producer)?),
                None,
                2,
            )?;
            ensure(
                links.as_slice() == std::slice::from_ref(&id),
                "pinned predecessor did not retain the waiting consumer",
            )?;
            let value = store
                .workflow_task(&workflow, row.generation, &id)?
                .ok_or("missing pending task")?;
            serde_json::to_vec(&value)?.len()
        } else {
            0
        };
        let integrity = if queued.is_some() && self.withdrawals.count()? == row.expired_tasks {
            self.verify_expired(&store, &workflow, row.generation)?;
            Some(integrity(&store)?)
        } else {
            None
        };
        let record = WorkflowRecord::from_snapshot(&store, snapshot)?;
        ensure(
            record.tasks.len() == usize::try_from(row.task_count)?
                && record.admitted_tasks == row.admitted_tasks
                && record.active_execution_ms == row.active_execution_ms,
            "persisted task inventory or elapsed time disagrees with public reads",
        )?;
        let execution = verify_execution(&record, queued, self.calls)?;
        Ok(json!({
            "physical_redb_bytes":physical,"workflow_document_bytes":document,
            "retained_tasks":row.task_count,"expired_tasks":row.expired_tasks,
            "charged_history_bytes":capacity.charged_history_bytes,
            "protected_history_bytes":capacity.protected_history_bytes,
            "charged_receipt_bytes":capacity.charged_receipt_bytes,
            "protected_receipt_bytes":capacity.protected_receipt_bytes,
            "storage_limits":capacity.limits,
            "integrity":integrity,
            "task_row_bytes":task_bytes,"work_index_bytes":index,"usage":usage,
            "queued_task_json_bytes":live_bytes,"execution":execution,
            "timings":timings(&record,samples)?
        }))
    }

    fn verify_expired(
        &self,
        store: &RedbStore,
        workflow: &WorkflowId,
        generation: u64,
    ) -> EvidenceResult {
        // Match every compact identity against the requests actually accepted
        // through control, independently of the workflow's reported totals.
        let mut expected = self.withdrawals.ids.iter();
        let mut after = None;
        loop {
            let page = store.workflow_expired_tasks(workflow, generation, after.as_ref(), 200)?;
            ensure(
                (1..=200).contains(&page.items.len()),
                "invalid compact page size",
            )?;
            for (id, value) in page.items {
                ensure(
                    expected.next().is_some_and(|(task, closure)| {
                        task == &id && super::expiry::Withdrawals::matches_compact(&value, *closure)
                    }),
                    "compact record did not match a withdrawal at the approved cutoff",
                )?;
                after = Some(id);
            }
            if page.next.is_none() {
                return ensure(expected.next().is_none(), "missing compact record");
            }
            ensure(page.next == after, "compact cursor lost its position")?;
        }
    }
}

fn integrity(store: &RedbStore) -> EvidenceResult<Value> {
    let mut cursor = None;
    let mut documents = 0u64;
    let mut artifacts = 0u64;
    for pages in 1..=256 {
        let page = store.scan_integrity(IntegrityScanRequest {
            limit: PageSize::new(MAX_PAGE_SIZE)?,
            verify_artifact_content: true,
            cursor,
        })?;
        ensure(
            page.failures.is_empty(),
            "storage integrity failed after expiry",
        )?;
        documents += page.documents_checked;
        artifacts += page.artifacts_checked;
        cursor = page.next_cursor;
        if cursor.is_none() {
            ensure(
                documents > 0 && artifacts > 0,
                "incomplete post-expiry inspection",
            )?;
            return Ok(
                json!({"pages":pages,"documents_checked":documents,"artifacts_checked":artifacts}),
            );
        }
    }
    Err("post-expiry integrity inspection exceeded its page budget".into())
}

#[derive(Serialize)]
struct Report<'a> {
    task: &'a TaskId,
    entered_ms: u64,
    ended_ms: u64,
}

fn verify_execution(
    record: &WorkflowRecord,
    queued: Option<&str>,
    calls: u32,
) -> EvidenceResult<Value> {
    let mut withdrawn = 0u32;
    let mut live = 0u32;
    let mut failures = 0u32;
    let mut entered = 0u32;
    let mut elapsed = 0u64;
    let mut reports = Vec::new();
    for task in record.tasks.values() {
        if task.removed || task.stop_requested {
            ensure(
                task.state == TaskState::Stopped
                    && task.frozen.is_none()
                    && !task.definition.required,
                "filler entered execution",
            )?;
            withdrawn += 1;
            continue;
        }
        if Some(task.id.as_str()) == queued {
            ensure(
                task.state == TaskState::Queued && task.frozen.is_none(),
                "waiting consumer entered early",
            )?;
            live += 1;
            continue;
        }
        let start = task
            .frozen
            .as_ref()
            .filter(|start| start.entered)
            .ok_or("missing external entry")?;
        let clock = start
            .execution_duration
            .as_ref()
            .ok_or("entry lacks execution time")?;
        let result = task.result.as_ref().ok_or("missing terminal report")?;
        ensure(
            matches!(task.state, TaskState::Completed | TaskState::Failed)
                && task.ended_at == Some(clock.accounted_at),
            "attempt did not settle with its clock",
        )?;
        entered += 1;
        if task.state == TaskState::Failed {
            ensure(
                result
                    .terminal
                    .failure()
                    .is_some_and(|failure| failure.code() == "process_nonzero_exit"),
                "expected the configured report executable to reject the malformed manifest",
            )?;
            failures += 1;
        }
        let duration = clock
            .accounted_at
            .get()
            .checked_sub(clock.started_at.get())
            .ok_or("execution clock reversed")?;
        elapsed = elapsed
            .checked_add(duration)
            .ok_or("elapsed execution overflow")?;
        if result.outputs.contains_key("report") {
            reports.push(Report {
                task: &task.id,
                entered_ms: clock.started_at.get(),
                ended_ms: clock.accounted_at.get(),
            });
        }
    }
    // The correction case follows the five initial model probes. It adds
    // four process entries and a model reader. Both good reports must overlap
    // after actual entry, even if preparation overlapped earlier.
    let repaired = calls > 5;
    let overlap = if repaired {
        let [left, right] = reports.as_slice() else {
            return Err("missing process pair".into());
        };
        let start = left.entered_ms.max(right.entered_ms);
        let end = left.ended_ms.min(right.ended_ms);
        Some(
            end.checked_sub(start)
                .filter(|n| *n > 0)
                .ok_or("process entries did not overlap")?,
        )
    } else {
        None
    };
    ensure(
        entered == calls + if repaired { 4 } else { 0 }
            && failures == if repaired { 2 } else { 0 }
            && live == u32::from(queued.is_some())
            && elapsed == record.active_execution_ms
            && record.committed_allowance.invocations == Some(u64::from(entered)),
        "lost or unexpected attempt, failed correction, active task or cumulative charge",
    )?;
    Ok(json!({
        "entered":entered,"failed":failures,"withdrawn":withdrawn,"live":live,
        "active_execution_ms":elapsed,"committed_allowance":record.committed_allowance,
        "successful_reports":reports,"entered_overlap_ms":overlap
    }))
}

fn timings(record: &WorkflowRecord, samples: &[Sample]) -> EvidenceResult<Value> {
    let mut raw = Vec::new();
    let mut ready = Vec::new();
    for sample in samples {
        let task = record
            .tasks
            .get(&TaskId::new(&sample.task)?)
            .ok_or("probe absent on reopen")?;
        let start = task.started_at.ok_or("probe start absent")?.get();
        let frozen = task.frozen.as_ref().ok_or("probe lost its frozen start")?;
        ensure(
            sample.command_generation < frozen.accepted_generation
                && frozen.accepted_generation < sample.settled_generation
                && sample.settled_generation < record.generation,
            "probe command, frozen start, settlement or input edit out of order",
        )?;
        let entered = frozen
            .execution_duration
            .as_ref()
            .ok_or("probe entry absent")?
            .started_at
            .get();
        let lag = sample
            .command
            .ready_delay_ms(task.created_at.get(), start)?;
        if let Some(lag) = lag {
            ready.push(Duration::from_millis(lag));
        }
        raw.push(json!({
            "task":sample.task,"admissions":sample.admissions,"command":sample.command,
            "command_generation":sample.command_generation,"start_generation":frozen.accepted_generation,
            "observed_settled_generation":sample.settled_generation,
            "submit_to_receipt_us":sample.accepted_us,"submit_to_observed_entry_us":sample.observed_entry_us,
            "submit_to_observed_end_us":sample.observed_end_us,"task_polls":sample.reads,
            "admitted_ms":task.created_at.get(),"started_ms":start,"entered_ms":entered,
            "settled_ms":task.ended_at.ok_or("probe settlement absent")?.get(),
            "ready_to_start_ms":lag
        }));
    }
    let summary = if ready.is_empty() {
        None
    } else {
        Some(LatencySummary::from_durations(ready)?)
    };
    Ok(json!({"raw":raw,"ready_on_admission_to_start":summary}))
}
