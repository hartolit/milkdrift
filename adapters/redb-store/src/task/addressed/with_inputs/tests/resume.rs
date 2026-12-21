use super::*;
use crate::{
    fault::FaultInjector,
    offline::{ConversionOperation, ConversionReport, INSPECTION_MARKER},
    store::{ARTIFACT_DIRECTORY, TEMP_DIRECTORY},
};
use milkdrift_persistence::WorkflowCommitOutcome;
use redb::backends::FileBackend;
use std::fs;

struct StopAt {
    before: FaultPoint,
    stop: FaultPoint,
}

impl FaultInjector for StopAt {
    fn check(&self, point: FaultPoint) -> Result<(), PersistenceError> {
        if matches!(
            point,
            FaultPoint::BeforeTaskProjectionCommit
                | FaultPoint::BeforeWorkIndexCommit
                | FaultPoint::BeforeTaskFormatCommit
        ) && point != self.before
        {
            return Err(error::corruption("retry repeated an earlier task commit"));
        }
        Interrupt(self.stop).check(point)
    }
}

fn convert(
    config: &RedbStoreConfig,
    scratch: &Path,
    operation: ConversionOperation<'_>,
    build_index_from: Option<u64>,
) -> Result<ConversionReport, PersistenceError> {
    let mut verified = false;
    let report = LegacyCopy::convert_tasks(
        config,
        scratch,
        operation,
        |_| Err(error::corruption("unexpected inline projection")),
        |_, _| Err(error::corruption("unexpected input cutover")),
        |reader, snapshot, physical| {
            let Some(format) = build_index_from else {
                return Err(error::corruption("unexpected work index projection"));
            };
            if (27..=32).contains(&format) {
                assert_eq!(snapshot.document, prior_document());
            } else {
                assert_eq!(snapshot.document, current_document()?);
            }
            assert_eq!(u64::from(physical), format);
            index(reader, snapshot, physical)
        },
        |reader, snapshot| {
            assert_eq!(snapshot.load, Some(ENTERED));
            if snapshot.work_index != Some(json!({"open":["draft"]})) {
                return Err(error::corruption("wrong work index on reopened copy"));
            }
            assert_eq!(snapshot.generation, 2);
            assert_eq!(snapshot.document, current_document()?);
            assert_eq!(
                reader.workflow_inputs(&snapshot.workflow, 2)?.get("brief"),
                Some(&binding("last").value)
            );
            let rows = reader.workflow_tasks(&snapshot.workflow, 2, None, 1)?;
            assert_eq!(rows.items.first().map(|(_, row)| row), Some(&task()));
            assert!(rows.next.is_none());
            verified = true;
            Ok(())
        },
    )?;
    assert!(verified);
    assert_eq!((report.workflows_checked, report.receipts_checked), (1, 2));
    Ok(report)
}

fn check_replay(store: &RedbStore) -> TestResult {
    let workflow = WorkflowId::new("waiting")?;
    let snapshot = store.workflow(&workflow)?.ok_or("lost workflow")?;
    for (generation, key, bindings) in [
        (1, "create", vec![binding("first")]),
        (2, "edit", vec![binding("middle"), binding("last")]),
    ] {
        let receipt = store
            .workflow_receipt("actor", key)?
            .ok_or("lost receipt")?;
        assert_eq!(receipt.workflow, workflow);
        assert_eq!(receipt.generation, generation);
        assert_eq!(receipt.acceptance.result, json!({"generation":generation}));
        let mut retry = WorkflowCommit {
            lineage_changes: Default::default(),
            expected_generation: None,
            snapshot: snapshot.clone(),
            task_rows: BTreeMap::new(),
            command: Some(WorkflowCommandAcceptance {
                actor: "actor".into(),
                key: key.into(),
                reserved_action: None,
                canonical_request: serde_json::to_vec(&json!(bindings))?,
                result: Value::Null,
            }),
            input_bindings: bindings,
        };
        assert_eq!(
            store.commit_workflow(retry.clone())?,
            WorkflowCommitOutcome::Replay(receipt)
        );
        retry
            .command
            .as_mut()
            .ok_or("missing request")?
            .canonical_request
            .push(b' ');
        assert!(matches!(
            store.commit_workflow(retry),
            Err(PersistenceError::WorkflowIdempotencyConflict { .. })
        ));
    }
    assert_eq!(store.workflow(&workflow)?, Some(snapshot));
    Ok(())
}

