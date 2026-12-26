//! A task version addresses the current definition and all its predecessors.
//! The frozen copy reuses that same version. Only the entry authorization in
//! the dispatch can change when a prepared invocation crosses final entry.
#![deny(clippy::arithmetic_side_effects)]

use crate::error;
use milkdrift_persistence::PersistenceError;
use serde_json::{Map, Value};

pub(super) const MAX_DEFINITIONS: usize = 129;
const DIRECTION: &str = "accepted_direction";
const MAX_REPORTS: usize = 256;
// A started task can retain both authorizations, its frozen start and a result.
pub(super) const MAX_FACTS: usize = MAX_DEFINITIONS + MAX_REPORTS + 4;
const START_FIELDS: [&str; 3] = ["accepted_generation", "inputs", "dispatch"];

type Fields = Map<String, Value>;
type Fact = (String, Value);

fn version(task: &Fields) -> Result<Option<usize>, &'static str> {
    // Opaque storage documents have no definition history to address.
    if !task.contains_key("version")
        && !task.contains_key("definition")
        && !task.contains_key("previous_definitions")
    {
        return Ok(None);
    }
    if task
        .get("id")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        return Err("task row lacks an identity");
    }
    task.get("version")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|n| (1..=MAX_DEFINITIONS).contains(n))
        .map(Some)
        .ok_or("invalid task definition version")
}

fn entered(frozen: &Fields) -> Result<bool, &'static str> {
    frozen
        .get("entered")
        .and_then(Value::as_bool)
        .ok_or("missing task entry flag")
}

fn dispatch(start: &mut Fields) -> Result<&mut Fields, &'static str> {
    start
        .get_mut("dispatch")
        .and_then(Value::as_object_mut)
        .ok_or("missing task dispatch")
}

fn check_start(start: &Fields, reports: &[Value]) -> Result<(), &'static str> {
    // The marker is part of the accepted start. A later observation may
    // neither turn ordinary output into a review nor remove its origin.
    let fields = match start.get("assessment") {
        None => START_FIELDS.len(),
        Some(Value::Bool(true)) => START_FIELDS.len().checked_add(1).ok_or("start too large")?,
        _ => return Err("invalid assessment marker"),
    };
    if start.len() != fields
        || start
            .get("accepted_generation")
            .and_then(Value::as_u64)
            .is_none_or(|n| n == 0)
        || !start.get("inputs").is_some_and(Value::is_object)
    {
        return Err("invalid frozen task start");
    }
    let invocation = start
        .get("dispatch")
        .and_then(|value| value.pointer("/request/invocation"))
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or("missing task invocation")?;
    if reports.len() > MAX_REPORTS {
        return Err("too many task reports");
    }
    for (sequence, report) in (1u64..).zip(reports) {
        if report.get("sequence").and_then(Value::as_u64) != Some(sequence)
            || report.get("invocation").and_then(Value::as_str) != Some(invocation)
            || report
                .pointer("/kind/type")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
        {
            return Err("task report does not match its invocation and position");
        }
    }
    Ok(())
}

fn check_result(result: &Value) -> Result<(), &'static str> {
    if !result.get("terminal").is_some_and(Value::is_object)
        || !result.get("outputs").is_some_and(Value::is_object)
        || !result.get("recorded_at").is_some_and(Value::is_u64)
    {
        return Err("invalid task result");
    }
    Ok(())
}

pub(super) fn split(document: &mut Value) -> Result<Vec<(String, Value)>, PersistenceError> {
    separate(document).map_err(|reason| PersistenceError::InvalidDocument(reason.into()))
}

