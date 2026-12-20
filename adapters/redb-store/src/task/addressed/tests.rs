use super::*;
use crate::{
    RedbStore,
    fault::FaultInjector,
    offline::{LegacyCopy, private_test_directory},
    schema::{INTERNAL_DOCUMENT_FORMAT_VERSION_KEY, METADATA, SCHEMA_VERSION_KEY, TASK_INPUTS},
};
use milkdrift_blueprint::WorkflowId;
use milkdrift_persistence::{
    StorageFailureClass, TimestampMillis, WorkflowCommandAcceptance, WorkflowCommit,
    WorkflowReader, WorkflowStore,
};
use std::{path::Path, sync::Arc};

type TestResult = Result<(), Box<dyn std::error::Error>>;

struct Interrupt(FaultPoint);

impl FaultInjector for Interrupt {
    fn check(&self, point: FaultPoint) -> Result<(), PersistenceError> {
        if point == self.0 {
            return Err(PersistenceError::Corruption(
                "injected conversion interruption".into(),
            ));
        }
        Ok(())
    }
}

fn insert_workflow(store: &RedbStore, index: u8) -> TestResult {
    let key = format!("waiting-{index:02}");
    let snapshot = WorkflowSnapshot {
        workflow: WorkflowId::new(key.clone())?,
        generation: 1,
        title: "Test input upgrade".into(),
        description: String::new(),
        owner_actor: "actor".into(),
        updated_at: TimestampMillis::new(1),
        document: serde_json::json!({"schema_version":5, "inputs":{
            "brief":{"kind":"text","text":"observed"}, "optional":{"kind":"absent"}
        }}),
        input_heads: BTreeMap::new(),
        activity: Default::default(),
        entered_invocations: vec![],
        managed_executions: vec![],
        task_bytes: 0,
        unentered_output_bytes: 0,
        open_outputs: BTreeMap::new(),
        reserved_bytes: 0,
        reserved_receipts: 0,
    };
    // This fixture uses the old envelope with embedded values. An empty index
    // and zero input count have exactly the physical 25 encoding.
    store.commit_workflow(WorkflowCommit {
        expected_generation: None,
        snapshot,
        task_rows: BTreeMap::new(),
        input_bindings: vec![],
        command: Some(WorkflowCommandAcceptance {
            actor: "actor".into(),
            key,
            reserved_action: None,
            canonical_request: b"{}".to_vec(),
            result: serde_json::json!({"saved":true}),
        }),
    })?;
    Ok(())
}

fn seed(root: &Path, count: u8) -> TestResult {
    let store = RedbStore::open(root)?;
    for index in 0..count {
        insert_workflow(&store, index)?;
    }
    drop(store);
    let db = Database::open(root.join(crate::store::DATABASE_FILENAME))?;
    let write = db.begin_write()?;
    assert!(write.delete_table(TASK_INPUTS)?);
    for key in [SCHEMA_VERSION_KEY, INTERNAL_DOCUMENT_FORMAT_VERSION_KEY] {
        write.open_table(METADATA)?.insert(key, 25)?;
    }
    write.commit()?;
    Ok(())
}

fn inspect(
    config: &RedbStoreConfig,
    scratch: &Path,
    falsify: bool,
    verify: impl FnMut(&dyn WorkflowReader, WorkflowSnapshot) -> Result<(), PersistenceError>,
) -> Result<(String, u64, u64), PersistenceError> {
    LegacyCopy::inspect_tasks(
        config,
        scratch,
        |_| Err(error::corruption("unexpected inline task reader")),
        |snapshot| {
            let fields = snapshot
                .document
                .as_object_mut()
                .ok_or_else(|| error::corruption("metadata missing"))?;
            assert_eq!(
                fields.insert("schema_version".into(), 6.into()),
                Some(5.into())
            );
            let mut inputs: BTreeMap<String, TaskInputValue> = serde_json::from_value(
                fields
                    .remove("inputs")
                    .ok_or_else(|| error::corruption("embedded inputs missing"))?,
            )?;
            if falsify {
                inputs.remove("brief");
            }
            Ok(inputs)
        },
        verify,
    )
}

