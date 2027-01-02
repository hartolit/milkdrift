//! Declared native directories share one durable conflict owner across attempts and restarts.

use milkdrift_blueprint::{
    ProjectEnvironment, TaskPathAccess, TaskProjectAccess, TaskProjectBinding, TaskProjectFolder,
};
use milkdrift_capability::{CapabilityCategory, CapabilityDescriptor, Locality, OperationId};
use milkdrift_persistence::{NativePathClaim, NativePathClaimStore, NativePathRoot};
use milkdrift_runtime::ExecutorError;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) struct NativePathClaims {
    store: Arc<dyn NativePathClaimStore>,
    project_protected_paths: Vec<PathBuf>,
}

impl NativePathClaims {
    pub(crate) fn new(store: Arc<dyn NativePathClaimStore>) -> Self {
        Self {
            store,
            project_protected_paths: Vec::new(),
        }
    }

    pub(crate) fn with_project_protection(mut self, paths: Vec<PathBuf>) -> Self {
        self.project_protected_paths = paths;
        self
    }

    pub(crate) fn check_protected_paths(
        &self,
        folder: &TaskProjectFolder,
    ) -> Result<(), ExecutorError> {
        // Every pinned scope must be a physical descendant of this folder.
        let root = Path::new(&folder.physical);
        if self
            .project_protected_paths
            .iter()
            .any(|path| path.starts_with(root) || root.starts_with(path))
        {
            return Err(refused(
                "accepted project overlaps current protected operator files. External entry refused",
            ));
        }
        Ok(())
    }

    pub(crate) fn acquire(
        &self,
        owner: &str,
        paths: &[TaskPathAccess],
    ) -> Result<(), ExecutorError> {
        if paths.is_empty() {
            return Ok(());
        }
        self.claim_attempt(owner, capture_paths(paths)?)
    }

    pub(crate) fn acquire_project(
        &self,
        owner: &str,
        binding: &TaskProjectBinding,
        paths: &[TaskPathAccess],
    ) -> Result<(), ExecutorError> {
        // A project process must use the exact scope already approved by control.
        // Taking a second path snapshot here could give the claim a different symlink target.
        if paths != binding.paths || binding.scopes.len() != paths.len() {
            return Err(refused(
                "configured process exceeds the accepted project scope",
            ));
        }
        self.claim_attempt(owner, Self::project_roots(binding))
    }

    fn project_roots(binding: &TaskProjectBinding) -> Vec<NativePathRoot> {
        binding
            .scopes
            .iter()
            .zip(&binding.paths)
            .map(|(scope, path)| NativePathRoot {
                requested: PathBuf::from(&scope.requested),
                physical: PathBuf::from(&scope.physical),
                identity: scope.identity.clone(),
                write: path.write,
            })
            .collect()
    }

    pub(crate) fn verify_project(
        &self,
        owner: &str,
        binding: &TaskProjectBinding,
    ) -> Result<(), ExecutorError> {
        let roots = self.roots(owner)?;
        if roots != Self::project_roots(binding) {
            return Err(refused("native claim differs from the accepted project"));
        }
        Self::verify_roots(&roots)
    }

    fn claim_attempt(&self, owner: &str, roots: Vec<NativePathRoot>) -> Result<(), ExecutorError> {
        // Storage checks exact replay under the same lock as overlapping writer exclusion.
        self.store
            .claim_native_paths(&NativePathClaim {
                owner: owner.to_owned(),
                roots,
            })
            .map_err(storage)?;
        self.revalidate(owner)
    }

    pub(crate) fn acquire_serving(
        &self,
        record: &milkdrift_persistence::PeerExecutionRecord,
        paths: &[TaskPathAccess],
    ) -> Result<String, ExecutorError> {
        let owner = record
            .managed_invocation()
            .map_err(|error| refused(&error.to_string()))?
            .to_string();
        self.store
            .claim_serving_native_paths(
                record,
                &NativePathClaim {
                    owner: owner.clone(),
                    roots: capture_paths(paths)?,
                },
            )
            .map_err(storage)?;
        self.revalidate(&owner)?;
        Ok(owner)
    }