fn separate(document: &mut Value) -> Result<Vec<Fact>, &'static str> {
    let task = document.as_object_mut().ok_or("missing task document")?;
    let Some(version) = version(task)? else {
        return Ok(Vec::new());
    };
    let Some(Value::Array(previous)) = task.remove("previous_definitions") else {
        return Err("missing previous task definitions");
    };
    if previous.len().checked_add(1) != Some(version) || !previous.iter().all(Value::is_object) {
        return Err("task definition history differs from its version");
    }
    let definition = task
        .remove("definition")
        .filter(Value::is_object)
        .ok_or("missing task definition")?;
    let mut directions = match task.remove("directions") {
        Some(Value::Object(map)) if !map.is_empty() => map,
        None => Fields::new(),
        _ => return Err("invalid definition directions"),
    };
    let frozen = task.get_mut("frozen").ok_or("missing frozen task field")?;
    if !frozen.is_null() && frozen.get("definition") != Some(&definition) {
        return Err("frozen definition differs from the accepted task version");
    }
    // Keep permission in the same immutable fact as its definition.
    // Earlier unsteered definitions keep their exact encoding.
    let mut facts = Vec::new();
    let mut prior = None;
    for (index, mut value) in (1..=version).zip(previous.into_iter().chain([definition])) {
        if value.get(DIRECTION).is_some() {
            return Err("definition contains its own direction");
        }
        if let Some(direction) = directions.remove(&index.to_string()) {
            prior = Some(check_direction(&direction, prior)?);
            value
                .as_object_mut()
                .ok_or("invalid definition")?
                .insert(DIRECTION.into(), direction);
        } else if prior.is_some() {
            return Err("missing definition direction");
        }
        facts.push((format!("d{index:03}"), value));
    }
    if !directions.is_empty() {
        return Err("direction does not name an accepted definition");
    }
    if !frozen.is_null() {
        let frozen = frozen.as_object_mut().ok_or("invalid frozen task")?;
        frozen.remove("definition");
        let mut start = Fields::new();
        for field in START_FIELDS {
            start.insert(
                field.into(),
                frozen.remove(field).ok_or("incomplete frozen task start")?,
            );
        }
        if let Some(marker) = frozen.remove("assessment") {
            start.insert("assessment".into(), marker);
        }
        let authorization = dispatch(&mut start)?
            .remove("entry_authorization")
            .filter(Value::is_object)
            .ok_or("missing task entry authorization")?;
        let Some(Value::Array(reports)) = frozen.remove("reports") else {
            return Err("missing task reports");
        };
        check_start(&start, &reports)?;
        frozen.insert("reports".into(), reports.len().into());
        let key = if entered(frozen)? { "e" } else { "p" };
        facts.push((key.into(), authorization));
        facts.extend(
            (1..=reports.len())
                .zip(reports)
                .map(|(index, value)| (format!("r{index:03}"), value)),
        );
        facts.push(("s".into(), Value::Object(start)));
    }
    let result = task.get_mut("result").ok_or("missing task result field")?;
    let present = !result.is_null();
    if present {
        check_result(result)?;
        facts.push(("t".into(), result.take()));
    }
    *result = Value::Bool(present);
    Ok(facts)
}

fn check_direction(value: &Value, prior: Option<u64>) -> Result<u64, &'static str> {
    value
        .as_u64()
        .filter(|v| *v >= prior.unwrap_or(2))
        .ok_or("invalid definition direction")
}

pub(super) fn join(
    document: &mut Value,
    facts: Vec<(String, Value)>,
) -> Result<(), PersistenceError> {
    restore(document, facts.into_iter()).map_err(error::corruption)
}

// Consume in storage order. A gap, duplicate or unrecognized key cannot be
// hidden by sorting or collecting the rows into a map.
fn next(facts: &mut std::vec::IntoIter<Fact>, key: &str) -> Result<Value, &'static str> {
    facts
        .next()
        .filter(|(name, value)| name == key && value.is_object())
        .map(|(_, value)| value)
        .ok_or("missing, invalid or out-of-order task fact")
}