// The destination must accept new work after conversion. Rebinding a
// previously supplied name must leave the already entered draft untouched.
fn edit_after_activation(destination: &Path) -> TestResult {
    let store = RedbStore::open(destination)?;
    assert_eq!(store.workflow_storage_usage()?.active, ENTERED);
    check_replay(&store)?;
    let id = WorkflowId::new("waiting")?;
    let mut snapshot = store.workflow(&id)?.ok_or("lost workflow")?;
    snapshot.generation = 3;
    snapshot.updated_at = TimestampMillis::new(3);
    snapshot.task_bytes = 0;
    snapshot.input_heads.clear();
    let bindings = vec![binding("reconsider"), binding("approved")];
    let request = WorkflowCommit {
        lineage_changes: Default::default(),
        expected_generation: Some(2),
        snapshot,
        task_rows: BTreeMap::new(),
        command: Some(WorkflowCommandAcceptance {
            actor: "actor".into(),
            key: "review".into(),
            reserved_action: None,
            canonical_request: serde_json::to_vec(&bindings)?,
            result: json!({"generation":3}),
        }),
        input_bindings: bindings,
    };
    assert!(matches!(
        store.commit_workflow(request.clone())?,
        WorkflowCommitOutcome::Applied(_)
    ));
    let usage = store.workflow_storage_usage()?;
    drop(store);
    let reopened = RedbStore::open(destination)?;
    let saved = reopened
        .workflow_receipt("actor", "review")?
        .ok_or("lost review")?;
    assert_eq!(saved.generation, 3);
    assert_eq!(
        reopened.commit_workflow(request)?,
        WorkflowCommitOutcome::Replay(saved)
    );
    assert_eq!(reopened.workflow_storage_usage()?, usage);
    assert_eq!(
        reopened.workflow_inputs(&id, 3)?.get("brief"),
        Some(&binding("approved").value)
    );
    assert_eq!(
        reopened.workflow_task(&id, 3, &TaskId::new("draft")?)?,
        Some(task())
    );
    #[cfg(feature = "test-admin")]
    for (generation, ordinal, text) in [
        (2, 0, "middle"),
        (2, 1, "last"),
        (3, 0, "reconsider"),
        (3, 1, "approved"),
    ] {
        let position = WorkflowInputPosition {
            generation,
            ordinal,
            cutover: false,
        };
        assert_eq!(reopened.input_binding(&id, position)?, Some(binding(text)));
    }
    check_replay(&reopened)
}

