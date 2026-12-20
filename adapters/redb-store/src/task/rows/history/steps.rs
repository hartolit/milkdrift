//! A model call shares its parent's reservation. Both stay in the compact
//! row, so compare them here even when a write changes no separate facts.
use super::{PersistenceError, Records, Row, Value, bounds};

fn account(row: &Row) -> Option<&Value> {
    row.document
        .pointer("/frozen/steps")
        .filter(|value| !value.is_null())
}

// Runtime checks which calls the reservation permits. Storage only needs
// the original reservation and the exact sequence of accepted values.
fn parts(value: &Value) -> Result<(&Value, &[Value]), PersistenceError> {
    if let Some(fields) = value.as_object()
        && fields.len() == 2
        && let Some(reservation) = fields.get("reservation").filter(|item| item.is_object())
        && let Some(entries) = fields.get("entries").and_then(Value::as_array)
    {
        return Ok((reservation, entries));
    }
    Err(bounds("invalid task step account"))
}

pub(super) fn check(
    prior: Option<&Row>,
    next: &Row,
    old: &Records,
    records: &Records,
) -> Result<(), PersistenceError> {
    let before = prior.and_then(account);
    let after = account(next);
    if before == after {
        return Ok(());
    }
    let after = after.ok_or_else(|| bounds("an accepted step account cannot be removed"))?;
    // Older entered starts can lack an account. Their missing evidence
    // cannot be supplied by a later edit or by returning from a pause.
    if !records.contains_key("e") || old.contains_key("e") != before.is_some() {
        return Err(bounds("step reservation must accompany final task entry"));
    }
    if old.contains_key("t")
        || prior.is_some_and(|row| {
            let state = row.document.get("state").and_then(Value::as_str);
            row.document
                .get("ended_at")
                .is_some_and(|end| !end.is_null())
                || row.document.get("stop_requested").and_then(Value::as_bool) == Some(true)
                || state == Some("uncertain")
                || before.is_some() && state != Some("running")
        })
    {
        return Err(bounds("task cannot accept further steps"));
    }
    let (reservation, entries) = parts(after)?;
    if let Some(previous) = before {
        let (accepted, prefix) = parts(previous)?;
        if reservation != accepted || !entries.starts_with(prefix) {
            return Err(bounds(
                "an accepted step reservation or entry cannot change",
            ));
        }
    }
    Ok(())
}
