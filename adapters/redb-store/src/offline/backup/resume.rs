//! The stopped source is the reference until projection begins. Keep the copy
//! journal beside the guarded destination so it cannot become a workflow file.
//! A retry rebuilds the exact sequence from the locked source. Only an entry
//! with durable intent and no completion can have a partial destination.
#![deny(clippy::arithmetic_side_effects)]

use super::{CONVERSION_GUARD, FileEntry, MANIFEST, inventory, paths, verify_guard, write_guard};
use crate::{
    error,
    offline::{COPY_CHUNK_BYTES, MAX_OFFLINE_DATABASE_BYTES, refuse_inspection_clone},
    store::{DATABASE_FILENAME, filesystem::verify_opened_identity, sync_owned_directory},
};
use milkdrift_persistence::PersistenceError;
use redb::{StorageBackend, backends::FileBackend};
use std::{
    fs::{self, File},
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
};

#[cfg(test)]
mod tests;

const HASH_BYTES: usize = blake3::OUT_LEN;
const RECORD_BYTES: usize = HASH_BYTES * 2;

type Inventory = (Vec<String>, Vec<FileEntry>);

pub(in crate::offline) fn resume_generation(
    root: &Path,
    source: &FileBackend,
    database_bytes: u64,
    destination: &Path,
) -> Result<Inventory, PersistenceError> {
    refuse_inspection_clone(root)?;
    let plan = Plan::read(root, source, database_bytes, destination)?;
    let mut journal = Journal::open(&plan)?;
    let target = &plan.destination;
    if !exists(target)? {
        if journal.written != HASH_BYTES {
            return Err(error::corruption("conversion lost its working directory"));
        }
        paths::create_directory(target)?;
        write_guard(target, CONVERSION_GUARD)?;
        sync_parent(target)?;
        #[cfg(test)]
        tests::interrupt(tests::Step::Guard)?;
    }
    let (directories, files) = journal.check_destination(&plan)?;
    let completed = journal.completed()?;
    for (ordinal, directory) in plan.directories.iter().enumerate().skip(completed) {
        journal.intent(ordinal)?;
        let path = target.join(directory);
        if ordinal >= directories.len() {
            paths::create_directory(&path)?;
        }
        sync_owned_directory(&path)?;
        sync_parent(&path)?;
        #[cfg(test)]
        tests::interrupt(tests::Step::Directory)?;
        journal.complete(ordinal)?;
    }
    for (position, entry) in plan.files.iter().enumerate() {
        let ordinal = plan
            .directories
            .len()
            .checked_add(position)
            .ok_or_else(invalid_progress)?;
        let path = target.join(&entry.path);
        if ordinal < completed {
            check_file(&path, entry)?;
            continue;
        }
        journal.intent(ordinal)?;
        copy_file(root, source, &path, entry, files.get(position))?;
        sync_parent(&path)?;
        #[cfg(test)]
        tests::interrupt(tests::Step::File)?;
        journal.complete(ordinal)?;
        #[cfg(test)]
        tests::interrupt(tests::Step::Recorded)?;
    }
    journal.file.rewind().map_err(error::io)?;
    if plan.check_prefix(&mut journal.file)? != plan.sequence.len() {
        return Err(invalid_progress());
    }
    sync_owned_directory(target)?;
    verify_guard(target, CONVERSION_GUARD)?;
    Ok((plan.directories, plan.files))
}

// After redb has opened the copy, the destination database may legitimately
// differ. The source and its completed copy journal must still agree exactly.
// Activation checks its own source fence, which is outside the inventory.
pub(in crate::offline) fn verify_source(
    root: &Path,
    source: &FileBackend,
    database_bytes: u64,
    destination: &Path,
) -> Result<Inventory, PersistenceError> {
    let plan = Plan::read(root, source, database_bytes, destination)?;
    paths::private_directory(&plan.destination)?;
    verify_guard(&plan.destination, CONVERSION_GUARD)?;
    let mut file = paths::read_file(&plan.journal)?;
    if plan.check_prefix(&mut file)? != plan.sequence.len() {
        return Err(invalid_progress());
    }
    Ok((plan.directories, plan.files))
}

