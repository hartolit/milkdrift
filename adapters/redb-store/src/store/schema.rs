use crate::{
    error,
    fault::FaultInjector,
    schema::{
        ARTIFACT_ACCOUNTING, CLOCK_WATERMARK_UNIX_MS_KEY, EVALUATION_PENDING_COUNT_KEY,
        INTERNAL_DOCUMENT_FORMAT_VERSION, INTERNAL_DOCUMENT_FORMAT_VERSION_KEY,
        MANAGED_ACTIVE_COUNT_KEY, MANAGED_ACTIVE_INSTALLATIONS, MANAGED_PENDING_EVALUATIONS,
        METADATA, PEER_EXECUTION_ACCOUNTING, PEER_EXECUTION_GLOBAL_ACCOUNTING_KEY,
        SCHEMA_VERSION_KEY, SECURITY_AUDIT, SECURITY_AUDIT_COUNT_KEY,
        SECURITY_AUDIT_NEXT_SEQUENCE_KEY, STORAGE_SCHEMA_VERSION,
    },
};
use milkdrift_persistence::{PersistenceError, TimestampMillis};
use redb::{Database, ReadableTable, ReadableTableMetadata};

pub(crate) fn validate_format(database: &Database) -> Result<(), PersistenceError> {
    let read = database.begin_read().map_err(error::redb)?;
    require_format(
        &read,
        STORAGE_SCHEMA_VERSION,
        INTERNAL_DOCUMENT_FORMAT_VERSION,
    )?;
    crate::schema::validate_tables(&read)?;
    crate::task::validate_accounting(&read, STORAGE_SCHEMA_VERSION)?;
    crate::task::collection::validate(&read)?;
    crate::task::expiry_queue::validate(&read)?;
    check_headers(&read)?;
    check_settlement_count(&read)
}

fn check_settlement_count(read: &redb::ReadTransaction) -> Result<(), PersistenceError> {
    let count = read
        .open_table(crate::schema::TASK_SETTLEMENTS)
        .map_err(error::redb)?
        .len()
        .map_err(error::redb)?;
    if count
        != read
            .open_table(crate::schema::TASK_WORKFLOWS)
            .map_err(error::redb)?
            .len()
            .map_err(error::redb)?
    {
        return Err(error::corruption(
            "workflow settlement count differs from records",
        ));
    }
    Ok(())
}

fn require_format(
    read: &redb::ReadTransaction,
    physical: u64,
    internal: u64,
) -> Result<(), PersistenceError> {
    let table = read.open_table(METADATA).map_err(error::redb)?;
    for (key, supported, document) in [
        (SCHEMA_VERSION_KEY, physical, "storage"),
        (
            INTERNAL_DOCUMENT_FORMAT_VERSION_KEY,
            internal,
            "redb internal document envelope",
        ),
    ] {
        let found = table
            .get(key)
            .map_err(error::redb)?
            .ok_or_else(|| error::corruption("storage format marker is missing"))?
            .value();
        if found != supported {
            return Err(PersistenceError::UnsupportedVersion {
                document,
                found: u32::try_from(found).unwrap_or(u32::MAX),
                supported: u32::try_from(supported)
                    .map_err(|_| error::corruption("schema exceeds u32"))?,
            });
        }
    }
    Ok(())
}

fn check_headers(read: &redb::ReadTransaction) -> Result<(), PersistenceError> {
    let heads = read
        .open_table(crate::schema::TASK_HEADERS)
        .map_err(error::redb)?;
    let workflows = read
        .open_table(crate::schema::TASK_WORKFLOWS)
        .map_err(error::redb)?;
    if heads.len().map_err(error::redb)? != workflows.len().map_err(error::redb)? {
        return Err(error::corruption(
            "workflow header count differs from records",
        ));
    }
    Ok(())
}

// Each generation retains the preceding tables. Physical 19 first
// acquires the metadata tables on the private copy and joins 20 here.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u64)]
pub(crate) enum ConversionSource {
    InlineTasks = 20,
    AddressedTasks = 25,
    WithInputs = 26,
    WithFacts = 27,
    WithWorkIndex = 28,
    WithSettlements = 29,
    WithDecisions = 30,
    WithReferences = 31,
    WithOpenProofs = 32,
    WithLineageAccounts = 33,
    WithRenewals = 34,
    WithWakes = 35,
    WithFanout = 36,
    WithActiveLoad = 37,
    WithClosedLineages = 38,
    WithStorageApprovals = 39,
    WithRetention = 40,
    WithExpiryQueue = 41,
    WithSteering = 42,
    WithPeerRequests = 43,
    WithAssessments = 44,
    WithProjects = 45,
    WithMethods = 46,
    WithWorkerAttachments = 47,
}

