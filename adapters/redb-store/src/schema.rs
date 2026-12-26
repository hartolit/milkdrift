use crate::store::schema::ConversionSource;
use milkdrift_persistence::PersistenceError;
use redb::{ReadTransaction, ReadableTable, TableDefinition, TableHandle as _};

pub(crate) const STORAGE_SCHEMA_VERSION: u64 = 48;
pub(crate) const SCHEMA_VERSION_KEY: &str = "storage_schema_version";
pub(crate) const INTERNAL_DOCUMENT_FORMAT_VERSION: u64 = 48;
pub(crate) const INTERNAL_DOCUMENT_FORMAT_VERSION_KEY: &str = "internal_document_format_version";
pub(crate) const CLOCK_WATERMARK_UNIX_MS_KEY: &str = "boundary_clock_high_water_unix_ms";
pub(crate) const SECURITY_AUDIT_NEXT_SEQUENCE_KEY: &str = "security_audit_next_sequence";
pub(crate) const SECURITY_AUDIT_COUNT_KEY: &str = "security_audit_count";
pub(crate) const MANAGED_ACTIVE_COUNT_KEY: &str = "managed_active_count";
pub(crate) const EVALUATION_PENDING_COUNT_KEY: &str = "evaluation_pending_count";
pub(crate) const ACTIVE_WORKFLOW_CHECK_KEY: &str = "active_workflow_check";
pub(crate) const PEER_EXECUTION_GLOBAL_ACCOUNTING_KEY: &str = "global";

enum TaskTables {
    Legacy,
    Addressed,
    WithInputs,
    WithFacts,
    WithSettlements,
    WithDecisions,
    WithReferences,
    WithWakes,
    WithClosedLineages,
    WithStorageApprovals,
    WithRetention,
    WithExpiryQueue,
    WithProjects,
    WithMethods,
}

// Adopting older planners can change the live flag, pending index,
// discovery hint, wake and their byte balances. Compare that group
// separately so a difference there still requires the precise delta.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Preserved {
    pub(crate) fixed: blake3::Hash,
    pub(crate) planners: blake3::Hash,
}