struct Plan {
    destination: PathBuf,
    journal: PathBuf,
    directories: Vec<String>,
    files: Vec<FileEntry>,
    sequence: Vec<u8>,
}

impl Plan {
    fn read(
        root: &Path,
        source: &FileBackend,
        database_bytes: u64,
        destination: &Path,
    ) -> Result<Self, PersistenceError> {
        paths::directory(root)?;
        let root = fs::canonicalize(root).map_err(error::io)?;
        if exists(&root.join(MANIFEST))?
            || !(1..=MAX_OFFLINE_DATABASE_BYTES).contains(&database_bytes)
            || source.len().map_err(error::io)? != database_bytes
        {
            return Err(error::corruption(
                "invalid conversion source or database length",
            ));
        }
        let parent = parent(destination)?;
        paths::private_directory(parent)?;
        let parent = fs::canonicalize(parent).map_err(error::io)?;
        let name = destination
            .file_name()
            .ok_or_else(|| error::corruption("missing conversion destination name"))?;
        paths::relative(
            name.to_str()
                .ok_or_else(|| error::corruption("conversion destination name is not UTF-8"))?,
        )?;
        let destination = parent.join(name);
        if destination.starts_with(&root) || root.starts_with(&destination) {
            return Err(error::corruption(
                "conversion source and destination overlap",
            ));
        }
        let mut sibling = name.to_owned();
        sibling.push(".milkdrift-copy");
        let journal = parent.join(sibling);

        let (directories, mut files) = inventory(&root)?;
        if !files
            .iter()
            .any(|entry| entry.path == DATABASE_FILENAME && entry.bytes == database_bytes)
        {
            return Err(error::corruption(
                "conversion inventory lost the source database",
            ));
        }
        let mut fingerprint = blake3::Hasher::new();
        fingerprint.update(b"milkdrift.offline.copy.v1\0");
        for path in [&root, &destination] {
            fingerprint.update(blake3::hash(path.as_os_str().as_encoded_bytes()).as_bytes());
        }
        serde_json::to_writer(&mut fingerprint, &directories)?;
        for entry in &mut files {
            let file = paths::read_file(&root.join(&entry.path))?;
            let identity = file_identity(&file)?;
            entry.blake3 = read_source(file, source, entry, |_| Ok(()))?;
            serde_json::to_writer(&mut fingerprint, &(identity, entry))?;
        }
        // inventory caps the number of records at 100,000. One 32-byte
        // fingerprint and two 32-byte checkpoints per path take at most 6,400,032 bytes.
        let mut sequence = fingerprint.finalize().as_bytes().to_vec();
        for path in directories
            .iter()
            .chain(files.iter().map(|file| &file.path))
        {
            fingerprint.update(b"intent");
            serde_json::to_writer(&mut fingerprint, path)?;
            sequence.extend_from_slice(fingerprint.finalize().as_bytes());
            fingerprint.update(b"complete");
            sequence.extend_from_slice(fingerprint.finalize().as_bytes());
        }
        Ok(Self {
            destination,
            journal,
            directories,
            files,
            sequence,
        })
    }

    fn check_prefix(&self, file: &mut File) -> Result<usize, PersistenceError> {
        let mut bytes = Vec::new();
        let limit = self
            .sequence
            .len()
            .checked_add(1)
            .ok_or_else(invalid_progress)?;
        file.take(limit as u64)
            .read_to_end(&mut bytes)
            .map_err(error::io)?;
        if bytes.len() < HASH_BYTES || !self.sequence.starts_with(&bytes) {
            return Err(invalid_progress());
        }
        Ok(bytes.len())
    }
}

struct Journal<'a> {
    file: File,
    sequence: &'a [u8],
    written: usize,
}

