//! Project tasks mount the accepted native identity. The installation continues
//! to own its working volume, which never becomes part of a project attachment.
use crate::{LinuxManagedPlatform, command, platform_error, recipe::Deployment, rejected};
use milkdrift_capability_host::{capture_native_project_root, managed::ManagedError};
use milkdrift_persistence::NativePathRoot;
#[cfg(target_os = "linux")]
use std::fs::File;
use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Duration,
};
pub(super) mod pin;

const PROJECT_ID: u64 = 65_534;

pub(super) struct PinnedProject {
    root: NativePathRoot,
    temporary: bool,
    #[cfg(target_os = "linux")]
    directory: File,
    helper: PathBuf,
    source: PathBuf,
}

#[cfg(target_os = "linux")]
fn open_directory(path: &Path, identity: &str) -> Result<File, ManagedError> {
    use rustix::fs::{Mode, OFlags};
    use std::os::unix::fs::MetadataExt;
    let directory = File::from(
        rustix::fs::open(
            path,
            OFlags::RDONLY
                | OFlags::CLOEXEC
                | OFlags::DIRECTORY
                | OFlags::NONBLOCK
                | OFlags::NOFOLLOW,
            Mode::empty(),
        )
        .map_err(rejected)?,
    );
    let meta = directory.metadata().map_err(rejected)?;
    if format!("unix:{}:{}", meta.dev(), meta.ino()) != identity {
        return Err(rejected("project folder was replaced before Podman entry"));
    }
    Ok(directory)
}

impl PinnedProject {
    pub(super) fn capture(
        root: NativePathRoot,
        d: &Deployment,
        helper: Option<&Path>,
        temporary: bool,
    ) -> Result<Self, ManagedError> {
        let helper = helper
            .ok_or_else(|| rejected("Podman attachment needs the configured daemon pin helper"))?;
        #[cfg(target_os = "linux")]
        if rustix::process::getuid().is_root() {
            return Err(rejected("project attachments require a rootless account"));
        }
        let home = PathBuf::from(
            std::env::var_os("HOME").ok_or_else(|| rejected("rootless home missing"))?,
        );
        let runtime = PathBuf::from(
            std::env::var_os("XDG_RUNTIME_DIR")
                .ok_or_else(|| rejected("active rootless user session missing"))?,
        );
        for protected in [
            &d.manager_root,
            &d.systemd_directory,
            &d.quadlet_directory,
            &runtime,
            &home.join(".local/share/containers"),
            &home.join(".config/containers"),
            Path::new("/proc"),
            Path::new("/dev"),
            Path::new("/sys"),
        ] {
            if root.physical.starts_with(protected) || protected.starts_with(&root.physical) {
                return Err(rejected(
                    "project overlaps protected manager, engine or kernel state",
                ));
            }
        }
        Self::open(root, helper, temporary)
    }

    #[cfg(target_os = "linux")]
    fn open(root: NativePathRoot, helper: &Path, temporary: bool) -> Result<Self, ManagedError> {
        let directory = open_directory(&root.physical, &root.identity)?;
        let project = Self {
            directory,
            root,
            temporary,
            helper: helper.to_owned(),
            source: PathBuf::new(),
        };
        project.revalidate()?;
        Ok(project)
    }
    #[cfg(not(target_os = "linux"))]
    fn open(_root: NativePathRoot, _helper: &Path, _temporary: bool) -> Result<Self, ManagedError> {
        Err(rejected("project attachments require Linux"))
    }

    pub(super) fn matches(&self, root: &NativePathRoot, temporary: bool) -> bool {
        &self.root == root && self.temporary == temporary
    }

    // Narrow the mount for this command while retaining the complete
    // accepted claim for revalidation, including its original write bit.
    fn writable(&self) -> bool {
        self.root.write && !self.temporary
    }

    pub(super) fn revalidate(&self) -> Result<(), ManagedError> {
        if capture_native_project_root(&self.root.requested, self.root.write).map_err(rejected)?
            != self.root
            || self.root.physical.parent().is_none()
        {
            return Err(rejected(
                "project folder changed after preparation. Restore it before entry",
            ));
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = self.directory.metadata().map_err(rejected)?;
            let uid = rustix::process::getuid();
            if meta.uid() != uid.as_raw()
                || meta.gid() != rustix::process::getgid().as_raw()
                || meta.mode() & 0o500 != 0o500
                || self.root.write && meta.mode() & 0o200 == 0
            {
                return Err(rejected(
                    "Podman projects require the daemon UID, primary GID, owner read/search and selected write access. Ownership and labels cannot be changed automatically",
                ));
            }
            let helper = &self.helper;
            let meta = std::fs::symlink_metadata(helper).map_err(rejected)?;
            if !helper.is_absolute()
                || !meta.is_file()
                || helper.canonicalize().map_err(rejected)? != *helper
                || helper.starts_with(&self.root.physical)
                || meta.mode() & 0o022 != 0
                || meta.mode() & 0o111 == 0
                || (meta.uid() != 0 && meta.uid() != uid.as_raw())
            {
                return Err(rejected(
                    "use a canonical trusted daemon pin executable outside the project, without group or other write permission",
                ));
            }
        }
        Ok(())
    }

