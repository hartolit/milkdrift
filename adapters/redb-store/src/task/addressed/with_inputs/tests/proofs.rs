//! Conversion keeps the original invocation proofs. An open native writer
//! also needs the hold that protects its directories while its outcome is unknown.
use super::*;
use crate::{
    offline::{ConversionOperation, INSPECTION_MARKER},
    task::proofs,
};
use milkdrift_persistence::{NativePathClaim, NativePathClaimStore, NativePathRoot};

const KEY: &str = "7:waitingentered";

fn native_start(root: &Path, state: &str) -> TestResult<(Value, NativePathClaim)> {
    // Neither directory exists on the inspecting machine. The host retained
    // the requested aliases separately from its physical observations.
    let paths = json!([
        {"path": root.join("notes"), "write": false},
        {"path": root.join("project"), "write": true}
    ]);
    let mut row = task();
    *row.get_mut("state").ok_or("missing state")? = state.into();
    for (field, key) in [
        ("/definition", "paths"),
        ("/frozen/definition", "paths"),
        ("/frozen/dispatch", "native_path_claims"),
    ] {
        row.pointer_mut(field)
            .and_then(Value::as_object_mut)
            .ok_or("missing definition or dispatch")?
            .insert(key.into(), paths.clone());
    }
    let claim = NativePathClaim {
        owner: "draft-start".into(),
        roots: vec![
            NativePathRoot {
                requested: root.join("notes"),
                physical: root.join("documents"),
                identity: "notes-folder".into(),
                write: false,
            },
            NativePathRoot {
                requested: root.join("project"),
                physical: root.join("worktree"),
                identity: "project-folder".into(),
                write: true,
            },
        ],
    };
    Ok((row, claim))
}

#[test]
fn running_task_requires_all_requested_roots_for_the_same_attempt() -> TestResult {
    let root = private_test_directory()?;
    let store = RedbStore::open(root.path())?;
    let (row, claim) = native_start(root.path(), "running")?;
    store.claim_native_paths(&claim)?;
    let snapshot = create_with_task(&store, &row)?;
    let id = TaskId::new("draft")?;
    let read = || store.workflow_task(&snapshot.workflow, snapshot.generation, &id);
    assert_eq!(read()?.as_ref(), Some(&row));
    let mut other = claim.clone();
    other.owner = "other-attempt".into();
    let mut partial = claim.clone();
    partial.roots.truncate(1);
    let mut changed = claim.clone();
    changed.roots.last_mut().ok_or("missing writer")?.requested = root.path().join("other");
    store.release_native_paths(&claim.owner)?;
    for replacement in [other, partial, changed] {
        store.claim_native_paths(&replacement)?;
        assert!(matches!(read(), Err(PersistenceError::Storage {
            class: StorageFailureClass::Corruption, message
        }) if message.contains("native path claim")));
        store.release_native_paths(&replacement.owner)?;
    }
    Ok(())
}

#[test]
fn physical_32_requires_the_uncertain_writers_native_claim_before_activation() -> TestResult {
    for saved_write in [None, Some(false), Some(true)] {
        let root = private_test_directory()?;
        let scratch = private_test_directory()?;
        let destination = &scratch.path().join("converted");
        let (row, claim) = native_start(root.path(), "uncertain")?;
        let store = RedbStore::open(root.path())?;
        store.claim_native_paths(&claim)?;
        let mut snapshot = create_with_task(&store, &row)?;
        snapshot.document = current_document()?;
        if saved_write != Some(true) {
            store.release_native_paths(&claim.owner)?;
            if let Some(write) = saved_write {
                let mut weakened = claim.clone();
                weakened.roots.last_mut().ok_or("missing writer")?.write = write;
                store.claim_native_paths(&weakened)?;
            }
        }
        drop(store);
        let file = root.path().join(DATABASE_FILENAME);
        previous_format(&Database::open(&file)?, 32)?;
        let original = std::fs::read(&file)?;
        let config = RedbStoreConfig::new(root.path());
        let convert = |operation: ConversionOperation<'_>| {
            LegacyCopy::convert_tasks(
                &config,
                scratch.path(),
                operation,
                |_| Err(error::corruption("unexpected inline projection")),
                |_, _| Err(error::corruption("unexpected input cutover")),
                |_, prior, _| Ok(projected(&prior, snapshot.work_index.clone())),
                |_, current| {
                    assert_eq!(current, snapshot);
                    Ok(())
                },
            )
        };
        let result = convert(ConversionOperation::Prepare { destination });
        assert_eq!(std::fs::read(&file)?, original);
        assert!(!root.path().join(INSPECTION_MARKER).try_exists()?);
        assert!(destination.join(INSPECTION_MARKER).is_file());
        if saved_write != Some(true) {
            assert!(
                matches!(&result, Err(PersistenceError::Storage {
                class: StorageFailureClass::Corruption, message
            }) if message.contains("native path claim")),
                "{result:?}"
            );
            assert!(RedbStore::open(destination).is_err());
            continue;
        }
        let report = result?;
        let activated = convert(ConversionOperation::Activate {
            destination,
            source_digest: &report.source_database_blake3,
            destination_digest: &report.destination_database_blake3,
        })?;
        assert!(activated.activated);
        assert_eq!(std::fs::read(&file)?, original);
        let store = RedbStore::open(destination)?;
        assert_eq!(
            store.workflow_task(
                &snapshot.workflow,
                snapshot.generation,
                &TaskId::new("draft")?
            )?,
            Some(row)
        );
        assert_eq!(
            store.native_path_claim(&claim.owner)?.as_ref(),
            Some(&claim)
        );
        let mut reader = claim;
        reader.owner = "other-attempt".into();
        reader.roots.last_mut().ok_or("missing writer")?.write = false;
        assert!(matches!(
            store.claim_native_paths(&reader),
            Err(PersistenceError::NativePathContention)
        ));
    }
    Ok(())
}

