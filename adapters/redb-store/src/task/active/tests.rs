//! A receipt-free wait can occupy a slot without changing any input,
//! receipt, producer or task counts. A rolled-back balance must still fail
//! before another workflow can use that slot.
use crate::{
    RedbStore,
    offline::{OfflineStore, private_test_directory},
    schema::TASK_ACCOUNTING,
    store::DATABASE_FILENAME,
};
use milkdrift_blueprint::WorkflowId;
use milkdrift_persistence::{
    PersistenceError, StorageFailureClass, TimestampMillis, WorkflowActivity, WorkflowCommit,
    WorkflowLoad, WorkflowSnapshot, WorkflowStore,
};
use serde_json::json;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn waiting(id: &str) -> TestResult<WorkflowCommit> {
    Ok(WorkflowCommit {
        project_id: None,
        project_guard: None,
        method_activation: None,
        released_pins: Default::default(),
        lineage_changes: Default::default(),
        expected_generation: None,
        command: None,
        input_bindings: vec![],
        task_rows: Default::default(),
        snapshot: WorkflowSnapshot {
            workflow: WorkflowId::new(id)?,
            generation: 1,
            title: "Waiting for a decision".into(),
            description: String::new(),
            owner_actor: "owner".into(),
            updated_at: TimestampMillis::new(1),
            document: json!({"schema_version":7}),
            activity: WorkflowActivity {
                wait_question: Some("Proceed?".into()),
                ..Default::default()
            },
            load: Some(WorkflowLoad {
                rows: 1,
                bytes: 42,
                ..Default::default()
            }),
            work_index: Some(json!([{"live":{}}])),
            input_heads: Default::default(),
            entered_invocations: vec![],
            managed_executions: vec![],
            task_bytes: 0,
            reserved_bytes: 0,
            reserved_receipts: 0,
            unentered_output_bytes: 0,
            open_outputs: Default::default(),
        },
    })
}

fn balance(store: &RedbStore) -> TestResult<Vec<u8>> {
    Ok(store
        .database()
        .begin_read()?
        .open_table(TASK_ACCOUNTING)?
        .get("global")?
        .ok_or("missing account")?
        .value()
        .to_vec())
}

#[test]
fn corrupt_bytes_and_a_valid_older_account_both_block_unrelated_growth_and_open() -> TestResult {
    for rollback in [false, true] {
        let root = private_test_directory()?;
        let scratch = private_test_directory()?;
        let store = RedbStore::open(root.path())?;
        let empty = balance(&store)?;
        store.commit_workflow(waiting("first")?)?;
        assert_eq!(store.workflow_storage_usage()?.active.rows, 1);
        let replacement = if rollback {
            empty
        } else {
            String::from_utf8(balance(&store)?)?
                .replace("\"rows\":1", "\"rows\":0")
                .into_bytes()
        };
        let write = store.database().begin_write()?;
        write
            .open_table(TASK_ACCOUNTING)?
            .insert("global", replacement.as_slice())?;
        write.commit()?;
        let next = waiting("second")?;
        let id = next.snapshot.workflow.clone();
        let error = store.commit_workflow(next);
        if rollback {
            assert!(matches!(error, Err(PersistenceError::Storage {
                class: StorageFailureClass::Corruption, message
            }) if message.contains("active workflow accounting")));
        } else {
            assert!(
                matches!(error, Err(PersistenceError::Corruption(message)) if message.contains("checksum"))
            );
        }
        assert!(store.workflow(&id)?.is_none());
        assert!(store.workflow_storage_usage().is_err());
        drop(store);
        let file = root.path().join(DATABASE_FILENAME);
        let prior = std::fs::read(&file)?;
        assert!(RedbStore::open(root.path()).is_err());
        assert!(OfflineStore::open(root.path(), scratch.path()).is_err());
        assert_eq!(std::fs::read(&file)?, prior);
    }
    Ok(())
}