fn check(reader: &dyn WorkflowReader, snapshot: WorkflowSnapshot) -> Result<(), PersistenceError> {
    assert_eq!(snapshot.document, serde_json::json!({"schema_version":6}));
    let values = reader.workflow_inputs(&snapshot.workflow, snapshot.generation)?;
    assert_eq!(values.get("optional"), Some(&TaskInputValue::Absent));
    assert_eq!(
        values.get("brief"),
        Some(&TaskInputValue::Text {
            text: "observed".into()
        })
    );
    let page = reader.workflow_tasks(&snapshot.workflow, snapshot.generation, None, 1)?;
    assert!(page.items.is_empty() && page.next.is_none());
    let receipt = reader
        .workflow_receipt("actor", snapshot.workflow.as_str())?
        .ok_or_else(|| error::corruption("missing upgraded receipt"))?;
    assert_eq!(receipt.workflow, snapshot.workflow);
    assert_eq!(receipt.generation, snapshot.generation);
    Ok(())
}

#[test]
fn addressed_upgrade_checks_values_receipts_and_each_interruption_without_changing_the_source()
-> TestResult {
    let root = tempfile::tempdir()?;
    let scratch = private_test_directory()?;
    seed(root.path(), 1)?;
    let path = root.path().join(crate::store::DATABASE_FILENAME);
    let before = std::fs::read(&path)?;
    assert!(RedbStore::open(root.path()).is_err());
    for point in [
        FaultPoint::BeforeTaskProjectionCommit,
        FaultPoint::AfterTaskProjectionCommit,
        FaultPoint::BeforeTaskFormatCommit,
        FaultPoint::AfterTaskFormatCommit,
    ] {
        let mut config = RedbStoreConfig::new(root.path());
        config.faults = Arc::new(Interrupt(point));
        assert!(matches!(inspect(&config,scratch.path(),false, check),
            Err(PersistenceError::Corruption(message)) if message == "injected conversion interruption"));
        assert_eq!(std::fs::read(&path)?, before);
    }
    let mut config = RedbStoreConfig::new(root.path());
    assert!(inspect(&config, scratch.path(), true, check).is_err());
    let (digest, workflows, receipts) = inspect(&config, scratch.path(), false, check)?;
    assert_eq!((workflows, receipts), (1, 1));
    assert_eq!(digest, blake3::hash(&before).to_hex().as_str());
    config.workflow_limits.history_bytes = 1;
    assert!(matches!(
        inspect(&config, scratch.path(), false, check),
        Err(PersistenceError::Bounds { .. })
    ));
    assert_eq!(std::fs::read(&path)?, before);
    assert_eq!(std::fs::read_dir(scratch.path())?.count(), 0);
    Ok(())
}

#[test]
fn reopened_workflows_are_checked_across_pages_before_returning_counts() -> TestResult {
    let root = tempfile::tempdir()?;
    let scratch = private_test_directory()?;
    seed(root.path(), 33)?;
    let path = root.path().join(crate::store::DATABASE_FILENAME);
    let before = std::fs::read(&path)?;
    let config = RedbStoreConfig::new(root.path());
    let mut verified = Vec::new();
    let refused = inspect(&config, scratch.path(), false, |reader, snapshot| {
        verified.push(snapshot.workflow.to_string());
        check(reader, snapshot)?;
        if verified.len() == 33 {
            assert!(matches!(
                LegacyCopy::stage(&config, &scratch.path().join("contested")),
                Err(PersistenceError::Storage {
                    class: StorageFailureClass::OwnerBusy,
                    ..
                })
            ));
            return Err(PersistenceError::InvalidDocument(
                "rejected last workflow".into(),
            ));
        }
        Ok(())
    });
    assert!(
        matches!(refused, Err(PersistenceError::InvalidDocument(message))
        if message == "rejected last workflow")
    );
    for (index, id) in verified.iter().enumerate() {
        assert_eq!(id, &format!("waiting-{index:02}"));
    }
    assert_eq!(std::fs::read(&path)?, before);
    assert_eq!(std::fs::read_dir(scratch.path())?.count(), 0);

    let mut retried = Vec::new();
    let (_, workflows, receipts) = inspect(&config, scratch.path(), false, |reader, snapshot| {
        retried.push(snapshot.workflow.to_string());
        check(reader, snapshot)
    })?;
    assert_eq!((workflows, receipts), (33, 33));
    assert_eq!(retried, verified);
    assert_eq!(std::fs::read(&path)?, before);
    assert_eq!(std::fs::read_dir(scratch.path())?.count(), 0);
    Ok(())
}
