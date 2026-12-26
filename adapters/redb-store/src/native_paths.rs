use crate::{RedbStore, error, json, schema::NATIVE_PATH_CLAIMS};
use milkdrift_persistence::{NativePathClaim, NativePathClaimStore, PersistenceError};
use redb::{ReadableTable, ReadableTableMetadata};

const MAX_CLAIMS: u64 = 4096;

impl NativePathClaimStore for RedbStore {
    fn claim_native_paths(&self, claim: &NativePathClaim) -> Result<(), PersistenceError> {
        require_local_owner(&claim.owner)?;
        let write = self.database().begin_write().map_err(error::redb)?;
        claim_in_transaction(&write, claim)?;
        write.commit().map_err(error::redb)
    }

    fn claim_serving_native_paths(
        &self,
        record: &milkdrift_persistence::PeerExecutionRecord,
        claim: &NativePathClaim,
    ) -> Result<(), PersistenceError> {
        let write = self.database().begin_write().map_err(error::redb)?;
        crate::peer::guard_native_path_claim(&write, record, &claim.owner)?;
        claim_in_transaction(&write, claim)?;
        write.commit().map_err(error::redb)
    }

    fn native_path_claim(&self, owner: &str) -> Result<Option<NativePathClaim>, PersistenceError> {
        let read = self.database().begin_read().map_err(error::redb)?;
        let table = read.open_table(NATIVE_PATH_CLAIMS).map_err(error::redb)?;
        table
            .get(owner)
            .map_err(error::redb)?
            .map(|bytes| decode_claim(owner, bytes.value()))
            .transpose()
    }

    fn release_native_paths(&self, owner: &str) -> Result<(), PersistenceError> {
        require_local_owner(owner)?;
        let write = self.database().begin_write().map_err(error::redb)?;
        release_in_transaction(&write, owner)?;
        write.commit().map_err(error::redb)
    }
}

// Only the serving record can prove that a peer's dispatch was requeued
// before entry or settled. A local claim cannot stand in for that proof.
fn require_local_owner(owner: &str) -> Result<(), PersistenceError> {
    if owner.starts_with("serving:") {
        return Err(PersistenceError::InvalidDocument(
            "serving path claims require their exact peer dispatch".into(),
        ));
    }
    Ok(())
}

fn claim_in_transaction(
    write: &redb::WriteTransaction,
    claim: &NativePathClaim,
) -> Result<(), PersistenceError> {
    validate_claim(&claim.owner, claim)?;
    let bytes = json::encode(claim, "native path claim")?;
    let mut table = write.open_table(NATIVE_PATH_CLAIMS).map_err(error::redb)?;
    if let Some(value) = table.get(claim.owner.as_str()).map_err(error::redb)? {
        let existing = decode_claim(&claim.owner, value.value())?;
        return if existing == *claim {
            Ok(())
        } else {
            Err(PersistenceError::ImmutableConflict {
                entity: "native path claim",
                identity: claim.owner.clone(),
            })
        };
    }
    if table.len().map_err(error::redb)? >= MAX_CLAIMS {
        return Err(PersistenceError::Bounds {
            location: "native_path_claims",
            reason: "native claim capacity is full; unresolved owners remain protected".to_owned(),
        });
    }
    for row in table.iter().map_err(error::redb)? {
        let (key, value) = row.map_err(error::redb)?;
        let existing = decode_claim(key.value(), value.value())?;
        if claim.roots.iter().any(|root| {
            existing.roots.iter().any(|other| {
                (root.write || other.write)
                    && (root.identity == other.identity
                        || root.physical.starts_with(&other.physical)
                        || other.physical.starts_with(&root.physical))
            })
        }) {
            return Err(PersistenceError::NativePathContention);
        }
    }
    table
        .insert(claim.owner.as_str(), bytes.as_slice())
        .map_err(error::redb)?;
    Ok(())
}

pub(crate) fn release_in_transaction(
    write: &redb::WriteTransaction,
    owner: &str,
) -> Result<(), PersistenceError> {
    write
        .open_table(NATIVE_PATH_CLAIMS)
        .map_err(error::redb)?
        .remove(owner)
        .map_err(error::redb)?;
    Ok(())
}

pub(crate) fn decode_claim(owner: &str, bytes: &[u8]) -> Result<NativePathClaim, PersistenceError> {
    let claim = json::decode(bytes, "native path claim")?;
    validate_claim(owner, &claim)
        .map_err(|_| error::corruption("invalid stored native path claim"))?;
    Ok(claim)
}

pub(crate) fn validate_claim(key: &str, claim: &NativePathClaim) -> Result<(), PersistenceError> {
    if key != claim.owner
        || claim.owner.is_empty()
        || claim.owner.len() > 512
        || claim.owner.chars().any(char::is_control)
        || claim.roots.is_empty()
        || claim.roots.len() > 32
        || !claim.roots.iter().all(valid_root)
    {
        return Err(PersistenceError::InvalidDocument(
            "native path claim has invalid owner, canonical roots or identities".into(),
        ));
    }
    Ok(())
}

pub(crate) fn valid_root(root: &milkdrift_persistence::NativePathRoot) -> bool {
    root.physical.is_absolute()
        && root.requested.is_absolute()
        && !root.identity.is_empty()
        && root.identity.len() <= 512
        && !root.physical.components().any(|component| {
            matches!(
                component,
                std::path::Component::ParentDir | std::path::Component::CurDir
            )
        })
        && root
            .physical
            .to_str()
            .is_some_and(|path| path.len() <= 4096)
        && root
            .requested
            .to_str()
            .is_some_and(|path| path.len() <= 4096)
}

#[cfg(test)]
mod tests {
    use super::*;
    use milkdrift_persistence::NativePathRoot;

    #[test]
    fn corrupt_existing_claim_is_not_temporary_contention() -> Result<(), Box<dyn std::error::Error>>
    {
        let directory = tempfile::tempdir()?;
        let store = RedbStore::open(directory.path())?;
        let write = store.database().begin_write()?;
        write
            .open_table(NATIVE_PATH_CLAIMS)?
            .insert("damaged-owner", b"not a claim".as_slice())?;
        write.commit()?;
        let claim = NativePathClaim {
            owner: "new-owner".into(),
            roots: vec![NativePathRoot {
                requested: directory.path().to_owned(),
                physical: directory.path().to_owned(),
                identity: "test-directory".into(),
                write: true,
            }],
        };
        assert!(matches!(
            store.claim_native_paths(&claim),
            Err(PersistenceError::Corruption(_))
        ));
        assert!(store.native_path_claim(&claim.owner)?.is_none());
        Ok(())
    }
}