/// Only a private offline copy enters this reader. Physical 19 first gains the
/// daemon metadata families, without changing any existing task or receipt bytes.
pub(crate) fn prepare_conversion(
    database: &Database,
    faults: &dyn FaultInjector,
) -> Result<ConversionSource, PersistenceError> {
    let read = database.begin_read().map_err(error::redb)?;
    let physical = read
        .open_table(METADATA)
        .map_err(error::redb)?
        .get(SCHEMA_VERSION_KEY)
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("missing conversion schema"))?
        .value();
    let format = match physical {
        19 | 20 => {
            require_format(&read, physical, 22)?;
            crate::schema::validate_legacy_tables(&read, physical == 20)?;
            ConversionSource::InlineTasks
        }
        25 => {
            require_format(&read, 25, 25)?;
            crate::schema::validate_addressed_tables(&read)?;
            check_headers(&read)?;
            ConversionSource::AddressedTasks
        }
        26 => {
            require_format(&read, 26, 26)?;
            crate::schema::validate_input_tables(&read)?;
            check_headers(&read)?;
            ConversionSource::WithInputs
        }
        27 | 28 => {
            require_format(&read, physical, physical)?;
            crate::schema::validate_fact_tables(&read)?;
            check_headers(&read)?;
            if physical == 27 {
                ConversionSource::WithFacts
            } else {
                ConversionSource::WithWorkIndex
            }
        }
        29..=47 => {
            require_format(&read, physical, physical)?;
            let source = match physical {
                29 => {
                    crate::schema::validate_settlement_tables(&read)?;
                    ConversionSource::WithSettlements
                }
                35..=37 => {
                    crate::schema::validate_wake_tables(&read)?;
                    match physical {
                        35 => ConversionSource::WithWakes,
                        36 => ConversionSource::WithFanout,
                        _ => ConversionSource::WithActiveLoad,
                    }
                }
                38 => {
                    crate::schema::validate_lineage_tables(&read)?;
                    ConversionSource::WithClosedLineages
                }
                39 => {
                    crate::schema::validate_approval_tables(&read)?;
                    ConversionSource::WithStorageApprovals
                }
                40 => {
                    crate::schema::validate_retention_tables(&read)?;
                    ConversionSource::WithRetention
                }
                41..=47 => {
                    if physical >= 46 {
                        crate::schema::validate_tables(&read)?;
                        crate::project::validate(&read, physical)?;
                        crate::task::method::validate(&read, physical)?;
                    } else if physical == 45 {
                        crate::schema::validate_project_tables(&read)?;
                        crate::project::validate(&read, physical)?;
                    } else {
                        crate::schema::validate_expiry_tables(&read)?;
                    }
                    crate::task::collection::validate(&read)?;
                    crate::task::expiry_queue::validate(&read)?;
                    match physical {
                        41 => ConversionSource::WithExpiryQueue,
                        42 => ConversionSource::WithSteering,
                        43 => ConversionSource::WithPeerRequests,
                        44 => ConversionSource::WithAssessments,
                        45 => ConversionSource::WithProjects,
                        46 => ConversionSource::WithMethods,
                        _ => ConversionSource::WithWorkerAttachments,
                    }
                }
                30 => {
                    crate::schema::validate_decision_tables(&read)?;
                    ConversionSource::WithDecisions
                }
                _ => {
                    crate::schema::validate_reference_tables(&read)?;
                    match physical {
                        31 => ConversionSource::WithReferences,
                        32 => ConversionSource::WithOpenProofs,
                        33 => ConversionSource::WithLineageAccounts,
                        _ => ConversionSource::WithRenewals,
                    }
                }
            };
            check_headers(&read)?;
            check_settlement_count(&read)?;
            source
        }
        _ => {
            return Err(PersistenceError::InvalidDocument(
                "offline conversion requires physical 19, 20 or 25 through 47".into(),
            ));
        }
    };
    crate::task::validate_accounting(&read, physical)?;
    validate_shared_state(database)?;
    if physical != 19 {
        crate::daemon::validate(&read)?;
        return Ok(format);
    }
    let write = database.begin_write().map_err(error::redb)?;
    crate::schema::initialize_daemon_tables(&write)?;
    write
        .open_table(METADATA)
        .map_err(error::redb)?
        .insert(SCHEMA_VERSION_KEY, 20)
        .map_err(error::redb)?;
    faults.check(crate::fault::FaultPoint::BeforeDaemonSchemaAdoptionCommit)?;
    write.commit().map_err(error::redb)?;
    faults.check(crate::fault::FaultPoint::AfterDaemonSchemaAdoptionCommit)?;
    Ok(format)
}