// One declaration owns physical names, types, initialization and exact membership.
// Transaction creation, durable metadata and commit/fault boundaries stay in store::schema.
macro_rules! physical_tables {
    ($($table:ident: $key:ty, $value:ty = $name:literal;)*) => {
        $(pub(crate) const $table: TableDefinition<'static, $key, $value> =
            TableDefinition::new($name);)*

        pub(crate) fn initialize_tables(write: &redb::WriteTransaction) -> Result<(), milkdrift_persistence::PersistenceError> {
            $(drop(write.open_table($table).map_err(crate::error::redb)?);)*
            initialize_daemon_tables(write)?;
            for table in PROJECT_TABLES.into_iter().chain(METHOD_TABLES) {
                drop(write.open_table(table).map_err(crate::error::redb)?);
            }
            drop(write.open_table(TASK_HEADERS).map_err(crate::error::redb)?);
            drop(write.open_table(TASK_PROOFS).map_err(crate::error::redb)?);
            drop(write.open_table(TASK_ROWS).map_err(crate::error::redb)?);
            drop(write.open_table(TASK_INPUTS).map_err(crate::error::redb)?);
            drop(write.open_table(TASK_FACTS).map_err(crate::error::redb)?);
            drop(write.open_table(TASK_WAKES).map_err(crate::error::redb)?);
            drop(write.open_table(TASK_CLOSED_LINEAGES).map_err(crate::error::redb)?);
            drop(write.open_table(TASK_STORAGE_APPROVALS).map_err(crate::error::redb)?);
            drop(write.open_table(TASK_EXPIRED).map_err(crate::error::redb)?);
            drop(write.open_table(TASK_RETENTION).map_err(crate::error::redb)?);
            drop(write.open_table(TASK_EXPIRY_QUEUE).map_err(crate::error::redb)?);
            drop(write.open_table(TASK_SETTLEMENTS).map_err(crate::error::redb)?);
            drop(write.open_table(TASK_DECISIONS).map_err(crate::error::redb)?);
            drop(write.open_table(TASK_ADMISSIONS).map_err(crate::error::redb)?);
            drop(write.open_table(TASK_REFERENCES).map_err(crate::error::redb)?);
            drop(write.open_table(TASK_INPUT_PINS).map_err(crate::error::redb)?);
            Ok(())
        }

        pub(crate) fn validate_tables(read: &redb::ReadTransaction) -> Result<(), milkdrift_persistence::PersistenceError> {
            validate_table_membership(read, true, TaskTables::WithMethods)
        }

        pub(crate) fn validate_project_tables(read: &ReadTransaction) -> Result<(), PersistenceError> {
            validate_table_membership(read, true, TaskTables::WithProjects)
        }

        pub(crate) fn validate_expiry_tables(read: &ReadTransaction) -> Result<(), PersistenceError> {
            validate_table_membership(read, true, TaskTables::WithExpiryQueue)
        }

        pub(crate) fn validate_retention_tables(read: &ReadTransaction) -> Result<(), milkdrift_persistence::PersistenceError> {
            validate_table_membership(read, true, TaskTables::WithRetention)
        }

        pub(crate) fn validate_approval_tables(read: &ReadTransaction) -> Result<(), milkdrift_persistence::PersistenceError> {
            validate_table_membership(read, true, TaskTables::WithStorageApprovals)
        }

        pub(crate) fn validate_lineage_tables(read: &ReadTransaction) -> Result<(), milkdrift_persistence::PersistenceError> {
            validate_table_membership(read, true, TaskTables::WithClosedLineages)
        }

        pub(crate) fn validate_wake_tables(read: &ReadTransaction) -> Result<(), milkdrift_persistence::PersistenceError> {
            validate_table_membership(read, true, TaskTables::WithWakes)
        }

        pub(crate) fn validate_reference_tables(read: &redb::ReadTransaction) -> Result<(), milkdrift_persistence::PersistenceError> {
            validate_table_membership(read, true, TaskTables::WithReferences)
        }

        pub(crate) fn validate_decision_tables(read: &ReadTransaction) -> Result<(), milkdrift_persistence::PersistenceError> {
            validate_table_membership(read, true, TaskTables::WithDecisions)
        }

        pub(crate) fn validate_settlement_tables(read: &redb::ReadTransaction) -> Result<(), milkdrift_persistence::PersistenceError> {
            validate_table_membership(read, true, TaskTables::WithSettlements)
        }

        pub(crate) fn validate_fact_tables(read: &redb::ReadTransaction) -> Result<(), milkdrift_persistence::PersistenceError> {
            validate_table_membership(read, true, TaskTables::WithFacts)
        }

        pub(crate) fn validate_input_tables(read: &redb::ReadTransaction) -> Result<(), milkdrift_persistence::PersistenceError> {
            validate_table_membership(read, true, TaskTables::WithInputs)
        }

        pub(crate) fn validate_addressed_tables(read: &redb::ReadTransaction) -> Result<(), milkdrift_persistence::PersistenceError> {
            validate_table_membership(read, true, TaskTables::Addressed)
        }

        pub(crate) fn validate_legacy_tables(read: &redb::ReadTransaction, has_daemon: bool) -> Result<(), milkdrift_persistence::PersistenceError> {
            validate_table_membership(read, has_daemon, TaskTables::Legacy)
        }

        // Compare the staged generation after daemon adoption with the reopened
        // copy. New shared tables participate unless conversion rewrites them.
        pub(crate) fn preserved_digest(read: &ReadTransaction, source: ConversionSource) -> Result<Preserved, PersistenceError> {
            let mut hash = blake3::Hasher::new();
            let mut planners = blake3::Hasher::new();
            $(
                if $table.name() != TASK_WORKFLOWS.name() && $table.name() != TASK_ACCOUNTING.name() {
                    digest_preserved_table(read, &mut hash, $table)?;
                } else if source >= ConversionSource::WithExpiryQueue {
                    digest_preserved_table(read, &mut planners, $table)?;
                }
            )*
            digest_preserved_table(read, &mut hash, DAEMON_METADATA)?;
            digest_preserved_table(read, &mut hash, DAEMON_RENAME_RECEIPTS)?;
            // Headers carry the runtime document version. Conversion checks
            // their old bytes before replacing them alongside each workflow.
            if source >= ConversionSource::WithInputs {
                for table in [TASK_INPUTS, TASK_PROOFS] {
                    digest_preserved_table(read, &mut hash, table)?;
                }
            }
            if source >= ConversionSource::WithFacts {
                digest_preserved_table(read, &mut planners, TASK_ROWS)?;
                digest_preserved_table(read, &mut hash, TASK_FACTS)?;
            }
            if source >= ConversionSource::WithReferences {
                digest_preserved_table(read, &mut hash, TASK_REFERENCES)?;
                digest_preserved_table(read, &mut hash, TASK_INPUT_PINS)?;
            }
            if source >= ConversionSource::WithDecisions {
                digest_preserved_table(read, &mut hash, TASK_DECISIONS)?;
                digest_preserved_table(read, &mut hash, TASK_ADMISSIONS)?;
            }
            if source >= ConversionSource::WithWakes {
                digest_preserved_table(read, &mut planners, TASK_WAKES)?;
            }
            if source >= ConversionSource::WithClosedLineages {
                digest_preserved_table(read, &mut hash, TASK_CLOSED_LINEAGES)?;
            }
            if source >= ConversionSource::WithStorageApprovals {
                digest_preserved_table(read, &mut hash, TASK_STORAGE_APPROVALS)?;
            }
            if source >= ConversionSource::WithRetention {
                digest_preserved_table(read, &mut hash, TASK_EXPIRED)?;
            }
            if source >= ConversionSource::WithExpiryQueue {
                // Earlier conversions rebuilt the queue and guarded collection
                // until review. Physical 41 already has both decisions and pins.
                digest_preserved_table(read, &mut planners, TASK_HEADERS)?;
                for table in [TASK_RETENTION, TASK_EXPIRY_QUEUE] {
                    digest_preserved_table(read, &mut hash, table)?;
                }
            }
            if source >= ConversionSource::WithSettlements {
                digest_preserved_table(read, &mut hash, TASK_SETTLEMENTS)?;
            }
            if source >= ConversionSource::WithProjects {
                for table in PROJECT_TABLES {
                    digest_preserved_table(read, &mut hash, table)?;
                }
            }
            if source >= ConversionSource::WithMethods {
                for table in METHOD_TABLES {
                    digest_preserved_table(read, &mut hash, table)?;
                }
            }
            Ok(Preserved { fixed: hash.finalize(), planners: planners.finalize() })
        }

        fn validate_table_membership(read: &redb::ReadTransaction, daemon_metadata: bool, tasks: TaskTables) -> Result<(), milkdrift_persistence::PersistenceError> {
            let addressed = !matches!(tasks, TaskTables::Legacy);
            let methods = matches!(tasks, TaskTables::WithMethods);
            let projects = methods || matches!(tasks, TaskTables::WithProjects);
            let expiry_queue = projects || matches!(tasks, TaskTables::WithExpiryQueue);
            let retention = expiry_queue || matches!(tasks, TaskTables::WithRetention);
            let approvals = retention || matches!(tasks, TaskTables::WithStorageApprovals);
            let lineages = approvals || matches!(tasks, TaskTables::WithClosedLineages);
            let wakes = lineages || matches!(tasks, TaskTables::WithWakes);
            let references = wakes || matches!(tasks, TaskTables::WithReferences);
            let decisions = references || matches!(tasks, TaskTables::WithDecisions);
            let settlements = decisions || matches!(tasks, TaskTables::WithSettlements);
            let facts = settlements || matches!(tasks, TaskTables::WithFacts);
            let inputs = facts || matches!(tasks, TaskTables::WithInputs);
            // Typed opens independently reject absent tables and wrong key/value encodings.
            $(drop(read.open_table($table).map_err(crate::error::redb)?);)*
            if projects {
                for table in PROJECT_TABLES {
                    drop(read.open_table(table).map_err(crate::error::redb)?);
                }
            }
            if methods {
                for table in METHOD_TABLES {
                    drop(read.open_table(table).map_err(crate::error::redb)?);
                }
            }
            if addressed {
                drop(read.open_table(TASK_HEADERS).map_err(crate::error::redb)?);
                drop(read.open_table(TASK_PROOFS).map_err(crate::error::redb)?);
                drop(read.open_table(TASK_ROWS).map_err(crate::error::redb)?);
            }
            if inputs {
                drop(read.open_table(TASK_INPUTS).map_err(crate::error::redb)?);
            }
            if facts {
                drop(read.open_table(TASK_FACTS).map_err(crate::error::redb)?);
            }
            if wakes {
                drop(read.open_table(TASK_WAKES).map_err(crate::error::redb)?);
            }
            if lineages {
                drop(read.open_table(TASK_CLOSED_LINEAGES).map_err(crate::error::redb)?);
            }
            if approvals {
                drop(read.open_table(TASK_STORAGE_APPROVALS).map_err(crate::error::redb)?);
            }
            if retention {
                drop(read.open_table(TASK_EXPIRED).map_err(crate::error::redb)?);
                drop(read.open_table(TASK_RETENTION).map_err(crate::error::redb)?);
            }
            if expiry_queue {
                drop(read.open_table(TASK_EXPIRY_QUEUE).map_err(crate::error::redb)?);
            }
            if settlements {
                drop(read.open_table(TASK_SETTLEMENTS).map_err(crate::error::redb)?);
            }
            if references {
                drop(read.open_table(TASK_REFERENCES).map_err(crate::error::redb)?);
                drop(read.open_table(TASK_INPUT_PINS).map_err(crate::error::redb)?);
            }
            if decisions {
                drop(read.open_table(TASK_DECISIONS).map_err(crate::error::redb)?);
                drop(read.open_table(TASK_ADMISSIONS).map_err(crate::error::redb)?);
            }
            if daemon_metadata {
                drop(read.open_table(DAEMON_METADATA).map_err(crate::error::redb)?);
                drop(read.open_table(DAEMON_RENAME_RECEIPTS).map_err(crate::error::redb)?);
            }
            for table in read.list_tables().map_err(crate::error::redb)? {
                if !matches!(table.name(), $($name)|*)
                    && !(projects && PROJECT_TABLES.iter().any(|definition| definition.name() == table.name()))
                    && !(methods && METHOD_TABLES.iter().any(|definition| definition.name() == table.name()))
                    && !(addressed && matches!(table.name(), TASK_HEADERS_NAME | TASK_PROOFS_NAME | TASK_ROWS_NAME))
                    && !(inputs && table.name() == TASK_INPUTS_NAME)
                    && !(facts && table.name() == TASK_FACTS_NAME)
                    && !(wakes && table.name() == TASK_WAKES_NAME)
                    && !(lineages && table.name() == TASK_CLOSED_LINEAGES_NAME)
                    && !(approvals && table.name() == TASK_STORAGE_APPROVALS_NAME)
                    && !(retention && matches!(table.name(), TASK_EXPIRED_NAME | TASK_RETENTION_NAME))
                    && !(expiry_queue && table.name() == TASK_EXPIRY_QUEUE_NAME)
                    && !(settlements && table.name() == TASK_SETTLEMENTS_NAME)
                    && !(references && matches!(table.name(), TASK_REFERENCES_NAME | TASK_INPUT_PINS_NAME))
                    && !(decisions && matches!(table.name(), TASK_DECISIONS_NAME | TASK_ADMISSIONS_NAME))
                    && !(daemon_metadata && matches!(table.name(), DAEMON_METADATA_TABLE | DAEMON_RENAME_RECEIPTS_TABLE))
                {
                    return Err(crate::error::corruption("unexpected physical table"));
                }
            }
            if read.list_multimap_tables().map_err(crate::error::redb)?.next().is_some() {
                return Err(crate::error::corruption("unexpected physical multimap table"));
            }
            Ok(())
        }
    };
}

