use super::{
    ARTIFACT_DIGEST_RESERVATIONS, ARTIFACT_MANIFEST, ARTIFACT_METADATA, ARTIFACT_PUBLICATIONS,
    ARTIFACT_PUBLICATIONS_BY_AGE, ARTIFACT_RESERVATIONS, ARTIFACT_TEMP_MANIFEST,
    ARTIFACT_TEMP_OWNERS, ARTIFACTS_BY_DIGEST, ArtifactId, ArtifactMetadata, ArtifactPublicationId,
    ArtifactReadChunk, ArtifactReadRequest, ArtifactReference, ArtifactStore,
    ArtifactWriteProgress, BeginArtifactOutcome, BeginArtifactPublication, CommitArtifactOutcome,
    ContentDigest, FaultPoint, MAX_CHUNK_BYTES, OrphanCleanupRequest, OrphanCleanupResult,
    PUBLICATION_SCHEMA_VERSION, PersistenceError, PublicationRecord, PublicationState, Read,
    ReadableTable, RedbStore, RunId, Seek, SeekFrom, StorageFailureClass, Write,
    authorize_artifact_read, codec, error, fs, json,
};
use super::{
    accounting::{
        commit_artifact_metadata, validate_artifact_state,
        validated_owner_artifact_reference_in_transaction,
    },
    cleanup::{
        finalize_released_publication_paths, release_writable_publication,
        validate_writable_publication_indexes,
    },
    path::{
        ArtifactPathKind, artifact_delete_guard_exists, artifact_path_entry, content_intent_state,
        ensure_temp_inventory_ready, open_regular_for_append, open_regular_for_read,
        publication_age_key, publication_length_or_published, publication_temp_name,
        put_artifact_path, require_content_intent, require_temp_inventory_ready, sync_directory,
        verify_blob,
    },
};
use crate::clock::require_clock_in_transaction;
impl ArtifactStore for RedbStore {
    fn artifact_usage(
        &self,
        owner: &milkdrift_workspace::ArtifactOwner,
    ) -> Result<super::WorkspaceUsage, PersistenceError> {
        let read = self.database().begin_read().map_err(error::redb)?;
        Ok(
            crate::artifact::domain::validated_workspace_domain(&read, owner)?
                .unwrap_or(super::WorkspaceUsage::EMPTY),
        )
    }
    #[tracing::instrument(
        name = "milkdrift.redb_store.begin_artifact_publication",
        skip_all,
        fields(
            owner = ?request.owner(),
            publication = %request.publication(),
            artifact = %request.metadata().reference().artifact(),
            size_bytes = request.metadata().reference().size_bytes()
        )
    )]
    fn begin_publication(
        &self,
        request: &BeginArtifactPublication,
    ) -> Result<BeginArtifactOutcome, PersistenceError> {
        validate_publication_request(self, request)?;
        let _serialization = self.lock_artifact_publications()?;
        let temp_name = publication_temp_name(request.publication());
        let temp_path = self.temp_root.join(&temp_name);
        let write = self.database().begin_write().map_err(error::redb)?;
        let artifact_accounting = validate_artifact_state(&write)?;
        if artifact_accounting.committed_content_bytes > self.max_total_artifact_bytes {
            return Err(PersistenceError::Storage {
                class: StorageFailureClass::ResourceExhausted,
                message: "committed artifact bytes exceed the configured aggregate limit"
                    .to_owned(),
            });
        }

        let existing_publication =
            optional_publication_in_transaction(&write, request.publication())?;
        if let Some(record) = existing_publication {
            if !record.matches(request) {
                return Err(PersistenceError::ImmutableConflict {
                    entity: "artifact_publication",
                    identity: request.publication().to_string(),
                });
            }
            return match record.state {
                PublicationState::Committed { .. } => {
                    let actual = crate::artifact::domain::validate_workspace_domain_in_transaction(
                        &write,
                        &record.owner,
                        &record.budget,
                    )?;
                    if !actual.covers(record.resulting_usage) {
                        return Err(error::corruption(
                            "committed publication is beyond current workspace usage",
                        ));
                    }
                    if !validated_owner_artifact_reference_in_transaction(
                        &write,
                        &record.owner,
                        record.metadata.reference(),
                    )? {
                        return Err(error::corruption(
                            "committed publication has no artifact ownership",
                        ));
                    }
                    match validated_artifact_metadata_in_transaction(
                        &write,
                        record.metadata.reference().artifact(),
                    )? {
                        Some(metadata) if metadata == record.metadata => {
                            verify_blob(
                                &self.content_path(record.metadata.reference().digest()),
                                record.metadata.reference(),
                                self.max_artifact_bytes,
                            )?;
                            Ok(BeginArtifactOutcome::AlreadyCommitted(record.metadata))
                        }
                        _ => Err(error::corruption(
                            "committed publication disagrees with its artifact manifest",
                        )),
                    }
                }
                PublicationState::Writable => {
                    let actual = crate::artifact::domain::validate_workspace_domain_in_transaction(
                        &write,
                        &record.owner,
                        &record.budget,
                    )?;
                    if actual != record.expected_usage {
                        return Err(error::corruption(
                            "writable publication disagrees with workspace usage",
                        ));
                    }
                    validate_writable_publication_indexes(&write, &record)?;
                    drop(write);
                    ensure_temp_inventory_ready(self, &record.publication)?;
                    let verify = self.database().begin_write().map_err(error::redb)?;
                    let verified = publication_in_transaction(&verify, &record.publication)?;
                    if verified != record {
                        return Err(error::corruption(
                            "artifact publication changed while materializing its temp path",
                        ));
                    }
                    require_temp_inventory_ready(&verify, &verified)?;
                    let offset = publication_length_or_published(
                        &temp_path,
                        &self.content_path(verified.metadata.reference().digest()),
                        verified.metadata.reference(),
                        self.max_artifact_bytes,
                    )?;
                    Ok(BeginArtifactOutcome::Resumed {
                        next_offset: offset,
                    })
                }
                PublicationState::Released => Err(PersistenceError::ImmutableConflict {
                    entity: "released_artifact_publication",
                    identity: record.publication.to_string(),
                }),
            };
        }

        if let Some(existing) =
            metadata_in_transaction(&write, request.metadata().reference().artifact())?
        {
            if existing != *request.metadata() {
                return Err(PersistenceError::ImmutableConflict {
                    entity: "artifact",
                    identity: request.metadata().reference().artifact().to_string(),
                });
            }
            verify_blob(
                &self.content_path(existing.reference().digest()),
                existing.reference(),
                self.max_artifact_bytes,
            )?;
            return Err(PersistenceError::ImmutableConflict {
                entity: "artifact_publication",
                identity: format!(
                    "artifact {} is already committed under another publication identity",
                    existing.reference().artifact()
                ),
            });
        }

        let actual = crate::artifact::domain::validate_or_initialize_workspace_domain(
            &write,
            request.owner(),
            request.budget(),
        )?;
        if actual != request.expected_usage() {
            if let Some(run) = request.owner().run() {
                return Err(PersistenceError::WorkspaceUsageConflict { run: run.clone() });
            }
            return Err(PersistenceError::ImmutableConflict {
                entity: "artifact_owner_usage",
                identity: super::owner::domain_key(request.owner())?,
            });
        }
        {
            let reservations = write
                .open_table(ARTIFACT_RESERVATIONS)
                .map_err(error::redb)?;
            if let Some(owner) = reservations
                .get(super::owner::domain_key(request.owner())?.as_str())
                .map_err(error::redb)?
                && owner.value() != request.publication().as_str()
            {
                return Err(PersistenceError::Storage {
                    class: StorageFailureClass::OwnerBusy,
                    message: format!(
                        "owner {:?} already has an active artifact publication",
                        request.owner()
                    ),
                });
            }
        }

        let created_at = self.clock.now()?;
        crate::task::begin_artifact(
            &write,
            request.owner(),
            request.metadata(),
            request.task_output_limit(),
            self.workflow_limits.history_bytes,
        )?;
        crate::task::check_published_usage(
            &write,
            request.owner(),
            request.budget(),
            request.resulting_usage(),
        )?;
        require_clock_in_transaction(&write, created_at)?;
        let created_at_millis = created_at.get();
        let record = PublicationRecord::from_request(request, created_at_millis);
        let bytes = json::encode(&record, "artifact publication")?;
        let transaction_result = (|| {
            {
                let mut publications = write
                    .open_table(ARTIFACT_PUBLICATIONS)
                    .map_err(error::redb)?;
                publications
                    .insert(request.publication().as_str(), bytes.as_slice())
                    .map_err(error::redb)?;
            }
            let pending = artifact_path_entry(&record, ArtifactPathKind::TempPending)?;
            put_artifact_path(&write, &pending)?;
            {
                let age_key = publication_age_key(created_at_millis, request.publication())?;
                let mut by_age = write
                    .open_table(ARTIFACT_PUBLICATIONS_BY_AGE)
                    .map_err(error::redb)?;
                by_age
                    .insert(age_key.as_slice(), request.publication().as_str())
                    .map_err(error::redb)?;
            }
            {
                let mut reservations = write
                    .open_table(ARTIFACT_RESERVATIONS)
                    .map_err(error::redb)?;
                reservations
                    .insert(
                        super::owner::domain_key(request.owner())?.as_str(),
                        request.publication().as_str(),
                    )
                    .map_err(error::redb)?;
            }
            {
                let mut owners = write
                    .open_table(ARTIFACT_TEMP_OWNERS)
                    .map_err(error::redb)?;
                owners
                    .insert(temp_name.as_str(), request.publication().as_str())
                    .map_err(error::redb)?;
            }
            {
                let bytes = json::encode(request.publication(), "artifact temporary manifest")?;
                let mut manifest = write
                    .open_table(ARTIFACT_TEMP_MANIFEST)
                    .map_err(error::redb)?;
                manifest
                    .insert(temp_name.as_str(), bytes.as_slice())
                    .map_err(error::redb)?;
            }
            {
                let digest = request.metadata().reference().digest().to_hex();
                let key = codec::pair(&digest, request.publication().as_str())?;
                let mut digest_reservations = write
                    .open_table(ARTIFACT_DIGEST_RESERVATIONS)
                    .map_err(error::redb)?;
                digest_reservations
                    .insert(key.as_slice(), 1)
                    .map_err(error::redb)?;
            }
            validate_artifact_state(&write)?;
            self.faults.check(FaultPoint::BeforeArtifactBeginCommit)?;
            write.commit().map_err(error::redb)
        })();
        transaction_result?;
        self.faults.check(FaultPoint::AfterArtifactBeginCommit)?;
        ensure_temp_inventory_ready(self, request.publication())?;
        Ok(BeginArtifactOutcome::Writable)
    }

    #[tracing::instrument(
        name = "milkdrift.redb_store.write_artifact_chunk",
        skip_all,
        fields(publication = %publication, offset = offset, chunk_bytes = bytes.len())
    )]
    fn write_chunk(
        &self,
        publication: &ArtifactPublicationId,
        offset: u64,
        bytes: &[u8],
    ) -> Result<ArtifactWriteProgress, PersistenceError> {
        if bytes.is_empty() || bytes.len() > MAX_CHUNK_BYTES {
            return Err(PersistenceError::Bounds {
                location: "artifact.write.chunk",
                reason: format!("must contain 1..={MAX_CHUNK_BYTES} bytes"),
            });
        }
        let _serialization = self.lock_artifact_publications()?;
        // A write transaction provides bounded in-process serialization without
        // leaking a lock or transaction through the public port.
        let write = self.database().begin_write().map_err(error::redb)?;
        validate_artifact_state(&write)?;
        let record = publication_in_transaction(&write, publication)?;
        if !matches!(record.state, PublicationState::Writable) {
            return Err(PersistenceError::ImmutableConflict {
                entity: "committed_artifact_publication",
                identity: publication.to_string(),
            });
        }
        let actual = crate::artifact::domain::validate_workspace_domain_in_transaction(
            &write,
            &record.owner,
            &record.budget,
        )?;
        if actual != record.expected_usage {
            return Err(error::corruption(
                "writable publication disagrees with workspace usage",
            ));
        }
        validate_writable_publication_indexes(&write, &record)?;
        require_temp_inventory_ready(&write, &record)?;
        let expected_size = record.metadata.reference().size_bytes();
        let resulting = offset
            .checked_add(
                u64::try_from(bytes.len()).map_err(|_| PersistenceError::Bounds {
                    location: "artifact.write.chunk",
                    reason: "chunk length does not fit u64".to_owned(),
                })?,
            )
            .ok_or_else(|| PersistenceError::Bounds {
                location: "artifact.write.offset",
                reason: "offset overflow".to_owned(),
            })?;
        if resulting > expected_size {
            return Err(PersistenceError::Bounds {
                location: "artifact.write",
                reason: format!("write would exceed exact size {expected_size}"),
            });
        }
        let path = self.temp_path(publication);
        let mut file = open_regular_for_append(&path)?;
        let actual = file.metadata().map_err(error::io)?.len();
        if actual != offset {
            return Err(PersistenceError::ImmutableConflict {
                entity: "artifact_publication_offset",
                identity: format!("{publication}: expected {actual}, supplied {offset}"),
            });
        }
        self.faults.check(FaultPoint::BeforeArtifactChunkWrite)?;
        file.seek(SeekFrom::Start(offset)).map_err(error::io)?;
        file.write_all(bytes).map_err(error::io)?;
        file.sync_all().map_err(error::io)?;
        self.faults.check(FaultPoint::AfterArtifactChunkSync)?;
        drop(write);
        Ok(ArtifactWriteProgress {
            bytes_received: resulting,
            complete_size: resulting == expected_size,
        })
    }

    #[tracing::instrument(
        name = "milkdrift.redb_store.commit_artifact_publication",
        skip_all,
        fields(publication = %publication)
    )]
    fn commit_publication(
        &self,
        publication: &ArtifactPublicationId,
    ) -> Result<CommitArtifactOutcome, PersistenceError> {
        let _serialization = self.lock_artifact_publications()?;
        let write = self.database().begin_write().map_err(error::redb)?;
        let artifact_accounting = validate_artifact_state(&write)?;
        if artifact_accounting.committed_content_bytes > self.max_total_artifact_bytes {
            return Err(PersistenceError::Storage {
                class: StorageFailureClass::ResourceExhausted,
                message: "committed artifact bytes exceed the configured aggregate limit"
                    .to_owned(),
            });
        }
        let mut record = publication_in_transaction(&write, publication)?;
        if let PublicationState::Committed { .. } = record.state {
            let actual = crate::artifact::domain::validate_workspace_domain_in_transaction(
                &write,
                &record.owner,
                &record.budget,
            )?;
            if !actual.covers(record.resulting_usage) {
                return Err(error::corruption(
                    "committed publication is beyond current workspace usage",
                ));
            }
            if !validated_owner_artifact_reference_in_transaction(
                &write,
                &record.owner,
                record.metadata.reference(),
            )? {
                return Err(error::corruption(
                    "committed publication has no artifact ownership",
                ));
            }
            if validated_artifact_metadata_in_transaction(
                &write,
                record.metadata.reference().artifact(),
            )?
            .as_ref()
                != Some(&record.metadata)
            {
                return Err(error::corruption(
                    "committed publication disagrees with its artifact manifest",
                ));
            }
            verify_blob(
                &self.content_path(record.metadata.reference().digest()),
                record.metadata.reference(),
                self.max_artifact_bytes,
            )?;
            drop(write);
            finalize_released_publication_paths(self, &record, None)?;
            return Ok(CommitArtifactOutcome::Replayed {
                metadata: record.metadata,
                usage: record.resulting_usage,
            });
        }
        if matches!(record.state, PublicationState::Released) {
            return Err(PersistenceError::ImmutableConflict {
                entity: "released_artifact_publication",
                identity: record.publication.to_string(),
            });
        }
        validate_writable_publication_indexes(&write, &record)?;
        require_temp_inventory_ready(&write, &record)?;

        let actual = crate::artifact::domain::validate_workspace_domain_in_transaction(
            &write,
            &record.owner,
            &record.budget,
        )?;
        if actual != record.expected_usage {
            return Err(error::corruption(
                "writable publication disagrees with workspace usage",
            ));
        }
        let content_intent_preexisted = content_intent_state(&write, &record)?;
        let content_identity = record.metadata.reference().digest().to_hex();
        if artifact_delete_guard_exists(&write, ArtifactPathKind::ContentIntent, &content_identity)?
        {
            return Err(PersistenceError::Storage {
                class: StorageFailureClass::OwnerBusy,
                message: "artifact content path is being durably finalized".to_owned(),
            });
        }
        if !content_intent_preexisted {
            let intent = artifact_path_entry(&record, ArtifactPathKind::ContentIntent)?;
            put_artifact_path(&write, &intent)?;
            self.faults
                .check(FaultPoint::BeforeArtifactContentIntentCommit)?;
            write.commit().map_err(error::redb)?;
            self.faults
                .check(FaultPoint::AfterArtifactContentIntentCommit)?;
        } else {
            drop(write);
        }
        let temp_path = self.temp_path(publication);
        let final_path = self.content_path(record.metadata.reference().digest());
        let final_parent = final_path
            .parent()
            .ok_or_else(|| crate::error::internal("artifact path has no parent"))?;
        let parent_existed = final_parent.exists();
        crate::store::prepare_owned_directory(final_parent, "artifact digest shard")?;
        if !parent_existed {
            sync_directory(&self.artifact_root)?;
        }

        let digest_was_known = {
            let read = self.database().begin_write().map_err(error::redb)?;
            let known = validated_artifact_digest_in_transaction(
                &read,
                record.metadata.reference().digest(),
                record.metadata.reference().size_bytes(),
            )?;
            require_content_intent(&read, &record)?;
            known
        };
        let content_deduplicated = if final_path.exists() {
            if temp_path.exists() {
                verify_blob(
                    &temp_path,
                    record.metadata.reference(),
                    self.max_artifact_bytes,
                )?;
            }
            verify_blob(
                &final_path,
                record.metadata.reference(),
                self.max_artifact_bytes,
            )?;
            if !digest_was_known && !content_intent_preexisted {
                return Err(error::corruption(
                    "artifact content exists without its durable digest index",
                ));
            }
            digest_was_known
        } else {
            verify_blob(
                &temp_path,
                record.metadata.reference(),
                self.max_artifact_bytes,
            )?;
            super::path::open_regular_no_follow(&temp_path, true)?
                .sync_all()
                .map_err(error::io)?;
            self.faults.check(FaultPoint::BeforeArtifactRename)?;
            fs::rename(&temp_path, &final_path).map_err(error::io)?;
            sync_directory(final_parent)?;
            self.faults.check(FaultPoint::AfterArtifactRename)?;
            false
        };
        verify_blob(
            &final_path,
            record.metadata.reference(),
            self.max_artifact_bytes,
        )?;

        let write = self.database().begin_write().map_err(error::redb)?;
        let reloaded = publication_in_transaction(&write, publication)?;
        if reloaded != record || !matches!(reloaded.state, PublicationState::Writable) {
            return Err(error::corruption(
                "artifact publication changed while its final path was prepared",
            ));
        }
        validate_writable_publication_indexes(&write, &record)?;
        require_temp_inventory_ready(&write, &record)?;
        require_content_intent(&write, &record)?;
        if artifact_delete_guard_exists(
            &write,
            ArtifactPathKind::ContentIntent,
            &record.metadata.reference().digest().to_hex(),
        )? {
            return Err(PersistenceError::Storage {
                class: StorageFailureClass::OwnerBusy,
                message: "artifact content path is being durably finalized".to_owned(),
            });
        }
        let actual = crate::artifact::domain::validate_workspace_domain_in_transaction(
            &write,
            &record.owner,
            &record.budget,
        )?;
        if actual != record.expected_usage {
            return Err(error::corruption(
                "writable publication changed workspace usage before metadata commit",
            ));
        }
        commit_artifact_metadata(self, &write, &mut record, content_deduplicated)?;
        self.faults
            .check(FaultPoint::BeforeArtifactMetadataCommit)?;
        write.commit().map_err(error::redb)?;
        self.faults.check(FaultPoint::AfterArtifactMetadataCommit)?;

        finalize_released_publication_paths(self, &record, None)?;
        Ok(CommitArtifactOutcome::Published {
            metadata: record.metadata,
            content_deduplicated,
            usage: record.resulting_usage,
        })
    }

    #[tracing::instrument(
        name = "milkdrift.redb_store.abort_artifact_publication",
        skip_all,
        fields(publication = %publication)
    )]
    fn abort_publication(
        &self,
        publication: &ArtifactPublicationId,
    ) -> Result<(), PersistenceError> {
        let _serialization = self.lock_artifact_publications()?;
        let write = self.database().begin_write().map_err(error::redb)?;
        validate_artifact_state(&write)?;
        let Some(record) = optional_publication_in_transaction(&write, publication)? else {
            drop(write);
            return Ok(());
        };
        let expected_usage = match record.state {
            PublicationState::Writable | PublicationState::Released => record.expected_usage,
            PublicationState::Committed { .. } => record.resulting_usage,
        };
        let actual = crate::artifact::domain::validate_workspace_domain_in_transaction(
            &write,
            &record.owner,
            &record.budget,
        )?;
        if (matches!(
            record.state,
            PublicationState::Writable | PublicationState::Released
        ) && actual != expected_usage)
            || (matches!(record.state, PublicationState::Committed { .. })
                && !actual.covers(expected_usage))
        {
            return Err(error::corruption(
                "artifact publication disagrees with workspace usage",
            ));
        }
        if matches!(record.state, PublicationState::Committed { .. }) {
            return Ok(());
        }
        if matches!(record.state, PublicationState::Released) {
            drop(write);
            finalize_released_publication_paths(
                self,
                &record,
                Some((
                    FaultPoint::BeforeArtifactAbortDelete,
                    FaultPoint::AfterArtifactAbortDelete,
                )),
            )?;
            return Ok(());
        }
        release_writable_publication(&write, &record)?;
        self.faults.check(FaultPoint::BeforeArtifactAbortCommit)?;
        write.commit().map_err(error::redb)?;
        self.faults.check(FaultPoint::AfterArtifactAbortCommit)?;
        let _removed = finalize_released_publication_paths(
            self,
            &record,
            Some((
                FaultPoint::BeforeArtifactAbortDelete,
                FaultPoint::AfterArtifactAbortDelete,
            )),
        )?;
        Ok(())
    }

    fn metadata(
        &self,
        artifact: &ArtifactId,
    ) -> Result<Option<ArtifactMetadata>, PersistenceError> {
        let write = self.database().begin_write().map_err(error::redb)?;
        validated_artifact_metadata_in_transaction(&write, artifact)
    }

    fn is_committed(&self, reference: &ArtifactReference) -> Result<bool, PersistenceError> {
        let Some(metadata) = self.metadata(reference.artifact())? else {
            return Ok(false);
        };
        if metadata.reference() != reference {
            return Ok(false);
        }
        verify_blob(
            &self.content_path(reference.digest()),
            reference,
            self.max_artifact_bytes,
        )?;
        Ok(true)
    }

    fn is_referenced_by_run(
        &self,
        run: &RunId,
        reference: &ArtifactReference,
    ) -> Result<bool, PersistenceError> {
        let write = self.database().begin_write().map_err(error::redb)?;
        validated_owner_artifact_reference_in_transaction(&write, run, reference)
    }

    fn read_chunk(
        &self,
        request: &ArtifactReadRequest,
    ) -> Result<ArtifactReadChunk, PersistenceError> {
        request.validate()?;
        let metadata = self
            .metadata(request.reference().artifact())?
            .ok_or_else(|| PersistenceError::NotFound {
                entity: "artifact",
                identity: request.reference().artifact().to_string(),
            })?;
        if metadata.reference() != request.reference() {
            return Err(PersistenceError::ImmutableConflict {
                entity: "artifact_reference",
                identity: request.reference().artifact().to_string(),
            });
        }
        authorize_artifact_read(metadata.sensitivity(), request.authority())?;
        if request.reference().size_bytes() > self.max_read_bytes {
            return Err(PersistenceError::Storage {
                class: StorageFailureClass::ResourceExhausted,
                message: format!(
                    "artifact size exceeds verified-read limit {}",
                    self.max_read_bytes
                ),
            });
        }
        let path = self.content_path(request.reference().digest());
        let mut file = open_regular_for_read(&path)?;
        super::path::verify_opened_blob(&mut file, request.reference(), self.max_read_bytes)?;
        let remaining = request
            .reference()
            .size_bytes()
            .checked_sub(request.offset())
            .ok_or_else(|| PersistenceError::Bounds {
                location: "artifact.read.offset",
                reason: "read offset exceeds artifact size".to_owned(),
            })?;
        let count = remaining.min(u64::from(request.maximum_bytes()));
        let count = usize::try_from(count).map_err(|_| PersistenceError::Bounds {
            location: "artifact.read.maximum_bytes",
            reason: "read length does not fit usize".to_owned(),
        })?;
        file.seek(SeekFrom::Start(request.offset()))
            .map_err(error::io)?;
        let mut bytes = vec![0_u8; count];
        file.read_exact(&mut bytes).map_err(|cause| {
            error::corruption(format!("artifact changed during verified read: {cause}"))
        })?;
        Ok(ArtifactReadChunk {
            offset: request.offset(),
            bytes,
            end_of_artifact: count as u64 == remaining,
        })
    }

    #[tracing::instrument(
        name = "milkdrift.redb_store.cleanup_artifact_orphans",
        skip_all,
        fields(
            observed_at = request.observed_at.get(),
            created_before = request.created_before.get(),
            limit = request.limit.get()
        )
    )]
    fn cleanup_orphans(
        &self,
        request: OrphanCleanupRequest,
    ) -> Result<OrphanCleanupResult, PersistenceError> {
        self.cleanup_orphans_scoped(request, false)
    }
}