fn settle(root: &Path) -> TestResult<WorkflowSnapshot> {
    let mut snapshot = create(root)?;
    let mut stopped = task();
    *stopped.get_mut("state").ok_or("missing state")? = "stopped".into();
    *stopped.get_mut("ended_at").ok_or("missing end time")? = 3.into();
    snapshot.generation = 3;
    snapshot.updated_at = TimestampMillis::new(3);
    snapshot.task_bytes = 0;
    snapshot.input_heads.clear();
    snapshot.open_outputs.clear();
    snapshot.load = Some(Default::default());
    snapshot.entered_invocations.clear();
    snapshot.work_index = Some(json!({"open":[]}));
    let store = RedbStore::open(root)?;
    store.commit_workflow(WorkflowCommit {
        project_id: None,
        project_guard: None,
        method_activation: None,
        released_pins: Default::default(),
        lineage_changes: Default::default(),
        expected_generation: Some(2),
        snapshot: snapshot.clone(),
        task_rows: BTreeMap::from([(TaskId::new("draft")?, stopped)]),
        input_bindings: vec![],
        command: None,
    })?;
    store
        .workflow(&snapshot.workflow)?
        .ok_or_else(|| "lost closed task".into())
}

#[test]
fn physical_33_expands_closed_proofs_before_comparing_and_rebuilding_the_complete_index()
-> TestResult {
    let root = private_test_directory()?;
    let scratch = private_test_directory()?;
    let path = root.path().join(DATABASE_FILENAME);
    let mut expected = settle(root.path())?;
    previous_format(&Database::open(&path)?, 33)?;
    let source = std::fs::read(&path)?;
    expected.document = current_document()?;
    let config = RedbStoreConfig::new(root.path());
    for changed in [Some(true), Some(false), None] {
        let mut compared = false;
        let result = LegacyCopy::inspect_tasks(
            &config,
            scratch.path(),
            |_| Err(error::corruption("unexpected inline projection")),
            |_, _| Err(error::corruption("unexpected input cutover")),
            |_, snapshot, _| {
                assert!(!compared);
                compared = true;
                assert_eq!(snapshot.document, expected.document);
                assert_eq!(snapshot.entered_invocations.len(), 1);
                assert_eq!(snapshot.work_index, expected.work_index);
                let mut upgrade = projected(&snapshot, expected.work_index.clone());
                if let Some(previous) = changed {
                    let field = if previous {
                        &mut upgrade.previous
                    } else {
                        &mut upgrade.work_index
                    };
                    *field = Some(json!({"open":["draft"]}));
                }
                Ok(upgrade)
            },
            |_, snapshot| {
                if snapshot.work_index != expected.work_index {
                    return Err(error::corruption("current work index differs on reopen"));
                }
                assert_eq!(snapshot, expected);
                assert!(snapshot.entered_invocations.is_empty());
                Ok(())
            },
        );
        if changed.is_some() {
            assert!(
                matches!(&result,
                Err(PersistenceError::Storage { class: StorageFailureClass::Corruption, message })
                if message.contains("work index")),
                "{result:?}"
            );
        } else {
            assert_eq!(result?.1, 1);
        }
        assert!(compared);
        assert_eq!(std::fs::read(&path)?, source);
    }
    Ok(())
}

