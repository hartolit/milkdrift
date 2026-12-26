//! Materialize only observed outputs through authorized, bounded core transfers.
use std::collections::BTreeSet;

use milkdrift_capability::{ArtifactReference, InvocationEventKind};
use milkdrift_capability_host::{
    AdapterError, AdapterReporter, PeerArtifactStore, PeerRelationship,
};
use milkdrift_peer_protocol::{
    ArtifactMetadataOffer, ArtifactTransferDecision, ArtifactTransferDirection, PeerExecutionId,
    PeerObservation,
};

use super::{Lifecycle, Ordering, RemoteCapabilityAdapter};
use crate::{PeerHttpClient, PeerHttpError, client::ObservationError};

pub(super) struct OutputTransfer<'a> {
    pub(super) client: &'a PeerHttpClient,
    pub(super) relationship: &'a PeerRelationship,
    pub(super) artifacts: &'a dyn PeerArtifactStore,
}

impl RemoteCapabilityAdapter {
    pub(super) fn import_output(
        &self,
        execution: &PeerExecutionId,
        observation: &PeerObservation,
        deadline: u64,
        imported: &mut BTreeSet<String>,
        total_bytes: &mut u64,
        reporter: &dyn AdapterReporter,
    ) -> Result<(), AdapterError> {
        let InvocationEventKind::Output { reference, .. } = observation.event.kind() else {
            return Ok(());
        };
        if imported.contains(reference.identity()) {
            return Ok(());
        }
        self.require_before_deadline(deadline)?;
        let size = reference
            .size_bytes()
            .ok_or_else(|| AdapterError::external_failure("peer output lacks an exact size"))?;
        let next_total = total_bytes
            .checked_add(size)
            .filter(|total| *total <= self.relationship.execution_limits.artifact_bytes)
            .ok_or_else(|| {
                AdapterError::external_failure(
                    "peer outputs exceed the accepted artifact allowance",
                )
            })?;
        if imported.len() >= self.relationship.execution_limits.observations as usize {
            return Err(AdapterError::external_failure(
                "peer output count exceeds the observation allowance",
            ));
        }
        reporter.heartbeat()?;
        let transfer = OutputTransfer {
            client: &self.client,
            relationship: &self.relationship,
            artifacts: self.artifacts.as_ref(),
        };
        let download = transfer
            .offer(execution, observation.sequence, reference)
            .map_err(|error| AdapterError::external_failure(error.transport().to_string()))?;
        if download.expires_at_unix_ms > deadline {
            return Err(AdapterError::external_failure(
                "peer transfer exceeds the attempt deadline",
            ));
        }
        transfer.download(&download, || {
            if self.lifecycle.load(Ordering::SeqCst) == Lifecycle::Stopped as u8 {
                return Err(AdapterError::external_failure(
                    "remote adapter shutdown interrupted output transfer",
                ));
            }
            self.require_before_deadline(deadline)?;
            reporter.heartbeat()
        })?;
        imported.insert(reference.identity().to_owned());
        *total_bytes = next_total;
        Ok(())
    }
}

