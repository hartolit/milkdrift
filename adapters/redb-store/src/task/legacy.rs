//! Offline historical checks. Read each prior row under its original size
//! limit and verify the corresponding counters without collecting history.
use super::{Accounting, add, read_receipt};
use crate::{
    error, json,
    schema::{TASK_ACCOUNTING, TASK_RECEIPTS, TASK_WORKFLOWS},
};
use milkdrift_persistence::{LegacyWorkflowSnapshot, PersistenceError};
use redb::ReadableTable;

pub(crate) fn inspect(read: &redb::ReadTransaction) -> Result<(u64, u64), PersistenceError> {
    let accounts = read.open_table(TASK_ACCOUNTING).map_err(error::redb)?;
    let global = accounts
        .get("global")
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("missing legacy task accounting"))?;
    let account: Accounting = json::decode(global.value(), "task accounting")?;
    let workflows = read.open_table(TASK_WORKFLOWS).map_err(error::redb)?;
    let mut count = 0;
    let mut history = 0;
    let mut remaining = 0;
    let mut stops = 0;
    for row in workflows.iter().map_err(error::redb)? {
        let (key, value) = row.map_err(error::redb)?;
        let saved: LegacyWorkflowSnapshot = json::decode(value.value(), "task workflow")?;
        super::conversion::require_manual(&saved.document)?;
        if saved
            .document
            .get("tasks")
            .and_then(serde_json::Value::as_object)
            .is_some_and(|tasks| {
                tasks
                    .values()
                    .any(|task| task.pointer("/frozen/peer").is_some())
            })
        {
            return Err(error::corruption("unexpected historical peer evidence"));
        }
        if saved.workflow.as_str() != key.value() {
            return Err(error::corruption("legacy task workflow identity mismatch"));
        }
        count = add(count, 1)?;
        history = add(history, value.value().len() as u64)?;
        remaining = add(remaining, saved.reserved_bytes)?;
        stops = add(stops, u64::from(saved.reserved_receipts))?;
    }
    if account.active.is_some()
        || account.input_count != 0
        || history != account.history_bytes
        || remaining != account.reserved_bytes
        || stops != account.reserved_receipts
    {
        return Err(error::corruption(
            "legacy workflow rows differ from retained accounting",
        ));
    }
    let receipts = read.open_table(TASK_RECEIPTS).map_err(error::redb)?;
    let mut accepted = 0;
    let mut replay_bytes = 0;
    for row in receipts.iter().map_err(error::redb)? {
        let (key, value) = row.map_err(error::redb)?;
        let receipt = read_receipt(key.value(), value.value())?;
        if workflows
            .get(receipt.workflow.as_str())
            .map_err(error::redb)?
            .is_none()
        {
            return Err(error::corruption("legacy receipt lost its workflow"));
        }
        accepted = add(accepted, 1)?;
        replay_bytes = add(replay_bytes, value.value().len() as u64)?;
    }
    if accepted != account.receipt_entries || replay_bytes != account.receipt_bytes {
        return Err(error::corruption(
            "legacy receipts differ from retained accounting",
        ));
    }
    Ok((count, accepted))
}

#[cfg(test)]
mod tests {
    mod resume;

    use super::*;
    use crate::{
        RedbStore, RedbStoreConfig,
        fault::{FaultInjector, FaultPoint},
        offline::LegacyCopy,
        schema,
        task::conversion::tests::{current_document, limits},
    };
    use milkdrift_blueprint::{TaskId, WorkflowId};
    use milkdrift_capability::{InvocationId, ResolvedCapabilitySnapshotDocument};
    use milkdrift_persistence::{
        StorageFailureClass, TimestampMillis, WorkflowCommandAcceptance, WorkflowCommandReceipt,
        WorkflowImport, WorkflowManagedExecution, WorkflowReader, WorkflowSnapshot,
    };
    use std::path::Path;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    struct Interrupt(FaultPoint);
    impl FaultInjector for Interrupt {
        fn check(&self, point: FaultPoint) -> Result<(), PersistenceError> {
            if point == self.0 {
                return Err(error::corruption("injected conversion interruption"));
            }
            Ok(())
        }
    }

