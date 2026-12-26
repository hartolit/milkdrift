use super::{
    Arc, Database, FaultInjector, Mutex, PathBuf, PersistenceError, TimestampMillis, error, fmt,
    no_faults,
};
pub(crate) const DATABASE_FILENAME: &str = "milkdrift.redb";
pub(crate) const ARTIFACT_DIRECTORY: &str = "artifacts";
pub(crate) const TEMP_DIRECTORY: &str = ".tmp";
pub(crate) const DEFAULT_MAX_ARTIFACT_BYTES: u64 = 1_073_741_824;
pub(crate) const DEFAULT_MAX_TOTAL_ARTIFACT_BYTES: u64 = 10_737_418_240;
pub(crate) const DEFAULT_MAX_READ_BYTES: u64 = 1_073_741_824;
pub(crate) const DEFAULT_MAX_SECURITY_AUDIT_RECORDS: u32 = 100_000;
pub(crate) const DEFAULT_MAX_ACTIVE_INSTALLATIONS: u32 = 1024;
pub(crate) const DEFAULT_MAX_PENDING_EVALUATIONS: u32 = 4096;

/// Injected clock sampled within storage transactions for durable boundary facts.
pub trait StoreClock: Send + Sync {
    /// Returns the current timestamp for a watermark, publication, or archival observation.
    ///
    /// # Errors
    /// Returns clock sampling failures. The system implementation refuses pre-epoch time
    /// and timestamps that cannot be represented as `u64` milliseconds.
    fn now(&self) -> Result<TimestampMillis, PersistenceError>;
}

/// Production storage clock backed by the host system clock.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemStoreClock;

impl StoreClock for SystemStoreClock {
    fn now(&self) -> Result<TimestampMillis, PersistenceError> {
        let duration = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|cause| error::corruption(format!("system clock precedes epoch: {cause}")))?;
        let millis = u64::try_from(duration.as_millis())
            .map_err(|_| error::corruption("system timestamp exceeds u64 milliseconds"))?;
        Ok(TimestampMillis::new(millis))
    }
}

/// Bounded local-store configuration.
///
/// Start with [`Self::new`] and override the limits needed by the deployment. Validation
/// happens at [`RedbStore::open_with_config`]. Artifact limits apply in addition to each
/// run's workspace budget; receipt archival and audit eviction have separate lifecycles.
pub struct RedbStoreConfig {
    pub(crate) active_limits: milkdrift_persistence::WorkflowLoad,
    pub(crate) workflow_limits: milkdrift_persistence::WorkflowStorageLimits,
    pub(crate) root: PathBuf,
    pub(crate) max_artifact_bytes: u64,
    pub(crate) max_total_artifact_bytes: u64,
    pub(crate) max_read_bytes: u64,
    pub(crate) max_security_audit_records: u32,
    pub(crate) max_active_installations: u32,
    pub(crate) max_pending_evaluations: u32,
    pub(crate) faults: Arc<dyn FaultInjector>,
    pub(crate) clock: Arc<dyn StoreClock>,
}

impl fmt::Debug for RedbStoreConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RedbStoreConfig")
            .field("root", &self.root)
            .field("max_artifact_bytes", &self.max_artifact_bytes)
            .field("max_total_artifact_bytes", &self.max_total_artifact_bytes)
            .field("max_read_bytes", &self.max_read_bytes)
            .field(
                "max_security_audit_records",
                &self.max_security_audit_records,
            )
            .finish_non_exhaustive()
    }
}

