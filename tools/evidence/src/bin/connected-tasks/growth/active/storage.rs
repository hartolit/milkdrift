//! Stop the child before opening redb. Full verification and task inventory
//! are deliberately outside the timed client commands and restart interval.
use super::{Exercise, Sample, bind, brief, change, client, ready, verify_pages, write_private};
use milkdrift_blueprint::{MAX_TASK_OUTPUT_BYTES, TaskId, WorkflowId};
use milkdrift_control_protocol::tasks::{WorkflowReadDto, WorkflowReceipt};
use milkdrift_evidence::{EvidenceResult, LatencySummary, application::ensure};
use milkdrift_persistence::{WorkflowDependency, WorkflowStore, WorkflowWakeReason};
use milkdrift_redb_store::RedbStore;
use milkdrift_runtime::{TaskState, WorkflowRecord};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    fs,
    time::{Duration, Instant},
};

impl Exercise<'_> {
    pub(super) async fn checkpoint(
        &mut self,
        row: &WorkflowReadDto,
        samples: &[Sample],
        observations: &mut Vec<Value>,
    ) -> EvidenceResult<WorkflowReceipt> {
        let last = samples.last().ok_or("missing execution sample")?;
        ensure(last.admissions == row.task_count, "wrong sample boundary")?;
        let started = Instant::now();
        let receipt = change(&self.api, row, vec![bind(brief())]).await?;
        let edit_us = started.elapsed().as_micros();
        let started = Instant::now();
        let saved = self.read(row.task_count).await?;
        let read_us = started.elapsed().as_micros();
        ensure(
            saved.generation == receipt.generation
                && saved.active_execution_ms == row.active_execution_ms,
            "a same-value input edit changed elapsed spending",
        )?;
        let pages = verify_pages(&self.api, &receipt, row.task_count, &last.task).await?;
        let restart = self.restart(&saved, &receipt, None, samples).await?;
        let observation = json!({
            "phase":"settled","workflow_id":row.id,"admissions":row.task_count,
            "generation":receipt.generation,"task_pages":pages,"account_revision":row.account.revision,
            "admission_limit":row.account.tasks,"read_us":read_us,"edit_us":edit_us,
            "restart":restart
        });
        write_private(
            &self
                .root
                .join(format!("checkpoint-{}.json", row.task_count)),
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
        let previous = self
            .previous
            .as_ref()
            .ok_or("missing preceding publication")?;
        let producer = self.api.task(&self.workflow, &previous.producer).await?;
        self.instance.child.shutdown()?;
        let trace = self
            .instance
            .cost
            .as_mut()
            .ok_or("missing active cost trace")?
            .checkpoint()?;
        let storage = self.inspect(row, queued, samples)?;
        let started = Instant::now();
        self.instance.relaunch(self.binary)?;
        ready(self.instance).await?;
        let recovery = started.elapsed().as_micros();
        self.api = client(self.instance)?;
        let after = self.read(row.task_count).await?;
        ensure(
            after.generation == row.generation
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
        let usage = store.workflow_storage_usage()?;
        let reservation = if queued.is_some() {
            MAX_TASK_OUTPUT_BYTES
        } else {
            0
        };
        ensure(
            snapshot.generation == row.generation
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
            "unexpected pending start, wake or output reservation",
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
        let record = WorkflowRecord::from_snapshot(&store, snapshot)?;
        ensure(
            record.tasks.len() == usize::try_from(row.task_count)?
                && record.active_execution_ms == row.active_execution_ms,
            "persisted task inventory or elapsed time disagrees with public reads",
        )?;
        let execution = verify_execution(&record, queued, self.calls)?;
        Ok(json!({
            "physical_redb_bytes":physical,"workflow_document_bytes":document,
            "task_row_bytes":task_bytes,"work_index_bytes":index,"usage":usage,
            "queued_task_json_bytes":live_bytes,"execution":execution,
            "timings":timings(&record,samples)?
        }))
    }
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
        if task.removed {
            ensure(
                task.state == TaskState::Stopped && task.frozen.is_none(),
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
        let entered = task
            .frozen
            .as_ref()
            .and_then(|f| f.execution_duration.as_ref())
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