    fn project(mut old: LegacyWorkflowSnapshot) -> Result<WorkflowImport, PersistenceError> {
        let fields = old
            .document
            .as_object_mut()
            .ok_or_else(|| error::corruption("missing fixture document"))?;
        Ok(WorkflowImport {
            inputs: serde_json::from_value(
                fields
                    .remove("inputs")
                    .ok_or_else(|| error::corruption("missing legacy input map"))?,
            )?,
            task_rows: serde_json::from_value(
                fields
                    .remove("tasks")
                    .ok_or_else(|| error::corruption("missing legacy task map"))?,
            )?,
            snapshot: WorkflowSnapshot {
                load: None,
                work_index: Some(serde_json::json!({"ready":["one-task"]})),
                input_heads: Default::default(),
                workflow: old.workflow,
                generation: old.generation,
                title: old.title,
                description: old.description,
                owner_actor: old.owner_actor,
                updated_at: old.updated_at,
                document: current_document()?,
                entered_invocations: old.entered_invocations,
                managed_executions: old.managed_executions,
                reserved_bytes: old.reserved_bytes,
                reserved_receipts: old.reserved_receipts,
                activity: milkdrift_persistence::WorkflowActivity {
                    task_count: 1,
                    ..Default::default()
                },
                task_bytes: 0,
                unentered_output_bytes: 0,
                open_outputs: std::collections::BTreeMap::from([(
                    InvocationId::new("one-entry")
                        .map_err(|_| error::corruption("invalid test entry"))?,
                    32,
                )]),
            },
        })
    }

    fn reject_addressed(
        _: WorkflowSnapshot,
        _: std::collections::BTreeMap<TaskId, serde_json::Value>,
    ) -> Result<WorkflowImport, PersistenceError> {
        Err(error::corruption("unexpected addressed workflow"))
    }

    fn index(
        reader: &dyn WorkflowReader,
        snapshot: WorkflowSnapshot,
        physical: u32,
    ) -> Result<milkdrift_persistence::WorkflowIndexUpgrade, PersistenceError> {
        assert_eq!(physical, 20);
        let page = reader.workflow_tasks(&snapshot.workflow, snapshot.generation, None, 1)?;
        let task = page
            .items
            .first()
            .ok_or_else(|| error::corruption("missing staged task"))?;
        Ok(crate::task::conversion::tests::projected(
            &snapshot,
            Some(serde_json::json!({"ready":[task.0]})),
        ))
    }

    fn seed(root: &Path) -> TestResult<(LegacyWorkflowSnapshot, WorkflowCommandReceipt)> {
        drop(RedbStore::open(root)?);
        let db = redb::Database::open(root.join(crate::store::DATABASE_FILENAME))?;
        let write = db.begin_write()?;
        for table in schema::offline_additions(20) {
            assert!(write.delete_table(table)?);
        }
        assert!(write.delete_table(schema::TASK_HEADERS)?);
        assert!(write.delete_table(schema::TASK_PROOFS)?);
        assert!(write.delete_table(schema::TASK_ROWS)?);
        assert!(write.delete_table(schema::TASK_INPUTS)?);
        assert!(write.delete_table(schema::TASK_FACTS)?);
        assert!(write.delete_table(schema::TASK_SETTLEMENTS)?);
        assert!(write.delete_table(schema::TASK_WAKES)?);
        assert!(write.delete_table(schema::TASK_CLOSED_LINEAGES)?);
        assert!(write.delete_table(schema::TASK_STORAGE_APPROVALS)?);
        assert!(write.delete_table(schema::TASK_EXPIRED)?);
        assert!(write.delete_table(schema::TASK_RETENTION)?);
        assert!(write.delete_table(schema::TASK_EXPIRY_QUEUE)?);
        assert!(write.delete_table(schema::TASK_DECISIONS)?);
        assert!(write.delete_table(schema::TASK_REFERENCES)?);
        assert!(write.delete_table(schema::TASK_INPUT_PINS)?);
        assert!(write.delete_table(schema::TASK_ADMISSIONS)?);
        write
            .open_table(schema::METADATA)?
            .insert(schema::SCHEMA_VERSION_KEY, 20)?;
        write
            .open_table(schema::METADATA)?
            .insert(schema::INTERNAL_DOCUMENT_FORMAT_VERSION_KEY, 22)?;
        write
            .open_table(schema::METADATA)?
            .remove(schema::ACTIVE_WORKFLOW_CHECK_KEY)?;
        let workflow = WorkflowId::new("one")?;
        let snapshot = LegacyWorkflowSnapshot {
            workflow: workflow.clone(),
            generation: 7,
            title: "prior".into(),
            description: String::new(),
            owner_actor: "actor".into(),
            updated_at: TimestampMillis::new(1),
            document: serde_json::json!({
                "schema_version": 4,
                "limits": limits(),
                "spending_currency": null,
                "tasks": {"one-task": {
                    "id":"one-task", "version":1,"definition":{},"previous_definitions":[],
                    "state":"running","ended_at":null,"result":null,
                    "frozen":{
                        "accepted_generation":1,"definition":{},"inputs":{},"reports":[],
                        "entered":true,"dispatch":{"run":"one","node":"one-task","attempt":"one-start",
                            "entry_authorization":{}, "request":{"invocation":"one-entry"}}
                    }
                }},
                "inputs": {
                    "summary": {"kind":"text","text":"current value"},
                    "appendix": {"kind":"absent"}
                }
            }),
            entered_invocations: vec![InvocationId::new("one-entry")?],
            managed_executions: vec![],
            artifact_capacity: 32,
            reserved_bytes: 0,
            reserved_receipts: 0,
        };
        let row = json::encode(&snapshot, "task workflow")?;
        write
            .open_table(TASK_WORKFLOWS)?
            .insert("one", row.as_slice())?;
        let receipt = WorkflowCommandReceipt {
            workflow,
            generation: 1,
            acceptance: WorkflowCommandAcceptance {
                actor: "actor".into(),
                key: "create".into(),
                reserved_action: None,
                canonical_request: b"{}".to_vec(),
                result: serde_json::json!({"saved":true}),
            },
        };
        let replay = json::encode(&receipt, "task receipt")?;
        write
            .open_table(TASK_RECEIPTS)?
            .insert("5:actorcreate", replay.as_slice())?;
        let totals = Accounting {
            history_bytes: row.len() as u64,
            artifact_reserved_bytes: snapshot.artifact_capacity,
            receipt_bytes: replay.len() as u64,
            receipt_entries: 1,
            ..Accounting::default()
        };
        let bytes = json::encode(&totals, "task accounting")?;
        write
            .open_table(TASK_ACCOUNTING)?
            .insert("global", bytes.as_slice())?;
        write.commit()?;
        Ok((snapshot, receipt))
    }

