//! Collect the unstarted withdrawals while one consumer still needs its
//! predecessor. Restore the initial policy before resuming the measured work.
use super::{Closure, Exercise, POLL, client, ready, renewal};
use milkdrift_blueprint::{TaskId, WorkflowId};
use milkdrift_control_client::{ClientError, ControlClient};
use milkdrift_control_protocol::{
    ErrorCode,
    tasks::{
        ChangeWorkflowRequest, RetentionPreviewDto, RetentionPreviewRequest, RetentionReceipt,
        SetRetentionRequest, TaskChangeDto, WorkflowReadDto, WorkflowReceipt,
    },
};
use milkdrift_evidence::{EvidenceResult, application::ensure};
use milkdrift_persistence::WorkflowStore;
use milkdrift_redb_store::RedbStore;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

const INITIAL: u32 = 30 * 24 * 60 * 60;
const SHORT: u32 = 1;
const COLLECTION_TIMEOUT: Duration = Duration::from_secs(360);

#[derive(Default)]
pub(super) struct Withdrawals {
    pub(super) ids: BTreeMap<TaskId, Closure>,
    first: Option<(ChangeWorkflowRequest, WorkflowReceipt)>,
}

impl Withdrawals {
    pub(super) fn count(&self) -> EvidenceResult<u64> {
        Ok(u64::try_from(self.ids.len())?)
    }

    pub(super) fn stops(&self) -> usize {
        self.ids
            .values()
            .filter(|c| matches!(c, Closure::Stop))
            .count()
    }

    pub(super) fn matches_compact(value: &Value, closure: Closure) -> bool {
        let Some(expired_at) = value.get("expired_at").and_then(Value::as_u64) else {
            return false;
        };
        value.get("removed") == Some(&Value::Bool(matches!(closure, Closure::Remove)))
            && value.get("state").and_then(Value::as_str) == Some("stopped")
            && value.get("start") == Some(&Value::Null)
            && value
                .get("cutoff")
                .and_then(Value::as_u64)
                .and_then(|cutoff| cutoff.checked_add(u64::from(SHORT) * 1000))
                == Some(expired_at)
    }

    pub(super) fn record(
        &mut self,
        request: ChangeWorkflowRequest,
        receipt: &WorkflowReceipt,
    ) -> EvidenceResult {
        ensure(
            request.request_id == receipt.request_id,
            "wrong withdrawal receipt",
        )?;
        for change in &request.changes {
            let (task, closure) = match change {
                TaskChangeDto::Remove {
                    task,
                    expected_version: 1,
                } => (task, Closure::Remove),
                TaskChangeDto::Stop { task } => (task, Closure::Stop),
                _ => return Err("unexpected filler withdrawal".into()),
            };
            ensure(
                self.ids.insert(TaskId::new(task)?, closure).is_none(),
                "duplicate withdrawal",
            )?;
        }
        if self.first.is_none() {
            self.first = Some((request, receipt.clone()));
        }
        Ok(())
    }

    pub(super) async fn replay(&self, api: &ControlClient) -> EvidenceResult {
        let (request, receipt) = self.first.as_ref().ok_or("missing first withdrawal")?;
        let Some(TaskChangeDto::Remove { task, .. }) = request.changes.first() else {
            return Err("missing withdrawn identity".into());
        };
        ensure(
            matches!(api.task(&receipt.workflow_id, task).await,
                Err(ClientError::Api(error)) if error.code == ErrorCode::NotFound),
            "expected expired task detail to be unavailable",
        )?;
        renewal::verify_change(api, request, receipt).await
    }
}

struct Decision {
    request: SetRetentionRequest,
    receipt: RetentionReceipt,
}

impl Decision {
    async fn approve(
        api: &ControlClient,
        actor: &str,
        sample: &RetentionPreviewDto,
        reason: &str,
    ) -> EvidenceResult<Self> {
        let request = SetRetentionRequest {
            request_id: format!("retention-{}", sample.generation),
            daemon_id: sample.daemon_id.clone(),
            expected_generation: sample.generation,
            period_seconds: sample.period_seconds,
            reason: reason.into(),
            preview: sample.preview.clone(),
        };
        let receipt = api.set_workflow_retention(&request).await?;
        ensure(
            receipt.actor == actor && receipt.previous_seconds == sample.current_seconds,
            "retention receipt lost the operator or previous duration",
        )?;
        Ok(Self { request, receipt })
    }

    async fn replay(&self, api: &ControlClient) -> EvidenceResult {
        let request = &self.request;
        let mut changed = request.clone();
        changed.reason.push('.');
        ensure(
            api.set_workflow_retention(request).await? == self.receipt
                && matches!(api.set_workflow_retention(&changed).await, Err(ClientError::Api(error))
                if error.code == ErrorCode::Conflict && error.message.contains("different retention decision"))
                && api
                    .workflow_retention_receipt(&request.daemon_id, &request.request_id)
                    .await?
                    == self.receipt,
            "retention replay or changed reuse lost the original decision",
        )
    }
}

