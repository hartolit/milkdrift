//! Observe an existing durable handoff through a configured peer, independently
//! of the adapter permit or catalog that once admitted it.
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

use milkdrift_blueprint::MAX_TASK_OUTPUT_BYTES;
use milkdrift_capability::{InvocationEvent, InvocationId, TerminalStatus};
use milkdrift_capability_host::AdapterError;
use milkdrift_peer_protocol::{
    ArchivedExecutionSummary, InvocationLookup, ObservationHistory, PeerExecutionId, PeerRequestId,
    RemoteExecutionStatus,
};
use milkdrift_runtime::{
    MAX_PEER_PROOF_BYTES, MAX_PEER_PROOF_EVENTS, PeerBinding, PeerObservationProof,
};

use super::{PeerRegistry, artifacts::OutputTransfer};
use crate::{PeerHttpError, client::ObservationError};

impl PeerRegistry {
    /// Ask the original peer about a recorded handoff, even after restart or catalog expiry.
    /// The caller must supply the runtime's saved binding. Neither a lookup miss nor an
    /// unconfirmed cancellation authorizes submission. A terminal proof may lack output
    /// content if its transfer is no longer authorized or the bytes cannot be verified.
    ///
    /// # Errors
    /// Returns authentication, transport and protocol failures when the peer cannot be
    /// observed. Leave the effect unresolved in that case.
    pub fn lookup_operation(
        &self,
        binding: &PeerBinding,
    ) -> Result<PeerObservationProof, PeerHttpError> {
        let lookup = Lookup {
            registry: self,
            started: Instant::now(),
        };
        match lookup.observe(binding) {
            Ok(proof) => Ok(proof),
            Err(ObservationError::Read(error)) => Err(error),
            Err(ObservationError::Conflict { digest, .. }) => Ok(PeerObservationProof::Conflict {
                observed_digest: digest,
            }),
        }
    }
}

struct Lookup<'a> {
    registry: &'a PeerRegistry,
    started: Instant,
}

