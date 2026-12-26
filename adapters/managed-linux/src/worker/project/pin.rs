//! Pin the approved directory in a mount namespace shared only with this start.
//! An OCI runtime need not accept a magic /proc link from another namespace.

use crate::{command, platform_error, rejected};
use milkdrift_capability_host::managed::ManagedError;
use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Duration,
};

const CONTAINER: &str = "MILKDRIFT_PROJECT_CONTAINER";
const SOURCE: &str = "MILKDRIFT_PROJECT_SOURCE";
const STAGING: &str = "milkdrift-project-pins";

fn runtime() -> Result<PathBuf, ManagedError> {
    let path = PathBuf::from(
        std::env::var_os("XDG_RUNTIME_DIR")
            .ok_or_else(|| rejected("project attachment requires a rootless user session"))?,
    );
    crate::platform::private_directory(&path)?;
    Ok(path.join(STAGING))
}

pub(super) fn stage() -> Result<PathBuf, ManagedError> {
    let root = runtime()?;
    match crate::platform::create_private_directory(&root) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(platform_error(error)),
    }
    crate::platform::private_directory(&root)?;
    allocate(&root)
}

fn allocate(root: &Path) -> Result<PathBuf, ManagedError> {
    let allocator = std::fs::File::open(root).map_err(platform_error)?;
    allocate_slot(root, allocator)
}

fn allocate_slot(root: &Path, allocator: std::fs::File) -> Result<PathBuf, ManagedError> {
    // A daemon can disappear between create and start. Count abandoned
    // placeholders against the same finite ceiling as active creators. Never
    // remove another invocation's staging name to make space.
    allocator.try_lock().map_err(|error| {
        platform_error(format!("project staging allocation unavailable: {error}"))
    })?;
    let slot = reserve_slot(root);
    // A concurrent process launch can inherit the open file description
    // until exec. Release the lock at the end of allocation even on refusal.
    allocator.unlock().map_err(platform_error)?;
    slot.map(tempfile::TempDir::keep)
}

fn reserve_slot(root: &Path) -> Result<tempfile::TempDir, ManagedError> {
    use milkdrift_capability::managed::MAX_MANAGED_USES;
    let slots = std::fs::read_dir(root)
        .map_err(platform_error)?
        .take(MAX_MANAGED_USES)
        .try_fold(0, |count, entry| entry.map(|_| count + 1))
        .map_err(platform_error)?;
    if slots == MAX_MANAGED_USES {
        return Err(rejected(
            "project staging is full. Inspect interrupted workers before retrying",
        ));
    }
    // Podman validates the source during create. Remove this empty placeholder
    // before start. Only the helper's private namespace will contain the mount.
    tempfile::Builder::new()
        .prefix("pin-")
        .tempdir_in(root)
        .map_err(platform_error)
}

pub(super) fn start(
    project: &super::PinnedProject,
    id: &str,
    timeout: Duration,
    output_limit: usize,
    cancel: Option<&AtomicBool>,
) -> Result<command::CommandOutput, ManagedError> {
    let text = |path: &Path| {
        path.to_str()
            .map(str::to_owned)
            .ok_or_else(|| rejected("project pin requires UTF-8 paths"))
    };
    let source = text(&project.source)?;
    command::run(
        Path::new("/usr/bin/podman"),
        &[
            "unshare".into(),
            "/usr/bin/unshare".into(),
            "--mount".into(),
            "--propagation".into(),
            "private".into(),
            text(&project.helper)?,
            "--internal-project-pin".into(),
            text(&project.root.physical)?,
            project.root.identity.clone(),
            timeout.as_millis().to_string(),
        ],
        &[(CONTAINER, id), (SOURCE, &source)],
        timeout,
        output_limit,
        cancel,
    )
}