fn digest_preserved_table<K: redb::Key, V: redb::Value>(
    read: &ReadTransaction,
    hash: &mut blake3::Hasher,
    definition: TableDefinition<'_, K, V>,
) -> Result<(), PersistenceError> {
    let name = definition.name();
    let table = read.open_table(definition).map_err(crate::error::redb)?;
    hash.update(b"table");
    frame(hash, name.as_bytes());
    for row in table.iter().map_err(crate::error::redb)? {
        let (key, value) = row.map_err(crate::error::redb)?;
        let key = key.value();
        let encoded = K::as_bytes(&key);
        let bytes = encoded.as_ref();
        if name == METADATA.name()
            && (bytes == SCHEMA_VERSION_KEY.as_bytes()
                || bytes == INTERNAL_DOCUMENT_FORMAT_VERSION_KEY.as_bytes()
                || bytes == ACTIVE_WORKFLOW_CHECK_KEY.as_bytes())
        {
            continue;
        }
        hash.update(b"row");
        frame(hash, bytes);
        if name == TASK_EXPIRY_QUEUE_NAME && bytes == crate::task::expiry_queue::CURSOR.as_bytes() {
            // The new sweep starts beside the original rotation coordinate.
            // Verify its link and compare the entire original coordinate.
            let cursor = crate::task::expiry_queue::original_cursor(read)?;
            frame(hash, cursor.as_bytes());
        } else {
            frame(hash, V::as_bytes(&value.value()).as_ref());
        }
    }
    Ok(())
}

