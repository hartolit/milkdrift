//! The stopped owner stays locked throughout verification and release. A
//! separate reference copy keeps the original read transaction available
//! even after an interrupted destination has replaced some workflow rows.
use super::{LegacyCopy, activation, backup, paths, seal::Seal, verify_readers};
use crate::{
    RedbStoreConfig, error,
    offline::{self, MAX_OFFLINE_DATABASE_BYTES, OfflineStore, refuse_inspection_clone},
    schema::{
        self, METADATA, SCHEMA_VERSION_KEY, STORAGE_SCHEMA_VERSION, TASK_RECEIPTS, TASK_WORKFLOWS,
    },
    store::{
        DATABASE_FILENAME,
        schema::{ConversionSource, prepare_conversion},
    },
    task::{addressed, conversion},
};
use milkdrift_blueprint::TaskId;
use milkdrift_persistence::{
    LegacyWorkflowSnapshot, PersistenceError, WorkflowImport, WorkflowReader, WorkflowSnapshot,
};
use redb::{Database, ReadableTableMetadata, StorageBackend, backends::FileBackend};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

/// File-owner decision about a stopped historical generation. Preparation
/// never enables service. Activation requires both hashes from that check.
#[derive(Clone, Copy)]
pub enum ConversionOperation<'a> {
    /// Start or resume a private guarded copy from this exact source.
    Prepare {
        /// New directory under an existing private parent, or the interrupted copy.
        destination: &'a Path,
    },
    /// Permanently fence the old owner before releasing the verified copy.
    Activate {
        /// Same private directory selected during preparation.
        destination: &'a Path,
        /// Original database fingerprint returned by preparation.
        source_digest: &'a str,
        /// Converted database fingerprint returned by preparation.
        destination_digest: &'a str,
    },
}

/// Verified inventory of the two databases. No operation here starts a host.
#[derive(Debug, serde::Serialize)]
pub struct ConversionReport {
    /// Original database fingerprint, before any housekeeping.
    pub source_database_blake3: String,
    /// Fingerprint of the closed database in the private destination.
    pub destination_database_blake3: String,
    /// Number of workflows checked through current readers.
    pub workflows_checked: u64,
    /// Number of receipts checked against the original.
    pub receipts_checked: u64,
    /// The source fence is in place and the destination guard has been lifted.
    pub activated: bool,
}

impl LegacyCopy {
    /// Resume conversion under exclusive file-owner authority or activate the
    /// exact verified generation. Keep the historical daemon quiescent and its
    /// original data root intact. A failure during activation can leave both
    /// generations fenced. Retry with the same hashes while the target is guarded.
    ///
    /// # Errors
    /// Refuses changed evidence, unsupported storage, missing progress, unsafe
    /// paths, lock conflicts, insufficient capacity or a failed reader or sync.
    /// After source fencing, recovery must proceed forward to the same target.
    pub fn convert_tasks(
        config: &RedbStoreConfig,
        scratch: &Path,
        operation: ConversionOperation<'_>,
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
    ) -> Result<ConversionReport, PersistenceError> {
        config.active_limits.validate_limits()?;
        crate::task::management::validate_limits(config.workflow_limits)?;
        let destination = match operation {
            ConversionOperation::Prepare { destination } => {
                refuse_inspection_clone(&config.root)?;
                destination
            }
            ConversionOperation::Activate {
                destination,
                source_digest,
                destination_digest,
            } => {
                activation::check_source(
                    &config.root,
                    destination,
                    source_digest,
                    destination_digest,
                )?;
                destination
            }
        };
        let original = Original::open(config, scratch, destination)?;
        let seal = Seal::new(destination, &original.digest)?;
        let started = seal.started()?;
        let preparing = matches!(operation, ConversionOperation::Prepare { .. });
        if preparing {
            refuse_inspection_clone(&original.root)?;
        }
        let (directories, files) = if started {
            backup::verify_source(&original.root, &original.lock, original.bytes, destination)?
        } else if preparing {
            let inventory = backup::resume_generation(
                &original.root,
                &original.lock,
                original.bytes,
                destination,
            )?;
            seal.start()?;
            inventory
        } else {
            return Err(error::corruption(
                "activation requires a prepared conversion",
            ));
        };
        backup::verify_conversion_files(destination, &directories, &files)?;
        let source = original.reference.begin_read().map_err(error::redb)?;
        let preserved = schema::preserved_digest(&source, original.format)?;
        let workflows = source
            .open_table(TASK_WORKFLOWS)
            .map_err(error::redb)?
            .len()
            .map_err(error::redb)?;
        let receipts = source
            .open_table(TASK_RECEIPTS)
            .map_err(error::redb)?
            .len()
            .map_err(error::redb)?;
        if preparing {
            let database =
                Database::open(destination.join(DATABASE_FILENAME)).map_err(error::database)?;
            if original.needs_projection(&database, config)? {
                let projected = match original.format {
                    ConversionSource::InlineTasks => {
                        conversion::convert(&database, source, config, project)?
                    }
                    ConversionSource::AddressedTasks => {
                        addressed::convert(&database, source, config, project_addressed)?
                    }
                    ConversionSource::WithInputs => {
                        addressed::convert_with_inputs(&database, source, config)?
                    }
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
                    | ConversionSource::WithClosedLineages => {
                        addressed::with_facts(source, original.format)?
                    }
                };
                conversion::finish(&database, config, projected, index, |digest| {
                    seal.bind(digest)
                })?;
            }
            drop(database);
        }
        let inspected = OfflineStore::open(destination, scratch)?;
        let selected = inspected.store.database.begin_read().map_err(error::redb)?;
        seal.verify(conversion::read_digest(&selected)?)?;
        if schema::preserved_digest(&selected, original.format)? != preserved {
            return Err(error::corruption("conversion changed retained evidence"));
        }
        addressed::check_current(&inspected.store.database, config)?;
        backup::verify_conversion_files(destination, &directories, &files)?;
        verify_readers(&inspected, workflows, verify_workflow)?;
        if let ConversionOperation::Activate {
            source_digest,
            destination_digest,
            ..
        } = operation
        {
            if source_digest != original.digest || destination_digest != inspected.database_digest {
                return Err(error::corruption(
                    "the selected conversion no longer matches the checked databases",
                ));
            }
            activation::activate(
                &original.root,
                destination,
                source_digest,
                destination_digest,
            )?;
        }
        Ok(ConversionReport {
            source_database_blake3: original.digest,
            destination_database_blake3: inspected.database_digest,
            workflows_checked: workflows,
            receipts_checked: receipts,
            activated: !preparing,
        })
    }
}