/// Internal role of the configured daemon executable. The worker has already
/// inspected the container and supplies its full ID and the private mount target.
/// On Linux this replaces the helper with the bounded foreground Podman start.
///
/// # Errors
/// Refuses unsupported hosts, stale identities, invalid launch data, or any
/// failure to mount and verify the accepted directory in the private namespace.
pub fn run_project_pin_helper(
    folder: &Path,
    identity: &str,
    lifetime_ms: u64,
) -> Result<(), ManagedError> {
    crate::recipe::validate_timeout(lifetime_ms, "project descriptor lifetime")?;
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (folder, identity);
        Err(rejected("project attachment requires Linux"))
    }
    #[cfg(target_os = "linux")]
    {
        use rustix::mount::{MountFlags, mount, mount_bind};
        use std::io::Read;
        use std::os::{
            fd::AsRawFd,
            unix::{fs::MetadataExt, process::CommandExt},
        };
        // A host-root process must never perform this operation. Podman maps
        // exactly one non-root caller to namespace root.
        for map in ["/proc/self/uid_map", "/proc/self/gid_map"] {
            let mut first = String::new();
            std::fs::File::open(map)
                .map_err(rejected)?
                .take(128)
                .read_to_string(&mut first)
                .map_err(rejected)?;
            let mut fields = first.split_whitespace();
            if fields.next() != Some("0")
                || fields
                    .next()
                    .and_then(|v| v.parse::<u32>().ok())
                    .is_none_or(|id| id == 0)
                || fields.next() != Some("1")
            {
                return Err(rejected(
                    "project pins require Podman's rootless user namespace",
                ));
            }
        }
        let id = std::env::var(CONTAINER).map_err(rejected)?;
        let source = PathBuf::from(std::env::var(SOURCE).map_err(rejected)?);
        let stage = runtime()?;
        crate::platform::private_directory(&stage)?;
        if !super::super::container_id(&id)
            || source.parent() != Some(stage.as_path())
            || !crate::recipe::safe_absolute(&source)
            || !source
                .file_name()
                .and_then(|v| v.to_str())
                .is_some_and(|s| s.starts_with("pin-"))
            || source.try_exists().map_err(rejected)?
        {
            return Err(rejected(
                "pin target or inspected container identity differs",
            ));
        }
        let directory = super::open_directory(folder, identity)?;
        let owner = directory.metadata().map_err(rejected)?;
        if owner.uid() != 0 || owner.gid() != 0 {
            return Err(rejected(
                "project owner does not match the rootless user and group mappings",
            ));
        }
        // Empty tmpfs hides any other staging names. Both mounts disappear
        // with this private namespace, even on an interrupted start.
        mount(
            "tmpfs",
            &stage,
            "tmpfs",
            MountFlags::NODEV | MountFlags::NOSUID | MountFlags::NOEXEC,
            c"mode=0700,size=65536",
        )
        .map_err(|error| platform_error(format!("private project staging failed: {error}")))?;
        std::fs::create_dir(&source).map_err(platform_error)?;
        mount_bind(format!("/proc/self/fd/{}", directory.as_raw_fd()), &source)
            .map_err(|error| platform_error(format!("descriptor bind refused: {error}")))?;
        super::open_directory(&source, identity)?;
        super::open_directory(folder, identity)?;
        // Keep Podman's rootless namespace environment. The caller owns the
        // deadline, output pipes and cancellation for this same process group.
        Err(platform_error(
            std::process::Command::new("/usr/bin/podman")
                .env_remove(CONTAINER)
                .env_remove(SOURCE)
                .args(["start", "--attach", &id])
                .exec(),
        ))
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn a_duplicated_directory_handle_does_not_extend_the_staging_lock()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let directory = std::fs::File::open(root.path())?;
    directory.try_lock()?;
    assert!(matches!(
        allocate(root.path()),
        Err(ManagedError::Platform(_))
    ));
    assert_eq!(std::fs::read_dir(root.path())?.count(), 0);
    directory.unlock()?;
    let first = allocate_slot(root.path(), directory.try_clone()?)?;
    let second = allocate(root.path())?;
    assert_ne!(first, second);
    assert!(first.is_dir() && second.is_dir());
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn interrupted_placeholders_remain_bounded_without_reusing_or_removing_them()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    for _ in 0..milkdrift_capability::managed::MAX_MANAGED_USES {
        allocate(root.path())?;
    }
    let directory = std::fs::File::open(root.path())?;
    let refusal = allocate_slot(root.path(), directory.try_clone()?)
        .err()
        .ok_or("allocated past staging cap")?;
    assert!(refusal.to_string().contains("staging is full"));
    std::fs::File::open(root.path())?.try_lock()?;
    assert_eq!(
        std::fs::read_dir(root.path())?.count(),
        milkdrift_capability::managed::MAX_MANAGED_USES
    );
    Ok(())
}
