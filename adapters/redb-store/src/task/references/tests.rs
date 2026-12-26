use super::{Delta, Table, Targets, links, update};
use crate::{RedbStore, schema::TASK_REFERENCES};
use milkdrift_blueprint::TaskId;
use redb::ReadableTable;
use serde_json::{Value, json};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const BASE: &str = "5:brief";
const INPUT: &str = "5:briefri5:notes";

fn with_table(test: impl FnOnce(&mut Table<'_>) -> TestResult) -> TestResult {
    let root = tempfile::tempdir()?;
    let store = RedbStore::open(root.path())?;
    let write = store.database().begin_write()?;
    {
        let mut table = write.open_table(TASK_REFERENCES)?;
        test(&mut table)?;
    }
    write.abort()?;
    Ok(())
}

fn physical(table: &Table<'_>) -> TestResult<u64> {
    let mut total = 0_u64;
    for row in table.iter()? {
        let (key, value) = row?;
        total = total
            .checked_add(key.value().len() as u64)
            .and_then(|n| n.checked_add(value.value().len() as u64))
            .ok_or("physical charge overflow")?;
    }
    Ok(total)
}

fn supplied() -> Value {
    json!({"definition":{"inputs":{"slot":{"kind":"supplied","name":"notes"}}}})
}

fn seed(table: &mut Table<'_>) -> TestResult<u64> {
    let mut delta = links::begin(table, BASE, None, 1)?;
    for id in ["middle", "first", "z"] {
        update(
            table,
            BASE,
            &TaskId::new(id)?,
            Targets::project(&supplied())?,
            &mut delta,
        )?;
    }
    let charged = delta.charge(0)?;
    assert_eq!(charged, physical(table)?);
    Ok(charged)
}

#[test]
fn isolated_gaps_and_damaged_consumers_cannot_shorten_a_page() -> TestResult {
    for id in ["first", "middle", "z"] {
        for missing in [true, false] {
            with_table(|table| {
                seed(table)?;
                let key = format!("{INPUT}{id}");
                if missing {
                    table.remove(key.as_str())?;
                } else {
                    table.insert(key.as_str(), [0u8; 32].as_slice())?;
                }
                assert!(links::page(table, BASE, INPUT, None, 3).is_err());
                if id == "z" {
                    assert!(links::page(table, BASE, INPUT, Some("middle"), 1).is_err());
                }
                assert!(
                    update(
                        table,
                        BASE,
                        &TaskId::new(id)?,
                        Targets::project(&supplied())?,
                        &mut Delta::default()
                    )
                    .is_err()
                );
                Ok(())
            })?;
        }
    }
    Ok(())
}

#[test]
fn empty_ranges_keep_their_generation_and_rewiring_has_no_extra_charge() -> TestResult {
    with_table(|table| {
        let mut history = seed(table)?;
        assert!(links::begin(table, BASE, Some(2), 3).is_err());
        let mut delta = links::begin(table, BASE, Some(1), 2)?;
        assert_eq!(delta.added, 0);
        assert_eq!(delta.removed, 0);
        for id in ["middle", "z", "first"] {
            let before = physical(table)?;
            update(
                table,
                BASE,
                &TaskId::new(id)?,
                Targets::default(),
                &mut delta,
            )?;
            let after = physical(table)?;
            assert_eq!(delta.added, 0);
            assert_eq!(before.checked_sub(after), Some(delta.removed));
            history = delta.charge(history)?;
            assert_eq!(history, after);
            delta = Delta::default();
        }
        assert!(links::page(table, BASE, INPUT, None, 1)?.is_empty());
        links::require(table, BASE, BASE, "00000000000000000002")?;
        assert_eq!(history, 59);
        assert!(links::begin(table, BASE, Some(1), 2).is_err());
        Ok(())
    })
}

#[test]
fn retained_inline_sources_have_separate_pins_and_fit_the_future_allowance() -> TestResult {
    with_table(|table| {
        let task = TaskId::new("x".repeat(128))?;
        let base = format!("128:{}", "w".repeat(128));
        let identity = "é".repeat(512);
        let inline = json!({"inputs":{"document":{"kind":"inline","value":{
            "kind":"artifact","reference":{"identity":identity, "digest":"b".repeat(64), "size_bytes":10}
        }}}});
        let mut delta = links::begin(table, &base, None, 1)?;
        update(
            table,
            &base,
            &task,
            Targets::project(&json!({"definition":inline}))?,
            &mut delta,
        )?;
        let history = delta.charge(0)?;
        assert_eq!(history, physical(table)?);
        assert!(history <= 2_048);
        let mut delta = links::begin(table, &base, Some(1), 2)?;
        update(
            table,
            &base,
            &task,
            Targets::project(&json!({"previous_definitions":[inline],"definition":{}}))?,
            &mut delta,
        )?;
        let digest = blake3::hash(identity.as_bytes());
        assert!(links::page(table, &base, &format!("{base}ra{digest}"), None, 1)?.is_empty());
        links::require(table, &base, &format!("{base}rh{digest}{task}"), "")?;
        assert_eq!(delta.charge(history)?, history);
        assert_eq!(history, physical(table)?);
        Ok(())
    })
}