pub(crate) fn validate_publication_request(
    store: &RedbStore,
    request: &BeginArtifactPublication,
) -> Result<(), PersistenceError> {
    request.validate()?;
    let size = request.metadata().reference().size_bytes();
    if size > store.max_artifact_bytes
        || request.resulting_usage().artifact_bytes() > store.max_total_artifact_bytes
    {
        return Err(PersistenceError::Storage {
            class: StorageFailureClass::ResourceExhausted,
            message: "artifact publication exceeds configured local-store limits".to_owned(),
        });
    }
    Ok(())
}

pub(crate) fn decode_publication(bytes: &[u8]) -> Result<PublicationRecord, PersistenceError> {
    let record: PublicationRecord = json::decode(bytes, "artifact publication")?;
    if record.schema_version != PUBLICATION_SCHEMA_VERSION {
        return Err(PersistenceError::UnsupportedVersion {
            document: "artifact_publication",
            found: record.schema_version,
            supported: PUBLICATION_SCHEMA_VERSION,
        });
    }
    if let milkdrift_workspace::ArtifactOwner::PeerInput { peer, .. } = &record.owner
        && !matches!(record.metadata.provenance().producer(), milkdrift_workspace::CausalReference::PeerClaim { peer: source, .. } if source == peer)
    {
        return Err(error::corruption(
            "peer input publication lost its authenticated source claim",
        ));
    }
    if let milkdrift_workspace::ArtifactOwner::ClientInput { host, client } = &record.owner
        && !matches!(record.metadata.provenance().producer(), milkdrift_workspace::CausalReference::ClientUpload { host: producer_host, client: producer_client, .. } if host == producer_host && client == producer_client)
    {
        return Err(error::corruption(
            "client input publication owner disagrees with its producer",
        ));
    }
    if let milkdrift_workspace::ArtifactOwner::HostInvocation { host, invocation } = &record.owner
        && record.metadata.provenance().producer()
            != &(milkdrift_workspace::CausalReference::HostInvocation {
                host: host.clone(),
                invocation: invocation.clone(),
            })
    {
        return Err(error::corruption(
            "serving publication owner disagrees with its producer",
        ));
    }
    record
        .budget
        .validate_usage(&record.expected_usage)
        .map_err(|cause| {
            error::corruption(format!(
                "artifact publication expected usage is invalid: {cause}"
            ))
        })?;
    let resulting = record
        .budget
        .admit_artifact(&record.expected_usage, &record.metadata)
        .map_err(|cause| {
            error::corruption(format!(
                "artifact publication budget transition is invalid: {cause}"
            ))
        })?;
    if resulting != record.resulting_usage {
        return Err(error::corruption(
            "artifact publication resulting usage does not match its immutable budget transition",
        ));
    }
    Ok(record)
}