// Keep the proof in memory only. Eligible bytes are a sample of gross
// detail charges. The actual change in storage includes compact evidence.
fn charges(preview: &RetentionPreviewDto) -> Value {
    json!({
        "observed_at":preview.observed_at, "cutoff":preview.cutoff,
        "eligible_tasks":preview.eligible_tasks,"eligible_bytes":preview.eligible_bytes,
        "protected_tasks":preview.protected_tasks,"protected_bytes":preview.protected_bytes,
        "more":preview.more
    })
}

impl Exercise<'_> {
    pub(super) async fn expire(
        &mut self,
        paused: &WorkflowReadDto,
        receipt: &WorkflowReceipt,
        queued: &str,
        observations: &mut Vec<Value>,
    ) -> EvidenceResult<(WorkflowReadDto, Value)> {
        let before = self.restart(paused, receipt, Some(queued), &[]).await?;
        let manager = self.instance.retention_client()?;
        let session = manager.task_session().await?;
        let prior = session.host_capacity.ok_or("missing retention capacity")?;
        ensure(
            prior.can_manage_retention
                && !prior.can_increase
                && !session.can_inspect_workflows
                && !session.can_create
                && prior.retention_seconds == Some(INITIAL),
            "expected a separate retention manager and the initial thirty-day policy",
        )?;
        let short = RetentionPreviewRequest {
            daemon_id: session.daemon_id,
            period_seconds: Some(SHORT),
        };
        // Wait for the daemon clock, including the last withdrawal. A
        // partial preview alone cannot show whether the tail has aged.
        let preview = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let sample = manager.preview_workflow_retention(&short).await?;
                let cutoff = sample.cutoff.unwrap_or_default();
                if cutoff >= paused.updated_at {
                    return Ok::<_, ClientError>(sample);
                }
                tokio::time::sleep(Duration::from_millis(paused.updated_at - cutoff)).await;
            }
        })
        .await
        .map_err(|_| "withdrawals never reached the retention cutoff")??;
        ensure(
            preview.current_seconds == Some(INITIAL)
                && preview.more
                && preview.eligible_tasks > 0
                && preview.eligible_bytes > 0,
            "short preview did not expose a bounded sample of eligible detail",
        )?;
        let producer = &self
            .previous
            .as_ref()
            .ok_or("missing predecessor")?
            .producer;
        let published = self.api.task(&self.workflow, producer).await?;
        let pending = self.api.task(&self.workflow, queued).await?;
        let active = Decision::approve(
            &manager,
            &session.actor_id,
            &preview,
            "Release unneeded detail in the isolated growth exercise",
        )
        .await?;
        let started = Instant::now();
        let (after, reads, interruption) =
            tokio::time::timeout(COLLECTION_TIMEOUT, self.collect(paused))
                .await
                .map_err(|_| {
                    format!(
                        "collection timed out at {} admissions",
                        paused.admitted_tasks
                    )
                })??;
        let collection_us = started.elapsed().as_micros();
        let manager = self.instance.retention_client()?;
        let protected = manager.preview_workflow_retention(&short).await?;
        ensure(
            protected.current_seconds == Some(SHORT)
                && protected.generation == active.receipt.generation
                && !protected.more
                && protected.eligible_tasks == 0
                && protected.eligible_bytes == 0
                && protected.protected_tasks == after.task_count
                && protected.protected_bytes == after.capacity.task_bytes,
            "short retention left eligible detail or miscounted protected bytes",
        )?;
        let restore = manager
            .preview_workflow_retention(&RetentionPreviewRequest {
                period_seconds: Some(INITIAL),
                ..short
            })
            .await?;
        let restored = Decision::approve(
            &manager,
            &session.actor_id,
            &restore,
            "Restore the initial policy before the next admission",
        )
        .await?;
        let storage = self.restart(&after, receipt, Some(queued), &[]).await?;
        let manager = self.instance.retention_client()?;
        active.replay(&manager).await?;
        restored.replay(&manager).await?;
        self.withdrawals.replay(&self.api).await?;
        let current = manager
            .task_session()
            .await?
            .host_capacity
            .ok_or("missing restored capacity")?;
        ensure(
            current.retention_seconds == Some(INITIAL)
                && current.generation == prior.generation
                && current.active == prior.active
                && current.history_bytes.charged < prior.history_bytes.charged
                && current.receipt_bytes.charged > prior.receipt_bytes.charged
                && current.receipt_bytes.protected == prior.receipt_bytes.protected
                && current.receipt_entries.protected == prior.receipt_entries.protected
                && current.receipt_entries.charged == prior.receipt_entries.charged + 2,
            "reclamation lost receipts or reservations, or failed to reduce history charges",
        )?;
        let restored_row = self.read(u32::try_from(after.admitted_tasks)?).await?;
        ensure(
            restored_row == after
                && self.api.task(&self.workflow, &published.id).await? == published
                && self.api.task(&self.workflow, queued).await? == pending,
            "collection or replay changed the pinned consumer or answer",
        )?;
        // The preview is paged. Use the complete before/after counters to
        // separate withdrawn detail from the net credit after compact records.
        let detail = paused
            .capacity
            .task_bytes
            .checked_sub(after.capacity.task_bytes)
            .filter(|bytes| *bytes > 0)
            .ok_or("collection released no task detail")?;
        let reclaimed = prior.history_bytes.charged - current.history_bytes.charged;
        observations.push(json!({
            "phase":"rolling_expiry","admissions":after.admitted_tasks,"before":before,
            "collection_us":collection_us,"workflow_reads":reads,"interruption":interruption,
            "preview":charges(&preview),"remaining":charges(&protected),
            "approval":active.receipt,"restoration":restored.receipt,
            "prior_capacity":prior,"current_capacity":current,
            "withdrawn_detail_bytes":detail,"net_history_credit_bytes":reclaimed,
            "expired_now":after.expired_tasks-paused.expired_tasks,
            "expired_tasks":after.expired_tasks,"retained_tasks":after.task_count,
            "withdrawal_and_decision_replay":true,"changed_reuse":"conflict"
        }));
        Ok((restored_row, storage))
    }

    async fn collect(
        &mut self,
        paused: &WorkflowReadDto,
    ) -> EvidenceResult<(WorkflowReadDto, u64, Option<Value>)> {
        let target = self.withdrawals.count()?;
        ensure(
            target > paused.expired_tasks,
            "no withdrawals in expiry cycle",
        )?;
        let mut prior = paused.expired_tasks;
        let mut interruption = None;
        let mut reads = 0u64;
        loop {
            let row = self.read(u32::try_from(paused.admitted_tasks)?).await?;
            reads += 1;
            ensure(
                (prior..=target).contains(&row.expired_tasks)
                    && row.generation.checked_sub(paused.generation)
                        == Some(row.expired_tasks - paused.expired_tasks)
                    && row.pause == paused.pause
                    && row.updated_at == paused.updated_at
                    && row.active_execution_ms == paused.active_execution_ms
                    && row.execution_grant == paused.execution_grant
                    && row.capacity.active == paused.capacity.active
                    && row.capacity.live_tasks == 1
                    && row.capacity.active_starts == 0
                    && row.capacity.reserved_receipts == paused.capacity.reserved_receipts
                    && row.capacity.promised_output_bytes == paused.capacity.promised_output_bytes,
                "collection changed the pause, spending, grant, live work or generation unexpectedly",
            )?;
            prior = row.expired_tasks;
            if paused.expired_tasks == 0 && prior > 0 && interruption.is_none() {
                // Stop between turns and verify durable partial progress.
                // Leave both halves in the same measured cost interval.
                self.instance.child.shutdown()?;
                let stopped = {
                    let store = RedbStore::open(self.root.join("daemon-a/data"))?;
                    let header = store
                        .workflow_header(&WorkflowId::new(&row.id)?)?
                        .ok_or("missing interrupted workflow")?;
                    header.activity.expired_tasks
                };
                ensure(
                    (prior..target).contains(&stopped),
                    "did not interrupt a partial collection",
                )?;
                let started = Instant::now();
                self.instance.relaunch(self.binary)?;
                ready(self.instance).await?;
                self.api = client(self.instance)?;
                interruption = Some(json!({
                    "expired_at_stop":stopped, "target":target,
                    "spawn_to_ready_us":started.elapsed().as_micros()
                }));
                prior = stopped;
            } else if prior == target {
                return Ok((row, reads, interruption));
            }
            tokio::time::sleep(if prior == 0 {
                POLL
            } else {
                Duration::from_millis(100)
            })
            .await;
        }
    }
}

#[test]
fn only_unstarted_withdrawals_at_the_approved_cutoff_match() -> EvidenceResult {
    let compact =
        json!({"removed":true,"state":"stopped","start":null,"cutoff":1250,"expired_at":2250});
    assert!(Withdrawals::matches_compact(&compact, Closure::Remove));
    assert!(!Withdrawals::matches_compact(&compact, Closure::Stop));
    let mut stopped = compact.clone();
    *stopped.get_mut("removed").ok_or("missing removal flag")? = json!(false);
    assert!(Withdrawals::matches_compact(&stopped, Closure::Stop));
    for (field, replacement) in [
        ("removed", json!(false)),
        ("start", json!({"entered":false})),
        ("cutoff", json!(0)),
        ("cutoff", json!(u64::MAX)),
        ("expired_at", json!(null)),
    ] {
        let mut changed = compact.clone();
        *changed.get_mut(field).ok_or("missing fixture field")? = replacement;
        assert!(!Withdrawals::matches_compact(&changed, Closure::Remove));
    }
    Ok(())
}