struct Original {
    reference: Database,
    _scratch: tempfile::TempDir,
    root: PathBuf,
    lock: FileBackend,
    bytes: u64,
    digest: String,
    format: ConversionSource,
}

impl Original {
    fn open(
        config: &RedbStoreConfig,
        scratch: &Path,
        destination: &Path,
    ) -> Result<Self, PersistenceError> {
        paths::directory(&config.root)?;
        paths::private_directory(scratch)?;
        let root = fs::canonicalize(&config.root).map_err(error::io)?;
        let scratch = fs::canonicalize(scratch).map_err(error::io)?;
        let parent = destination
            .parent()
            .ok_or_else(|| error::corruption("conversion requires a private parent"))?;
        paths::private_directory(parent)?;
        let directory = fs::canonicalize(parent).map_err(error::io)?.join(
            destination
                .file_name()
                .ok_or_else(|| error::corruption("missing conversion destination"))?,
        );
        if scratch.starts_with(&root)
            || scratch.starts_with(&directory)
            || directory.starts_with(&root)
            || root.starts_with(&directory)
        {
            return Err(error::corruption(
                "conversion scratch or destination overlaps the source or its copy",
            ));
        }
        let lock = FileBackend::new(paths::read_file(&root.join(DATABASE_FILENAME))?)
            .map_err(error::database)?;
        let bytes = lock.len().map_err(error::io)?;
        if !(1..=MAX_OFFLINE_DATABASE_BYTES).contains(&bytes) {
            return Err(error::corruption(
                "conversion source exceeds database copy bounds",
            ));
        }
        let temporary = tempfile::Builder::new()
            .prefix("milkdrift-reference-")
            .tempdir_in(scratch)
            .map_err(error::io)?;
        backup::write_guard(temporary.path(), "conversion-reference")?;
        let path = temporary.path().join(DATABASE_FILENAME);
        let digest = offline::copy_database(&lock, &path, bytes)?;
        let reference = Database::open(path).map_err(error::database)?;
        // Fault injection belongs to the durable destination, never to the
        // read-only reference we can reconstruct from the original owner.
        let format = prepare_conversion(&reference, &crate::fault::NoFaults)?;
        Ok(Self {
            reference,
            _scratch: temporary,
            root,
            lock,
            bytes,
            digest,
            format,
        })
    }

    fn needs_projection(
        &self,
        db: &Database,
        config: &RedbStoreConfig,
    ) -> Result<bool, PersistenceError> {
        let read = db.begin_read().map_err(error::redb)?;
        let metadata = read.open_table(METADATA).map_err(error::redb)?;
        let version = metadata
            .get(SCHEMA_VERSION_KEY)
            .map_err(error::redb)?
            .ok_or_else(|| error::corruption("conversion lost physical version"))?
            .value();
        if version == STORAGE_SCHEMA_VERSION {
            crate::store::schema::validate_schema(db)?;
            return Ok(false);
        }
        let expected = self.format as u64;
        if conversion::has_progress(&read)? {
            let internal = metadata
                .get(schema::INTERNAL_DOCUMENT_FORMAT_VERSION_KEY)
                .map_err(error::redb)?
                .ok_or_else(|| error::corruption("conversion lost document format"))?
                .value();
            if version != expected || internal != if expected == 20 { 22 } else { expected } {
                return Err(error::corruption("interrupted conversion changed formats"));
            }
        } else if prepare_conversion(db, config.faults.as_ref())? != self.format {
            return Err(error::corruption(
                "conversion source and destination format disagree",
            ));
        }
        Ok(true)
    }
}