    fn before_daemon_metadata(path: &Path) -> TestResult {
        let db = redb::Database::open(path)?;
        let write = db.begin_write()?;
        assert!(write.delete_table(schema::DAEMON_METADATA)?);
        assert!(write.delete_table(schema::DAEMON_RENAME_RECEIPTS)?);
        write
            .open_table(schema::METADATA)?
            .insert(schema::SCHEMA_VERSION_KEY, 19)?;
        write.commit()?;
        Ok(())
    }

    #[test]
    fn physical_19_adopts_daemon_metadata_before_indexing_the_copied_workflow() -> TestResult {
        let root = tempfile::tempdir()?;
        let scratch = crate::offline::private_test_directory()?;
        let (source, receipt) = seed(root.path())?;
        let path = root.path().join(crate::store::DATABASE_FILENAME);
        before_daemon_metadata(&path)?;
        let before = std::fs::read(&path)?;
        let (_, workflows, receipts) = LegacyCopy::inspect_tasks(
            &RedbStoreConfig::new(root.path()),
            scratch.path(),
            project,
            reject_addressed,
            index,
            |reader, snapshot| {
                assert_eq!(snapshot.generation, source.generation);
                assert_eq!(
                    snapshot.work_index,
                    Some(serde_json::json!({"ready":["one-task"]}))
                );
                assert_eq!(
                    reader.workflow_receipt("actor", "create")?.as_ref(),
                    Some(&receipt)
                );
                Ok(())
            },
        )?;
        assert_eq!((workflows, receipts), (1, 1));
        assert_eq!(std::fs::read(&path)?, before);
        Ok(())
    }