    pub(super) fn stage(&mut self) -> Result<(), ManagedError> {
        self.revalidate()?;
        let engine = LinuxManagedPlatform::podman(&["info".into(), "--format=json".into()])?;
        let info = serde_json::from_slice(&engine).map_err(platform_error)?;
        LinuxManagedPlatform::verify_engine_info(&info, 1)?;
        self.verify_engine_paths(&info)?;
        self.source = pin::stage()?;
        Ok(())
    }

    fn verify_engine_paths(&self, value: &serde_json::Value) -> Result<(), ManagedError> {
        for field in ["graphRoot", "runRoot"] {
            let path = value
                .get("store")
                .and_then(|store| store.get(field))
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| rejected("Podman did not report protected storage roots"))?;
            let path = Path::new(path).canonicalize().map_err(rejected)?;
            if path.starts_with(&self.root.physical) || self.root.physical.starts_with(&path) {
                return Err(rejected(
                    "project overlaps Podman's configured storage or runtime",
                ));
            }
        }
        Ok(())
    }

    pub(super) fn arguments(&self, timeout_ms: u64) -> Result<Vec<String>, ManagedError> {
        if !crate::recipe::safe_absolute(&self.source) {
            return Err(rejected("a private project staging path is required"));
        }
        let seconds = u32::try_from(timeout_ms.div_ceil(1000))
            .map_err(|_| rejected("project task exceeds Podman's runtime bound"))?;
        Ok(vec![
            format!(
                "--userns=auto:size={},uidmapping={PROJECT_ID}:0:1,gidmapping={PROJECT_ID}:0:1",
                crate::recipe::PRIVATE_USER_IDS
            ),
            format!("--user={PROJECT_ID}:{PROJECT_ID}"),
            format!("--timeout={seconds}"),
            "--mount".into(),
            format!(
                "type=bind,src={},dst=/project,{},bind-propagation=rprivate,bind-nonrecursive",
                self.source.display(),
                if self.writable() { "rw" } else { "ro" }
            ),
            "--workdir=/project".into(),
            "--env=HOME=/tmp".into(),
        ])
    }

    pub(super) fn start(
        &self,
        id: &str,
        timeout: Duration,
        output_limit: usize,
        cancel: Option<&AtomicBool>,
    ) -> Result<command::CommandOutput, ManagedError> {
        self.revalidate()?;
        std::fs::remove_dir(&self.source).map_err(platform_error)?;
        pin::start(self, id, timeout, output_limit, cancel)
    }

    pub(super) fn verify(
        &self,
        value: &serde_json::Value,
        timeout_ms: u64,
    ) -> Result<(), ManagedError> {
        self.revalidate()?;
        if value
            .pointer("/State/Status")
            .and_then(serde_json::Value::as_str)
            != Some("created")
            || value
                .pointer("/Config/Timeout")
                .and_then(serde_json::Value::as_u64)
                != Some(timeout_ms.div_ceil(1000))
            || value
                .pointer("/HostConfig/RestartPolicy/Name")
                .and_then(serde_json::Value::as_str)
                != Some("no")
            || value
                .pointer("/HostConfig/RestartPolicy/MaximumRetryCount")
                .and_then(serde_json::Value::as_u64)
                != Some(0)
        {
            return Err(platform_error(
                "project worker start state, timeout or restart policy differs",
            ));
        }
        if value
            .pointer("/Config/WorkingDir")
            .and_then(serde_json::Value::as_str)
            != Some("/project")
            || value
                .pointer("/Config/User")
                .and_then(serde_json::Value::as_str)
                != Some(&format!("{PROJECT_ID}:{PROJECT_ID}"))
            || !project_id_mappings(value.pointer("/HostConfig/IDMappings"))
            || value.pointer("/HostConfig/GroupAdd").is_some_and(|groups| {
                !groups.is_null() && !groups.as_array().is_some_and(Vec::is_empty)
            })
        {
            return Err(platform_error(
                "project worker requires /project and exact non-root UID/GID mappings",
            ));
        }
        let expected = format!("{}:/project:", self.source.display());
        let mode = if self.writable() { "rw" } else { "ro" };
        let binds = value
            .pointer("/HostConfig/Binds")
            .and_then(serde_json::Value::as_array);
        let binding = match binds.map(Vec::as_slice) {
            Some([binding]) => binding.as_str().and_then(|v| v.strip_prefix(&expected)),
            _ => None,
        };
        if !binding.is_some_and(|options| {
            let actual = options.split(',').collect::<Vec<_>>();
            actual.len() == 5
                && [mode, "rprivate", "bind", "nosuid", "nodev"]
                    .into_iter()
                    .all(|word| actual.contains(&word))
        }) {
            return Err(platform_error(
                "project bind mount has an unexpected source or options",
            ));
        }
        let mounts = value
            .get("Mounts")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| platform_error("attached worker actual mounts missing"))?;
        let mut project = false;
        let mut temporary = false;
        for mount in mounts {
            match mount.get("Destination").and_then(serde_json::Value::as_str) {
                Some("/tmp")
                    if !temporary
                        && mount.get("Type").and_then(serde_json::Value::as_str)
                            == Some("tmpfs") =>
                {
                    temporary = true
                }
                Some("/project")
                    if !project
                        && mount.get("Type").and_then(serde_json::Value::as_str)
                            == Some("bind")
                        && mount.get("Source").and_then(serde_json::Value::as_str)
                            == self.source.to_str()
                        && mount.get("RW").and_then(serde_json::Value::as_bool)
                            == Some(self.writable())
                        && mount.get("Propagation").and_then(serde_json::Value::as_str)
                            == Some("rprivate")
                        && mount.get("Mode").and_then(serde_json::Value::as_str) == Some("")
                        && mount
                            .get("Options")
                            .and_then(serde_json::Value::as_array)
                            .is_some_and(|options| {
                                options.len() == 3
                                    && ["bind", "nosuid", "nodev"]
                                        .into_iter()
                                        .all(|word| options.iter().any(|v| v == word))
                            }) =>
                {
                    project = true
                }
                _ => {
                    return Err(platform_error(
                        "project worker has an extra or mismatched mount",
                    ));
                }
            }
        }
        if !project {
            return Err(platform_error("project attachment missing"));
        }
        Ok(())
    }
}

