//! Stage an old generation under the same exclusive file ownership as backup.
//! Only the guarded destination is ever opened by redb.
mod activation;
mod generation;
mod seal;

use super::{MAX_OFFLINE_DATABASE_BYTES, backup, paths, refuse_inspection_clone};
use crate::{
    RedbStoreConfig, error,
    store::{DATABASE_FILENAME, schema::ConversionSource},
};
pub use generation::{ConversionOperation, ConversionReport};
use milkdrift_blueprint::TaskId;
use milkdrift_persistence::{
    LegacyWorkflowSnapshot, PersistenceError, WorkflowImport, WorkflowPage, WorkflowReader,
    WorkflowSnapshot, WorkflowStore,
};
use redb::{Database, ReadableTableMetadata, StorageBackend, backends::FileBackend};
use std::io;
use std::{collections::BTreeMap, fs, path::Path};
use tempfile::NamedTempFile;

/// An isolated conversion input. The original owner stays locked until this
/// handle drops. Staging alone never grants the destination permission to serve.
pub struct LegacyCopy {
    database: Database,
    format: ConversionSource,
    _source: FileBackend,
    digest: String,
    directories: Vec<String>,
    files: Vec<backup::FileEntry>,
}

impl LegacyCopy {
    /// Copy a stopped generation into a new directory under a private parent.
    /// Check every copied file, then apply physical 19's metadata adoption to
    /// the copy if needed. No execution, recovery or retention runs here.
    ///
    /// # Errors
    /// Rejects live, inspection-only or incompatible sources, unsafe paths,
    /// existing destinations, failed writes and checksum or metadata failures.
    /// An interrupted destination is guarded and must not be used for execution.
    pub fn stage(config: &RedbStoreConfig, destination: &Path) -> Result<Self, PersistenceError> {
        config.active_limits.validate_limits()?;
        crate::task::management::validate_limits(config.workflow_limits)?;
        paths::directory(&config.root)?;
        let root = fs::canonicalize(&config.root).map_err(error::io)?;
        refuse_inspection_clone(&root)?;
        let source = FileBackend::new(paths::read_file(&root.join(DATABASE_FILENAME))?)
            .map_err(error::database)?;
        let bytes = source.len().map_err(error::io)?;
        if bytes == 0 || bytes > MAX_OFFLINE_DATABASE_BYTES {
            return Err(error::corruption(
                "conversion source exceeds database copy bounds",
            ));
        }
        let (directories, files) =
            backup::copy_generation(&root, &source, bytes, destination, backup::CONVERSION_GUARD)?;
        let entry = files
            .iter()
            .find(|file| file.path == DATABASE_FILENAME)
            .filter(|file| file.bytes == bytes)
            .ok_or_else(|| error::corruption("conversion inventory lost the database"))?;
        let database =
            Database::open(destination.join(DATABASE_FILENAME)).map_err(error::database)?;
        let format = crate::store::schema::prepare_conversion(&database, config.faults.as_ref())?;
        Ok(Self {
            database,
            format,
            _source: source,
            digest: entry.blake3.clone(),
            directories,
            files,
        })
    }

