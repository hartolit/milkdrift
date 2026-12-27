//! Use one daemon's clock for overlap. Client polling bounds the first
//! observation of a start or stop, not the physical instant of either.
use super::{
    REPETITIONS, Request, Search, Trial,
    fixture::{COUNT, LARGE},
};
use crate::delivery::Row;
use milkdrift_evidence::{EvidenceResult, application::ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct Samples {
    metrics: BTreeMap<&'static str, Vec<u64>>,
    repetitions: BTreeSet<usize>,
    stop_in_search: usize,
    stop_in_turn: usize,
    ready_in_search: usize,
}

fn sample<'a>(
    request: &Request,
    rows: &'a BTreeMap<u64, Row>,
    used: &mut BTreeSet<u64>,
) -> EvidenceResult<&'a Row> {
    ensure(
        request.sent_us <= request.received_us,
        "reversed client interval",
    )?;
    let row = rows
        .get(&request.id)
        .ok_or("missing correlated daemon interval")?;
    ensure(
        row.valid
            && (200..300).contains(&row.status)
            && row.operation == request.operation
            && used.insert(request.id),
        "reused, failed or mismatched delivery interval",
    )?;
    Ok(row)
}

impl Samples {
    fn add(&mut self, metric: &'static str, value: u64) {
        self.metrics.entry(metric).or_default().push(value);
    }

    fn observe(
        &mut self,
        t: &Trial,
        rows: &BTreeMap<u64, Row>,
        used: &mut BTreeSet<u64>,
    ) -> EvidenceResult {
        ensure(
            t.repetition < REPETITIONS
                && self.repetitions.insert(t.repetition)
                && t.stop.is_some() == t.ready.is_some(),
            "unpaired controls or repeated trial",
        )?;
        let direct = sample(&t.direct, rows, used)?;
        self.add("direct_us", t.direct.received_us - t.direct.sent_us);
        self.add("direct_wait_us", direct.dequeued_us - direct.enqueued_us);
        self.add(
            "direct_service_us",
            direct.completed_us - direct.dequeued_us,
        );
        self.add(
            "direct_response_us",
            direct.response_us - direct.completed_us,
        );
        let pages = t
            .pages
            .iter()
            .map(|req| sample(req, rows, used))
            .collect::<EvidenceResult<Vec<_>>>()?;
        let expected = if t.search == Search::Nonmatch {
            u64::try_from(COUNT * LARGE)?
        } else {
            0
        };
        ensure(
            pages.iter().map(|page| page.artifact_bytes).sum::<u64>() == expected,
            "search skipped or repeated text bytes",
        )?;
        ensure(
            pages.is_empty() == (t.search == Search::None),
            "missing discovery requests",
        )?;
        if let (Some(first), Some(last)) = (t.pages.first(), t.pages.last()) {
            self.add("search_us", last.received_us - first.sent_us);
            self.add("pages", u64::try_from(pages.len())?);
            self.add(
                "search_service_us",
                pages.iter().map(|p| p.completed_us - p.dequeued_us).sum(),
            );
            self.add(
                "longest_turn_us",
                pages
                    .iter()
                    .map(|p| p.completed_us - p.dequeued_us)
                    .max()
                    .ok_or("no page")?,
            );
            self.add(
                "largest_turn_bytes",
                pages
                    .iter()
                    .map(|p| p.artifact_bytes)
                    .max()
                    .ok_or("no page")?,
            );
            self.add("task_bytes", pages.iter().map(|p| p.task_bytes).sum());
        }
        let overlaps = |us| {
            pages
                .first()
                .zip(pages.last())
                .is_some_and(|(first, last)| first.dequeued_us <= us && us <= last.completed_us)
        };
        if let (Some(stop), Some(ready)) = (&t.stop, &t.ready) {
            let cancelled = sample(&stop.request, rows, used)?;
            let admitted = sample(&ready.request, rows, used)?;
            self.stop_in_search += usize::from(overlaps(cancelled.enqueued_us));
            self.stop_in_turn += usize::from(pages.iter().any(|page| {
                (page.dequeued_us..=page.completed_us).contains(&cancelled.enqueued_us)
            }));
            self.ready_in_search += usize::from(overlaps(admitted.enqueued_us));
            self.add(
                "stop_wait_us",
                cancelled.dequeued_us - cancelled.enqueued_us,
            );
            self.add(
                "stop_service_us",
                cancelled.completed_us - cancelled.dequeued_us,
            );
            self.add(
                "stop_reply_us",
                stop.request.received_us - stop.request.sent_us,
            );
            self.add("stopped_us", stop.settled_us - stop.request.sent_us);
            self.add("ready_wait_us", admitted.dequeued_us - admitted.enqueued_us);
            self.add(
                "ready_reply_us",
                ready.request.received_us - ready.request.sent_us,
            );
            self.add("start_seen_us", ready.start_seen_us - ready.request.sent_us);
            self.add(
                "post_reply_start_us",
                ready.start_seen_us - ready.request.received_us,
            );
            self.add("completed_us", ready.settled_us - ready.request.sent_us);
        }
        Ok(())
    }