fn prior_envelope(db: &Database, snapshot: &WorkflowSnapshot) -> TestResult<Vec<u8>> {
    let read = db.begin_read()?;
    let original = proofs::expand(&read, snapshot)?;
    assert_eq!(
        original.entered_invocations,
        [InvocationId::new("entered")?]
    );
    let bytes = json::encode(&original, "task workflow")?;
    let write = db.begin_write()?;
    let old_len = write
        .open_table(TASK_WORKFLOWS)?
        .insert(snapshot.workflow.as_str(), bytes.as_slice())?
        .ok_or("lost workflow")?
        .value()
        .len();
    let mut accounts = write.open_table(TASK_ACCOUNTING)?;
    let mut totals: Accounting = json::decode(
        accounts.get("global")?.ok_or("no balance")?.value(),
        "task accounting",
    )?;
    totals.history_bytes = replace(totals.history_bytes, old_len as u64, bytes.len() as u64)?;
    accounts.insert(
        "global",
        json::encode(&totals, "task accounting")?.as_slice(),
    )?;
    drop(accounts);
    write.commit()?;
    let proof = read
        .open_table(TASK_PROOFS)?
        .get(KEY)?
        .ok_or("missing proof")?
        .value()
        .to_vec();
    previous_format(db, 31)?;
    Ok(proof)
}

#[test]
fn physical_31_cannot_resume_without_the_original_closed_proof() -> TestResult {
    let root = private_test_directory()?;
    let scratch = private_test_directory()?;
    let destination = &scratch.path().join("converted");
    let file = root.path().join(DATABASE_FILENAME);
    let mut snapshot = settle(root.path())?;
    let proof = prior_envelope(&Database::open(&file)?, &snapshot)?;
    snapshot.document = current_document()?;
    let original = std::fs::read(&file)?;
    let mut config = RedbStoreConfig::new(root.path());
    config.faults = Arc::new(Interrupt(FaultPoint::AfterWorkIndexCommit));
    let prepare = ConversionOperation::Prepare { destination };
    let convert = |operation: ConversionOperation<'_>| {
        LegacyCopy::convert_tasks(
            &config,
            scratch.path(),
            operation,
            |_| Err(error::corruption("unexpected inline projection")),
            |_, _| Err(error::corruption("unexpected input cutover")),
            |_, prior, _| {
                assert_eq!(prior.entered_invocations.len(), 1);
                Ok(projected(&prior, snapshot.work_index.clone()))
            },
            |_, current| {
                assert_eq!(current, snapshot);
                assert!(current.entered_invocations.is_empty());
                Ok(())
            },
        )
    };
    assert!(
        matches!(convert(prepare),Err(PersistenceError::Corruption(message)) if message=="injected conversion interruption")
    );
    let target = destination.join(DATABASE_FILENAME);
    {
        let db = Database::open(&target)?;
        let write = db.begin_write()?;
        let removed = write
            .open_table(TASK_PROOFS)?
            .remove(KEY)?
            .ok_or("lost proof")?
            .value()
            .to_vec();
        assert_eq!(removed, proof);
        write.commit()?;
    }
    assert!(matches!(
        convert(prepare),
        Err(PersistenceError::Storage {
            class: StorageFailureClass::Corruption,
            ..
        })
    ));
    {
        let db = Database::open(&target)?;
        let write = db.begin_write()?;
        write
            .open_table(TASK_PROOFS)?
            .insert(KEY, proof.as_slice())?;
        write.commit()?;
    }
    let report = convert(prepare)?;
    let activated = convert(ConversionOperation::Activate {
        destination,
        source_digest: &report.source_database_blake3,
        destination_digest: &report.destination_database_blake3,
    })?;
    assert!(activated.activated);
    assert_eq!(std::fs::read(file)?, original);
    let store = RedbStore::open(destination)?;
    snapshot.generation = 4;
    snapshot.updated_at = TimestampMillis::new(4);
    snapshot.title = "Reviewed".into();
    snapshot.task_bytes = 0;
    snapshot.input_heads.clear();
    store.commit_workflow(WorkflowCommit {
        project_id: None,
        project_guard: None,
        method_activation: None,
        released_pins: Default::default(),
        lineage_changes: Default::default(),
        snapshot: snapshot.clone(),
        expected_generation: Some(3),
        task_rows: BTreeMap::new(),
        input_bindings: vec![],
        command: None,
    })?;
    let current = store
        .workflow(&snapshot.workflow)?
        .ok_or("lost reviewed workflow")?;
    assert!(current.entered_invocations.is_empty());
    assert_eq!(current.title, "Reviewed");
    let read = store.database().begin_read()?;
    assert_eq!(
        read.open_table(TASK_PROOFS)?
            .get(KEY)?
            .ok_or("lost proof")?
            .value(),
        proof
    );
    Ok(())
}