    pub(crate) fn revalidate(&self, owner: &str) -> Result<(), ExecutorError> {
        Self::verify_roots(&self.roots(owner)?)
    }

    fn verify_roots(roots: &[NativePathRoot]) -> Result<(), ExecutorError> {
        for root in roots {
            if capture_native_project_root(&root.requested, root.write)? != *root {
                return Err(refused(
                    "native directory or symlink target changed after its claim; entry refused",
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn revalidate_if_present(&self, owner: &str) -> Result<(), ExecutorError> {
        if let Some(claim) = self.store.native_path_claim(owner).map_err(storage)? {
            Self::verify_roots(&claim.roots)?;
        }
        Ok(())
    }

    pub(crate) fn verify_configured(
        &self,
        owner: &str,
        paths: &[TaskPathAccess],
    ) -> Result<(), ExecutorError> {
        let owned = self.roots(owner)?;
        Self::verify_roots(&owned)?;
        for path in paths {
            let current = capture_native_project_root(Path::new(&path.path), path.write)?;
            if !owned.iter().any(|root| {
                (!current.write || root.write)
                    && current.physical == root.physical
                    && current.identity == root.identity
            }) {
                return Err(refused(
                    "configured process directory was not included in the parent task's native claim",
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn file_roots(
        &self,
        owner: &str,
        paths: &[TaskPathAccess],
    ) -> Result<Vec<NativePathRoot>, ExecutorError> {
        let mut roots = self.roots(owner)?;
        // A configured process may hold a writer claim on the same path. Only the
        // task's declared prefix grants file-tool access, including its access mode.
        roots.truncate(paths.len());
        if roots.len() != paths.len()
            || roots.iter().zip(paths).any(|(root, path)| {
                root.requested != Path::new(&path.path) || root.write != path.write
            })
        {
            return Err(refused("native claim differs from the accepted file scope"));
        }
        Ok(roots)
    }

    fn roots(&self, owner: &str) -> Result<Vec<NativePathRoot>, ExecutorError> {
        self.store
            .native_path_claim(owner)
            .map_err(storage)?
            .map(|claim| claim.roots)
            .ok_or_else(|| refused("accepted native directory claim is missing; entry refused"))
    }

    /// The caller supplies terminal evidence or exclusive non-entry after dropping preparation.
    pub(crate) fn release(&self, owner: &str) -> Result<(), ExecutorError> {
        self.store.release_native_paths(owner).map_err(storage)
    }
}

fn capture_paths(paths: &[TaskPathAccess]) -> Result<Vec<NativePathRoot>, ExecutorError> {
    paths
        .iter()
        .map(|path| capture_native_project_root(Path::new(&path.path), path.write))
        .collect()
}

/// Captures a native directory without creating, relocating or adopting its contents.
///
/// # Errors
/// Refuses unavailable directories and platforms without qualified native identities.
pub fn capture_native_project_root(
    requested: &Path,
    write: bool,
) -> Result<NativePathRoot, ExecutorError> {
    if !requested.is_absolute() {
        return Err(refused("native project roots must be absolute paths"));
    }
    let physical = requested
        .canonicalize()
        .map_err(|error| refused(&format!("native project root cannot be resolved: {error}")))?;
    if physical.to_str().is_none_or(|value| value.len() > 4096) {
        return Err(refused(
            "resolved native directory must be a bounded UTF-8 path",
        ));
    }
    let metadata = physical
        .metadata()
        .map_err(|error| refused(&format!("native project root cannot be inspected: {error}")))?;
    if !metadata.is_dir() {
        return Err(refused("native project root must be an existing directory"));
    }
    let identity = physical_identity(&metadata)?;
    Ok(NativePathRoot {
        requested: requested.to_path_buf(),
        physical,
        identity,
        write,
    })
}

/// Refuses a missing, relocated or substituted registered folder before project execution.
///
/// # Errors
/// Returns a pre-entry refusal when the current native identity differs from acceptance.
pub fn verify_project_binding(binding: &TaskProjectBinding) -> Result<(), ExecutorError> {
    if pin_project_paths(binding)? != binding.scopes {
        return Err(refused(
            "accepted project subdirectory changed. Entry refused",
        ));
    }
    Ok(())
}

pub(crate) fn pin_project_paths(
    binding: &TaskProjectBinding,
) -> Result<Vec<TaskProjectFolder>, ExecutorError> {
    let current = capture_native_project_root(Path::new(&binding.folder.requested), false)?;
    if current.physical != Path::new(&binding.folder.physical)
        || current.identity != binding.folder.identity
    {
        return Err(refused(
            "registered project folder changed. Restore it or explicitly attach the new folder",
        ));
    }
    if binding.paths.len() > 32
        || (binding.access == TaskProjectAccess::None
            && (!binding.paths.is_empty() || !binding.tools.is_empty()))
        || (binding.access == TaskProjectAccess::Write && !binding.settings.allow_changes)
        || (binding.access != TaskProjectAccess::Write
            && binding.paths.iter().any(|path| path.write))
    {
        return Err(refused("project paths or tools exceed the accepted access"));
    }
    capture_paths(&binding.paths)?
        .into_iter()
        .map(|root| {
            if !root.physical.starts_with(&current.physical) {
                return Err(refused("task path or alias escapes its registered project"));
            }
            Ok(TaskProjectFolder {
                requested: root.requested.to_string_lossy().into_owned(),
                physical: root.physical.to_string_lossy().into_owned(),
                identity: root.identity,
            })
        })
        .collect()
}

pub(crate) fn validate_local_process(
    binding: &TaskProjectBinding,
    descriptor: &CapabilityDescriptor,
    operation: &OperationId,
) -> Result<(), ExecutorError> {
    let ProjectEnvironment::Process {
        capability,
        operation: selected_operation,
        generation,
    } = &binding.settings.environment
    else {
        return Err(refused(
            "choose a configured process environment to run a project process",
        ));
    };
    if descriptor.category() != &CapabilityCategory::Process
        || descriptor.locality() != Locality::Local
        || descriptor.identity().as_str() != capability
        || operation.as_str() != selected_operation
        || descriptor.descriptor_revision() != *generation
        || !descriptor.extensions().iter().any(|(key, value)| {
            key.as_str() == "org.milkdrift/process-profile"
                && value
                    .value()
                    .get("project_directory")
                    .and_then(serde_json::Value::as_bool)
                    == Some(true)
        })
    {
        return Err(refused(
            "select the accepted process generation with a pinned project working directory",
        ));
    }
    if !binding.settings.allow_changes
        || binding.access != TaskProjectAccess::Write
        || !matches!(binding.paths.as_slice(), [path] if path.path == binding.folder.requested && path.write)
        || binding.scopes != std::slice::from_ref(&binding.folder)
    {
        return Err(refused(
            "trusted host processes require writable access to the whole project",
        ));
    }
    Ok(())
}

pub(crate) fn validate_podman_project(
    binding: &TaskProjectBinding,
    descriptor: &CapabilityDescriptor,
    operation: &OperationId,
) -> Result<NativePathRoot, ExecutorError> {
    let worker =
        milkdrift_persistence::managed::podman_worker(descriptor, operation).map_err(storage)?;
    if !matches!(&binding.settings.environment, ProjectEnvironment::Podman {
        capability, operation: selected, generation,
    } if capability == descriptor.identity().as_str()
        && selected == operation.as_str() && *generation == worker.generation)
    {
        return Err(refused(
            "worker differs from the accepted Podman project environment",
        ));
    }
    let write = binding.access == TaskProjectAccess::Write;
    if binding.access == TaskProjectAccess::None
        || write && !binding.settings.allow_changes
        || !matches!(binding.paths.as_slice(), [path] if path.path == binding.folder.requested && path.write == write)
        || binding.scopes != std::slice::from_ref(&binding.folder)
    {
        return Err(refused(
            "Podman requires matching read or write access to the whole project",
        ));
    }
    Ok(NativePathRoot {
        requested: binding.folder.requested.clone().into(),
        physical: binding.folder.physical.clone().into(),
        identity: binding.folder.identity.clone(),
        write,
    })
}

pub(crate) fn open_project_directory(
    binding: &TaskProjectBinding,
    descriptor: &CapabilityDescriptor,
    operation: &OperationId,
    executable: &Path,
    writable_roots: &[PathBuf],
) -> Result<std::fs::File, ExecutorError> {
    validate_local_process(binding, descriptor, operation)?;
    let physical = Path::new(&binding.folder.physical);
    if executable.starts_with(physical) {
        return Err(refused(
            "project folder contains the configured process executable",
        ));
    }
    if !writable_roots.iter().any(|root| physical.starts_with(root)) {
        return Err(refused(
            "project folder is outside the process profile's configured writable roots",
        ));
    }
    #[cfg(target_os = "linux")]
    {
        open_pinned_directory(physical, &binding.folder.identity)
    }
    #[cfg(not(target_os = "linux"))]
    Err(refused("pinned project process directories require Linux"))
}

#[cfg(target_os = "linux")]
pub(crate) fn open_pinned_directory(
    physical: &Path,
    identity: &str,
) -> Result<std::fs::File, ExecutorError> {
    use rustix::fs::{Mode, OFlags};
    let directory = std::fs::File::from(
        rustix::fs::open(
            physical,
            OFlags::RDONLY
                | OFlags::CLOEXEC
                | OFlags::DIRECTORY
                | OFlags::NONBLOCK
                | OFlags::NOFOLLOW,
            Mode::empty(),
        )
        .map_err(|error| refused(&format!("cannot open claimed directory: {error}")))?,
    );
    let metadata = directory
        .metadata()
        .map_err(|error| refused(&error.to_string()))?;
    if physical_identity(&metadata)? != identity {
        return Err(refused("native directory differs from its durable claim"));
    }
    Ok(directory)
}

#[cfg(unix)]
fn physical_identity(metadata: &std::fs::Metadata) -> Result<String, ExecutorError> {
    use std::os::unix::fs::MetadataExt;
    Ok(format!("unix:{}:{}", metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
fn physical_identity(_metadata: &std::fs::Metadata) -> Result<String, ExecutorError> {
    Err(refused(
        "native project directory identity is not qualified on this platform",
    ))
}

fn refused(message: &str) -> ExecutorError {
    ExecutorError::BoundaryBeforeEntry(message.to_owned())
}
fn storage(error: milkdrift_persistence::PersistenceError) -> ExecutorError {
    match error {
        milkdrift_persistence::PersistenceError::NativePathContention => {
            ExecutorError::NativePathBusy
        }
        other => refused(&other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use milkdrift_redb_store::RedbStore;

    #[cfg(unix)]
    #[test]
    fn podman_project_and_host_alias_obey_the_same_claim_after_restart()
    -> Result<(), Box<dyn std::error::Error>> {
        let database = tempfile::tempdir()?;
        let project = tempfile::tempdir()?;
        let folder = project.path().join("folder");
        let alias = project.path().join("alias");
        std::fs::create_dir(&folder)?;
        std::os::unix::fs::symlink(&folder, &alias)?;
        let root = capture_native_project_root(&folder, false)?;
        let mut binding = TaskProjectBinding {
            project_id: "project:test".into(),
            generation: 1,
            folder: TaskProjectFolder {
                requested: root.requested.to_string_lossy().into_owned(),
                physical: root.physical.to_string_lossy().into_owned(),
                identity: root.identity,
            },
            settings: milkdrift_blueprint::ProjectSettings {
                tool_assistant: None,
                environment: ProjectEnvironment::Podman {
                    capability: "managed.build.worker".into(),
                    operation: "workspace.execute".into(),
                    generation: 1,
                },
                allow_changes: true,
            },
            access: TaskProjectAccess::Read,
            tools: Vec::new(),
            paths: vec![TaskPathAccess {
                path: folder.to_string_lossy().into_owned(),
                write: false,
            }],
            scopes: Vec::new(),
        };
        binding.scopes = pin_project_paths(&binding)?;
        let host_path = |write| TaskPathAccess {
            path: alias.to_string_lossy().into_owned(),
            write,
        };
        let claims = NativePathClaims::new(Arc::new(RedbStore::open(database.path())?));
        claims.acquire("host", &[host_path(true)])?;
        assert!(matches!(
            claims.acquire_project("worker", &binding, &binding.paths),
            Err(ExecutorError::NativePathBusy)
        ));
        claims.release("host")?;
        claims.acquire_project("worker", &binding, &binding.paths)?;
        claims.acquire("host", &[host_path(false)])?;
        claims.release("worker")?;
        binding.access = TaskProjectAccess::Write;
        binding.paths.first_mut().ok_or("missing scope")?.write = true;
        assert!(matches!(
            claims.acquire_project("worker", &binding, &binding.paths),
            Err(ExecutorError::NativePathBusy)
        ));
        claims.release("host")?;
        claims.acquire_project("worker", &binding, &binding.paths)?;
        drop(claims);
        let claims = NativePathClaims::new(Arc::new(RedbStore::open(database.path())?));
        assert!(matches!(
            claims.acquire("host", &[host_path(false)]),
            Err(ExecutorError::NativePathBusy)
        ));
        claims.verify_project("worker", &binding)?;
        std::fs::rename(&folder, project.path().join("old-folder"))?;
        std::fs::create_dir(&folder)?;
        assert!(claims.verify_project("worker", &binding).is_err());
        assert!(matches!(
            claims.acquire("host", &[host_path(true)]),
            Err(ExecutorError::NativePathBusy)
        ));
        claims.release("worker")?;
        claims.acquire("host", &[host_path(true)])?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn process_writer_does_not_upgrade_a_file_reader_on_the_same_directory()
    -> Result<(), Box<dyn std::error::Error>> {
        let database = tempfile::tempdir()?;
        let directory = tempfile::tempdir()?;
        let claims = NativePathClaims::new(Arc::new(RedbStore::open(database.path())?));
        let read = TaskPathAccess {
            path: directory.path().to_string_lossy().into_owned(),
            write: false,
        };
        let writer = TaskPathAccess {
            write: true,
            ..read.clone()
        };
        claims.acquire("reader-and-process", &[read.clone(), writer.clone()])?;
        claims.verify_configured("reader-and-process", std::slice::from_ref(&writer))?;
        let roots = claims.file_roots("reader-and-process", &[read])?;
        assert!(matches!(roots.as_slice(), [root] if !root.write));
        assert!(claims.file_roots("reader-and-process", &[writer]).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn process_tool_preflight_cannot_switch_to_an_unclaimed_directory()
    -> Result<(), Box<dyn std::error::Error>> {
        let store_directory = tempfile::tempdir()?;
        let first = tempfile::tempdir()?;
        let second = tempfile::tempdir()?;
        let claims = NativePathClaims::new(Arc::new(RedbStore::open(store_directory.path())?));
        let selected = TaskPathAccess {
            path: first.path().to_string_lossy().into_owned(),
            write: true,
        };
        claims.acquire("parent-attempt", std::slice::from_ref(&selected))?;
        claims.verify_configured("parent-attempt", &[selected])?;
        assert!(
            claims
                .verify_configured(
                    "parent-attempt",
                    &[TaskPathAccess {
                        path: second.path().to_string_lossy().into_owned(),
                        write: true,
                    }]
                )
                .is_err()
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn project_scope_pinning_rejects_escaped_aliases_and_replaced_subdirectories()
    -> Result<(), Box<dyn std::error::Error>> {
        use milkdrift_blueprint::ProjectSettings;
        let project = tempfile::tempdir()?;
        let outside = tempfile::tempdir()?;
        let child = project.path().join("research");
        std::fs::create_dir(&child)?;
        let root = capture_native_project_root(project.path(), true)?;
        let mut binding = TaskProjectBinding {
            project_id: "project:test".into(),
            generation: 1,
            folder: TaskProjectFolder {
                requested: root.requested.to_string_lossy().into_owned(),
                physical: root.physical.to_string_lossy().into_owned(),
                identity: root.identity,
            },
            settings: ProjectSettings {
                tool_assistant: None,
                environment: ProjectEnvironment::Host,
                allow_changes: true,
            },
            access: TaskProjectAccess::Write,
            tools: Vec::new(),
            paths: vec![TaskPathAccess {
                path: child.to_string_lossy().into_owned(),
                write: true,
            }],
            scopes: Vec::new(),
        };
        binding.scopes = pin_project_paths(&binding)?;
        verify_project_binding(&binding)?;
        let directory = tempfile::tempdir()?;
        let store = Arc::new(RedbStore::open(directory.path())?);
        let claims = NativePathClaims::new(store.clone());
        let accepted_child = capture_native_project_root(&child, true)?;
        std::fs::rename(&child, project.path().join("original-research"))?;
        std::fs::create_dir(&child)?;
        assert!(verify_project_binding(&binding).is_err());
        assert!(
            claims
                .acquire_project("attempt", &binding, &binding.paths)
                .is_err()
        );
        assert_eq!(
            store
                .native_path_claim("attempt")?
                .ok_or("claim missing")?
                .roots,
            vec![accepted_child]
        );
        binding.scopes.clear();
        let alias = project.path().join("escaped");
        std::os::unix::fs::symlink(outside.path(), &alias)?;
        binding.paths = vec![TaskPathAccess {
            path: alias.to_string_lossy().into_owned(),
            write: true,
        }];
        assert!(pin_project_paths(&binding).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn overlapping_writer_survives_host_reopen_until_durable_settlement()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let project = tempfile::tempdir()?;
        std::fs::create_dir(project.path().join("research"))?;
        let path = |write, path: &Path| TaskPathAccess {
            path: path.to_string_lossy().into_owned(),
            write,
        };
        {
            let host = NativePathClaims::new(Arc::new(RedbStore::open(root.path())?));
            host.acquire("writer", &[path(true, project.path())])?;
            assert!(matches!(
                host.acquire("reader", &[path(false, &project.path().join("research"))]),
                Err(ExecutorError::NativePathBusy)
            ));
        }
        let host = NativePathClaims::new(Arc::new(RedbStore::open(root.path())?));
        assert!(matches!(
            host.acquire("new-writer", &[path(true, project.path())]),
            Err(ExecutorError::NativePathBusy)
        ));
        host.acquire("writer", &[path(true, project.path())])?;
        host.release("writer")?;
        host.acquire("reader-a", &[path(false, project.path())])?;
        host.acquire("reader-b", &[path(false, &project.path().join("research"))])?;
        assert!(
            host.acquire("writer", &[path(true, project.path())])
                .is_err()
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn disappearing_claim_refuses_final_entry() -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let project = tempfile::tempdir()?;
        let store = Arc::new(RedbStore::open(root.path())?);
        let host = NativePathClaims::new(store.clone());
        host.acquire(
            "writer",
            &[TaskPathAccess {
                path: project.path().to_string_lossy().into_owned(),
                write: true,
            }],
        )?;
        store.release_native_paths("writer")?;
        assert!(matches!(
            host.revalidate("writer"),
            Err(ExecutorError::BoundaryBeforeEntry(_))
        ));
        Ok(())
    }

    #[cfg(not(unix))]
    #[test]
    fn unqualified_directory_identity_refuses_native_entry()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let project = tempfile::tempdir()?;
        let host = NativePathClaims::new(Arc::new(RedbStore::open(root.path())?));
        assert!(matches!(
            host.acquire(
                "writer",
                &[TaskPathAccess {
                    path: project.path().to_string_lossy().into_owned(),
                    write: true,
                }]
            ),
            Err(ExecutorError::BoundaryBeforeEntry(_))
        ));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn aliases_conflict_and_changed_symlink_or_directory_refuses_entry()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let project = tempfile::tempdir()?;
        let other = tempfile::tempdir()?;
        let link = root.path().join("project-alias");
        std::os::unix::fs::symlink(project.path(), &link)?;
        let host = NativePathClaims::new(Arc::new(RedbStore::open(root.path().join("store"))?));
        host.acquire(
            "writer",
            &[TaskPathAccess {
                path: link.to_string_lossy().into_owned(),
                write: true,
            }],
        )?;
        assert!(matches!(
            host.acquire(
                "alias-writer",
                &[TaskPathAccess {
                    path: project.path().to_string_lossy().into_owned(),
                    write: true
                }]
            ),
            Err(ExecutorError::NativePathBusy)
        ));
        std::fs::remove_file(&link)?;
        std::os::unix::fs::symlink(other.path(), &link)?;
        assert!(matches!(
            host.revalidate("writer"),
            Err(ExecutorError::BoundaryBeforeEntry(_))
        ));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn independent_research_folders_admit_together_but_parent_capture_conflicts()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let project = tempfile::tempdir()?;
        let left = project.path().join("research-a");
        let right = project.path().join("research-b");
        std::fs::create_dir(&left)?;
        std::fs::create_dir(&right)?;
        let host = NativePathClaims::new(Arc::new(RedbStore::open(root.path())?));
        let access = |path: &Path, write| TaskPathAccess {
            path: path.to_string_lossy().into_owned(),
            write,
        };
        host.acquire("research-a", &[access(&left, true)])?;
        host.acquire("research-b", &[access(&right, true)])?;
        assert!(
            host.acquire("capture-project", &[access(project.path(), false)])
                .is_err()
        );
        assert!(host.acquire("same-folder", &[access(&left, true)]).is_err());
        host.release("research-a")?;
        assert!(
            host.acquire("capture-project", &[access(project.path(), false)])
                .is_err()
        );
        host.release("research-b")?;
        host.acquire("capture-project", &[access(project.path(), false)])?;
        assert!(host.acquire("research-a", &[access(&left, true)]).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn simultaneous_capture_and_writer_claims_have_exactly_one_owner()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let project = tempfile::tempdir()?;
        let store = Arc::new(RedbStore::open(root.path())?);
        let host = NativePathClaims::new(store.clone());
        let starts = std::sync::Barrier::new(2);
        let attempted = std::sync::Barrier::new(2);
        let outcomes = std::thread::scope(|scope| {
            let contender = |owner, write| {
                let path = TaskPathAccess {
                    path: project.path().to_string_lossy().into_owned(),
                    write,
                };
                starts.wait();
                let result = host.acquire(owner, &[path]);
                // Neither side releases a successful claim before the other has attempted entry.
                attempted.wait();
                result
            };
            let reader = scope.spawn(move || contender("capture", false));
            let writer = scope.spawn(move || contender("writer", true));
            (reader.join(), writer.join())
        });
        let reader = outcomes.0.map_err(|_| "capture claimant panicked")?;
        let writer = outcomes.1.map_err(|_| "writer claimant panicked")?;
        assert_ne!(reader.is_ok(), writer.is_ok());
        assert_eq!(
            store.native_path_claim("capture")?.is_some(),
            reader.is_ok()
        );
        assert_eq!(store.native_path_claim("writer")?.is_some(), writer.is_ok());
        Ok(())
    }
}