    fn report(self, search: Search, active: bool, controls: bool) -> EvidenceResult<Value> {
        if controls && search == Search::Nonmatch {
            ensure(
                self.stop_in_search > 0 && self.ready_in_search > 0,
                "no actual overlap between discovery and the queued controls",
            )?;
        }
        ensure(self.repetitions.len() == REPETITIONS, "missing trial")?;
        let mut summary = BTreeMap::new();
        for (metric, mut values) in self.metrics {
            ensure(values.len() == REPETITIONS, "incomplete pressure cell")?;
            values.sort_unstable();
            summary.insert(
                metric,
                json!({
                    "min":values.first(),"median":values.get(REPETITIONS/2),"max":values.last()
                }),
            );
        }
        Ok(
            json!({"active_observer":active,"controls":controls,"search":search,
            "stop_in_search":self.stop_in_search,"stop_in_turn":self.stop_in_turn,
            "ready_in_search":self.ready_in_search,"metrics":summary}),
        )
    }
}

pub(super) fn summarize(
    trials: &[Trial],
    rows: &BTreeMap<u64, Row>,
    setup_us: u64,
    extra: usize,
) -> EvidenceResult<Value> {
    ensure(
        trials.len() == 12 * REPETITIONS,
        "incomplete measurement matrix",
    )?;
    let mut results = Vec::new();
    let mut used = BTreeSet::new();
    for active in [false, true] {
        for controls in [false, true] {
            for search in [Search::None, Search::Early, Search::Nonmatch] {
                let mut samples = Samples::default();
                for trial in trials.iter().filter(|t| {
                    t.search == search
                        && t.active_observer == active
                        && t.stop.is_some() == controls
                }) {
                    samples.observe(trial, rows, &mut used)?;
                }
                results.push(samples.report(search, active, controls)?);
            }
        }
    }
    let overloads = rows
        .values()
        .filter(|row| matches!(row.status, 429 | 503))
        .count();
    let resyncs = rows.values().filter(|row| row.status == 410).count();
    let timeouts = rows
        .values()
        .filter(|row| matches!(row.status, 408 | 504))
        .count();
    ensure(
        overloads + resyncs + timeouts == 0,
        "HTTP error during pressure measurement",
    )?;
    Ok(
        json!({"samples":trials.len(),"additional_workflows":extra,"setup_us":setup_us,
        "requests":rows.len(),"overloads":overloads,"resyncs":resyncs,"timeouts":timeouts,
        "repetitions":REPETITIONS,"large_rows":COUNT,"bytes_per_result":LARGE,"cells":results}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::delivery::Row;

    #[test]
    fn only_a_complete_unique_measurement_can_support_a_comparison() -> EvidenceResult {
        let request = |id, operation| Request {
            id,
            operation,
            sent_us: 0,
            received_us: 9,
        };
        let row = |id, operation: &str, artifact_bytes| Row {
            id,
            operation: operation.into(),
            valid: true,
            enqueued_us: 2,
            dequeued_us: 3,
            completed_us: 5,
            response_us: 8,
            tasks: 1,
            task_bytes: 32,
            artifacts: 1,
            artifact_bytes,
            status: 200,
        };
        let mut trial = Trial {
            pages: vec![request(1, "search")],
            search: Search::Nonmatch,
            direct: request(2, "workflow"),
            active_observer: false,
            stop: None,
            ready: None,
            repetition: 0,
        };
        let mut used = BTreeSet::new();
        let mut rows = BTreeMap::from([(1, row(1, "search", 0)), (2, row(2, "workflow", 0))]);
        assert!(
            Samples::default()
                .observe(&trial, &rows, &mut BTreeSet::new())
                .is_err()
        );
        rows.insert(1, row(1, "search", u64::try_from(COUNT * LARGE)?));
        let mut cell = Samples::default();
        cell.observe(&trial, &rows, &mut used)?;
        assert!(cell.observe(&trial, &rows, &mut BTreeSet::new()).is_err());
        assert!(cell.report(Search::Nonmatch, false, false).is_err());
        assert!(
            Samples::default()
                .observe(&trial, &rows, &mut used)
                .is_err()
        );
        trial.direct.sent_us = 10;
        assert!(sample(&trial.direct, &rows, &mut BTreeSet::new()).is_err());
        rows.remove(&1);
        assert!(sample(&request(1, "search"), &rows, &mut BTreeSet::new()).is_err());
        Ok(())
    }
}
