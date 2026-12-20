//! Reproduce the earlier work index only for checking a stopped source.
//! Field order matters because the source hashed the serialized Rust values.
use super::{
    RuntimeError, TaskId, Value, Work, WorkflowRecord, build, encode, inconsistent, policy,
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

pub(in crate::tasks) fn derive_historical(record: &WorkflowRecord) -> Result<Value, RuntimeError> {
    if record.tasks.baseline.is_some() {
        return Err(inconsistent());
    }
    let index = build(record)?;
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
    encode(&historical, &record.id, record.decision_generation)
}