fn resume_after_each_commit(format: u64) -> TestResult {
    use FaultPoint::{
        AfterTaskFormatCommit, AfterTaskProjectionCommit, AfterWorkIndexCommit,
        BeforeTaskFormatCommit, BeforeTaskProjectionCommit, BeforeWorkIndexCommit,
    };
    let original = private_test_directory()?;
    let scratch = private_test_directory()?;
    let root = original.path();
    let destination = &scratch.path().join("converted");
    let source_file = root.join(DATABASE_FILENAME);
    let target_file = destination.join(DATABASE_FILENAME);
    if format == 26 {
        seed(root)?;
    } else {
        if format >= 34 {
            create_with_document(&RedbStore::open(root)?, &task(), &current_document()?)?;
        } else {
            create(root)?;
        }
        previous_format(&Database::open(&source_file)?, format)?;
    }
    let pending = Path::new(ARTIFACT_DIRECTORY)
        .join(TEMP_DIRECTORY)
        .join("upload");
    fs::write(root.join(&pending), b"saved")?;
    let bytes = fs::read(&source_file)?;
    let mut config = RedbStoreConfig::new(root);
    for (before, after) in [
        (BeforeTaskProjectionCommit, AfterTaskProjectionCommit),
        (BeforeWorkIndexCommit, AfterWorkIndexCommit),
        (BeforeTaskFormatCommit, AfterTaskFormatCommit),
    ] {
        // Formats from physical 27 already store each execution fact separately.
        if format >= 27 && before == BeforeTaskProjectionCommit {
            continue;
        }
        for stop in [before, after] {
            config.faults = Arc::new(StopAt { before, stop });
            let result = convert(
                &config,
                scratch.path(),
                ConversionOperation::Prepare { destination },
                (before == BeforeWorkIndexCommit).then_some(format),
            )
            .map(|_| ());
            assert!(
                matches!(&result, Err(PersistenceError::Corruption(message))
                if message == "injected conversion interruption"),
                "physical {format} at {stop:?} returned {result:?}"
            );
            assert_eq!(fs::read(&source_file)?, bytes);
            assert!(!root.join(INSPECTION_MARKER).try_exists()?);
            assert!(destination.join(INSPECTION_MARKER).is_file());
            assert!(RedbStore::open(destination).is_err());
        }
    }

    config.faults = Arc::new(Interrupt(BeforeTaskFormatCommit));
    let prepared = convert(
        &config,
        scratch.path(),
        ConversionOperation::Prepare { destination },
        None,
    )?;
    assert!(!prepared.activated);
    let source = blake3::hash(&bytes).to_string();
    let target = blake3::hash(&fs::read(&target_file)?).to_string();
    assert_ne!(source, target);
    assert_eq!(prepared.source_database_blake3, source);
    assert_eq!(prepared.destination_database_blake3, target);
    assert!(RedbStore::open(destination).is_err());
    let activate = |source_digest: &str, destination_digest: &str| {
        convert(
            &config,
            scratch.path(),
            ConversionOperation::Activate {
                destination,
                source_digest,
                destination_digest,
            },
            None,
        )
    };
    let stale = blake3::hash(b"stale generation").to_string();
    assert!(activate(&stale, &target).is_err());
    assert!(activate(&source, &stale).is_err());
    for generation in [root, destination.as_path()] {
        let lock = FileBackend::new(fs::File::open(generation.join(DATABASE_FILENAME))?)?;
        assert!(activate(&source, &target).is_err());
        drop(lock);

        // The database fingerprints still match if a pending file changed in place.
        let file = generation.join(&pending);
        assert_eq!(fs::read(&file)?, b"saved");
        fs::write(&file, b"other")?;
        assert!(activate(&source, &target).is_err());
        assert_eq!(fs::read(&file)?, b"other");
        fs::write(&file, b"saved")?;
    }
    assert!(!root.join(INSPECTION_MARKER).try_exists()?);
    assert!(destination.join(INSPECTION_MARKER).is_file());
    assert_eq!(blake3::hash(&fs::read(&target_file)?).to_string(), target);

    let active = activate(&source, &target)?;
    assert!(active.activated);
    assert_eq!(active.source_database_blake3, source);
    assert_eq!(active.destination_database_blake3, target);
    assert_eq!(blake3::hash(&fs::read(&target_file)?).to_string(), target);
    assert!(!destination.join(INSPECTION_MARKER).try_exists()?);
    assert!(root.join(INSPECTION_MARKER).is_file());
    assert!(RedbStore::open(root).is_err());
    assert_eq!(fs::read(&source_file)?, bytes);
    edit_after_activation(destination)?;
    assert!(activate(&source, &target).is_err());
    assert!(root.join(INSPECTION_MARKER).is_file());
    Ok(())
}

#[test]
fn physical_26_resumes_the_split_index_and_format_then_replays_after_activation() -> TestResult {
    resume_after_each_commit(26)
}

#[test]
fn physical_27_resumes_the_index_and_format_without_splitting_entered_facts() -> TestResult {
    resume_after_each_commit(27)
}

#[test]
fn physical_28_rechecks_the_existing_index_and_resumes_release_backfill() -> TestResult {
    resume_after_each_commit(28)
}

#[test]
fn physical_29_preserves_settlements_and_resumes_decision_backfill() -> TestResult {
    resume_after_each_commit(29)
}

#[test]
fn physical_30_keeps_the_decision_chain_and_resumes_reference_indexing() -> TestResult {
    resume_after_each_commit(30)
}

#[test]
fn physical_31_preserves_existing_references_when_compacting_the_proof_lists() -> TestResult {
    resume_after_each_commit(31)
}

