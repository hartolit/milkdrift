use super::*;
use crate::store::DATABASE_FILENAME;
use milkdrift_capability::{InvocationId, PeerId};
use milkdrift_persistence::{ArtifactPublicationId, ArtifactStore, BeginArtifactPublication};
use milkdrift_workspace::{
    ArtifactId, ArtifactMetadata, ArtifactProvenance, ArtifactReference, ArtifactRetention,
    ArtifactSensitivity, CausalId, CausalReference, ContentDigest, MediaType, RunId,
    WorkspaceBudget, WorkspaceUsage,
};

fn metadata(name: &str, producer: CausalReference) -> TestResult<ArtifactMetadata> {
    Ok(ArtifactMetadata::new(
        ArtifactReference::new(
            ArtifactId::new(name)?,
            ContentDigest::for_bytes(b"draft"),
            MediaType::new("text/plain")?,
            5,
        ),
        ArtifactSensitivity::Public,
        ArtifactRetention::WhileReferenced,
        ArtifactProvenance::new(producer, Vec::new())?,
    )?)
}

fn set_pending(path: &Path, pending: u64) -> TestResult {
    let db = Database::open(path)?;
    let write = db.begin_write()?;
    let mut accounts = write.open_table(TASK_ACCOUNTING)?;
    let mut totals: Accounting = json::decode(
        accounts.get("global")?.ok_or("missing account")?.value(),
        "task accounting",
    )?;
    totals.pending_artifact_bytes = pending;
    accounts.insert(
        "global",
        json::encode(&totals, "task accounting")?.as_slice(),
    )?;
    drop(accounts);
    write.commit()?;
    Ok(())
}

#[test]
fn conversion_checks_full_pending_sizes_across_owners_even_for_matching_content() -> TestResult {
    let root = private_test_directory()?;
    let scratch = private_test_directory()?;
    let config = RedbStoreConfig::new(root.path());
    let file = root.path().join(DATABASE_FILENAME);
    let store = RedbStore::open(root.path())?;
    let budget = WorkspaceBudget::new(1, 64, 64)?;
    let input = |name: &str| -> TestResult<BeginArtifactPublication> {
        Ok(BeginArtifactPublication::new(
            ArtifactPublicationId::new(name)?,
            RunId::new(name)?,
            metadata(
                name,
                CausalReference::External {
                    source: CausalId::new("input")?,
                },
            )?,
            budget.clone(),
            WorkspaceUsage::EMPTY,
        )?)
    };
    let saved = input("saved")?;
    store.begin_publication(&saved)?;
    store.write_chunk(saved.publication(), 0, b"draft")?;
    store.commit_publication(saved.publication())?;
    let aborted = input("aborted")?;
    store.begin_publication(&aborted)?;
    store.abort_publication(aborted.publication())?;

    // Both open writes reserve their full sizes despite the committed digest,
    // different owner domains, a partial upload and a replayed begin.
    let draft = input("pending")?;
    store.begin_publication(&draft)?;
    store.write_chunk(draft.publication(), 0, b"dr")?;
    store.begin_publication(&draft)?;
    let host = PeerId::new("host")?;
    let invocation = InvocationId::new("call")?;
    let served = BeginArtifactPublication::for_host_invocation(
        ArtifactPublicationId::new("served")?,
        host.clone(),
        invocation.clone(),
        metadata(
            "served",
            CausalReference::HostInvocation { host, invocation },
        )?,
        budget,
        WorkspaceUsage::EMPTY,
    )?;
    store.begin_publication(&served)?;
    assert_eq!(store.workflow_storage_usage()?.pending_artifact_bytes, 10);
    drop(store);
    previous_format(&Database::open(&file)?, 32)?;
    let verify = || inspect(&config, scratch.path(), project, check);
    verify()?;
    for pending in [0, 5, 15] {
        set_pending(&file, pending)?;
        let before = std::fs::read(&file)?;
        let result = verify();
        assert!(
            matches!(&result, Err(PersistenceError::Storage {
            class: StorageFailureClass::Corruption, message
        }) if message == "pending artifact bytes differ from writable publications"),
            "{result:?}"
        );
        assert_eq!(std::fs::read(&file)?, before);
    }
    Ok(())
}