pub(crate) fn publication_in_transaction(
    write: &redb::WriteTransaction,
    publication: &ArtifactPublicationId,
) -> Result<PublicationRecord, PersistenceError> {
    optional_publication_in_transaction(write, publication)?.ok_or_else(|| {
        PersistenceError::NotFound {
            entity: "artifact_publication",
            identity: publication.to_string(),
        }
    })
}

pub(crate) fn optional_publication_in_transaction(
    write: &redb::WriteTransaction,
    publication: &ArtifactPublicationId,
) -> Result<Option<PublicationRecord>, PersistenceError> {
    validate_artifact_state(write)?;
    let table = write
        .open_table(ARTIFACT_PUBLICATIONS)
        .map_err(error::redb)?;
    let Some(stored) = table.get(publication.as_str()).map_err(error::redb)? else {
        return Ok(None);
    };
    let record = decode_publication(stored.value())?;
    if record.publication != *publication {
        return Err(error::corruption(
            "artifact-publication key does not match its document",
        ));
    }
    Ok(Some(record))
}

pub(crate) fn metadata_in_transaction(
    write: &redb::WriteTransaction,
    artifact: &ArtifactId,
) -> Result<Option<ArtifactMetadata>, PersistenceError> {
    validated_artifact_metadata_in_transaction(write, artifact)
}

