//! Join by the diagnostic header on each measured response. Daemon stamps
//! share a clock within one store. Only elapsed intervals cross clock domains.
use super::{Acceptance, Display, Probe};
use crate::delivery::{self, Row};
use milkdrift_evidence::{EvidenceResult, application::ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};

pub(super) async fn record(
    root: &Path,
    probe: &Probe,
    edit: &Acceptance,
    displays: [&Display; 2],
    previous: u64,
) -> EvidenceResult<(u64, Value)> {
    let [a, b] = displays;
    let ids = [
        edit.submission_id,
        edit.direct_read_id,
        a.session_id,
        a.read_id,
        b.session_id,
        b.read_id,
    ];
    // The log pump can lag the client. This wait is outside all observed
    // intervals and never extends a request or a browser deadline.
    let started = Instant::now();
    loop {
        let rows = delivery::read(root, &probe.name)?;
        if ids.iter().all(|id| rows.contains_key(id)) {
            let (last, stages) = match_rows(rows, edit, displays, previous)?;
            return Ok((
                last,
                json!({
                    "installation":probe.installation, "fixture":probe.fixture, "actor":probe.actor,
                    "workflow":probe.workflow, "request_id":edit.receipt.request_id,
                    "generation":edit.receipt.generation, "stages":stages,
                }),
            ));
        }
        ensure(
            started.elapsed() < Duration::from_secs(1),
            "missing daemon measurement for a browser pair",
        )?;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

pub(super) fn match_rows(
    mut rows: BTreeMap<u64, Row>,
    edit: &Acceptance,
    displays: [&Display; 2],
    previous: u64,
) -> EvidenceResult<(u64, Value)> {
    // Remove each response exactly once. Two client labels on the same
    // session or workflow read do not demonstrate two independent readings.
    let mut stage =
        |id, operation: &str, after, duration: u64, tolerance| -> EvidenceResult<(u64, Value)> {
            let row = rows.remove(&id).ok_or("repeated or missing delivery ID")?;
            ensure(
                row.valid
                    && row.operation == operation
                    && (200..300).contains(&row.status)
                    && row.enqueued_us >= after
                    && row.response_us - row.enqueued_us <= duration.saturating_add(tolerance),
                "daemon interval does not match the observed request",
            )?;
            Ok((
                row.response_us,
                json!({
                    "daemon":row, "client_us":duration,
                    "wait_us":row.dequeued_us-row.enqueued_us,
                    "service_us":row.completed_us-row.dequeued_us,
                    "reply_us":row.response_us-row.completed_us,
                }),
            ))
        };
    let (accepted, submission) = stage(
        edit.submission_id,
        "change",
        previous,
        edit.submission_us,
        1,
    )?;
    let (controlled, direct) = stage(
        edit.direct_read_id,
        "workflow",
        accepted,
        edit.direct_read_us,
        1,
    )?;
    let mut end = controlled;
    let mut stages = json!({"submission":submission, "direct":direct});
    for display in displays {
        // The sender returns before either refresh starts. The two
        // observers may overlap and may finish in either order.
        let (ready, session) = stage(
            display.session_id,
            "session",
            controlled,
            display.session_finished_us - display.session_us,
            1_000,
        )?;
        let (finished, read) = stage(
            display.read_id,
            "workflow",
            ready,
            display.read_finished_us - display.read_started_us,
            1_000,
        )?;
        end = end.max(finished);
        stages.as_object_mut().ok_or("missing stages")?.insert(
            display.client_id.clone(),
            json!({"session":session, "read":read}),
        );
    }
    Ok((end, stages))
}