impl RedbStoreConfig {
    /// Creates a configuration rooted at an owned local data directory.
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            active_limits: milkdrift_persistence::WorkflowLoad::DEFAULT_LIMITS,
            workflow_limits: milkdrift_persistence::WorkflowStorageLimits::default(),
            root: root.into(),
            max_artifact_bytes: DEFAULT_MAX_ARTIFACT_BYTES,
            max_total_artifact_bytes: DEFAULT_MAX_TOTAL_ARTIFACT_BYTES,
            max_read_bytes: DEFAULT_MAX_READ_BYTES,
            max_security_audit_records: DEFAULT_MAX_SECURITY_AUDIT_RECORDS,
            max_active_installations: DEFAULT_MAX_ACTIVE_INSTALLATIONS,
            max_pending_evaluations: DEFAULT_MAX_PENDING_EVALUATIONS,
            faults: no_faults(),
            clock: Arc::new(SystemStoreClock),
        }
    }

    /// Sets the initial task history and receipt ceilings. Reserve at least
    /// one entry and 8192 receipt bytes for storage management. Once the first
    /// increase commits, its durable totals replace these configured values.
    #[must_use]
    pub fn with_workflow_limits(
        mut self,
        limits: milkdrift_persistence::WorkflowStorageLimits,
    ) -> Self {
        self.workflow_limits = limits;
        self
    }

    /// Bounds active work across all workflows in this store. Reducing a limit
    /// on reopen preserves earlier obligations. Only increases beyond the
    /// new ceiling refuse, so settlement and cleanup can make room again.
    #[must_use]
    pub fn with_active_limits(mut self, limits: milkdrift_persistence::WorkflowLoad) -> Self {
        self.active_limits = limits;
        self
    }

    /// Applies the independent retained security-audit prefix bound.
    #[must_use]
    pub fn with_security_audit_limit(mut self, max_security_audit_records: u32) -> Self {
        self.max_security_audit_records = max_security_audit_records;
        self
    }

    /// Bounds non-removed installations and incomplete candidate evaluations independently.
    /// Completed history and command receipts remain durable and do not consume these slots.
    /// Smaller limits on reopen refuse new admission until existing obligations settle.
    #[must_use]
    pub fn with_managed_limits(
        mut self,
        active_installations: u32,
        pending_evaluations: u32,
    ) -> Self {
        self.max_active_installations = active_installations;
        self.max_pending_evaluations = pending_evaluations;
        self
    }

    /// Applies adapter-wide content and verified-read bounds.
    ///
    /// All arguments are bytes. `max_read_bytes` bounds the complete artifact rehashed
    /// for a read, not just the returned chunk. A small range request therefore cannot
    /// read an artifact larger than that verification bound.
    #[must_use]
    pub fn with_artifact_limits(
        mut self,
        max_artifact_bytes: u64,
        max_total_artifact_bytes: u64,
        max_read_bytes: u64,
    ) -> Self {
        self.max_artifact_bytes = max_artifact_bytes;
        self.max_total_artifact_bytes = max_total_artifact_bytes;
        self.max_read_bytes = max_read_bytes;
        self
    }

    /// Installs a synchronous deterministic fault hook for durability tests.
    #[cfg(feature = "test-admin")]
    #[must_use]
    pub fn with_fault_injector(mut self, faults: Arc<dyn FaultInjector>) -> Self {
        self.faults = faults;
        self
    }

    /// Installs the clock used for fresh watermark, publication, and archival observations.
    #[must_use]
    pub fn with_clock(mut self, clock: Arc<dyn StoreClock>) -> Self {
        self.clock = clock;
        self
    }
}

/// Production local persistence and content-addressed artifact owner.
///
/// The embedded database remains private; callers interact only through the
/// `milkdrift-persistence` ports implemented by this type.
/// Share this owner rather than opening a separate database for each port. Dropping the
/// final owner releases storage; the application must first drain workers that may still
/// publish observations or artifacts.
pub struct RedbStore {
    pub(crate) active_limits: milkdrift_persistence::WorkflowLoad,
    pub(crate) workflow_limits: milkdrift_persistence::WorkflowStorageLimits,
    pub(crate) database: Database,
    pub(crate) traffic: Option<Arc<super::traffic::Traffic>>,
    pub(crate) root: PathBuf,
    pub(crate) artifact_root: PathBuf,
    pub(crate) temp_root: PathBuf,
    pub(crate) max_artifact_bytes: u64,
    pub(crate) max_total_artifact_bytes: u64,
    pub(crate) max_read_bytes: u64,
    pub(crate) max_security_audit_records: u32,
    pub(crate) max_active_installations: u32,
    pub(crate) max_pending_evaluations: u32,
    pub(crate) faults: Arc<dyn FaultInjector>,
    pub(crate) clock: Arc<dyn StoreClock>,
    pub(crate) artifact_serialization: Mutex<()>,
}