impl<'a> Journal<'a> {
    fn open(plan: &'a Plan) -> Result<Self, PersistenceError> {
        if !exists(&plan.journal)? {
            if exists(&plan.destination)? {
                return Err(error::corruption(
                    "existing conversion directory has no copy journal",
                ));
            }
            let mut file = paths::new_file(&plan.journal)?;
            file.write_all(
                plan.sequence
                    .get(..HASH_BYTES)
                    .ok_or_else(invalid_progress)?,
            )
            .map_err(error::io)?;
            file.sync_all().map_err(error::io)?;
            sync_parent(&plan.journal)?;
            #[cfg(test)]
            tests::interrupt(tests::Step::Fingerprint)?;
        }
        let mut file = append_handle(&plan.journal)?;
        file.try_lock().map_err(|cause| error::io(cause.into()))?;
        let written = plan.check_prefix(&mut file)?;
        // A retry can observe a complete previous write whose sync failed.
        // Make its intent durable again before creating the addressed entry.
        file.sync_all().map_err(error::io)?;
        sync_parent(&plan.journal)?;
        Ok(Self {
            file,
            sequence: &plan.sequence,
            written,
        })
    }

    fn completed(&self) -> Result<usize, PersistenceError> {
        Ok(self
            .written
            .checked_sub(HASH_BYTES)
            .ok_or_else(invalid_progress)?
            / RECORD_BYTES)
    }

    fn check_destination(&self, plan: &Plan) -> Result<Inventory, PersistenceError> {
        paths::private_directory(&plan.destination)?;
        verify_guard(&plan.destination, CONVERSION_GUARD)?;
        if exists(&plan.destination.join(MANIFEST))? {
            return Err(error::corruption(
                "conversion directory contains a backup manifest",
            ));
        }
        let (directories, files) = inventory(&plan.destination)?;
        let count = directories
            .len()
            .checked_add(files.len())
            .ok_or_else(invalid_progress)?;
        let done = self.completed()?;
        let phase = self
            .written
            .checked_sub(HASH_BYTES)
            .ok_or_else(invalid_progress)?
            % RECORD_BYTES;
        let ahead = count.checked_sub(done).ok_or_else(invalid_progress)?;
        // A torn checkpoint must be an exact prefix. A partial intent permits
        // no data, and a partial completion requires the entire entry.
        if ahead > usize::from(phase >= HASH_BYTES)
            || phase > HASH_BYTES && ahead != 1
            || !plan.directories.starts_with(&directories)
            || !files.is_empty() && directories != plan.directories
        {
            return Err(invalid_progress());
        }
        for (position, file) in files.iter().enumerate() {
            let expected = plan.files.get(position).ok_or_else(invalid_progress)?;
            let partial = ahead == 1 && phase == HASH_BYTES && files.last() == Some(file);
            if file.path != expected.path
                || file.bytes > expected.bytes
                || !partial && file.bytes != expected.bytes
            {
                return Err(invalid_progress());
            }
        }
        Ok((directories, files))
    }

    fn intent(&mut self, ordinal: usize) -> Result<(), PersistenceError> {
        self.advance(ordinal, HASH_BYTES)
    }

    fn complete(&mut self, ordinal: usize) -> Result<(), PersistenceError> {
        self.advance(ordinal, RECORD_BYTES)
    }

    fn advance(&mut self, ordinal: usize, phase: usize) -> Result<(), PersistenceError> {
        let end = ordinal
            .checked_mul(RECORD_BYTES)
            .and_then(|offset| offset.checked_add(HASH_BYTES))
            .and_then(|offset| offset.checked_add(phase))
            .ok_or_else(invalid_progress)?;
        if end > self.written {
            let bytes = self
                .sequence
                .get(self.written..end)
                .ok_or_else(invalid_progress)?;
            self.file.write_all(bytes).map_err(error::io)?;
            self.file.sync_all().map_err(error::io)?;
            self.written = end;
        }
        Ok(())
    }
}