// Keys and values may contain arbitrary bytes, including the table and row tags.
pub(crate) fn frame(hash: &mut blake3::Hasher, bytes: &[u8]) {
    hash.update(&(bytes.len() as u64).to_be_bytes());
    hash.update(bytes);
}

const TASK_REFERENCES_NAME: &str = "milkdrift.v2.tasks.references";
pub(crate) const TASK_REFERENCES: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new(TASK_REFERENCES_NAME);
const TASK_INPUT_PINS_NAME: &str = "milkdrift.v2.tasks.input_pins";
pub(crate) const TASK_INPUT_PINS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new(TASK_INPUT_PINS_NAME);
const TASK_DECISIONS_NAME: &str = "milkdrift.v2.tasks.decisions";
pub(crate) const TASK_DECISIONS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new(TASK_DECISIONS_NAME);
const TASK_ADMISSIONS_NAME: &str = "milkdrift.v2.tasks.admissions";
pub(crate) const TASK_ADMISSIONS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new(TASK_ADMISSIONS_NAME);
const TASK_STORAGE_APPROVALS_NAME: &str = "milkdrift.v2.tasks.storage_approvals";
pub(crate) const TASK_STORAGE_APPROVALS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new(TASK_STORAGE_APPROVALS_NAME);
const TASK_EXPIRED_NAME: &str = "milkdrift.v2.tasks.expired";
pub(crate) const TASK_EXPIRED: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new(TASK_EXPIRED_NAME);
const TASK_RETENTION_NAME: &str = "milkdrift.v2.tasks.retention";
pub(crate) const TASK_RETENTION: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new(TASK_RETENTION_NAME);
const TASK_EXPIRY_QUEUE_NAME: &str = "milkdrift.v2.tasks.expiry_queue";
pub(crate) const TASK_EXPIRY_QUEUE: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new(TASK_EXPIRY_QUEUE_NAME);
const TASK_CLOSED_LINEAGES_NAME: &str = "milkdrift.v2.tasks.closed_lineages";
pub(crate) const TASK_CLOSED_LINEAGES: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new(TASK_CLOSED_LINEAGES_NAME);
const TASK_WAKES_NAME: &str = "milkdrift.v2.tasks.wakes";
pub(crate) const TASK_WAKES: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new(TASK_WAKES_NAME);
const TASK_SETTLEMENTS_NAME: &str = "milkdrift.v2.tasks.settlements";
pub(crate) const TASK_SETTLEMENTS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new(TASK_SETTLEMENTS_NAME);
const TASK_FACTS_NAME: &str = "milkdrift.v2.tasks.facts";
pub(crate) const TASK_FACTS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new(TASK_FACTS_NAME);
const TASK_INPUTS_NAME: &str = "milkdrift.v2.tasks.inputs";
pub(crate) const TASK_INPUTS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new(TASK_INPUTS_NAME);

