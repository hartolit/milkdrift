//! The caller holds both database locks and verifies the private copy and its
//! evidence on every attempt. Only the two inspection markers change here.
//! Once the source is fenced, an interruption can only be resolved forward.

use super::publish;
use crate::{
    error,
    offline::{INSPECTION_MARKER, backup, paths},
    store::{filesystem::verify_opened_identity, sync_owned_directory},
};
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

pub(super) fn check_source(
    root: &Path,
    destination: &Path,
    source_digest: &str,
    target_digest: &str,
) -> Result<(), PersistenceError> {
    let activation = Activation::new(root, destination, source_digest, target_digest)?;
    activation.source_fenced().map(|_| ())
}

pub(super) fn activate(
    root: &Path,
    destination: &Path,
    source_digest: &str,
    target_digest: &str,
) -> Result<(), PersistenceError> {
    let activation = Activation::new(root, destination, source_digest, target_digest)?;
    let destination = &activation.destination;
    backup::verify_guard(destination, backup::CONVERSION_GUARD)?;
    let parent = destination
        .parent()
        .ok_or_else(|| error::corruption("conversion destination requires a private parent"))?;
    if !activation.source_fenced()? {
        activation.publish_fence(parent)?;
    }

    // A previous attempt may have returned immediately after the rename.
    // Sync both directories even on retry before releasing the new owner.
    sync_owned_directory(&activation.root)?;
    sync_owned_directory(parent)?;
    #[cfg(test)]
    tests::interrupt(tests::Step::Fenced)?;
    if !activation.source_fenced()? {
        return Err(error::corruption("conversion lost its source fence"));
    }
    backup::verify_guard(destination, backup::CONVERSION_GUARD)?;
    fs::remove_file(destination.join(INSPECTION_MARKER)).map_err(error::io)?;
    #[cfg(test)]
    tests::interrupt(tests::Step::Released)?;
    sync_owned_directory(destination)
}

struct Activation {
    root: PathBuf,
    destination: PathBuf,
    fence: Vec<u8>,
}

impl Activation {
    fn new(
        root: &Path,
        destination: &Path,
        source_digest: &str,
        target_digest: &str,
    ) -> Result<Self, PersistenceError> {
        paths::directory(root)?;
        paths::directory(destination)?;
        let root = fs::canonicalize(root).map_err(error::io)?;
        let destination = fs::canonicalize(destination).map_err(error::io)?;
        if destination.starts_with(&root) || root.starts_with(&destination) {
            return Err(error::corruption(
                "conversion source and destination overlap",
            ));
        }
        for digest in [source_digest, target_digest] {
            if ContentDigest::from_hex(digest).is_err() {
                return Err(error::corruption("invalid conversion database digest"));
            }
        }
        let path_digest = blake3::hash(destination.as_os_str().as_encoded_bytes());
        let fence = format!(
            "{{\"inspection_only\":true,\"conversion_fence\":1,\
             \"source_database_blake3\":\"{source_digest}\",\
             \"target_database_blake3\":\"{target_digest}\",\
             \"target_path_blake3\":\"{path_digest}\"}}\n"
        )
        .into_bytes();
        Ok(Self {
            root,
            destination,
            fence,
        })
    }

    fn source_fenced(&self) -> Result<bool, PersistenceError> {
        let path = self.root.join(INSPECTION_MARKER);
        match fs::symlink_metadata(&path) {
            Err(cause) if cause.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(cause) => return Err(error::io(cause)),
            Ok(_) => {}
        }
        let mut bytes = Vec::new();
        paths::read_file(&path)?
            .take((self.fence.len() as u64).saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(error::io)?;
        if bytes != self.fence {
            return Err(error::corruption(
                "source inspection marker does not match this conversion and destination",
            ));
        }
        Ok(true)
    }

    fn publish_fence(&self, parent: &Path) -> Result<(), PersistenceError> {
        // A crash before publication must not add files to the source inventory.
        let mut staged = NamedTempFile::new_in(parent).map_err(error::io)?;
        staged.write_all(&self.fence).map_err(error::io)?;
        staged.as_file().sync_all().map_err(error::io)?;
        verify_opened_identity(staged.path(), staged.as_file(), false)?;
        #[cfg(test)]
        tests::interrupt(tests::Step::Staged)?;
        publish(staged, &self.root.join(INSPECTION_MARKER)).map_err(|cause| {
            if cause.kind() == io::ErrorKind::CrossesDevices {
                error::corruption(
                    "conversion destination parent and source must share a filesystem for atomic activation",
                )
            } else {
                error::io(cause)
            }
        })?;
        #[cfg(test)]
        tests::interrupt(tests::Step::Published)?;
        Ok(())
    }
}