pub(crate) fn validated_artifact_metadata_in_transaction(
    write: &redb::WriteTransaction,
    artifact: &ArtifactId,
) -> Result<Option<ArtifactMetadata>, PersistenceError> {
    validate_artifact_state(write)?;
    let metadata = write.open_table(ARTIFACT_METADATA).map_err(error::redb)?;
    let stored = metadata
        .get(artifact.as_str())
        .map_err(error::redb)?
        .map(|bytes| {
            let metadata: ArtifactMetadata = json::decode(bytes.value(), "artifact metadata")?;
            if metadata.reference().artifact() != artifact {
                return Err(error::corruption(
                    "artifact-metadata key does not match its document",
                ));
            }
            Ok(metadata)
        })
        .transpose()?;
    drop(metadata);
    let manifest = write.open_table(ARTIFACT_MANIFEST).map_err(error::redb)?;
    let manifested = manifest
        .get(artifact.as_str())
        .map_err(error::redb)?
        .map(|bytes| json::decode::<ArtifactMetadata>(bytes.value(), "artifact manifest"))
        .transpose()?;
    drop(manifest);
    if stored != manifested {
        return Err(error::corruption(
            "artifact metadata disagrees with its authoritative manifest",
        ));
    }
    let Some(stored) = stored else {
        return Ok(None);
    };
    let digest = stored.reference().digest().to_hex();
    let digest_key = codec::pair(&digest, artifact.as_str())?;
    let by_digest = write.open_table(ARTIFACTS_BY_DIGEST).map_err(error::redb)?;
    let indexed = by_digest
        .get(digest_key.as_slice())
        .map_err(error::redb)?
        .ok_or_else(|| error::corruption("artifact metadata is absent from its digest index"))?;
    let indexed: ArtifactMetadata = json::decode(indexed.value(), "artifact metadata")?;
    if indexed != stored {
        return Err(error::corruption(
            "artifact digest index disagrees with authoritative metadata",
        ));
    }
    Ok(Some(stored))
}

