use super::*;
use crate::{
    fault::FaultInjector,
    offline::{ConversionOperation, ConversionReport, INSPECTION_MARKER},
    store::{ARTIFACT_DIRECTORY, TEMP_DIRECTORY},
};
use milkdrift_authority::ActorRef;
use milkdrift_blueprint::{NewTask, ProjectEnvironment, method::MethodTemplate};
use milkdrift_capability::{CapabilityId, CapabilityRequirement, OperationId, PeerId};
use milkdrift_persistence::{
    DaemonDisplayName, DaemonMetadataStore, NativePathRoot, ProjectMutation, ProjectOperation,
    ProjectRecord, ProjectStore, WorkflowCommitOutcome, WorkflowStorageIncrease,
    WorkflowStorageLimits, WorkflowStorageManagement,
    method::{MethodCatalog, MethodMutation, MethodOperation, MethodRecord, MethodStore},
};
use redb::backends::FileBackend;
use std::fs;

mod methods;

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

pub(super) fn check_replay(store: &RedbStore) -> TestResult {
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
            project_id: None,
            project_guard: None,
            method_activation: None,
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
fn edit_after_activation(destination: &Path, format: u64) -> TestResult {
    let store = RedbStore::open(destination)?;
    assert_eq!(store.workflow_storage_usage()?.active, ENTERED);
    check_replay(&store)?;
    let id = WorkflowId::new("waiting")?;
    if format >= 46 {
        let (receipt, method) = prior_method()?;
        assert_eq!(
            store.method_operation(&receipt.actor, &receipt.key)?,
            Some(receipt.clone())
        );
        assert_eq!(
            store.method_catalog()?.templates.get(&receipt.id),
            Some(&method)
        );
        assert_eq!(
            store.mutate_method(0, receipt.clone(), MethodMutation::Save(method))?,
            receipt
        );
    } else {
        assert_eq!(store.method_catalog()?, MethodCatalog::default());
    }
    assert!(store.method_origin(&id, &TaskId::new("draft")?)?.is_none());
    if format >= 45 {
        let project = store
            .project_for_workflow(&id)?
            .ok_or("lost project association")?;
        assert_eq!(project.id, "pinned");
        if format >= 47 {
            assert_eq!(project.settings.environment, worker_environment());
        }
        let actor = ActorRef::new("actor")?;
        for key in ["attach", "associate"] {
            let operation = store
                .project_operation(&actor, key)?
                .ok_or("lost project receipt")?;
            assert_eq!(operation.project, project);
            assert_eq!(operation.canonical_request, serde_json::to_vec(key)?);
            assert_eq!(operation.workflow, (key == "associate").then(|| id.clone()));
        }
    } else {
        assert!(store.projects(None, 1)?.is_empty());
        assert!(store.project_for_workflow(&id)?.is_none());
    }
    let check_history = |store: &RedbStore, generation| -> TestResult {
        if format >= 41 {
            assert_eq!(
                crate::task::collection::period_ms(&store.database().begin_read()?)?,
                Some(2_592_000_000)
            );
            let page = store.workflow_expired_tasks(&id, generation, None, 1)?;
            assert!(page.items.is_empty() && page.next.is_none());
            Ok(())
        } else {
            conversion::tests::check_adopted_history(store, &id, generation)
        }
    };
    check_history(&store, 2)?;
    let mut snapshot = store.workflow(&id)?.ok_or("lost workflow")?;
    snapshot.generation = 3;
    snapshot.updated_at = TimestampMillis::new(3);
    snapshot.task_bytes = 0;
    snapshot.input_heads.clear();
    let bindings = vec![binding("reconsider"), binding("approved")];
    let request = WorkflowCommit {
        project_id: None,
        project_guard: None,
        method_activation: None,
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
    check_history(&reopened, 3)?;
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

fn prior_method() -> TestResult<(MethodOperation, MethodRecord)> {
    let receipt = MethodOperation {
        actor: ActorRef::new("editor")?,
        key: "save".into(),
        canonical_request: serde_json::to_vec("save")?,
        id: "reading".into(),
        generation: 1,
        workflow: None,
        workflow_generation: None,
    };
    let alias = TaskId::new("read")?;
    let capability = CapabilityRequirement::new(OperationId::new("measure.read")?)
        .exact(CapabilityId::new("local")?);
    let record = MethodRecord {
        id: receipt.id.clone(),
        owner: receipt.actor.clone(),
        generation: 1,
        generations: BTreeMap::from([(alias.clone(), 1)]),
        template: MethodTemplate {
            name: "Read a measurement".into(),
            parameters: BTreeMap::new(),
            instructions: BTreeMap::new(),
            tasks: vec![NewTask {
                alias,
                definition: serde_json::from_value(json!({
                    "title": "Read", "instructions": "Read the measurement.",
                    "capability": capability, "required": false,
                }))?,
            }],
            apply_instructions: BTreeMap::new(),
            calls: Vec::new(),
            exports: BTreeMap::new(),
        },
    };
    Ok((receipt, record))
}

fn associate_project(
    store: &RedbStore,
    root: &Path,
    workflow: WorkflowId,
    environment: ProjectEnvironment,
) -> TestResult {
    let project = ProjectRecord {
        id: "pinned".into(),
        generation: 1,
        name: DaemonDisplayName::new("Preserved project")?,
        folder: NativePathRoot {
            requested: root.into(),
            physical: root.into(),
            identity: "directory:pinned".into(),
            write: false,
        },
        settings: milkdrift_blueprint::ProjectSettings {
            tool_assistant: None,
            environment,
            allow_changes: false,
        },
    };
    for (key, mutation) in [
        ("attach", ProjectMutation::Attach(project.clone())),
        (
            "associate",
            ProjectMutation::Associate {
                id: project.id.clone(),
                expected_generation: 1,
                workflow: workflow.clone(),
            },
        ),
    ] {
        store.mutate_project(
            ProjectOperation {
                actor: ActorRef::new("actor")?,
                key: key.into(),
                canonical_request: serde_json::to_vec(key)?,
                project: project.clone(),
                workflow: (key == "associate").then(|| workflow.clone()),
            },
            mutation,
        )?;
    }
    Ok(())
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
            let store = RedbStore::open(root)?;
            let snapshot = create_with_document(&store, &task(), &current_document()?)?;
            if format >= 45 {
                let environment = if format >= 47 {
                    worker_environment()
                } else {
                    ProjectEnvironment::Host
                };
                associate_project(&store, root, snapshot.workflow, environment)?;
            }
            if format >= 46 {
                let (receipt, method) = prior_method()?;
                store.mutate_method(0, receipt, MethodMutation::Save(method))?;
            }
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
        if format >= 27 && before == BeforeTaskProjectionCommit
            || format >= 44 && before == BeforeWorkIndexCommit
        {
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
    edit_after_activation(destination, format)?;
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
fn physical_39_resumes_with_configured_limits_until_the_first_approval() -> TestResult {
    resume_after_each_commit(39)
}

#[test]
fn physical_40_resumes_queue_adoption_and_replays_both_acceptances() -> TestResult {
    resume_after_each_commit(40)
}

#[test]
fn physical_41_resumes_without_replacing_the_existing_queue_or_receipts() -> TestResult {
    resume_after_each_commit(41)
}

#[test]
fn physical_42_resumes_without_assigning_peer_evidence_to_an_entered_task() -> TestResult {
    resume_after_each_commit(42)
}

#[test]
fn physical_43_resumes_without_assigning_assessment_authority() -> TestResult {
    resume_after_each_commit(43)
}

#[test]
fn physical_44_resumes_without_associating_earlier_work_and_replays_both_acceptances() -> TestResult
{
    resume_after_each_commit(44)
}

#[test]
fn physical_45_preserves_project_and_workflow_receipts_without_creating_origins() -> TestResult {
    resume_after_each_commit(45)
}

#[test]
fn physical_46_preserves_methods_and_projects_without_worker_attachments() -> TestResult {
    resume_after_each_commit(46)
}

#[test]
fn physical_47_preserves_entered_work_and_replays_receipts_across_cutover() -> TestResult {
    resume_after_each_commit(47)
}

#[test]
fn physical_48_preserves_entered_work_and_replays_receipts_across_cutover() -> TestResult {
    resume_after_each_commit(48)
}

#[test]
fn physical_46_refuses_worker_settings_in_an_earlier_task_definition() -> TestResult {
    let root = private_test_directory()?;
    let mut row = task();
    *row.get_mut("version").ok_or("missing version")? = json!(2);
    *row.get_mut("previous_definitions")
        .ok_or("missing history")? = json!([{
        "title":"Earlier draft",
        "execution":{"kind":"bound","binding":{"settings":{"environment":{"kind":"podman"}}}},
    }]);
    create_with_document(&RedbStore::open(root.path())?, &row, &current_document()?)?;
    refuse_worker_selection(root.path(), "unexpected historical Podman task selection")
}

fn worker_environment() -> ProjectEnvironment {
    ProjectEnvironment::Podman {
        capability: "managed.build.worker".into(),
        operation: "workspace.execute".into(),
        generation: 1,
    }
}

#[test]
fn physical_46_refuses_worker_settings_in_a_saved_method() -> TestResult {
    use milkdrift_blueprint::{ProjectSettings, TaskExecution, TaskProjectAccess};
    let root = private_test_directory()?;
    let (receipt, mut method) = prior_method()?;
    let task = method.template.tasks.first_mut().ok_or("missing task")?;
    task.definition.capability = CapabilityRequirement::new(OperationId::new("workspace.execute")?)
        .exact(CapabilityId::new("managed.build.worker")?);
    task.definition.execution = TaskExecution::Explicit {
        expected_generation: 1,
        settings: ProjectSettings {
            tool_assistant: None,
            environment: worker_environment(),
            allow_changes: false,
        },
        access: TaskProjectAccess::Read,
        tools: Vec::new(),
    };
    RedbStore::open(root.path())?.mutate_method(0, receipt, MethodMutation::Save(method))?;
    refuse_worker_selection(root.path(), "unexpected historical Podman method selection")
}

#[test]
fn physical_46_cannot_introduce_a_worker_attachment_on_conversion() -> TestResult {
    let root = private_test_directory()?;
    let store = RedbStore::open(root.path())?;
    let snapshot = create_with_document(&store, &task(), &current_document()?)?;
    associate_project(&store, root.path(), snapshot.workflow, worker_environment())?;
    drop(store);
    refuse_worker_selection(
        root.path(),
        "unexpected historical Podman project registration",
    )
}

fn refuse_worker_selection(root: &Path, expected: &str) -> TestResult {
    let scratch = private_test_directory()?;
    let source = root.join(DATABASE_FILENAME);
    previous_format(&Database::open(&source)?, 46)?;
    let original = fs::read(&source)?;
    assert!(matches!(
        RedbStore::open(root),
        Err(PersistenceError::UnsupportedVersion {
            found: 46,
            supported: 49,
            ..
        })
    ));
    let config = RedbStoreConfig::new(root);
    assert!(matches!(inspect(&config, scratch.path(), |_, _| Ok(())),
        Err(PersistenceError::Storage { class: StorageFailureClass::Corruption, message })
            if message == expected));
    assert_eq!(fs::read(source)?, original);
    Ok(())
}

#[test]
fn physical_39_cannot_claim_a_prior_expiry_even_with_a_matching_header_and_balance() -> TestResult {
    let root = private_test_directory()?;
    let scratch = private_test_directory()?;
    let path = root.path().join(DATABASE_FILENAME);
    let saved = create_with_document(
        &RedbStore::open(root.path())?,
        &task(),
        &current_document()?,
    )?;
    let db = Database::open(&path)?;
    previous_format(&db, 39)?;
    let write = db.begin_write()?;
    let mut snapshot = saved.clone();
    snapshot.activity.expired_tasks = 1;
    let bytes = json::encode(&snapshot, "task workflow")?;
    let prior = write
        .open_table(TASK_WORKFLOWS)?
        .insert(snapshot.workflow.as_str(), bytes.as_slice())?
        .ok_or("missing source")?
        .value()
        .len();
    let mut accounts = write.open_table(TASK_ACCOUNTING)?;
    let mut totals: Accounting = json::decode(
        accounts.get("global")?.ok_or("missing account")?.value(),
        "task accounting",
    )?;
    totals.history_bytes = replace(totals.history_bytes, prior as u64, bytes.len() as u64)?;
    totals.history_bytes = headers::replace(&write, Some(&saved), &snapshot, totals.history_bytes)?;
    accounts.insert(
        "global",
        json::encode(&totals, "task accounting")?.as_slice(),
    )?;
    drop(accounts);
    write.commit()?;
    drop(db);
    let original = fs::read(&path)?;
    let config = RedbStoreConfig::new(root.path());
    assert!(matches!(inspect(&config, scratch.path(), |_, _| Ok(())),
        Err(PersistenceError::Storage { class: StorageFailureClass::Corruption, message })
            if message == "unexpected expiry at conversion"));
    assert_eq!(fs::read(path)?, original);
    Ok(())
}

#[test]
fn physical_39_empty_store_keeps_expiry_disabled_after_a_lost_format_commit_reply() -> TestResult {
    let root = private_test_directory()?;
    let scratch = private_test_directory()?;
    let destination = &scratch.path().join("converted");
    let path = root.path().join(DATABASE_FILENAME);
    drop(RedbStore::open(root.path())?);
    previous_format(&Database::open(&path)?, 39)?;
    let original = fs::read(&path)?;
    let mut config = RedbStoreConfig::new(root.path());
    config.faults = Arc::new(Interrupt(FaultPoint::AfterTaskFormatCommit));
    let convert = |operation: ConversionOperation<'_>| {
        LegacyCopy::convert_tasks(
            &config,
            scratch.path(),
            operation,
            |_| Err(error::corruption("unexpected inline projection")),
            |_, _| Err(error::corruption("unexpected input projection")),
            |_, _, _| Err(error::corruption("unexpected work index")),
            |_, _| Err(error::corruption("unexpected workflow")),
        )
    };
    let prepare = ConversionOperation::Prepare { destination };
    assert!(
        matches!(convert(prepare), Err(PersistenceError::Corruption(message))
        if message == "injected conversion interruption")
    );

    // Both policies have valid checksums. The seal must still distinguish
    // a converted empty store from a newly initialized one.
    let replace_policy = |fresh| -> TestResult {
        let db = Database::open(destination.join(DATABASE_FILENAME))?;
        let write = db.begin_write()?;
        assert!(write.delete_table(crate::schema::TASK_RETENTION)?);
        crate::task::collection::initialize(&write, fresh)?;
        write.commit()?;
        Ok(())
    };
    replace_policy(true)?;
    assert!(matches!(convert(prepare),
        Err(PersistenceError::Storage { class: StorageFailureClass::Corruption, message })
            if message.contains("sealed generation")));
    assert!(RedbStore::open(destination).is_err());
    assert!(!root.path().join(INSPECTION_MARKER).try_exists()?);
    replace_policy(false)?;
    let report = convert(prepare)?;
    assert_eq!((report.workflows_checked, report.receipts_checked), (0, 0));
    let activated = convert(ConversionOperation::Activate {
        destination,
        source_digest: &report.source_database_blake3,
        destination_digest: &report.destination_database_blake3,
    })?;
    assert!(activated.activated);
    let store = RedbStore::open(destination)?;
    assert_eq!(
        crate::task::collection::period_ms(&store.database().begin_read()?)?,
        None
    );
    assert_eq!(fs::read(path)?, original);
    Ok(())
}

pub(super) fn increase(generation: u64, reason: &str) -> TestResult<WorkflowStorageIncrease> {
    let delta = WorkflowStorageLimits {
        history_bytes: 2 << 20,
        receipt_bytes: 32 << 10,
        receipt_entries: if generation == 1 { 3 } else { 2 },
    };
    let key = format!("increase-{generation}");
    Ok(WorkflowStorageIncrease {
        installation: PeerId::new("installation")?,
        actor: ActorRef::new("manager")?,
        expected_generation: generation,
        canonical_request: serde_json::to_vec(&json!({
            "daemon_id": "installation", "request_id": key,
            "delta": delta, "expected_generation": generation, "reason": reason,
        }))?,
        key,
        reason: reason.into(),
        delta,
    })
}

#[test]
fn physical_39_keeps_approved_limits_exact_receipts_and_the_successor_slot() -> TestResult {
    let root = private_test_directory()?;
    let scratch = private_test_directory()?;
    let destination = &scratch.path().join("converted");
    let path = root.path().join(DATABASE_FILENAME);
    // The configuration alone cannot admit this workflow. The approvals
    // fund two ordinary receipts, a stop, themselves and their successor.
    let initial = WorkflowStorageLimits {
        history_bytes: 1,
        receipt_bytes: 8192,
        receipt_entries: 1,
    };
    let mut config = RedbStoreConfig::new(root.path()).with_workflow_limits(initial);
    let store = RedbStore::open_with_config(
        RedbStoreConfig::new(root.path()).with_workflow_limits(initial),
    )?;
    let first = increase(1, "more execution history")?;
    let second = increase(2, "reserve the stop")?;
    store.initialize_daemon_metadata(&first.installation, &Default::default())?;
    let saved = store.increase_workflow_storage(first.clone())?;
    let latest = store.increase_workflow_storage(second.clone())?;
    create_with_document(&store, &task(), &current_document()?)?;
    let before = store.workflow_capacity()?;
    assert_eq!(before.usage.reserved_receipts, 2);
    assert_eq!(
        before.charged_receipt_entries,
        u64::from(latest.limits.receipt_entries)
    );
    assert_eq!(before.protected_receipt_bytes, 2 * 8192);
    assert_eq!(
        crate::task::collection::period_ms(&store.database().begin_read()?)?,
        Some(2_592_000_000)
    );
    drop(store);
    previous_format(&Database::open(&path)?, 39)?;
    let original = fs::read(&path)?;
    assert!(matches!(
        RedbStore::open(root.path()),
        Err(PersistenceError::UnsupportedVersion {
            found: 39,
            supported: 49,
            ..
        })
    ));
    let (_, workflows, receipts) = inspect(&config, scratch.path(), |_, _| Ok(()))?;
    assert_eq!((workflows, receipts), (1, 2));
    let prepare = ConversionOperation::Prepare { destination };
    config.faults = Arc::new(Interrupt(FaultPoint::AfterWorkIndexCommit));
    assert!(
        matches!(convert(&config, scratch.path(), prepare, Some(39)),
        Err(PersistenceError::Corruption(message)) if message == "injected conversion interruption")
    );

    // Neither the old approval nor either new index may be silently
    // recreated during resume.
    for definition in [
        crate::schema::TASK_STORAGE_APPROVALS,
        crate::schema::TASK_EXPIRED,
        crate::schema::TASK_EXPIRY_QUEUE,
    ] {
        let target = destination.join(DATABASE_FILENAME);
        let (key, bytes) = {
            let db = Database::open(&target)?;
            let write = db.begin_write()?;
            let mut table = write.open_table(definition)?;
            let (key, bytes) = table.pop_first()?.ok_or("missing conversion record")?;
            let row = (key.value().to_owned(), bytes.value().to_vec());
            drop(key);
            drop(bytes);
            drop(table);
            write.commit()?;
            row
        };
        assert!(matches!(
            convert(&config, scratch.path(), prepare, None),
            Err(PersistenceError::Storage {
                class: StorageFailureClass::Corruption,
                ..
            })
        ));
        assert!(RedbStore::open(destination).is_err());
        let db = Database::open(&target)?;
        let write = db.begin_write()?;
        write
            .open_table(definition)?
            .insert(key.as_str(), bytes.as_slice())?;
        write.commit()?;
    }

    let report = convert(&config, scratch.path(), prepare, None)?;
    let activated = convert(
        &config,
        scratch.path(),
        ConversionOperation::Activate {
            destination,
            source_digest: &report.source_database_blake3,
            destination_digest: &report.destination_database_blake3,
        },
        None,
    )?;
    assert!(activated.activated);
    assert_eq!(fs::read(path)?, original);
    let store = RedbStore::open(destination)?;
    conversion::tests::check_adopted_history(&store, &WorkflowId::new("waiting")?, 2)?;
    assert_eq!(store.workflow_capacity()?, before);
    check_replay(&store)?;
    assert_eq!(store.increase_workflow_storage(first.clone())?, saved);
    assert_eq!(
        store.workflow_storage_receipt(&first.installation, &first.actor, &first.key)?,
        Some(saved)
    );
    assert!(matches!(
        store.increase_workflow_storage(increase(1, "changed reason")?),
        Err(PersistenceError::StorageIdempotencyConflict { .. })
    ));
    assert_eq!(store.increase_workflow_storage(second)?, latest);
    assert_eq!(store.workflow_capacity()?, before);
    drop(store);
    let reopened = RedbStore::open_with_config(
        RedbStoreConfig::new(destination).with_workflow_limits(initial),
    )?;
    assert_eq!(reopened.workflow_capacity()?, before);
    let next = reopened.increase_workflow_storage(increase(3, "new work")?)?;
    assert_eq!(next.previous, latest.limits);
    assert_eq!(next.generation, 4);
    Ok(())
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
