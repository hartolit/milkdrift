//! Workflow commitments belong to an authorized generation. The shared
//! ceilings and other workflows' charges require a separate health decision.
use super::{ActorSession, Owner, PublicFailure};
use crate::host::{metadata::storage::amounts, read_model};
use milkdrift_blueprint::MAX_LIVE_WORKFLOW_TASKS;
use milkdrift_control_protocol::tasks::{
    HostCapacityDto, StorageCapacityDto, WorkflowCapacityDto, WorkflowLoadDto, WorkflowWaitsDto,
};
use milkdrift_persistence::{
    MAX_RETAINED_TASK_ROWS, WorkflowLoad, WorkflowStorageCapacity, WorkflowStorageLimits,
};
use milkdrift_runtime::TaskWindow;

// Both clients must see the same exact number, even after an operator
// changes a limit or a damaged counter reaches the read boundary.
fn exact(value: u64) -> Result<u64, PublicFailure> {
    (value <= 9_007_199_254_740_991)
        .then_some(value)
        .ok_or_else(read_model::internal)
}

fn load(value: WorkflowLoad) -> Result<WorkflowLoadDto, PublicFailure> {
    Ok(WorkflowLoadDto {
        rows: exact(value.rows)?,
        edges: exact(value.edges)?,
        checks: exact(value.checks)?,
        reservations: exact(value.reservations)?,
        bytes: exact(value.bytes)?,
    })
}

fn exhausted<const N: usize>(checks: [(&str, bool); N]) -> Vec<String> {
    checks
        .into_iter()
        .filter(|(_, reached)| *reached)
        .map(|(code, _)| code.to_owned())
        .collect()
}

pub(super) fn workflow(record: &TaskWindow) -> Result<WorkflowCapacityDto, PublicFailure> {
    let capacity = &record.capacity;
    let activity = &record.header.activity;
    let limits = &record.limits;
    let slots_full = |held| capacity.live_tasks.checked_add(held) == Some(MAX_LIVE_WORKFLOW_TASKS);
    Ok(WorkflowCapacityDto {
        active: load(capacity.active)?,
        live_tasks: capacity.live_tasks,
        open_proposals: capacity.open_proposals,
        pending_releases: capacity.pending_releases,
        live_limit: MAX_LIVE_WORKFLOW_TASKS,
        retained_limit: MAX_RETAINED_TASK_ROWS,
        active_starts: activity.active_starts,
        effective_concurrency: capacity.effective_concurrency,
        runtime_reserved_bytes: exact(capacity.runtime_reserved_bytes)?,
        reserved_receipts: capacity.reserved_receipts,
        promised_output_bytes: exact(capacity.promised_output_bytes)?,
        task_bytes: exact(capacity.task_bytes)?,
        model_admission_wait: activity
            .model_admission_wait
            .as_ref()
            .map(ToString::to_string),
        waits: WorkflowWaitsDto {
            missing_input: capacity.missing_input,
            dependencies: capacity.dependencies,
            busy: capacity.busy,
            uncertain: capacity.uncertain,
            stopping: capacity.stopping,
            unmet: capacity.unmet,
            exhausted_lineages: capacity.exhausted_lineages,
        },
        exhausted: exhausted([
            ("live_tasks", slots_full(capacity.open_proposals)),
            (
                "executor_releases",
                capacity.pending_releases > 0 && slots_full(capacity.pending_releases),
            ),
            (
                "retained_tasks",
                activity.task_count >= MAX_RETAINED_TASK_ROWS,
            ),
            (
                "concurrency",
                activity.active_starts >= capacity.effective_concurrency,
            ),
            ("admissions", record.admitted_tasks >= limits.tasks),
            (
                "model_batches",
                record.admitted_model_batches >= limits.model_batches,
            ),
            (
                "execution_time",
                record.active_execution_ms >= limits.active_execution_ms,
            ),
            (
                "rejections",
                record.rejected_responses >= limits.rejected_responses,
            ),
            ("corrective_failures", capacity.exhausted_lineages > 0),
        ]),
    })
}

impl Owner {
    pub(super) fn host_capacity(
        &self,
        session: &ActorSession,
    ) -> Result<Option<HostCapacityDto>, PublicFailure> {
        let Some(management) = self.management_decision(
            session,
            milkdrift_authority::AuthorityOperation::IncreaseWorkflowStorage,
            "daemon:increase-workflow-storage",
        )?
        else {
            return Ok(None);
        };
        let can_manage_retention = self
            .retention_decision(session)?
            .is_some_and(|d| d.is_allowed());
        let capacity = self
            .store
            .workflow_capacity()
            .map_err(read_model::public_persistence)?;
        let mut sample = host(
            capacity,
            self.store.active_limits(),
            management.is_allowed(),
        )?;
        if can_manage_retention {
            sample.can_manage_retention = true;
            sample.retention_seconds = self
                .store
                .workflow_retention_seconds()
                .map_err(read_model::public_persistence)?;
        }
        Ok(Some(sample))
    }
}

