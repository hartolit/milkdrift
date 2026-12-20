//! Stage an old generation under the same exclusive file ownership as backup.
//! Only the guarded destination is ever opened by redb.
use super::{MAX_OFFLINE_DATABASE_BYTES, backup, paths, refuse_inspection_clone};
use crate::{RedbStoreConfig, error, store::DATABASE_FILENAME};
use milkdrift_persistence::PersistenceError;
use redb::{Database, StorageBackend, backends::FileBackend};
use std::{fs, path::Path};

/// An isolated conversion input. The original owner stays locked until this
/// handle drops. Staging alone never grants the destination permission to serve.
pub struct LegacyCopy {
    _database: Database,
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
        crate::store::schema::adopt_daemon_metadata(&database, config.faults.as_ref())?;
        Ok(Self {
            _database: database,
            _source: source,
            digest: entry.blake3,
        })
    }

    /// Fingerprint of the source database before opening the private copy.
    #[must_use]
    pub fn source_digest(&self) -> &str {
        &self.digest
    }
}