const TASK_PROOFS_NAME: &str = "milkdrift.v2.tasks.proofs";
pub(crate) const TASK_PROOFS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new(TASK_PROOFS_NAME);

const TASK_ROWS_NAME: &str = "milkdrift.v2.tasks.rows";
pub(crate) const TASK_ROWS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new(TASK_ROWS_NAME);

const TASK_HEADERS_NAME: &str = "milkdrift.v2.tasks.headers";
pub(crate) const TASK_HEADERS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new(TASK_HEADERS_NAME);

const DAEMON_METADATA_TABLE: &str = "milkdrift.v1.daemon.metadata";
const DAEMON_RENAME_RECEIPTS_TABLE: &str = "milkdrift.v1.daemon.rename_receipts";
pub(crate) const DAEMON_METADATA: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new(DAEMON_METADATA_TABLE);
pub(crate) const DAEMON_RENAME_RECEIPTS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new(DAEMON_RENAME_RECEIPTS_TABLE);

pub(crate) const PROJECTS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new("milkdrift.v1.projects.registrations");
pub(crate) const PROJECT_OPERATIONS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new("milkdrift.v1.projects.operations");
pub(crate) const WORKFLOW_PROJECTS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new("milkdrift.v1.projects.workflow_associations");
pub(crate) const PROJECT_TABLES: [TableDefinition<'static, &'static str, &'static [u8]>; 3] =
    [PROJECTS, PROJECT_OPERATIONS, WORKFLOW_PROJECTS];

pub(crate) const METHOD_CATALOG: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new("milkdrift.v1.methods.catalog");
pub(crate) const METHOD_OPERATIONS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new("milkdrift.v1.methods.operations");
pub(crate) const METHOD_ACTIVATIONS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new("milkdrift.v1.methods.activations");
pub(crate) const METHOD_ORIGINS: TableDefinition<'static, &'static str, &'static [u8]> =
    TableDefinition::new("milkdrift.v1.methods.origins");
pub(crate) const METHOD_TABLES: [TableDefinition<'static, &'static str, &'static [u8]>; 4] = [
    METHOD_CATALOG,
    METHOD_OPERATIONS,
    METHOD_ACTIVATIONS,
    METHOD_ORIGINS,
];

// Conversion must leave every family absent from the stopped source empty.
pub(crate) fn offline_additions(
    version: u64,
) -> impl Iterator<Item = TableDefinition<'static, &'static str, &'static [u8]>> {
    METHOD_TABLES
        .into_iter()
        .filter(move |_| version < ConversionSource::WithMethods as u64)
        .chain(
            PROJECT_TABLES
                .into_iter()
                .filter(move |_| version < ConversionSource::WithProjects as u64),
        )
}