    /// Convert one historical workflow at a time on a temporary, guarded copy.
    /// Check row digests and compare exact receipt bytes. After reopening, check
    /// the records outside the task projection and every copied file outside redb
    /// against their staged contents, including unfinished execution work.
    /// Return the original database fingerprint and verified workflow and workflow command
    /// receipt counts. Storage approvals are verified separately.
    /// Planners through physical 43 require individual review, even when a frozen start has
    /// yet to reply. Check the original work index before adding missing
    /// holds. Park automatic assessment and preserve unrelated retry times.
    /// From physical 26 onward retain binding history. Keep the individual
    /// execution records from 27 onward and check the work index from 28.
    /// Physical 29 already tracks unconfirmed executor releases. Preserve
    /// those records, including any acknowledgments. Earlier formats need
    /// a conservative release retry for each terminal dispatch.
    /// Separate closed admissions and retain only observed decisions at cutover.
    /// Physical 30 already has these records. Preserve the sequence and links
    /// and build references from the original tasks and supplied values.
    /// Physical 31 already stores those links. Keep the invocation records
    /// and remove settled entries from the active proof lists.
    /// Physical 32 through 34 already keep closed proofs separately. Runtime
    /// checks the saved work index against the copied tasks, including closed
    /// corrective lineages from 33. Through physical 33 the workflow account
    /// starts with the accepted limits. Physical 34 retains its prior approvals.
    /// Conversion counts open starts and indexes wake and release obligations
    /// without granting a renewal or changing spending. The index reader
    /// receives the source format so it can also verify physical 36's
    /// pending fan-out and physical 37's active charges. Physical 38
    /// already has closed roots, including those with no failures. Compare
    /// each count with the original and retain the exact rows. Preserve
    /// physical 39's approved limits and every original approval. Physical
    /// 40 already records compact settlements. Keep their evidence intact
    /// and queue only the remaining settled detail for review. Keep expiry
    /// disabled through physical 40 pending an authorized review. Physical
    /// 41 keeps its original queue, period and approvals. Physical 42
    /// also keeps steering decisions and recent acceptances. Physical 43
    /// retains peer bindings and pending lookups. Earlier sources cannot
    /// supply peer bindings for their starts. Physical 44 retains review grants,
    /// active reviewers and pending planner replies. Physical 45 also preserves
    /// project registrations, receipts and associations. Physical 46 keeps
    /// its catalog, method uses, receipts and source snapshots. No source
    /// can supply a project attachment to a worker. All sources must
    /// fit the queue and the reserve for the next storage increase.
    /// An index returned by either earlier projection must also match the rows.
    /// Once the copy reopens, `verify_workflow` must check each snapshot against
    /// the task rows, inputs and receipts the current runtime will read.
    ///
    /// # Errors
    /// Refuses unsafe scratch, unsupported generations, damaged envelopes, counter
    /// disagreements or a refusal from either the historical or current reader.
    pub fn inspect_tasks(
        config: &RedbStoreConfig,
        scratch: &Path,
        project: impl FnMut(LegacyWorkflowSnapshot) -> Result<WorkflowImport, PersistenceError>,
        project_addressed: impl FnMut(
            WorkflowSnapshot,
            BTreeMap<TaskId, serde_json::Value>,
        ) -> Result<WorkflowImport, PersistenceError>,
        index: impl FnMut(
            &dyn WorkflowReader,
            WorkflowSnapshot,
            u32,
        )
            -> Result<milkdrift_persistence::WorkflowIndexUpgrade, PersistenceError>,
        verify_workflow: impl FnMut(
            &dyn WorkflowReader,
            WorkflowSnapshot,
        ) -> Result<(), PersistenceError>,
    ) -> Result<(String, u64, u64), PersistenceError> {
        let root = &config.root;
        paths::private_directory(scratch)?;
        paths::directory(root)?;
        if fs::canonicalize(scratch)
            .map_err(error::io)?
            .starts_with(fs::canonicalize(root).map_err(error::io)?)
        {
            return Err(error::corruption(
                "conversion scratch must be outside the source",
            ));
        }
        let temporary = tempfile::Builder::new()
            .prefix("milkdrift-legacy-")
            .tempdir_in(scratch)
            .map_err(error::io)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o700))
                .map_err(error::io)?;
        }
        let destination = temporary.path().join("generation");
        let copy = Self::stage(config, &destination)?;
        // Physical 19 has acquired its two empty daemon tables. From here on,
        // only the task projection, its balance and the format keys can change.
        let before = copy.database.begin_read().map_err(error::redb)?;
        let source = copy.database.begin_read().map_err(error::redb)?;
        let (workflows, receipts) = prepare_copy(
            (copy.format, source),
            &copy.database,
            config,
            project,
            project_addressed,
            index,
            |_| Ok(()),
        )?;
        let preserved = verify_preserved(
            &before,
            &copy.database.begin_read().map_err(error::redb)?,
            copy.format,
        )?;
        drop(before);
        // Close redb, retaining the original file lock. Reopen through the
        // ordinary offline owner to verify the committed copy and its blobs.
        drop(copy.database);
        let converted = super::OfflineStore::open(&destination, temporary.path())?;
        if crate::schema::preserved_digest(
            &converted.store.database.begin_read().map_err(error::redb)?,
            copy.format,
        )? != preserved
        {
            return Err(error::corruption(
                "conversion changed records outside the task projection",
            ));
        }
        backup::verify_conversion_files(&destination, &copy.directories, &copy.files)?;
        crate::task::addressed::check_current(&converted.store.database, config, copy.format)?;
        verify_readers(&converted, workflows, verify_workflow)?;
        Ok((copy.digest, workflows, receipts))
    }

    /// Fingerprint of the source database before opening the private copy.
    #[must_use]
    pub fn source_digest(&self) -> &str {
        &self.digest
    }
}

