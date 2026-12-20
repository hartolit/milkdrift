//! Reproduce the earlier work index only for checking a stopped source.
//! Field order matters because the source hashed the serialized Rust values.
use super::{
    Readiness, RuntimeError, Stage, TaskId, Value, Work, WorkIndex, WorkflowRecord,
    WorkflowSnapshot, build, encode, inconsistent, policy, reconstructed,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize)]
struct HistoricalIndex {
    live: BTreeMap<TaskId, Work>,
    settled: HistoricalSettled,
    pending: BTreeSet<TaskId>,
}

#[derive(Serialize)]
struct HistoricalSettled {
    count: u32,
    non_stopped: bool,
    failed: bool,
    unmet: bool,
    lineages: BTreeMap<TaskId, HistoricalLineage>,
}

#[derive(Serialize)]
struct HistoricalLineage {
    failures: u32,
    unmet: bool,
}

impl WorkIndex {
    // Through physical 35, each blocked edge repeated its producer's
    // current state. The old index did not charge diagnostic text or
    // distinguish a planner from other queued tasks.
    pub(super) fn previous_fields(&mut self, record: &WorkflowRecord) -> Result<(), RuntimeError> {
        if self.fanout.is_some() {
            return Err(inconsistent());
        }
        for (id, work) in &mut self.live {
            work.charge = None;
            work.reason_bytes = None;
            if let Stage::Queued {
                planner, readiness, ..
            } = &mut work.stage
            {
                *planner = false;
                let task = record.tasks.get(id).ok_or_else(inconsistent)?;
                *readiness = Readiness::inspect(&record.tasks, &record.inputs, task)
                    .map_err(RuntimeError::InvalidHistory)?;
            }
        }
        Ok(())
    }
}

pub(in crate::tasks) fn reconstruct_previous(
    record: &WorkflowRecord,
    snapshot: &WorkflowSnapshot,
    physical: u32,
) -> Result<Value, RuntimeError> {
    let mut index = reconstructed(record, snapshot)?;
    if physical == 37 {
        // The source hashed its active charge together with the original
        // lineage map. Check that charge independently of the stored digest.
        let load = index.load(record)?;
        if snapshot.load != Some(load) {
            return Err(inconsistent());
        }
        return encode(&index, &record.id, record.decision_generation, Some(load));
    } else if physical == 36 {
        // Fan-out, planner markers and diagnostic credits all predate the
        // active account. Preserve them in the stopped-source comparison.
        for work in index.live.values_mut() {
            work.charge = None;
        }
    } else {
        index.previous_fields(record)?;
    }
    encode(&index, &record.id, record.decision_generation, None)
}

pub(in crate::tasks) fn derive_historical(record: &WorkflowRecord) -> Result<Value, RuntimeError> {
    if record.tasks.baseline.is_some() {
        return Err(inconsistent());
    }
    let mut index = build(record)?;
    index.previous_fields(record)?;
    let active: BTreeSet<_> = index
        .live
        .iter()
        .map(|(id, work)| work.root.as_ref().unwrap_or(id))
        .collect();
    let mut settled = HistoricalSettled {
        count: index.settled.count,
        non_stopped: index.settled.non_stopped,
        failed: index.settled.failed(),
        unmet: index.settled.unmet(),
        lineages: BTreeMap::new(),
    };
    // The old owner kept every live account but only the first closed
    // lineage enforcing a stop, in identity order. The workflow-wide flags
    // above still covered every settlement.
    let mut retained_stop = false;
    for (root, account) in index.settled.lineages {
        let unmet = account.unmet != 0;
        if !active.contains(&root) {
            if retained_stop || !unmet || !policy::exhausted(record, account.failures) {
                continue;
            }
            retained_stop = true;
        }
        settled.lineages.insert(
            root,
            HistoricalLineage {
                failures: account.failures,
                unmet,
            },
        );
    }
    let historical = HistoricalIndex {
        live: index.live,
        settled,
        pending: index.pending,
    };
    encode(&historical, &record.id, record.decision_generation, None)
}