pub(crate) fn validated_artifact_digest_in_transaction(
    write: &redb::WriteTransaction,
    digest: ContentDigest,
    size_bytes: u64,
) -> Result<bool, PersistenceError> {
    let digest_hex = digest.to_hex();
    let prefix = codec::component(&digest_hex)?;
    let end = codec::prefix_end(prefix.clone())
        .ok_or_else(|| error::corruption("artifact digest prefix has no range end"))?;
    let by_digest = write.open_table(ARTIFACTS_BY_DIGEST).map_err(error::redb)?;
    let mut rows = by_digest
        .range(prefix.as_slice()..end.as_slice())
        .map_err(error::redb)?;
    let Some(row) = rows.next().transpose().map_err(error::redb)? else {
        return Ok(false);
    };
    let (key, bytes) = row;
    let components = codec::decode_components::<2>(key.value())?;
    let metadata: ArtifactMetadata = json::decode(bytes.value(), "artifact metadata")?;
    if components[0] != digest_hex
        || components[1] != metadata.reference().artifact().as_str()
        || metadata.reference().digest() != digest
        || metadata.reference().size_bytes() != size_bytes
    {
        return Err(error::corruption(
            "artifact digest index key or document is inconsistent",
        ));
    }
    Ok(true)
}

#[test]
fn older_invocation_publication_resumes_without_repricing_its_pending_bytes()
-> Result<(), Box<dyn std::error::Error>> {
    use milkdrift_persistence::WorkflowStore;
    use milkdrift_workspace::{
        ArtifactProvenance, ArtifactRetention, ArtifactSensitivity, CausalId, CausalReference,
        MediaType, WorkspaceBudget, WorkspaceUsage,
    };

    let root = tempfile::tempdir()?;
    let store = RedbStore::open(root.path())?;
    let request = |producer| -> Result<_, Box<dyn std::error::Error>> {
        Ok(BeginArtifactPublication::new(
            ArtifactPublicationId::new("earlier-publication")?,
            RunId::new("workflow")?,
            ArtifactMetadata::new(
                ArtifactReference::new(
                    ArtifactId::new("result")?,
                    ContentDigest::for_bytes(b"draft"),
                    MediaType::new("text/plain")?,
                    5,
                ),
                ArtifactSensitivity::Public,
                ArtifactRetention::WhileReferenced,
                ArtifactProvenance::new(producer, Vec::new())?,
            )?,
            WorkspaceBudget::new(1, 5, 5)?,
            WorkspaceUsage::EMPTY,
        )?)
    };
    // The old writer could begin before entry. Its indexes and pending
    // charge match an external publication with the same identity and bytes.
    let external = request(CausalReference::External {
        source: CausalId::new("author")?,
    })?;
    store.begin_publication(&external)?;
    store.write_chunk(external.publication(), 0, b"dr")?;
    let prior = request(CausalReference::Invocation {
        invocation: milkdrift_capability::InvocationId::new("attempt")?,
    })?;
    let write = store.database().begin_write()?;
    let mut record = publication_in_transaction(&write, prior.publication())?;
    record.metadata = prior.metadata().clone();
    let bytes = json::encode(&record, "artifact publication")?;
    write
        .open_table(ARTIFACT_PUBLICATIONS)?
        .insert(prior.publication().as_str(), bytes.as_slice())?;
    write.commit()?;
    drop(store);

    let store = RedbStore::open(root.path())?;
    let before = store.workflow_storage_usage()?;
    assert_eq!(before.pending_artifact_bytes, 5);
    assert_eq!(store.begin_publication(&prior)?.next_offset(), Some(2));
    let changed = prior.clone().with_task_output_limit(5)?;
    assert!(matches!(
        store.begin_publication(&changed),
        Err(PersistenceError::ImmutableConflict {
            entity: "artifact_publication",
            ..
        })
    ));
    assert_eq!(store.workflow_storage_usage()?, before);
    store.abort_publication(prior.publication())?;
    assert_eq!(store.workflow_storage_usage()?.pending_artifact_bytes, 0);
    Ok(())
}