pub(super) fn verify_command(
    value: &serde_json::Value,
    argv: &[String],
) -> Result<(), ManagedError> {
    let (executable, args) = argv
        .split_first()
        .ok_or_else(|| rejected("project command missing"))?;
    let exact_args = match value.get("Args") {
        Some(serde_json::Value::Null) => args.is_empty(),
        Some(serde_json::Value::Array(observed)) => observed.iter().eq(args),
        _ => false,
    };
    if value.get("Path").and_then(serde_json::Value::as_str) != Some(executable) || !exact_args {
        return Err(platform_error(
            "project worker command differs from the accepted arguments",
        ));
    }
    Ok(())
}

impl Drop for PinnedProject {
    fn drop(&mut self) {
        if !self.source.as_os_str().is_empty()
            && let Err(error) = std::fs::remove_dir(&self.source)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::error!(%error,"empty project staging directory cleanup unconfirmed");
        }
    }
}

fn project_id_mappings(value: Option<&serde_json::Value>) -> bool {
    ["UidMap", "GidMap"].into_iter().all(|key| {
        let Some(maps) = value
            .and_then(|v| v.get(key))
            .and_then(serde_json::Value::as_array)
        else {
            return false;
        };
        let Some(mut ranges) = maps
            .iter()
            .map(|map| {
                let mut fields = map.as_str()?.split(':').map(str::parse::<u32>);
                let container = fields.next()?.ok()?;
                let host = fields.next()?.ok()?;
                let size = fields.next()?.ok()?;
                if fields.next().is_some() || size == 0 {
                    return None;
                }
                Some((container, host, size))
            })
            .collect::<Option<Vec<_>>>()
        else {
            return false;
        };
        ranges.sort_unstable_by_key(|r| r.1);
        let mut next = 0u32;
        for &(container, host, size) in &ranges {
            if host < next || host == 0 && (u64::from(container) != PROJECT_ID || size != 1) {
                return false;
            }
            let Some(end) = host.checked_add(size) else {
                return false;
            };
            next = end;
        }
        if ranges.first().is_none_or(|r| r.1 != 0) {
            return false;
        }
        ranges.sort_unstable();
        next = 0;
        for (container, _, size) in ranges {
            if container != next {
                return false;
            }
            let Some(end) = container.checked_add(size) else {
                return false;
            };
            next = end;
        }
        u64::from(next) == crate::recipe::PRIVATE_USER_IDS
    })
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
