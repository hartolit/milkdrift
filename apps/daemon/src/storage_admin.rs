//! Explicit OS-owner operations, outside runtime/configuration/credential composition.
mod scan;

use clap::{Args, Subcommand, ValueEnum};
use milkdrift_persistence::PageSize;
use milkdrift_redb_store::offline::{
    BackupProducer, ConversionOperation, InspectionFamily, LegacyCopy, OfflineStore,
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::PathBuf,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Args)]
pub(super) struct Arguments {
    /// Existing stopped data root; no schema or missing root is initialized.
    #[arg(long)]
    root: PathBuf,
    /// Existing private directory outside the source for the temporary database copy.
    #[arg(long)]
    scratch: PathBuf,
    #[command(subcommand)]
    operation: Operation,
}

#[derive(Subcommand)]
enum Operation {
    /// Check task and receipt evidence on a temporary copy of a physical 19, 20 or 25 through 35 store.
    CheckLegacyTasks,
    /// Prepare or resume a private converted generation without enabling execution.
    PrepareTaskConversion {
        /// Directory under a private parent, outside the stopped source.
        #[arg(long)]
        destination: PathBuf,
    },
    /// Permanently fence the stopped source and release the verified converted generation.
    ActivateTaskConversion {
        /// Same guarded directory returned by preparation.
        #[arg(long)]
        destination: PathBuf,
        /// Original database BLAKE3 reported by preparation.
        #[arg(long)]
        source_digest: String,
        /// Converted database BLAKE3 reported by preparation.
        #[arg(long)]
        destination_digest: String,
    },
    /// Schema, durable clock and table counts; no whole-history logical scan.
    Overview,
    /// Bounded redacted lease/account/receipt/peer/artifact records.
    Records {
        #[arg(long, value_enum)]
        family: Family,
        #[arg(long, default_value_t = 32, value_parser = clap::value_parser!(u32).range(1..=128))]
        limit: u32,
        #[arg(long)]
        after: Option<String>,
        #[arg(long)]
        hash_artifacts: bool,
    },
    /// Explicit resumable integrity scan; choose artifact hashing deliberately.
    Scan {
        #[arg(long, default_value_t = 32, value_parser = clap::value_parser!(u32).range(1..=128))]
        limit: u32,
        #[arg(long)]
        after: Option<String>,
        #[arg(long)]
        hash_artifacts: bool,
    },
    /// Copy a complete stopped generation and verify all files/current readers.
    Backup {
        #[arg(long)]
        destination: PathBuf,
    },
    /// Verify a completed backup's exact inventory, file digests and current readers.
    VerifyBackup,
    /// Verify then restore into a new, inspection-only directory.
    Restore {
        #[arg(long)]
        destination: PathBuf,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Family {
    Workflows,
    Receipts,
    Peers,
    PeerTombstones,
    Artifacts,
    Managed,
}
impl From<Family> for InspectionFamily {
    fn from(value: Family) -> Self {
        match value {
            Family::Workflows => Self::Workflows,
            Family::Receipts => Self::Receipts,
            Family::Peers => Self::Peers,
            Family::PeerTombstones => Self::PeerTombstones,
            Family::Artifacts => Self::Artifacts,
            Family::Managed => Self::Managed,
        }
    }
}

fn invalid_history(
    error: milkdrift_runtime::RuntimeError,
) -> milkdrift_persistence::PersistenceError {
    milkdrift_persistence::PersistenceError::InvalidDocument(error.to_string())
}

pub(super) fn run(arguments: Arguments) -> Result<()> {
    let Arguments {
        root,
        scratch,
        operation,
    } = arguments;
    let report = match operation {
        Operation::CheckLegacyTasks => conversion(&root, &scratch, None)?,
        Operation::PrepareTaskConversion { destination } => conversion(
            &root,
            &scratch,
            Some(ConversionOperation::Prepare {
                destination: &destination,
            }),
        )?,
        Operation::ActivateTaskConversion {
            destination,
            source_digest,
            destination_digest,
        } => conversion(
            &root,
            &scratch,
            Some(ConversionOperation::Activate {
                destination: &destination,
                source_digest: &source_digest,
                destination_digest: &destination_digest,
            }),
        )?,
        Operation::VerifyBackup => backup_report(OfflineStore::verify_backup(&root, &scratch)?),
        Operation::Restore { destination } => {
            backup_report(OfflineStore::restore(&root, &destination, &scratch)?)
        }
        operation => {
            let store = OfflineStore::open(&root, &scratch)?;
            let data = match operation {
                Operation::Overview => serde_json::to_value(store.overview()?)?,
                Operation::Records {
                    family,
                    limit,
                    after,
                    hash_artifacts,
                } => serde_json::to_value(store.inspect(
                    family.into(),
                    PageSize::new(limit)?,
                    after.as_deref(),
                    hash_artifacts,
                )?)?,
                Operation::Scan {
                    limit,
                    after,
                    hash_artifacts,
                } => scan::page(&store, limit, after.as_deref(), hash_artifacts)?,
                Operation::Backup { destination } => {
                    backup_report(store.backup(&destination, &scratch, producer()?)?)
                }
                Operation::CheckLegacyTasks
                | Operation::PrepareTaskConversion { .. }
                | Operation::ActivateTaskConversion { .. }
                | Operation::VerifyBackup
                | Operation::Restore { .. } => {
                    return Err("invalid maintenance dispatch".into());
                }
            };
            json!({"source_database_blake3": store.database_digest(), "data": data})
        }
    };
    let bytes =
        serde_json::to_vec_pretty(&json!({"schema_version": 1, "kind": "inspection_report",
        "execution_authorized": false, "report": report}))?;
    if bytes.len() > 8 * 1024 * 1024 {
        return Err("diagnostic report exceeds 8 MiB; select a smaller page".into());
    }
    let mut output = std::io::stdout().lock();
    output.write_all(&bytes)?;
    writeln!(output)?;
    Ok(())
}

fn conversion(
    root: &std::path::Path,
    scratch: &std::path::Path,
    operation: Option<ConversionOperation<'_>>,
) -> Result<Value> {
    use milkdrift_persistence::{WorkflowReader, WorkflowSnapshot};
    use milkdrift_runtime::WorkflowRecord;
    let config = milkdrift_redb_store::RedbStoreConfig::new(root);
    let inline = |snapshot| WorkflowRecord::project_legacy(snapshot).map_err(invalid_history);
    let addressed =
        |snapshot, rows| WorkflowRecord::project_addressed(snapshot, rows).map_err(invalid_history);
    let index = |reader: &dyn WorkflowReader, snapshot: WorkflowSnapshot, physical: u32| {
        WorkflowRecord::upgrade_work_index(reader, snapshot, physical).map_err(invalid_history)
    };
    let verify = |reader: &dyn WorkflowReader, snapshot: WorkflowSnapshot| {
        WorkflowRecord::verify_import(reader, snapshot).map_err(invalid_history)
    };
    if let Some(operation) = operation {
        let report = LegacyCopy::convert_tasks(
            &config, scratch, operation, inline, addressed, index, verify,
        )?;
        return Ok(serde_json::to_value(report)?);
    }
    let (digest, workflows, receipts) =
        LegacyCopy::inspect_tasks(&config, scratch, inline, addressed, index, verify)?;
    Ok(
        json!({"source_database_blake3": digest, "workflows_checked": workflows, "receipts_checked": receipts}),
    )
}

fn backup_report(manifest: milkdrift_redb_store::offline::BackupManifest) -> Value {
    json!({"copy_complete": manifest.complete, "source_database_blake3": manifest.source_database_digest,
        "producer": manifest.producer, "storage_schema": manifest.storage_schema, "document_format": manifest.document_format,
        "clock_high_water_unix_ms": manifest.clock_high_water_unix_ms,
        "documents_checked": manifest.documents_checked, "artifacts_checked": manifest.artifacts_checked,
        "integrity_failures": manifest.integrity_failures,
        "disposition": "preserved inspection-only generation; unresolved effects remain unresolved"})
}

fn producer() -> Result<BackupProducer> {
    let mut file = std::fs::File::open(std::env::current_exe()?)?;
    let mut digest = blake3::Hasher::new();
    let mut buffer = vec![0; 1024 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(
            buffer
                .get(..count)
                .ok_or("binary read exceeded its buffer")?,
        );
    }
    Ok(BackupProducer {
        version: env!("CARGO_PKG_VERSION").into(),
        binary_digest: digest.finalize().to_hex().to_string(),
        source_revision: option_env!("MILKDRIFT_SOURCE_REVISION")
            .unwrap_or("unavailable; binary digest is authoritative producer identity")
            .into(),
    })
}
