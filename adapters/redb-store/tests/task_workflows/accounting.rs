//! Inspect physical charges separately from the writer and resume each scan after one item.
use milkdrift_persistence::{IntegrityScanRequest, PageSize, StorageAdmin, WorkflowStorageUsage};
use milkdrift_redb_store::RedbStore;
use redb::{Database, ReadableTable, TableDefinition};
use std::path::Path;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
type Table = TableDefinition<'static, &'static str, &'static [u8]>;
pub(super) const ACTION_OWNERS: TableDefinition<'static, &'static str, &'static str> =
    TableDefinition::new("milkdrift.v1.tasks.action_owners");

pub(super) fn reference_bytes(read: &redb::ReadTransaction) -> TestResult<u64> {
    let mut total = 0;
    for row in read
        .open_table(Table::new("milkdrift.v2.tasks.expiry_queue"))?
        .iter()?
    {
        let (key, value) = row?;
        // The global length and rotation position are store metadata.
        if !matches!(key.value(), "g" | "gc") {
            total += (key.value().len() + value.value().len()) as u64;
        }
    }
    for name in [
        "milkdrift.v2.tasks.wakes",
        "milkdrift.v2.tasks.closed_lineages",
        "milkdrift.v2.tasks.expired",
        "milkdrift.v2.tasks.references",
        "milkdrift.v2.tasks.input_pins",
    ] {
        for row in read.open_table(Table::new(name))?.iter()? {
            let (key, value) = row?;
            total += (key.value().len() + value.value().len()) as u64;
        }
    }
    Ok(total)
}

pub(super) fn check_charges(root: &Path, usage: WorkflowStorageUsage) -> TestResult {
    let db = Database::open(root.join("milkdrift.redb"))?;
    let read = db.begin_read()?;
    let mut history = reference_bytes(&read)?;
    for name in [
        "milkdrift.v1.tasks.workflows",
        "milkdrift.v2.tasks.headers",
        "milkdrift.v2.tasks.settlements",
        "milkdrift.v2.tasks.rows",
        "milkdrift.v2.tasks.proofs",
        "milkdrift.v2.tasks.facts",
    ] {
        for row in read.open_table(Table::new(name))?.iter()? {
            history += row?.1.value().len() as u64;
        }
    }
    for table in [
        "milkdrift.v2.tasks.decisions",
        "milkdrift.v2.tasks.admissions",
        "milkdrift.v2.tasks.inputs",
    ] {
        for row in read.open_table(Table::new(table))?.iter()? {
            let (key, value) = row?;
            history += (key.value().len() + value.value().len()) as u64;
        }
    }
    assert_eq!(usage.history_bytes, history);
    let mut receipts = 0;
    for row in read
        .open_table(Table::new("milkdrift.v1.tasks.receipts"))?
        .iter()?
    {
        receipts += row?.1.value().len() as u64;
    }
    // Earlier action-to-actor rows keep their original receipt charge.
    for row in read.open_table(ACTION_OWNERS)?.iter()? {
        let (key, value) = row?;
        if key.value().starts_with("v2:") {
            receipts += (key.value().len() + value.value().len()) as u64;
        }
    }
    assert_eq!(usage.receipt_bytes, receipts);
    Ok(())
}

pub(super) fn failures(store: &RedbStore) -> TestResult<Vec<String>> {
    let mut cursor = None;
    let mut failures = Vec::new();
    for _ in 0..256 {
        let report = store.scan_integrity(IntegrityScanRequest {
            cursor,
            limit: PageSize::new(1)?,
            verify_artifact_content: false,
        })?;
        assert!(report.documents_checked <= 1);
        for failure in report.failures {
            failures.push(failure.component.as_str().to_owned());
        }
        cursor = report.next_cursor;
        if cursor.is_none() {
            return Ok(failures);
        }
    }
    Err("task integrity scan did not finish".into())
}
