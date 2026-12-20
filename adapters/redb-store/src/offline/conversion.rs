//! Stage an old generation under the same exclusive file ownership as backup.
//! Only the guarded destination is ever opened by redb.
use super::{MAX_OFFLINE_DATABASE_BYTES, backup, paths, refuse_inspection_clone};
use crate::{
    RedbStoreConfig, error,
    store::{DATABASE_FILENAME, schema::ConversionSource},
};
use milkdrift_blueprint::TaskInputValue;
use milkdrift_persistence::PersistenceError;
use redb::{Database, StorageBackend, backends::FileBackend};
use std::{collections::BTreeMap, fs, path::Path};

/// An isolated conversion input. The original owner stays locked until this
/// handle drops. Staging alone never grants the destination permission to serve.
pub struct LegacyCopy {
    database: Database,
    format: ConversionSource,
    _source: FileBackend,
    digest: String,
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
        let (_, inventory) =
            backup::copy_generation(&root, &source, bytes, destination, "conversion-incomplete")?;
        let entry = inventory
            .into_iter()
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
            digest: entry.blake3,
        })
    }

    /// Convert one historical workflow at a time on a temporary, guarded copy.
    /// Check row digests and compare exact receipt bytes. Return the original
    /// database fingerprint and verified workflow and receipt counts.
    /// Runtime projects the original inline tasks or extracts the current supplied
    /// values from an already addressed workflow, according to the checked format.
    ///
    /// # Errors
    /// Refuses unsafe scratch, unsupported generations, damaged envelopes, counter
    /// disagreements and any task refused by the supplied historical reader.
    pub fn inspect_tasks(
        config: &RedbStoreConfig,
        scratch: &Path,
        verify: impl FnMut(
            milkdrift_persistence::LegacyWorkflowSnapshot,
        ) -> Result<milkdrift_persistence::WorkflowImport, PersistenceError>,
        upgrade_inputs: impl FnMut(
            &mut milkdrift_persistence::WorkflowSnapshot,
        )
            -> Result<BTreeMap<String, TaskInputValue>, PersistenceError>,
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
        let (workflows, receipts) = match copy.format {
            ConversionSource::InlineTasks => {
                crate::task::conversion::convert(&copy.database, config, verify)?
            }
            ConversionSource::AddressedTasks => {
                crate::task::addressed::convert(&copy.database, config, upgrade_inputs)?
            }
        };
        // Close redb, retaining the original file lock. Reopen through the
        // ordinary offline owner to verify the committed copy and its blobs.
        drop(copy.database);
        let converted = super::OfflineStore::open(&destination, temporary.path())?;
        let (_, _, failures) = backup::verify_readers(&converted)?;
        if failures != 0 {
            return Err(error::corruption(
                "converted copy failed retained document or artifact checks",
            ));
        }
        Ok((copy.digest, workflows, receipts))
    }

    /// Fingerprint of the source database before opening the private copy.
    #[must_use]
    pub fn source_digest(&self) -> &str {
        &self.digest
    }
}