fn storage(charged: u64, protected: u64, limit: u64) -> Result<StorageCapacityDto, PublicFailure> {
    if protected > charged {
        return Err(read_model::internal());
    }
    Ok(StorageCapacityDto {
        charged: exact(charged)?,
        protected: exact(protected)?,
        limit: exact(limit)?,
    })
}

fn host(
    capacity: WorkflowStorageCapacity,
    limits: WorkflowLoad,
    can_increase: bool,
) -> Result<HostCapacityDto, PublicFailure> {
    let active = capacity.usage.active;
    let history_bytes = storage(
        capacity.charged_history_bytes,
        capacity.protected_history_bytes,
        capacity.limits.history_bytes,
    )?;
    let receipt_bytes = storage(
        capacity.charged_receipt_bytes,
        capacity.protected_receipt_bytes,
        capacity.limits.receipt_bytes,
    )?;
    let receipt_entries = storage(
        capacity.charged_receipt_entries,
        capacity.usage.reserved_receipts,
        u64::from(capacity.limits.receipt_entries),
    )?;
    Ok(HostCapacityDto {
        generation: exact(capacity.generation)?,
        can_increase,
        can_manage_retention: false,
        retention_seconds: None,
        maximums: amounts(WorkflowStorageLimits::MAXIMUM),
        active: load(active)?,
        active_limits: load(limits)?,
        exhausted: exhausted([
            ("rows", active.rows >= limits.rows),
            ("edges", active.edges >= limits.edges),
            ("checks", active.checks >= limits.checks),
            ("reservations", active.reservations >= limits.reservations),
            ("bytes", active.bytes >= limits.bytes),
            (
                "history_bytes",
                history_bytes.charged >= history_bytes.limit,
            ),
            (
                "receipt_bytes",
                receipt_bytes.charged >= receipt_bytes.limit,
            ),
            (
                "receipt_entries",
                receipt_entries.charged >= receipt_entries.limit,
            ),
        ]),
        history_bytes,
        receipt_bytes,
        receipt_entries,
    })
}

#[cfg(test)]
mod tests {
    use super::{PublicFailure, WorkflowLoad, WorkflowStorageCapacity, exact, host, storage};
    use milkdrift_persistence::{WorkflowStorageLimits, WorkflowStorageUsage};

    #[test]
    fn shared_ceilings_include_reserved_space_and_existing_excess() -> Result<(), PublicFailure> {
        let limits = WorkflowLoad::DEFAULT_LIMITS;
        let sample = WorkflowStorageCapacity {
            generation: 1,
            usage: WorkflowStorageUsage {
                active: WorkflowLoad {
                    bytes: limits.bytes + 1,
                    ..limits
                },
                reserved_receipts: 1,
                ..WorkflowStorageUsage::default()
            },
            limits: WorkflowStorageLimits {
                history_bytes: 512,
                receipt_bytes: 128,
                receipt_entries: 2,
            },
            charged_history_bytes: 512,
            protected_history_bytes: 320,
            charged_receipt_bytes: 128,
            protected_receipt_bytes: 64,
            charged_receipt_entries: 2,
        };
        let result = host(sample, limits, false)?;
        assert_eq!(result.generation, 1);
        assert!(!result.can_increase);
        assert_eq!(
            result.exhausted,
            [
                "rows",
                "edges",
                "checks",
                "reservations",
                "bytes",
                "history_bytes",
                "receipt_bytes",
                "receipt_entries",
            ]
        );
        assert_eq!(result.history_bytes.protected, 320);
        assert_eq!(result.receipt_bytes.protected, 64);
        assert_eq!(result.receipt_entries.protected, 1);
        assert_eq!(result.active.bytes, limits.bytes + 1);
        Ok(())
    }

    #[test]
    fn the_client_never_receives_rounded_or_contradictory_charges() -> Result<(), PublicFailure> {
        let maximum = 9_007_199_254_740_991;
        assert_eq!(exact(maximum)?, maximum);
        assert!(exact(maximum + 1).is_err());
        assert!(storage(1, 2, 10).is_err());
        assert!(storage(1, 0, u64::MAX).is_err());
        Ok(())
    }
}