    #[test]
    fn legacy_reader_checks_envelope_and_counts_and_preserves_a_rejected_source() -> TestResult {
        let root = tempfile::tempdir()?;
        let scratch = crate::offline::private_test_directory()?;
        let db_path = root.path().join(crate::store::DATABASE_FILENAME);
        let (snapshot, receipt) = seed(root.path())?;
        let before = std::fs::read(&db_path)?;
        let mut verified = Vec::new();
        let mut check = |reader: &dyn WorkflowReader, row: WorkflowSnapshot| {
            assert_eq!(row.generation, snapshot.generation);
            assert_eq!(row.document, current_document()?);
            assert_eq!(
                row.work_index,
                Some(serde_json::json!({"ready":["one-task"]}))
            );
            assert_eq!(row.entered_invocations, snapshot.entered_invocations);
            let tasks = reader.workflow_tasks(&row.workflow, row.generation, None, 1)?;
            assert_eq!(tasks.items.len(), 1);
            assert_eq!(
                tasks.items.first().map(|(id, _)| id.as_str()),
                Some("one-task")
            );
            assert!(tasks.next.is_none());
            assert_eq!(
                Some(&serde_json::to_value(
                    reader.workflow_inputs(&row.workflow, row.generation)?
                )?),
                snapshot.document.get("inputs")
            );
            assert_eq!(
                reader.workflow_receipt("actor", "create")?.as_ref(),
                Some(&receipt)
            );
            verified.push(row.workflow);
            Ok(())
        };
        for point in [
            FaultPoint::BeforeTaskProjectionCommit,
            FaultPoint::AfterTaskProjectionCommit,
            FaultPoint::BeforeTaskFormatCommit,
            FaultPoint::AfterTaskFormatCommit,
        ] {
            let mut config = RedbStoreConfig::new(root.path());
            config.faults = std::sync::Arc::new(Interrupt(point));
            let result = LegacyCopy::inspect_tasks(
                &config,
                scratch.path(),
                project,
                reject_addressed,
                index,
                &mut check,
            );
            assert!(
                matches!(result, Err(PersistenceError::Storage { class: StorageFailureClass::Corruption, message })
                if message == "injected conversion interruption")
            );
            assert_eq!(std::fs::read(&db_path)?, before);
            assert_eq!(std::fs::read_dir(scratch.path())?.count(), 0);
        }
        let mut config = RedbStoreConfig::new(root.path());
        config.workflow_limits.history_bytes = 1;
        assert!(matches!(
            LegacyCopy::inspect_tasks(
                &config,
                scratch.path(),
                project,
                reject_addressed,
                index,
                &mut check
            ),
            Err(PersistenceError::Bounds { .. })
        ));
        let (digest, workflows, receipts) = LegacyCopy::inspect_tasks(
            &RedbStoreConfig::new(root.path()),
            scratch.path(),
            |actual| {
                assert_eq!(actual, snapshot);
                project(actual)
            },
            reject_addressed,
            index,
            &mut check,
        )?;
        assert_eq!((workflows, receipts), (1, 1));
        assert_eq!(digest, blake3::hash(&before).to_hex().as_str());
        assert!(
            LegacyCopy::inspect_tasks(
                &RedbStoreConfig::new(root.path()),
                scratch.path(),
                |_| Err(error::corruption("invalid runtime evidence")),
                reject_addressed,
                index,
                &mut check,
            )
            .is_err()
        );
        assert_eq!(std::fs::read(&db_path)?, before);
        let db = redb::Database::open(&db_path)?;
        let write = db.begin_write()?;
        write.open_table(TASK_RECEIPTS)?.remove("5:actorcreate")?;
        write.commit()?;
        drop(db);
        let damaged = std::fs::read(&db_path)?;
        assert!(
            LegacyCopy::inspect_tasks(
                &RedbStoreConfig::new(root.path()),
                scratch.path(),
                project,
                reject_addressed,
                index,
                &mut check,
            )
            .is_err()
        );
        assert_eq!(damaged, std::fs::read(&db_path)?);
        assert_eq!(verified, [snapshot.workflow]);
        assert_eq!(std::fs::read_dir(scratch.path())?.count(), 0);
        Ok(())
    }