fn restore(document: &mut Value, mut facts: std::vec::IntoIter<Fact>) -> Result<(), &'static str> {
    let task = document.as_object_mut().ok_or("missing task document")?;
    let Some(version) = version(task)? else {
        return if facts.next().is_none() {
            Ok(())
        } else {
            Err("task facts without a version")
        };
    };
    if task.contains_key("definition")
        || task.contains_key("previous_definitions")
        || task.contains_key("directions")
    {
        return Err("task row duplicates a definition");
    }
    let mut previous = Vec::with_capacity(version);
    let mut directions = Fields::new();
    let mut prior = None;
    for index in 1..=version {
        let mut value = next(&mut facts, &format!("d{index:03}"))?;
        if let Some(direction) = value
            .as_object_mut()
            .ok_or("invalid definition")?
            .remove(DIRECTION)
        {
            prior = Some(check_direction(&direction, prior)?);
            directions.insert(index.to_string(), direction);
        } else if prior.is_some() {
            return Err("missing definition direction");
        }
        previous.push(value);
    }
    if !directions.is_empty() {
        task.insert("directions".into(), Value::Object(directions));
    }
    let definition = previous.pop().ok_or("missing definition")?;
    let frozen = task.get_mut("frozen").ok_or("missing frozen task field")?;
    if !frozen.is_null() {
        let frozen = frozen.as_object_mut().ok_or("invalid frozen task")?;
        if frozen.contains_key("definition")
            || frozen.contains_key("assessment")
            || START_FIELDS.iter().any(|key| frozen.contains_key(*key))
        {
            return Err("task row duplicates a frozen start");
        }
        let authorization = if entered(frozen)? {
            let entry = next(&mut facts, "e")?;
            // A converted invocation may already have entered when separate
            // authorization history began. Preserve any earlier decision on disk.
            if facts.as_slice().first().is_some_and(|(key, _)| key == "p") {
                next(&mut facts, "p")?;
            }
            entry
        } else {
            next(&mut facts, "p")?
        };
        let count = frozen
            .get("reports")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&n| n <= MAX_REPORTS)
            .ok_or("invalid task report count")?;
        let reports = (1..=count)
            .map(|index| next(&mut facts, &format!("r{index:03}")))
            .collect::<Result<Vec<_>, _>>()?;
        let Value::Object(mut start) = next(&mut facts, "s")? else {
            return Err("invalid frozen task start");
        };
        check_start(&start, &reports)?;
        if dispatch(&mut start)?
            .insert("entry_authorization".into(), authorization)
            .is_some()
        {
            return Err("frozen dispatch duplicates an entry authorization");
        }
        frozen.extend(start);
        frozen.insert("definition".into(), definition.clone());
        frozen.insert("reports".into(), Value::Array(reports));
    }
    task.insert("definition".into(), definition);
    task.insert("previous_definitions".into(), Value::Array(previous));
    let result = task.get_mut("result").ok_or("missing task result field")?;
    *result = if result.as_bool().ok_or("invalid task result flag")? {
        let value = next(&mut facts, "t")?;
        check_result(&value)?;
        value
    } else {
        Value::Null
    };
    if facts.next().is_some() {
        return Err("unexpected task fact");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{join, split};
    use serde_json::{Value, json};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn finished() -> Value {
        json!({
            "id": "test", "version": 2, "previous_definitions": [{"title":"first"}],
            "definition":{"title":"latest"}, "state":"completed",
            "frozen":{
                "definition":{"title":"latest"}, "accepted_generation":3,
                "inputs":{"data":{"kind":"json","value":null}},
                "dispatch":{"request":{"invocation":"call"}, "entry_authorization":{"decision":"entry"}},
                "entered":true, "execution_duration":{"accounted_at":100}, "steps":{"next":2},
                "reports":[
                    {"invocation":"call","sequence":1,"kind":{"type":"progress","message":"running"}},
                    {"invocation":"call","sequence":2,"kind":{"type":"terminal","terminal":{"status":"success"}}}
                ]
            },
            "result":{"terminal":{"status":"success"}, "outputs":{}, "recorded_at":100}
        })
    }

    #[test]
    fn direction_belongs_to_the_exact_immutable_definition_version() -> TestResult {
        let mut original = finished();
        original
            .as_object_mut()
            .ok_or("task")?
            .insert("directions".into(), json!({"2":3}));
        assert!(super::super::require_historical_start(&original).is_err());
        let mut row = original.clone();
        let facts = split(&mut row)?;
        assert!(row.get("directions").is_none());
        let proof = |name| {
            facts
                .iter()
                .find(|(key, _)| key == name)
                .and_then(|(_, value)| value.get("accepted_direction"))
        };
        assert!(proof("d001").is_none());
        assert_eq!(proof("d002"), Some(&json!(3)));
        assert!(proof("s").is_none());
        let mut forged = row.clone();
        forged
            .as_object_mut()
            .ok_or("live row")?
            .insert("directions".into(), json!({"2":4}));
        assert!(join(&mut forged, facts.clone()).is_err());
        join(&mut row, facts)?;
        assert_eq!(row, original);
        for invalid in [
            json!({"2":1}),
            json!({"3":4}),
            json!({"1":2}),
            json!({"1":4,"2":3}),
        ] {
            let mut row = original.clone();
            *row.get_mut("directions").ok_or("proof")? = invalid;
            assert!(split(&mut row).is_err());
        }
        Ok(())
    }

    #[test]
    fn only_a_positive_assessment_marker_can_accompany_the_immutable_start() -> TestResult {
        let mut original = finished();
        let frozen = original
            .get_mut("frozen")
            .and_then(Value::as_object_mut)
            .ok_or("frozen")?;
        frozen.insert("assessment".into(), true.into());
        let mut row = original.clone();
        let facts = split(&mut row)?;
        assert!(row.pointer("/frozen/assessment").is_none());
        assert!(
            facts
                .iter()
                .any(|(key, value)| key == "s"
                    && value.get("assessment") == Some(&Value::Bool(true)))
        );
        join(&mut row, facts)?;
        assert_eq!(row, original);
        for marker in [Value::Bool(false), Value::Null, json!("true")] {
            let mut bad = original.clone();
            *bad.pointer_mut("/frozen/assessment").ok_or("marker")? = marker;
            assert!(split(&mut bad).is_err());
        }
        Ok(())
    }

    #[test]
    fn final_entry_reuses_the_start_with_or_without_a_retained_preparation() -> TestResult {
        let mut row = finished();
        let mut facts = split(&mut row)?;
        assert_eq!(
            row,
            json!({
                "id":"test", "version":2, "state":"completed", "result":true,
                "frozen":{"entered":true, "execution_duration":{"accounted_at":100}, "steps":{"next":2}, "reports":2}
            })
        );
        assert!(
            facts
                .iter()
                .map(|(key, _)| key.as_str())
                .eq(["d001", "d002", "e", "r001", "r002", "s", "t"])
        );
        let mut converted = row.clone();
        join(&mut converted, facts.clone())?;
        assert_eq!(converted, finished());

        let mut prepared = finished();
        for (path, value) in [
            ("/state", json!("running")),
            (
                "/frozen/dispatch/entry_authorization/decision",
                json!("start"),
            ),
            ("/frozen/entered", json!(false)),
            ("/frozen/execution_duration", Value::Null),
            ("/frozen/reports", json!([])),
            ("/result", Value::Null),
        ] {
            *prepared.pointer_mut(path).ok_or("missing field")? = value;
        }
        let mut live = prepared.clone();
        let initial = split(&mut live)?;
        assert!(
            initial
                .iter()
                .map(|(key, _)| key.as_str())
                .eq(["d001", "d002", "p", "s"])
        );
        for fact in &initial {
            if fact.0 == "p" {
                facts.insert(3, fact.clone());
            } else {
                assert!(facts.contains(fact));
            }
        }
        join(&mut live, initial)?;
        assert_eq!(live, prepared);
        join(&mut row, facts)?;
        assert_eq!(row, finished());
        Ok(())
    }

    #[test]
    fn queued_and_opaque_rows_do_not_acquire_execution_evidence() -> TestResult {
        let original = json!({"id":"test", "version":1, "definition":{"title":"first"},
            "previous_definitions":[], "frozen":null, "result":null});
        let mut row = original.clone();
        let facts = split(&mut row)?;
        assert_eq!(facts, vec![("d001".into(), json!({"title":"first"}))]);
        assert_eq!(
            row,
            json!({"id":"test","version":1,"frozen":null,"result":false})
        );
        join(&mut row, facts.clone())?;
        assert_eq!(row, original);
        let opaque = json!({"id":"test","frozen":{"accepted_generation":1}});
        let mut row = opaque.clone();
        assert!(split(&mut row)?.is_empty());
        join(&mut row, Vec::new())?;
        assert_eq!(row, opaque);
        assert!(join(&mut row, facts).is_err());
        Ok(())
    }

    #[test]
    fn every_position_is_required_exactly_once_and_in_order() -> TestResult {
        let mut row = finished();
        let facts = split(&mut row)?;
        for (index, fact) in facts.iter().enumerate() {
            let mut missing = facts.clone();
            missing.remove(index);
            assert!(join(&mut row.clone(), missing).is_err());
            let mut duplicate = facts.clone();
            duplicate.insert(index, fact.clone());
            assert!(join(&mut row.clone(), duplicate).is_err());
            let mut invalid = facts.clone();
            invalid.get_mut(index).ok_or("missing fact")?.1 = Value::Null;
            assert!(join(&mut row.clone(), invalid).is_err());
        }
        let mut reversed = facts;
        reversed.reverse();
        assert!(join(&mut row, reversed).is_err());
        Ok(())
    }

    #[test]
    fn conflicting_or_incomplete_facts_cannot_be_hidden_by_reconstruction() -> TestResult {
        for path in [
            "/version",
            "/previous_definitions",
            "/definition",
            "/frozen/definition",
            "/frozen/inputs",
            "/frozen/accepted_generation",
            "/frozen/dispatch/entry_authorization",
            "/frozen/reports/0/invocation",
            "/frozen/reports/1/sequence",
            "/result/outputs",
        ] {
            let mut task = finished();
            *task.pointer_mut(path).ok_or("missing field")? = Value::Null;
            assert!(split(&mut task).is_err(), "{path}");
        }
        for field in [
            "version",
            "definition",
            "previous_definitions",
            "frozen",
            "result",
        ] {
            let mut task = finished();
            task.as_object_mut().ok_or("task")?.remove(field);
            assert!(split(&mut task).is_err(), "{field}");
        }
        let mut row = finished();
        let facts = split(&mut row)?;
        for (path, key) in [
            ("", "definition"),
            ("", "previous_definitions"),
            ("/frozen", "definition"),
            ("/frozen", "dispatch"),
            ("/frozen", "inputs"),
            ("/frozen", "accepted_generation"),
            ("/frozen", "assessment"),
        ] {
            let mut task = row.clone();
            task.pointer_mut(path)
                .and_then(Value::as_object_mut)
                .ok_or("missing object")?
                .insert(key.into(), Value::Null);
            assert!(join(&mut task, facts.clone()).is_err());
        }
        for (key, path, value) in [
            ("r001", "/invocation", json!("other")),
            ("r002", "/sequence", json!(1)),
            (
                "s",
                "/dispatch",
                json!({"request":{"invocation":"call"},"entry_authorization":{}}),
            ),
            ("t", "/recorded_at", json!("unknown")),
        ] {
            let mut broken = facts.clone();
            let (_, fact) = broken
                .iter_mut()
                .find(|(k, _)| k == key)
                .ok_or("missing fact")?;
            *fact.pointer_mut(path).ok_or("missing field")? = value;
            assert!(join(&mut row.clone(), broken).is_err(), "{path}");
        }
        Ok(())
    }

    #[test]
    fn definitions_and_reports_stop_at_the_last_addressable_position() -> TestResult {
        let mut task = finished();
        *task.get_mut("version").ok_or("version")? = 129.into();
        *task.get_mut("previous_definitions").ok_or("history")? =
            Value::Array((1..=128).map(|i| json!({"title":i.to_string()})).collect());
        let reports = task
            .pointer_mut("/frozen/reports")
            .and_then(Value::as_array_mut)
            .ok_or("reports")?;
        let mut terminal = reports.pop().ok_or("missing terminal")?;
        *terminal.get_mut("sequence").ok_or("sequence")? = 256.into();
        reports.extend((2..=255).map(|i| json!({"invocation":"call","sequence":i,"kind":{"type":"progress","message":"working"}})));
        reports.push(terminal);
        let mut row = task.clone();
        let facts = split(&mut row)?;
        assert!(facts.is_sorted_by(|left, right| left.0 < right.0));
        assert!(facts.iter().any(|(key, _)| key == "d129"));
        assert!(facts.iter().any(|(key, _)| key == "r256"));
        for path in ["/version", "/frozen/reports"] {
            let mut bad = row.clone();
            *bad.pointer_mut(path).ok_or("count")? = u64::MAX.into();
            assert!(join(&mut bad, facts.clone()).is_err());
        }
        join(&mut row, facts)?;
        assert_eq!(row, task);
        row.pointer_mut("/frozen/reports").and_then(Value::as_array_mut).ok_or("reports")?
            .push(json!({"invocation":"call","sequence":257,"kind":{"type":"progress","message":"extra"}}));
        assert!(split(&mut row).is_err());
        *task.get_mut("version").ok_or("version")? = 130.into();
        task.get_mut("previous_definitions")
            .and_then(Value::as_array_mut)
            .ok_or("history")?
            .push(json!({"title":"extra"}));
        assert!(split(&mut task).is_err());
        Ok(())
    }
}