pub(crate) fn initialize_schema(
    database: &Database,
    faults: &dyn FaultInjector,
    startup_observation: TimestampMillis,
) -> Result<(), PersistenceError> {
    let write = database.begin_write().map_err(error::redb)?;
    crate::schema::initialize_tables(&write)?;
    crate::task::initialize_accounting(&write)?;
    {
        let mut table = write.open_table(METADATA).map_err(error::redb)?;
        for (key, value) in [
            (SCHEMA_VERSION_KEY, STORAGE_SCHEMA_VERSION),
            (
                INTERNAL_DOCUMENT_FORMAT_VERSION_KEY,
                INTERNAL_DOCUMENT_FORMAT_VERSION,
            ),
            (CLOCK_WATERMARK_UNIX_MS_KEY, startup_observation.get()),
            (SECURITY_AUDIT_NEXT_SEQUENCE_KEY, 1),
            (SECURITY_AUDIT_COUNT_KEY, 0),
            (MANAGED_ACTIVE_COUNT_KEY, 0),
            (EVALUATION_PENDING_COUNT_KEY, 0),
        ] {
            table.insert(key, value).map_err(error::redb)?;
        }
    }
    crate::task::collection::initialize(&write, true)?;
    crate::task::expiry_queue::initialize(&write)?;
    let bytes = crate::json::encode(
        &crate::artifact::ArtifactAccountingRecord::EMPTY,
        "artifact accounting",
    )?;
    write
        .open_table(ARTIFACT_ACCOUNTING)
        .map_err(error::redb)?
        .insert(crate::artifact::GLOBAL_ARTIFACT_BYTES_KEY, bytes.as_slice())
        .map_err(error::redb)?;
    let bytes = crate::json::encode(
        &crate::peer::GlobalPeerAccounting::EMPTY,
        "peer global accounting",
    )?;
    write
        .open_table(PEER_EXECUTION_ACCOUNTING)
        .map_err(error::redb)?
        .insert(PEER_EXECUTION_GLOBAL_ACCOUNTING_KEY, bytes.as_slice())
        .map_err(error::redb)?;
    faults.check(crate::fault::FaultPoint::BeforeSchemaCommit)?;
    write.commit().map_err(error::redb)?;
    faults.check(crate::fault::FaultPoint::AfterSchemaCommit)
}

pub(crate) fn validate_schema(database: &Database) -> Result<(), PersistenceError> {
    validate_format(database)?;
    validate_shared_state(database)?;
    let read = database.begin_read().map_err(error::redb)?;
    crate::daemon::validate(&read)?;
    crate::project::validate(&read, STORAGE_SCHEMA_VERSION)?;
    crate::task::method::validate(&read, STORAGE_SCHEMA_VERSION)
}

fn validate_shared_state(database: &Database) -> Result<(), PersistenceError> {
    let read = database.begin_read().map_err(error::redb)?;
    let metadata = read.open_table(METADATA).map_err(error::redb)?;
    for key in [
        CLOCK_WATERMARK_UNIX_MS_KEY,
        SECURITY_AUDIT_NEXT_SEQUENCE_KEY,
        SECURITY_AUDIT_COUNT_KEY,
    ] {
        if metadata.get(key).map_err(error::redb)?.is_none() {
            return Err(error::corruption("required durable metadata is missing"));
        }
    }
    for (index, key) in [
        (MANAGED_ACTIVE_INSTALLATIONS, MANAGED_ACTIVE_COUNT_KEY),
        (MANAGED_PENDING_EVALUATIONS, EVALUATION_PENDING_COUNT_KEY),
    ] {
        super::capacity::verify_read_count(&read, index, key)?;
    }
    let audit = read.open_table(SECURITY_AUDIT).map_err(error::redb)?;
    let count = metadata
        .get(SECURITY_AUDIT_COUNT_KEY)
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("audit count absent"))?
        .value();
    let next = metadata
        .get(SECURITY_AUDIT_NEXT_SEQUENCE_KEY)
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("audit sequence absent"))?
        .value();
    if audit.len().map_err(error::redb)? != count
        || audit
            .last()
            .map_err(error::redb)?
            .map_or(1, |(key, _)| key.value().saturating_add(1))
            != next
    {
        return Err(error::corruption(
            "security audit accounting differs from retained records",
        ));
    }
    let accounting = read
        .open_table(PEER_EXECUTION_ACCOUNTING)
        .map_err(error::redb)?;
    let bytes = accounting
        .get(PEER_EXECUTION_GLOBAL_ACCOUNTING_KEY)
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("peer global accounting is missing"))?;
    let _: crate::peer::GlobalPeerAccounting =
        crate::json::decode(bytes.value(), "peer global accounting")?;
    Ok(())
}
