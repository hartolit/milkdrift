//! Pin one component at a time under the worker's existing project mount.
//! Read through the validated descriptor, even if an editor retargets a name.
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Error, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

// Linux x86-64 open(2). O_PATH lets us reject a FIFO or device without
// opening it for I/O. O_NOFOLLOW pins a symlink itself, which we reject.
const O_PATH: i32 = 0o10_000_000;
const O_NOFOLLOW: i32 = 0o400_000;
const MAX_FILE: usize = 256 * 1024;
const MAX_ENTRIES: usize = 512;
const MAX_COPY_BYTES: u64 = 16 * 1024 * 1024;

fn descriptor(file: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

fn pin(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(O_PATH | O_NOFOLLOW)
        .open(path)?;
    let meta = file.metadata()?;
    if meta.is_dir() || (meta.is_file() && meta.nlink() == 1) {
        Ok(file)
    } else {
        Err(Error::other(
            "Only ordinary files and directories without links are supported",
        ))
    }
}

fn directory(path: &Path) -> io::Result<File> {
    let file = pin(path)?;
    if !file.metadata()?.is_dir() {
        return Err(Error::other("Expected an existing directory"));
    }
    Ok(file)
}

fn validate(path: &str) -> io::Result<()> {
    if path.len() > 1024
        || path.split('/').count() > 16
        || path.split('/').any(|part| matches!(part, "" | "." | ".."))
        || path.contains('\\')
        || path.chars().any(char::is_control)
    {
        return Err(Error::other("Use an ordinary path relative to the project"));
    }
    Ok(())
}

pub(super) fn project_path(path: &str) -> io::Result<&str> {
    let path = path.strip_prefix("/project/").unwrap_or(path);
    validate(path)?;
    Ok(path)
}

struct Entry {
    parent: File,
    path: PathBuf,
}

impl Entry {
    fn locate(root: &Path, path: &str) -> io::Result<Self> {
        validate(path)?;
        let mut parent = directory(root)?;
        let mut parts = path.split('/');
        let name = parts
            .next_back()
            .ok_or_else(|| Error::other("Missing file name"))?;
        for component in parts {
            parent = directory(&descriptor(&parent).join(component))?;
        }
        let path = descriptor(&parent).join(name);
        Ok(Self { parent, path })
    }

    fn load(&self) -> io::Result<(Vec<u8>, u32)> {
        let pinned = pin(&self.path)?;
        let meta = pinned.metadata()?;
        if !meta.is_file() || meta.len() > MAX_FILE as u64 {
            return Err(Error::other("Expected a regular file of at most 256 KiB"));
        }
        let mut bytes = Vec::new();
        File::open(descriptor(&pinned))?
            .take(MAX_FILE as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_FILE {
            return Err(Error::other("File grew beyond 256 KiB"));
        }
        Ok((bytes, meta.mode() & 0o777))
    }

    fn install(&self, before: Option<(&str, u32)>, after: &str) -> io::Result<()> {
        if after.len() > MAX_FILE {
            return Err(Error::other("Result would exceed 256 KiB"));
        }
        // Keep the staging file on the same filesystem as its destination.
        // Never reuse a pre-existing staging name or replace an unexpected file
        // during creation. A crash can leave a staging file for inspection.
        // A fresh worker can reuse PID 1 after the previous run was killed.
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(Error::other)?
            .as_nanos();
        let temp =
            descriptor(&self.parent).join(format!(".milkdrift-{}-{stamp}.tmp", std::process::id()));
        if temp == self.path {
            return Err(Error::other("Reserved staging name"));
        }
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temp)?;
        let result = (|| {
            file.write_all(after.as_bytes())?;
            if let Some((original, mode)) = before {
                file.set_permissions(Permissions::from_mode(mode))?;
                let (current, permissions) = self.load()?;
                if current != original.as_bytes() || permissions != mode {
                    return Err(Error::other("File changed during edit. Read it again."));
                }
                fs::rename(&temp, &self.path)
            } else {
                fs::hard_link(&temp, &self.path).map_err(|error| {
                    if error.kind() == io::ErrorKind::AlreadyExists {
                        Error::other("File already exists. Supply its revision for a whole-file replacement or old text for a single edit.")
                    } else {
                        error
                    }
                })
            }
        })();
        if result.is_err() || before.is_none() {
            fs::remove_file(&temp).map_err(|e| {
                Error::other(format!(
                    "Check the project before retrying. Staging cleanup failed ({e})"
                ))
            })?;
        }
        result
    }
}

pub(super) fn contents(root: &Path, path: &str) -> io::Result<Vec<u8>> {
    Ok(Entry::locate(root, path)?.load()?.0)
}

// Copy all ordinary entries or refuse the build. Even an unrecognized file
// can change how a project builds, so do not guess at exclusions.
pub(super) fn copy_project(root: &Path, work: &Path) -> io::Result<()> {
    let before = inventory(root)?;
    let mut remaining = MAX_COPY_BYTES;
    for &size in before.values() {
        if size > MAX_FILE as u64 {
            return Err(Error::other(
                "Temporary builds support files of at most 256 KiB",
            ));
        }
        remaining = remaining.checked_sub(size).ok_or_else(|| {
            Error::other("Temporary builds support at most 16 MiB of project files")
        })?;
    }
    // The sorted inventory lists each parent before its children. Only
    // create new entries inside this private directory.
    let mut directory = fs::DirBuilder::new();
    directory.mode(0o700).create(work)?;
    let changed = || Error::other("Project changed while copying. Retry the temporary build.");
    for (name, &size) in &before {
        let destination = work.join(name);
        if name.ends_with('/') {
            directory.create(destination)?;
        } else {
            let (bytes, mode) = Entry::locate(root, name)?.load()?;
            if bytes.len() as u64 != size {
                return Err(changed());
            }
            let mut file = File::create_new(destination)?;
            file.write_all(&bytes)?;
            file.set_permissions(Permissions::from_mode(0o600 | (mode & 0o111)))?;
        }
    }
    if inventory(root)? != before {
        return Err(changed());
    }
    Ok(())
}

pub(super) fn revision(text: &str) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

pub(super) enum Edit<'a> {
    Patch(&'a str),
    Replace(&'a str),
}

pub(super) fn edit(root: &Path, path: &str, edit: Edit<'_>, new: &str) -> io::Result<String> {
    let entry = Entry::locate(root, path)?;
    if let Edit::Patch("") = edit {
        entry.install(None, new)?;
        return Ok(format!("Created {path} (rev {})\n", revision(new)));
    }
    let (bytes, mode) = entry.load()?;
    let original = std::str::from_utf8(&bytes).map_err(Error::other)?;
    let updated = match edit {
        Edit::Patch(old) => {
            if !original.contains(old) || original.find(old) != original.rfind(old) {
                return Err(Error::other(
                    "OLD must occur exactly once. Read the file and include more surrounding text.",
                ));
            }
            original.replacen(old, new, 1)
        }
        Edit::Replace(expected) => {
            if expected.len() != 16
                || !expected
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            {
                return Err(Error::other(
                    "Invalid revision. Copy just the 16 lowercase hex digits after rev in the file header. Put replacement text in new.",
                ));
            }
            if revision(original) != expected {
                return Err(Error::other(
                    "Stale revision. Read the current file before replacing it.",
                ));
            }
            new.to_owned()
        }
    };
    entry.install(Some((original, mode)), &updated)?;
    Ok(format!("Updated {path} (rev {})\n", revision(&updated)))
}

// Include empty directories and all files. Stop with a refusal instead
// of inferring that a path was removed from an incomplete inventory.
pub(super) fn inventory(root: &Path) -> io::Result<BTreeMap<String, u64>> {
    fn visit(dir: File, prefix: &str, map: &mut BTreeMap<String, u64>) -> io::Result<()> {
        for entry in fs::read_dir(descriptor(&dir))? {
            if map.len() >= MAX_ENTRIES {
                return Err(Error::other(
                    "Project exceeds 512 entries. Read specific files instead.",
                ));
            }
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| Error::other("Non-UTF-8 file name"))?;
            let mut relative = format!("{prefix}{name}");
            validate(&relative)?;
            let child = pin(&entry.path())?;
            let meta = child.metadata()?;
            if meta.is_dir() {
                relative.push('/');
                map.insert(relative.clone(), 0);
                visit(child, &relative, map)?;
            } else {
                map.insert(relative, meta.len());
            }
        }
        Ok(())
    }
    let mut map = BTreeMap::new();
    visit(directory(root)?, "", &mut map)?;
    Ok(map)
}