// A disposable inspection and a resumable activation must agree on which
// evidence is already addressed and which records need a runtime projection.
fn prepare_copy(
    (format, source): (ConversionSource, redb::ReadTransaction),
    database: &Database,
    config: &RedbStoreConfig,
    project: impl FnMut(LegacyWorkflowSnapshot) -> Result<WorkflowImport, PersistenceError>,
    project_addressed: impl FnMut(
        WorkflowSnapshot,
        BTreeMap<TaskId, serde_json::Value>,
    ) -> Result<WorkflowImport, PersistenceError>,
    index: impl FnMut(
        &dyn WorkflowReader,
        WorkflowSnapshot,
        u32,
    ) -> Result<milkdrift_persistence::WorkflowIndexUpgrade, PersistenceError>,
    bind: impl FnOnce(blake3::Hash) -> Result<(), PersistenceError>,
) -> Result<(u64, u64), PersistenceError> {
    use crate::task::{addressed, conversion};
    let projected = match format {
        ConversionSource::WithAssessments
        | ConversionSource::WithProjects
        | ConversionSource::WithMethods => {
            // This layout needs no task changes, including to pending reviews.
            let count = |table| {
                source
                    .open_table(table)
                    .map_err(error::redb)?
                    .len()
                    .map_err(error::redb)
            };
            let counts = (
                count(crate::schema::TASK_WORKFLOWS)?,
                count(crate::schema::TASK_RECEIPTS)?,
            );
            conversion::publish(
                database,
                config,
                database.begin_write().map_err(error::redb)?,
                format as u64,
                bind,
            )?;
            return Ok(counts);
        }
        ConversionSource::InlineTasks => conversion::convert(database, source, config, project),
        ConversionSource::AddressedTasks => {
            addressed::convert(database, source, config, project_addressed)
        }
        ConversionSource::WithInputs => addressed::convert_with_inputs(database, source, config),
        ConversionSource::WithFacts
        | ConversionSource::WithWorkIndex
        | ConversionSource::WithSettlements
        | ConversionSource::WithDecisions
        | ConversionSource::WithReferences
        | ConversionSource::WithOpenProofs
        | ConversionSource::WithLineageAccounts
        | ConversionSource::WithRenewals
        | ConversionSource::WithWakes
        | ConversionSource::WithFanout
        | ConversionSource::WithActiveLoad
        | ConversionSource::WithClosedLineages
        | ConversionSource::WithStorageApprovals
        | ConversionSource::WithRetention
        | ConversionSource::WithExpiryQueue
        | ConversionSource::WithSteering
        | ConversionSource::WithPeerRequests => addressed::with_facts(source, format),
    }?;
    conversion::finish(database, config, projected, index, bind)
}

fn verify_preserved(
    source: &redb::ReadTransaction,
    converted: &redb::ReadTransaction,
    format: ConversionSource,
) -> Result<crate::schema::Preserved, PersistenceError> {
    if format < ConversionSource::WithAssessments {
        return crate::task::conversion::verify_preserved(source, converted, format);
    }
    let expected = crate::schema::preserved_digest(source, format)?;
    if expected != crate::schema::preserved_digest(converted, format)? {
        return Err(error::corruption(
            "adding empty tables changed retained evidence",
        ));
    }
    Ok(expected)
}