impl Lookup<'_> {
    // Share one fresh transport window across pages and chunks. An already
    // running request and its cleanup still have their own HTTP timeouts.
    fn check(&self) -> Result<(), PeerHttpError> {
        if self.started.elapsed() >= self.registry.client.request_timeout() {
            return Err(PeerHttpError::Unavailable(
                "peer observation window elapsed".to_owned(),
            ));
        }
        self.registry
            .require_relationship_live(self.registry.now()?)
    }

    fn observe(&self, binding: &PeerBinding) -> Result<PeerObservationProof, ObservationError> {
        let client = &self.registry.client;
        if binding.peer != client.remote_peer().as_str()
            || binding.caller != client.local_peer().as_str()
        {
            return Err(PeerHttpError::Unauthorized(
                "peer handoff names another host or caller".to_owned(),
            )
            .into());
        }
        let invocation = InvocationId::new(&binding.invocation)
            .map_err(|error| PeerHttpError::Protocol(error.to_string()))?;
        let request = PeerRequestId::new(&binding.request)
            .map_err(|error| PeerHttpError::Protocol(error.to_string()))?;
        if request.as_str() != format!("request:{invocation}")
            || !milkdrift_contracts::is_canonical_blake3_digest(&binding.request_digest)
            || binding.deadline_unix_ms == 0
            || binding.catalog_generation == 0
            || binding.registration_generation == 0
        {
            return Err(PeerHttpError::Protocol("invalid peer handoff".to_owned()).into());
        }
        self.check()?;
        let session = client.handshake()?;
        let limits = session
            .limits
            .validate()
            .map_err(|error| PeerHttpError::Protocol(error.to_string()))?;
        self.check()?;
        let lookup = client.checked_lookup(&request)?;
        let InvocationLookup::Known {
            ref execution,
            ref request_digest,
            accepted_at_unix_ms,
            status,
            last_sequence,
            ref history,
            ..
        } = lookup
        else {
            return Ok(PeerObservationProof::Pending);
        };
        if *request_digest != binding.request_digest
            || accepted_at_unix_ms > binding.deadline_unix_ms
        {
            return Err(ObservationError::conflict(
                &lookup,
                "peer acceptance contradicts the saved request",
            ));
        }
        if status != RemoteExecutionStatus::Terminal || last_sequence == 0 {
            return Ok(PeerObservationProof::Pending);
        }
        let Some((events, archived)) = self.events(
            execution,
            &invocation,
            history,
            last_sequence,
            usize::from(limits.observation_items),
        )?
        else {
            return Ok(PeerObservationProof::Pending);
        };
        self.check()?;
        let Some((last, prefix)) = events.split_last() else {
            return Ok(PeerObservationProof::Pending);
        };
        if events.iter().any(|event| event.invocation() != &invocation)
            || prefix
                .iter()
                .any(|event| event.sequence() >= last.sequence())
        {
            return Err(ObservationError::conflict(
                &events,
                "foreign or unordered peer observations",
            ));
        }
        let Some(terminal) = last.kind().terminal() else {
            return Ok(PeerObservationProof::Pending);
        };
        if terminal.status() == TerminalStatus::Uncertain || encoded_bytes(last)? > 131_072 {
            return Ok(PeerObservationProof::Pending);
        }
        let mut outputs = BTreeSet::new();
        let mut identities = BTreeMap::new();
        let mut bytes = 0_u64;
        for event in prefix {
            let Some((name, reference)) = event.kind().output() else {
                continue;
            };
            if !outputs.insert(name)
                || identities
                    .insert(reference.identity(), reference)
                    .is_some_and(|prior| prior != reference)
            {
                return Err(ObservationError::conflict(
                    &events,
                    "contradictory output identities",
                ));
            }
            let Some(total) = reference
                .size_bytes()
                .and_then(|size| bytes.checked_add(size))
                .filter(|&total| total <= MAX_TASK_OUTPUT_BYTES && outputs.len() <= 64)
            else {
                return Ok(PeerObservationProof::Pending);
            };
            bytes = total;
        }
        if terminal
            .outputs()
            .iter()
            .any(|reference| identities.get(reference.identity()) != Some(&reference))
        {
            return Err(ObservationError::conflict(
                &events,
                "unobserved terminal output",
            ));
        }
        let missing = !outputs.is_empty()
            && (!session.features.resumable_artifacts
                || bytes > self.registry.relationship.execution_limits.artifact_bytes
                || bytes > self.registry.relationship.maximum_artifact_bytes
                || !self.materialize(execution, prefix)?);
        self.registry
            .require_relationship_live(self.registry.now()?)?;
        Ok(PeerObservationProof::Terminal {
            binding: binding.clone(),
            execution: execution.as_str().to_owned(),
            events,
            archived,
            missing,
        })
    }

    fn events(
        &self,
        execution: &PeerExecutionId,
        invocation: &InvocationId,
        history: &ObservationHistory,
        last_sequence: u64,
        page_size: usize,
    ) -> Result<Option<(Vec<InvocationEvent>, bool)>, ObservationError> {
        let mut events = Vec::new();
        let archived = match history {
            ObservationHistory::Archived { summary } => {
                append_summary(&mut events, summary, last_sequence)?;
                true
            }
            ObservationHistory::Hot => {
                if last_sequence > MAX_PEER_PROOF_EVENTS as u64 {
                    return Ok(None);
                }
                let mut after = 0;
                let mut encoded = 2_usize; // JSON array brackets
                loop {
                    self.check()?;
                    let page = self
                        .registry
                        .client
                        .checked_observations(execution, after, page_size)?;
                    if page.status != RemoteExecutionStatus::Terminal
                        || page.next_sequence > last_sequence
                    {
                        return Err(ObservationError::conflict(
                            &page,
                            "peer terminal head changed",
                        ));
                    }
                    if let ObservationHistory::Archived { summary } = &page.history {
                        append_summary(&mut events, summary, last_sequence)?;
                        break true;
                    }
                    if page.observations.is_empty() {
                        return Ok(None);
                    }
                    if page.observations.iter().any(|row| {
                        row.event.invocation() != invocation
                            || row.event.kind().terminal().is_some()
                                && row.sequence != last_sequence
                    }) || page.closed && page.next_sequence != last_sequence
                    {
                        return Err(ObservationError::conflict(
                            &page,
                            "peer observations contradict the terminal head",
                        ));
                    }
                    after = page.next_sequence;
                    for row in page.observations {
                        let event_bytes = encoded_bytes(&row.event)?;
                        let Some(next) = encoded
                            .checked_add(usize::from(!events.is_empty()))
                            .and_then(|bytes| bytes.checked_add(event_bytes))
                            .filter(|&bytes| bytes <= MAX_PEER_PROOF_BYTES)
                        else {
                            return Ok(None);
                        };
                        encoded = next;
                        events.push(row.event);
                    }
                    if after == last_sequence {
                        if !page.terminal {
                            return Ok(None);
                        }
                        break false;
                    }
                }
            }
        };
        if archived
            && (events.len() > MAX_PEER_PROOF_EVENTS
                || encoded_bytes(&events)? > MAX_PEER_PROOF_BYTES)
        {
            return Ok(None);
        }
        Ok(Some((events, archived)))
    }

    fn materialize(
        &self,
        execution: &PeerExecutionId,
        events: &[InvocationEvent],
    ) -> Result<bool, ObservationError> {
        let transfer = OutputTransfer {
            client: &self.registry.client,
            relationship: &self.registry.relationship,
            artifacts: self.registry.artifacts.as_ref(),
        };
        for event in events {
            let Some((_, reference)) = event.kind().output() else {
                continue;
            };
            self.check()?;
            let offer = match transfer.offer(execution, event.sequence(), reference) {
                Ok(offer) => offer,
                Err(ObservationError::Read(_)) => return Ok(false),
                Err(error) => return Err(error),
            };
            let result = transfer.download(&offer, || {
                self.check()
                    .map_err(|error| AdapterError::external_failure(error.to_string()))
            });
            if result.is_err() {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn encoded_bytes(value: &impl serde::Serialize) -> Result<usize, PeerHttpError> {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .map_err(|error| PeerHttpError::Protocol(error.to_string()))
}

fn append_summary(
    events: &mut Vec<InvocationEvent>,
    summary: &ArchivedExecutionSummary,
    last_sequence: u64,
) -> Result<(), ObservationError> {
    // Archival can win between lookup and any observation page. Retained
    // output rows must agree with the entire prefix already read.
    let after = events.last().map_or(0, InvocationEvent::sequence);
    if summary.last_sequence != last_sequence
        || !summary
            .output_observations
            .iter()
            .take_while(|row| row.sequence <= after)
            .map(|row| &row.event)
            .eq(events
                .iter()
                .filter(|event| event.kind().output().is_some()))
    {
        return Err(ObservationError::conflict(
            summary,
            "archive contradicts the hot observations",
        ));
    }
    events.clear();
    events.extend(
        summary
            .output_observations
            .iter()
            .chain(&summary.final_observation)
            .map(|row| row.event.clone()),
    );
    Ok(())
}