pub(crate) fn initialize_daemon_tables(
    write: &redb::WriteTransaction,
) -> Result<(), milkdrift_persistence::PersistenceError> {
    drop(
        write
            .open_table(DAEMON_METADATA)
            .map_err(crate::error::redb)?,
    );
    drop(
        write
            .open_table(DAEMON_RENAME_RECEIPTS)
            .map_err(crate::error::redb)?,
    );
    Ok(())
}

physical_tables! {
TASK_WORKFLOWS: &'static str, &'static [u8] = "milkdrift.v1.tasks.workflows";
TASK_RECEIPTS: &'static str, &'static [u8] = "milkdrift.v1.tasks.receipts";
TASK_ACCOUNTING: &'static str, &'static [u8] = "milkdrift.v1.tasks.accounting";
TASK_ACTION_OWNERS: &'static str, &'static str = "milkdrift.v1.tasks.action_owners";
TASK_OUTPUT_USAGE: &'static str, &'static [u8] = "milkdrift.v1.tasks.output_usage";
NATIVE_PATH_CLAIMS: &'static str, &'static [u8] = "milkdrift.v1.host.native_path_claims";
// Resource authority outlives serving observation compaction and invocation leases.
MANAGED_INSTALLATIONS: &'static str, &'static [u8] = "milkdrift.v1.managed.installations";
MANAGED_ACTIVE_INSTALLATIONS: &'static str, u64 = "milkdrift.v1.managed.active_installations";
MANAGED_RECEIPTS: &'static [u8], &'static [u8] = "milkdrift.v1.managed.receipts";
MANAGED_EVALUATIONS: &'static str, &'static [u8] = "milkdrift.v1.managed.evaluations";
MANAGED_PENDING_EVALUATIONS: &'static str, u64 = "milkdrift.v1.managed.pending_evaluations";
MANAGED_TRANSITIONS: &'static str, &'static [u8] = "milkdrift.v1.managed.transitions";
MANAGED_USES: &'static str, &'static str = "milkdrift.v1.managed.uses";
// Every durable family has a distinct, permanently named table. Keys that need
// ordering use the closed binary encodings in `codec`; documents are canonical
// JSON owned by the inward contracts.
// Physical-format markers and optimistic aggregate revisions.
METADATA: &'static str, u64 = "milkdrift.v1.metadata";
// Installation identity is independent of role, configured callers and process boot.
SERVING_HOST_IDENTITY: &'static str, &'static str = "milkdrift.v1.serving.host_identity";
// Independently retained protected-operation audit.
SECURITY_AUDIT: u64, &'static [u8] = "milkdrift.v1.application.security_audit";
// Authoritative artifact metadata/publication coordination and derived/verifiable
// digest, age, ownership, reference, and temporary-path indexes.
ARTIFACT_METADATA: &'static str, &'static [u8] = "milkdrift.v1.artifacts.metadata_by_id";
ARTIFACT_MANIFEST: &'static str, &'static [u8] = "milkdrift.v1.artifacts.authoritative_manifest";
ARTIFACT_PUBLICATIONS: &'static str, &'static [u8] = "milkdrift.v1.artifacts.publications";
ARTIFACT_PUBLICATIONS_BY_AGE: &'static [u8], &'static str = "milkdrift.v1.artifacts.writable_by_age";
ARTIFACT_RESERVATIONS: &'static str, &'static str = "milkdrift.v1.artifacts.reservations_by_run";
ARTIFACT_TEMP_OWNERS: &'static str, &'static str = "milkdrift.v1.artifacts.temp_owners";
ARTIFACT_TEMP_MANIFEST: &'static str, &'static [u8] = "milkdrift.v1.artifacts.temporary_manifest";
ARTIFACT_PATHS: &'static [u8], &'static [u8] = "milkdrift.v2.artifacts.path_inventory";
ARTIFACT_DELETE_GUARDS: &'static [u8], u8 = "milkdrift.v2.artifacts.delete_guards";
ARTIFACT_DIGEST_RESERVATIONS: &'static [u8], u8 = "milkdrift.v1.artifacts.reservations_by_digest";
ARTIFACTS_BY_DIGEST: &'static [u8], &'static [u8] = "milkdrift.v1.artifacts.by_digest_and_id";
// Derived occurrence index plus authoritative per-run membership/accounting evidence.
ARTIFACT_REFERENCES: &'static [u8], &'static [u8] = "milkdrift.v1.artifacts.references";
ARTIFACT_OWNERSHIP: &'static [u8], &'static [u8] = "milkdrift.v1.artifacts.ownership_by_run";
ARTIFACT_ACCOUNTING: &'static str, &'static [u8] = "milkdrift.v1.artifacts.accounting";
WORKSPACE_USAGE: &'static str, &'static [u8] = "milkdrift.v1.workspace.usage";
WORKSPACE_BUDGETS: &'static str, &'static [u8] = "milkdrift.v1.workspace.budgets";

// Serving-peer durable acceptance, queue ownership, append-only observations and retention.
PEER_RELATIONSHIPS: &'static str, &'static [u8] = "milkdrift.v1.peers.relationships";
PEER_CATALOGS: &'static str, &'static [u8] = "milkdrift.v1.peers.catalogs";
PEER_EXECUTIONS: &'static str, &'static [u8] = "milkdrift.v2.peers.executions.hot";
PEER_EXECUTION_TOMBSTONES: &'static str, &'static [u8] = "milkdrift.v2.peers.executions.tombstones";
PEER_EXECUTION_LOCATIONS: &'static str, u8 = "milkdrift.v2.peers.executions.locations";
PEER_EXECUTIONS_BY_REQUEST: &'static [u8], &'static str = "milkdrift.v2.peers.executions_by_request";
PEER_OBSERVATIONS: &'static [u8], &'static [u8] = "milkdrift.v2.peers.observations.hot";
PEER_OBSERVATION_ARTIFACTS: &'static [u8], &'static [u8] = "milkdrift.v2.peers.observation_artifacts.hot";
PEER_DISPATCH_AVAILABLE: &'static [u8], &'static str = "milkdrift.v2.peers.dispatch_available";
PEER_ACTIVE_CLAIMS: &'static [u8], &'static str = "milkdrift.v2.peers.active_claims";
PEER_TERMINAL_INDEX: &'static [u8], &'static str = "milkdrift.v2.peers.hot_terminal_retention";
PEER_EXECUTION_ACCOUNTING: &'static str, &'static [u8] = "milkdrift.v2.peers.accounting";
}

#[cfg(test)]
mod tests;