fn verify_readers(
    converted: &super::OfflineStore,
    workflows: u64,
    mut verify_workflow: impl FnMut(
        &dyn WorkflowReader,
        WorkflowSnapshot,
    ) -> Result<(), PersistenceError>,
) -> Result<(), PersistenceError> {
    let (_, _, failures) = backup::verify_readers(converted)?;
    if failures != 0 {
        return Err(error::corruption(
            "converted copy failed retained document or artifact checks",
        ));
    }
    let mut remaining = workflows;
    let mut after = None;
    loop {
        let page = converted.store.workflows(after.as_deref(), 32)?;
        remaining = remaining_after(&page, after.as_deref(), remaining)?;
        for snapshot in page.items {
            verify_workflow(&converted.store, snapshot)?;
        }
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    Ok(())
}

// Require one no-replace rename. A hard-link fallback could leave two names
// after a crash, making the fence fail the single-owner check on restart.
#[cfg(any(
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android",
    target_os = "redox"
))]
fn publish(mut staged: NamedTempFile, marker: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, staged.path(), CWD, marker, RenameFlags::NOREPLACE)?;
    staged.disable_cleanup(true);
    Ok(())
}

#[cfg(windows)]
fn publish(staged: NamedTempFile, marker: &Path) -> io::Result<()> {
    staged
        .persist_noclobber(marker)
        .map(drop)
        .map_err(|cause| cause.error)
}

#[cfg(not(any(
    windows,
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android",
    target_os = "redox"
)))]
fn publish(_staged: NamedTempFile, _marker: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "atomic conversion fencing is unavailable",
    ))
}

// The source count bounds the scan. Even a short page must advance to its
// last identity until the entire inventory has passed the current reader.
fn remaining_after(
    page: &WorkflowPage,
    after: Option<&str>,
    mut remaining: u64,
) -> Result<u64, PersistenceError> {
    let mut previous = after;
    for snapshot in &page.items {
        let id = snapshot.workflow.as_str();
        if previous.is_some_and(|last| id <= last) {
            return Err(error::corruption("converted workflows are out of order"));
        }
        previous = Some(id);
        remaining = remaining
            .checked_sub(1)
            .ok_or_else(|| error::corruption("converted copy has extra workflows"))?;
    }
    match page.next.as_deref() {
        None if remaining == 0 => Ok(0),
        Some(cursor) if remaining > 0 && !page.items.is_empty() && Some(cursor) == previous => {
            Ok(remaining)
        }
        _ => Err(error::corruption(
            "converted workflow continuation disagrees with the source inventory",
        )),
    }
}

#[test]
fn converted_pages_must_advance_and_exhaust_the_original_inventory()
-> Result<(), Box<dyn std::error::Error>> {
    let snapshot = super::tests::receipt("first", b"initial")?.snapshot;
    let id = snapshot.workflow.as_str();
    let mut page = WorkflowPage {
        items: vec![],
        next: None,
    };
    assert_eq!(remaining_after(&page, None, 0)?, 0);
    assert!(remaining_after(&page, None, 1).is_err());
    page.next = Some(id.to_owned());
    assert!(remaining_after(&page, Some(id), 1).is_err());
    page.items.push(snapshot.clone());
    assert_eq!(remaining_after(&page, None, 2)?, 1);
    assert!(remaining_after(&page, Some(id), 2).is_err());
    assert!(remaining_after(&page, None, 1).is_err());
    page.next = Some("skipped".into());
    assert!(remaining_after(&page, None, 2).is_err());
    page.next = None;
    assert_eq!(remaining_after(&page, None, 1)?, 0);
    assert!(remaining_after(&page, None, 0).is_err());
    page.items.push(snapshot);
    assert!(remaining_after(&page, None, 2).is_err());
    Ok(())
}