fn copy_file(
    root: &Path,
    source: &FileBackend,
    path: &Path,
    entry: &FileEntry,
    existing: Option<&FileEntry>,
) -> Result<(), PersistenceError> {
    let mut output = if existing.is_some() {
        append_handle(path)?
    } else {
        paths::new_file(path)?
    };
    let mut prefix = existing.map_or(0, |file| file.bytes);
    if output.metadata().map_err(error::io)?.len() != prefix {
        return Err(invalid_progress());
    }
    let file = paths::read_file(&root.join(&entry.path))?;
    let digest = read_source(file, source, entry, |chunk| {
        let overlap =
            usize::try_from(prefix.min(chunk.len() as u64)).map_err(|_| invalid_progress())?;
        let (retained, missing) = chunk
            .split_at_checked(overlap)
            .ok_or_else(invalid_progress)?;
        if overlap != 0 {
            let mut bytes = vec![0; overlap];
            output.read_exact(&mut bytes).map_err(error::io)?;
            if bytes != retained {
                return Err(error::corruption(
                    "interrupted copy differs from its source",
                ));
            }
            prefix = prefix
                .checked_sub(overlap as u64)
                .ok_or_else(invalid_progress)?;
        }
        if !missing.is_empty() {
            output.write_all(missing).map_err(error::io)?;
            #[cfg(test)]
            tests::interrupt(tests::Step::Chunk)?;
        }
        Ok(())
    })?;
    if digest != entry.blake3 || prefix != 0 {
        return Err(error::corruption("source changed during conversion copy"));
    }
    output.sync_all().map_err(error::io)?;
    check_file(path, entry)
}

fn read_source(
    mut file: File,
    source: &FileBackend,
    entry: &FileEntry,
    mut consume: impl FnMut(&[u8]) -> Result<(), PersistenceError>,
) -> Result<String, PersistenceError> {
    let mut digest = blake3::Hasher::new();
    let mut offset = 0;
    while offset < entry.bytes {
        let remaining = entry
            .bytes
            .checked_sub(offset)
            .ok_or_else(invalid_progress)?;
        let count = usize::try_from(remaining.min(COPY_CHUNK_BYTES as u64))
            .map_err(|_| invalid_progress())?;
        let bytes = if entry.path == DATABASE_FILENAME {
            if source.len().map_err(error::io)? != entry.bytes {
                return Err(error::corruption("locked database length changed"));
            }
            source.read(offset, count).map_err(error::io)?
        } else {
            let mut bytes = vec![0; count];
            file.read_exact(&mut bytes).map_err(error::io)?;
            bytes
        };
        digest.update(&bytes);
        consume(&bytes)?;
        offset = offset
            .checked_add(count as u64)
            .ok_or_else(invalid_progress)?;
    }
    if file.metadata().map_err(error::io)?.len() != entry.bytes {
        return Err(error::corruption("conversion source file length changed"));
    }
    Ok(digest.finalize().to_hex().to_string())
}

fn file_identity(file: &File) -> Result<(u64, u64), PersistenceError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let metadata = file.metadata().map_err(error::io)?;
        Ok((metadata.dev(), metadata.ino()))
    }
    #[cfg(windows)]
    {
        let info = winapi_util::file::information(file).map_err(error::io)?;
        Ok((info.volume_serial_number(), info.file_index()))
    }
    #[cfg(not(any(unix, windows)))]
    Err(error::corruption(
        "conversion file identities are unavailable",
    ))
}

fn check_file(path: &Path, entry: &FileEntry) -> Result<(), PersistenceError> {
    let (bytes, hash) = paths::hash_file(path)?;
    if bytes != entry.bytes || hash != entry.blake3 {
        return Err(error::corruption("conversion file digest mismatch"));
    }
    Ok(())
}

fn append_handle(path: &Path) -> Result<File, PersistenceError> {
    let checked = paths::read_file(path)?;
    let mut file = fs::OpenOptions::new()
        .read(true)
        .append(true)
        .open(path)
        .map_err(error::io)?;
    verify_opened_identity(path, &file, false)?;
    if file_identity(&checked)? != file_identity(&file)? {
        return Err(error::corruption("conversion file changed while opening"));
    }
    file.rewind().map_err(error::io)?;
    Ok(file)
}

fn exists(path: &Path) -> Result<bool, PersistenceError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(cause) if cause.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(cause) => Err(error::io(cause)),
    }
}

fn parent(path: &Path) -> Result<&Path, PersistenceError> {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| error::corruption("conversion requires an explicit parent"))
}

fn sync_parent(path: &Path) -> Result<(), PersistenceError> {
    sync_owned_directory(parent(path)?)
}

fn invalid_progress() -> PersistenceError {
    error::corruption("conversion copy journal, source or staged inventory disagrees")
}