impl OutputTransfer<'_> {
    pub(super) fn offer(
        &self,
        execution: &PeerExecutionId,
        sequence: u64,
        reference: &ArtifactReference,
    ) -> Result<ArtifactMetadataOffer, ObservationError> {
        let download = self
            .client
            .checked_output_artifact_offer(execution, sequence)?;
        if download.artifact.artifact().as_str() != reference.identity()
            || download.artifact.digest().to_hex() != reference.digest()
            || Some(download.artifact.size_bytes()) != reference.size_bytes()
            || Some(download.artifact.media_type().as_str()) != reference.media_type()
        {
            return Err(ObservationError::conflict(
                &download,
                "peer output metadata contradicts the exact observation",
            ));
        }
        if !self
            .relationship
            .artifact_sensitivities
            .contains(&download.sensitivity)
            || download.artifact.size_bytes() > self.relationship.maximum_artifact_bytes
        {
            return Err(PeerHttpError::Unauthorized(
                "peer output exceeds the current transfer scope".to_owned(),
            )
            .into());
        }
        Ok(download)
    }

    pub(super) fn download(
        &self,
        download: &ArtifactMetadataOffer,
        renew: impl Fn() -> Result<(), AdapterError>,
    ) -> Result<(), AdapterError> {
        let size = download.artifact.size_bytes();
        let peer = self.client.remote_peer();
        let transfer = download.transfer.clone();
        let result = (|| {
            renew()?;
            let remote_limit = match self
                .client
                .negotiate_artifact(download)
                .map_err(|error| AdapterError::external_failure(error.to_string()))?
            {
                ArtifactTransferDecision::Transfer {
                    maximum_chunk_bytes,
                    ..
                } if maximum_chunk_bytes > 0 => maximum_chunk_bytes,
                _ => {
                    return Err(AdapterError::external_failure(
                        "peer output download was refused",
                    ));
                }
            };
            let mut upload = download.clone();
            upload.direction = ArtifactTransferDirection::Upload;
            upload.expires_at_unix_ms = upload
                .expires_at_unix_ms
                .min(self.relationship.expires_at_unix_ms);
            let (mut offset, local_limit) = match self
                .artifacts
                .negotiate(peer, &upload, self.relationship.maximum_artifact_bytes)
                .map_err(|error| AdapterError::external_failure(error.to_string()))?
            {
                ArtifactTransferDecision::AlreadyPresent => return Ok(()),
                ArtifactTransferDecision::Transfer {
                    next_offset,
                    maximum_chunk_bytes,
                } if maximum_chunk_bytes > 0 && next_offset < size => {
                    (next_offset, maximum_chunk_bytes)
                }
                _ => {
                    return Err(AdapterError::external_failure(
                        "core peer output publication was refused",
                    ));
                }
            };
            let chunk_limit = remote_limit
                .min(local_limit)
                .min(milkdrift_peer_protocol::MAX_ARTIFACT_CHUNK_BYTES);
            while offset < size {
                renew()?;
                // The serving grant checks the requested range before reading.
                // A three-byte output must not require a full chunk of authority.
                let maximum = chunk_limit.min(u32::try_from(size - offset).unwrap_or(u32::MAX));
                let chunk = self
                    .client
                    .read_artifact_chunk(&transfer, offset, maximum)
                    .map_err(|error| AdapterError::external_failure(error.to_string()))?;
                if chunk.transfer != transfer || chunk.offset != offset || chunk.bytes.is_empty() {
                    return Err(AdapterError::external_failure(
                        "peer output transfer made no exact progress",
                    ));
                }
                let next = offset
                    .checked_add(chunk.bytes.len() as u64)
                    .filter(|next| *next <= size)
                    .ok_or_else(|| {
                        AdapterError::external_failure("peer output chunk exceeds its exact size")
                    })?;
                if chunk.final_chunk != (next == size) {
                    return Err(AdapterError::external_failure(
                        "peer output final marker contradicts its size",
                    ));
                }
                let decision = self
                    .artifacts
                    .write_chunk(peer, &chunk, chunk_limit)
                    .map_err(|error| AdapterError::external_failure(error.to_string()))?;
                match decision {
                    ArtifactTransferDecision::AlreadyPresent if next == size => (),
                    ArtifactTransferDecision::Transfer { next_offset, .. }
                        if next_offset == next && next < size => {}
                    _ => {
                        return Err(AdapterError::external_failure(
                            "peer output publication did not accept the exact chunk",
                        ));
                    }
                }
                offset = next;
            }
            Ok(())
        })();
        // Attempt both cleanups even if one fails. A completed durable artifact survives
        // abort, while failed staging cleanup remains owned for retry or expiry.
        finish_transfer(
            result.and_then(|()| renew()),
            self.client.abort_artifact(&transfer),
            self.artifacts.abort(peer, &transfer),
        )
    }
}

pub(super) fn finish_transfer(
    outcome: Result<(), AdapterError>,
    remote: Result<(), crate::PeerHttpError>,
    local: Result<(), milkdrift_capability_host::PeerArtifactError>,
) -> Result<(), AdapterError> {
    if remote.is_ok() && local.is_ok() {
        return outcome;
    }
    let summary = |error: Option<String>| {
        error.map_or_else(
            || "confirmed".to_owned(),
            |error| milkdrift_contracts::truncate_utf8(&error, 140).to_owned(),
        )
    };
    Err(AdapterError::external_failure(format!(
        "transfer cleanup unconfirmed; remote: {}; local: {}; original: {}",
        summary(remote.err().map(|error| error.to_string())),
        summary(local.err().map(|error| error.to_string())),
        outcome.err().map_or_else(
            || "transfer completed".to_owned(),
            |error| milkdrift_contracts::truncate_utf8(&error.to_string(), 140).to_owned()
        ),
    )))
}

impl RemoteCapabilityAdapter {
    // Remote sequence addresses retained output facts; local sequence is contiguous even when
    // progress between those outputs has already been compacted by the serving owner.
    #[expect(
        clippy::too_many_arguments,
        reason = "Archived recovery requires the exact retained execution, local report sequence, effect contract and shared transfer accounting"
    )]
    pub(super) fn recover_archived_outputs(
        &self,
        execution: &PeerExecutionId,
        deadline: u64,
        imported: &mut BTreeSet<String>,
        bytes: &mut u64,
        invocation: &milkdrift_capability::InvocationId,
        mut sequence: u64,
        side_effect: milkdrift_capability::SideEffectClass,
        summary: &milkdrift_peer_protocol::ArchivedExecutionSummary,
        reporter: &dyn AdapterReporter,
    ) -> Result<(), AdapterError> {
        let after = sequence.saturating_sub(1);
        for output in summary
            .output_observations
            .iter()
            .filter(|output| output.sequence > after)
        {
            if output.event.invocation() != invocation {
                return Err(AdapterError::external_failure(
                    "archived output targets another invocation",
                ));
            }
            if let Err(error) =
                self.import_output(execution, output, deadline, imported, bytes, reporter)
            {
                return super::report_uncertainty(
                    invocation,
                    sequence,
                    side_effect,
                    &format!("archived output could not be materialized: {error}"),
                    reporter,
                );
            }
            reporter.invocation(
                milkdrift_capability::InvocationEvent::new(
                    invocation.clone(),
                    sequence,
                    output.event.kind().clone(),
                )
                .map_err(|error| AdapterError::external_failure(error.to_string()))?,
            )?;
            sequence = sequence.saturating_add(1);
        }
        super::report_archived_summary(invocation, sequence, side_effect, summary, reporter)
    }
}