#[test]
fn physical_32_rechecks_both_work_indexes_and_resumes_with_open_proofs() -> TestResult {
    resume_after_each_commit(32)
}

#[test]
fn physical_33_resumes_account_adoption_and_replays_both_original_acceptances() -> TestResult {
    resume_after_each_commit(33)
}

#[test]
fn physical_38_resumes_with_an_empty_approval_history_and_replays_both_acceptances() -> TestResult {
    resume_after_each_commit(38)
}

#[test]
fn physical_37_resumes_without_recharging_active_work_and_replays_both_acceptances() -> TestResult {
    resume_after_each_commit(37)
}

#[test]
fn physical_36_resumes_with_the_original_retries_and_charges_the_workflow_once() -> TestResult {
    resume_after_each_commit(36)
}

#[test]
fn physical_35_resumes_with_original_wakes_and_replays_both_acceptances() -> TestResult {
    resume_after_each_commit(35)
}

#[test]
fn physical_34_preserves_the_account_and_resumes_after_wake_index_commit() -> TestResult {
    resume_after_each_commit(34)
}

#[test]
fn physical_33_rejects_an_unearned_renewal_or_stale_header_before_restoring_progress() -> TestResult
{
    let root = private_test_directory()?;
    let scratch = private_test_directory()?;
    let destination = &scratch.path().join("converted");
    let source = root.path().join(DATABASE_FILENAME);
    let target = destination.join(DATABASE_FILENAME);
    create(root.path())?;
    previous_format(&Database::open(&source)?, 33)?;
    let original = fs::read(&source)?;
    let mut config = RedbStoreConfig::new(root.path());
    config.faults = Arc::new(Interrupt(FaultPoint::AfterWorkIndexCommit));
    let prepare = ConversionOperation::Prepare { destination };
    assert!(matches!(
        convert(&config, scratch.path(), prepare, Some(33)),
        Err(PersistenceError::Corruption(message)) if message == "injected conversion interruption"
    ));

    let (workflow, header) = {
        let db = Database::open(&target)?;
        let read = db.begin_read()?;
        assert!(conversion::has_progress(&read)?);
        let workflow = read
            .open_table(TASK_WORKFLOWS)?
            .get("waiting")?
            .ok_or("lost workflow")?
            .value()
            .to_vec();
        let header = read
            .open_table(TASK_HEADERS)?
            .get("waiting")?
            .ok_or("lost workflow header")?
            .value()
            .to_vec();
        (workflow, header)
    };
    let mut changed: WorkflowSnapshot = json::decode(&workflow, "task workflow")?;
    assert_eq!(changed.document, current_document()?);
    *changed
        .document
        .pointer_mut("/account/revision")
        .ok_or("lost account revision")? = json!(2);
    let mut stale = headers::decode("waiting", &header)?;
    assert_eq!(stale.document_version.replace(6), Some(7));
    for (table, saved, tampered, expected) in [
        (
            TASK_WORKFLOWS,
            workflow,
            json::encode(&changed, "task workflow")?,
            "converted account",
        ),
        (
            TASK_HEADERS,
            header,
            json::encode(&stale, "workflow header")?,
            "workflow header",
        ),
    ] {
        // Both replacements are canonical, checksummed and the original size.
        // A byte balance alone cannot establish that the account is authorized.
        assert_eq!(saved.len(), tampered.len());
        let replace_row = |bytes: &[u8]| -> TestResult {
            let db = Database::open(&target)?;
            let write = db.begin_write()?;
            write.open_table(table)?.insert("waiting", bytes)?;
            write.commit()?;
            Ok(())
        };
        replace_row(&tampered)?;
        let result = convert(&config, scratch.path(), prepare, None);
        assert!(
            matches!(&result,
            Err(PersistenceError::Storage { class: StorageFailureClass::Corruption, message })
            if message.contains(expected)),
            "{result:?}"
        );
        assert!(destination.join(INSPECTION_MARKER).is_file());
        assert!(RedbStore::open(destination).is_err());
        assert_eq!(fs::read(&source)?, original);
        replace_row(&saved)?;
    }
    let report = convert(&config, scratch.path(), prepare, None)?;
    assert!(!report.activated);
    assert_eq!(fs::read(&source)?, original);
    Ok(())
}