    #[test]
    fn inline_projection_preserves_accepted_metadata_proofs_and_task_identities() -> TestResult {
        let root = tempfile::tempdir()?;
        let scratch = crate::offline::private_test_directory()?;
        let (source, _) = seed(root.path())?;
        let path = root.path().join(crate::store::DATABASE_FILENAME);
        let before = std::fs::read(&path)?;
        let config = RedbStoreConfig::new(root.path());
        // Even a verifier that accepts the rewritten destination cannot authorize
        // changes to evidence the storage owner can compare with the source.
        let inspect = |change: &dyn Fn(&mut WorkflowImport)| {
            LegacyCopy::inspect_tasks(
                &config,
                scratch.path(),
                |old| {
                    let mut projected = project(old)?;
                    change(&mut projected);
                    Ok(projected)
                },
                reject_addressed,
                index,
                |_, _| Ok(()),
            )
        };
        let (_, workflows, receipts) = inspect(&|_| {})?;
        assert_eq!((workflows, receipts), (1, 1));
        let refuse = |expected: &str, change: &dyn Fn(&mut WorkflowImport)| {
            let result = inspect(change);
            assert!(
                matches!(
                    &result,
                    Err(PersistenceError::Storage {
                        class: StorageFailureClass::Corruption,
                        message
                    }) if message == expected
                ),
                "{result:?}"
            );
        };
        let workflow = "conversion changed original workflow evidence";
        let replacement = WorkflowId::new("other")?;
        refuse(workflow, &|p| p.snapshot.workflow = replacement.clone());
        refuse(workflow, &|p| p.snapshot.title = "changed".into());
        refuse(workflow, &|p| p.snapshot.description = "changed".into());
        refuse(workflow, &|p| p.snapshot.owner_actor = "another".into());
        refuse(workflow, &|p| {
            p.snapshot.updated_at = TimestampMillis::new(2)
        });
        refuse(workflow, &|p| p.snapshot.generation = 8);
        refuse(workflow, &|p| p.snapshot.reserved_receipts = 1);
        refuse(workflow, &|p| p.snapshot.activity.assess = true);
        refuse(workflow, &|p| p.snapshot.activity.expired_tasks = 1);
        refuse("converted account differs from the accepted limits", &|p| {
            if let Some(fields) = p.snapshot.document.as_object_mut() {
                fields.remove("account");
            }
        });
        refuse("projected work index differs from staged rows", &|p| {
            p.snapshot.work_index = Some(serde_json::json!({"ready":["other"]}));
        });
        refuse(workflow, &|p| p.snapshot.entered_invocations.clear());
        let selection = ResolvedCapabilitySnapshotDocument::from_json(include_bytes!(
            "../../../../crates/capability/tests/fixtures/resolved-capability-snapshot-v3.json"
        ))?;
        let managed = WorkflowManagedExecution {
            task: TaskId::new("one-task")?,
            invocation: InvocationId::new("one-entry")?,
            accepted_generation: source.generation,
            selection: selection.body().clone(),
            entered: true,
            settled: true,
        };
        refuse(workflow, &|p| {
            p.snapshot.managed_executions.push(managed.clone())
        });
        refuse("conversion changed or duplicated observed inputs", &|p| {
            p.inputs.remove("summary");
        });
        let task = "conversion changed or duplicated legacy task identities";
        let other = TaskId::new("another")?;
        refuse(task, &|p| {
            p.task_rows.clear();
            p.snapshot.activity.task_count = 0;
        });
        refuse(task, &|p| {
            p.task_rows
                .insert(other.clone(), serde_json::json!({"id":"another"}));
            p.snapshot.activity.task_count = 2;
        });
        refuse(task, &|p| {
            p.task_rows.clear();
            p.task_rows
                .insert(other.clone(), serde_json::json!({"id":"another"}));
        });
        refuse(task, &|p| {
            if let Some(fields) = p.snapshot.document.as_object_mut() {
                fields.insert("tasks".into(), serde_json::json!(p.task_rows));
            }
        });
        assert_eq!(std::fs::read(&path)?, before);
        assert_eq!(std::fs::read_dir(scratch.path())?.count(), 0);
        Ok(())
    }

    #[test]
    fn inline_copy_rejects_a_same_size_receipt_from_a_future_generation() -> TestResult {
        let root = tempfile::tempdir()?;
        let scratch = crate::offline::private_test_directory()?;
        let (source, mut receipt) = seed(root.path())?;
        let path = root.path().join(crate::store::DATABASE_FILENAME);
        let db = redb::Database::open(&path)?;
        let write = db.begin_write()?;
        receipt.generation = source
            .generation
            .checked_add(1)
            .ok_or("generation exhausted")?;
        let future = json::encode(&receipt, "task receipt")?;
        {
            let mut receipts = write.open_table(TASK_RECEIPTS)?;
            let prior = receipts
                .insert("5:actorcreate", future.as_slice())?
                .ok_or("missing fixture receipt")?;
            assert_eq!(future.len(), prior.value().len());
        }
        write.commit()?;
        drop(db);
        let before = std::fs::read(&path)?;
        let result = LegacyCopy::inspect_tasks(
            &RedbStoreConfig::new(root.path()),
            scratch.path(),
            project,
            reject_addressed,
            index,
            |_, _| Ok(()),
        );
        assert!(matches!(
            result,
            Err(PersistenceError::Storage {
                class: StorageFailureClass::Corruption,
                ..
            })
        ));
        assert_eq!(std::fs::read(&path)?, before);
        assert_eq!(std::fs::read_dir(scratch.path())?.count(), 0);
        Ok(())
    }
}
