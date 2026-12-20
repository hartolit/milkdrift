//! Opening redb can change the copied database before conversion writes a row.
//! Remember that boundary separately from the predicted logical result. Both
//! markers live outside the generation and can only be published once.

use crate::{
    error,
    offline::{backup, paths},
    schema::{INTERNAL_DOCUMENT_FORMAT_VERSION, STORAGE_SCHEMA_VERSION},
    store::{filesystem::verify_opened_identity, sync_owned_directory},
};
use blake3::Hash;
use milkdrift_persistence::PersistenceError;
use milkdrift_workspace::ContentDigest;
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[cfg(test)]
mod tests;

pub(super) struct Seal {
    parent: PathBuf,
    destination: PathBuf,
    started: PathBuf,
    bound: PathBuf,
    identity: Hash,
}

#[derive(PartialEq, Eq)]
enum Progress {
    Copying,
    Started,
    Bound(Hash),
}

impl Seal {
    pub(super) fn new(destination: &Path, source_digest: &str) -> Result<Self, PersistenceError> {
        ContentDigest::from_hex(source_digest)
            .map_err(|_| error::corruption("invalid conversion source digest"))?;
        // The working directory may not exist when the caller first checks
        // progress. Its parent must already be under the operator's control.
        let parent = destination
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .ok_or_else(|| error::corruption("conversion requires a private parent"))?;
        paths::private_directory(parent)?;
        let parent = fs::canonicalize(parent).map_err(error::io)?;
        let name = destination
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| error::corruption("conversion needs a UTF-8 destination name"))?;
        paths::relative(name)?;
        let destination = parent.join(name);
        let mut identity = blake3::Hasher::new();
        identity.update(b"milkdrift.offline.projection.v1\0");
        identity.update(&STORAGE_SCHEMA_VERSION.to_be_bytes());
        identity.update(&INTERNAL_DOCUMENT_FORMAT_VERSION.to_be_bytes());
        identity.update(source_digest.as_bytes());
        identity.update(destination.as_os_str().as_encoded_bytes());
        Ok(Self {
            started: parent.join(format!("{name}.milkdrift-start")),
            bound: parent.join(format!("{name}.milkdrift-seal")),
            parent,
            destination,
            identity: identity.finalize(),
        })
    }

    pub(super) fn started(&self) -> Result<bool, PersistenceError> {
        if self.progress()? == Progress::Copying {
            return Ok(false);
        }
        // An earlier attempt may have returned just after publishing the name.
        sync_owned_directory(&self.parent)?;
        Ok(true)
    }

    pub(super) fn start(&self) -> Result<(), PersistenceError> {
        if !self.started()? {
            self.guard()?;
            self.publish(&self.started, self.identity.as_bytes())?;
            if !self.started()? {
                return Err(error::corruption("conversion start marker disappeared"));
            }
        }
        Ok(())
    }

    pub(super) fn bind(&self, logical_digest: Hash) -> Result<(), PersistenceError> {
        match self.progress()? {
            Progress::Copying => return Err(error::corruption("conversion has not started")),
            Progress::Started => self.publish(&self.bound, &self.binding(logical_digest))?,
            Progress::Bound(_) => {}
        }
        self.verify(logical_digest)?;
        sync_owned_directory(&self.parent)
    }

    pub(super) fn verify(&self, logical_digest: Hash) -> Result<(), PersistenceError> {
        if self.progress()? != Progress::Bound(logical_digest) {
            return Err(error::corruption(
                "conversion result differs from the sealed generation",
            ));
        }
        Ok(())
    }

    fn guard(&self) -> Result<(), PersistenceError> {
        paths::directory(&self.destination)?;
        if fs::canonicalize(&self.destination).map_err(error::io)? != self.destination {
            return Err(error::corruption("conversion destination changed identity"));
        }
        if !self
            .destination
            .join(crate::offline::INSPECTION_MARKER)
            .try_exists()
            .map_err(error::io)?
        {
            return Err(error::corruption(
                "conversion destination is no longer guarded and may already be active. Keep the source fenced and inspect the destination",
            ));
        }
        backup::verify_guard(&self.destination, backup::CONVERSION_GUARD)
    }

    fn progress(&self) -> Result<Progress, PersistenceError> {
        let start = marker(&self.started)?;
        let bound = marker(&self.bound)?;
        if start.is_none() && bound.is_none() {
            return Ok(Progress::Copying);
        }
        if start.as_deref() != Some(self.identity.as_bytes().as_slice()) {
            return Err(error::corruption(
                "conversion start does not match the source, destination and format",
            ));
        }
        self.guard()?;
        let Some(bytes) = bound else {
            return Ok(Progress::Started);
        };
        let digest = bytes
            .get(..blake3::OUT_LEN)
            .and_then(|prefix| prefix.try_into().ok())
            .map(Hash::from_bytes)
            .ok_or_else(|| error::corruption("incomplete conversion seal"))?;
        if bytes != self.binding(digest) {
            return Err(error::corruption("invalid conversion seal"));
        }
        Ok(Progress::Bound(digest))
    }

    fn binding(&self, digest: Hash) -> Vec<u8> {
        let mut check = blake3::Hasher::new();
        check.update(self.identity.as_bytes());
        check.update(digest.as_bytes());
        let mut bytes = digest.as_bytes().to_vec();
        bytes.extend_from_slice(check.finalize().as_bytes());
        bytes
    }

    fn publish(&self, path: &Path, bytes: &[u8]) -> Result<(), PersistenceError> {
        let mut staged = NamedTempFile::new_in(&self.parent).map_err(error::io)?;
        staged.write_all(bytes).map_err(error::io)?;
        staged.as_file().sync_all().map_err(error::io)?;
        verify_opened_identity(staged.path(), staged.as_file(), false)?;
        #[cfg(test)]
        tests::interrupt(tests::Step::Staged)?;
        super::publish(staged, path).map_err(error::io)?;
        #[cfg(test)]
        tests::interrupt(tests::Step::Published)?;
        Ok(())
    }
}

fn marker(path: &Path) -> Result<Option<Vec<u8>>, PersistenceError> {
    match fs::symlink_metadata(path) {
        Err(cause) if cause.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(cause) => return Err(error::io(cause)),
        Ok(_) => {}
    }
    // The longest valid marker is two digests. One extra byte detects any tail.
    let mut bytes = Vec::new();
    paths::read_file(path)?
        .take((2 * blake3::OUT_LEN + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(error::io)?;
    Ok(Some(bytes))
}
