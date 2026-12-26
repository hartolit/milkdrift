//! A wake only suggests a use to recheck. The catalog and workflow, never this cache,
//! decide what is still authorized. Process one candidate per owner turn.
use super::{ActorSession, Owner, PublicFailure, read_model};
use milkdrift_authority::ActorRef;
use milkdrift_blueprint::WorkflowId;
use milkdrift_control_protocol::methods::{MethodCommandDto, MethodCommandRequest};
use milkdrift_persistence::WorkflowStore;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub(in crate::host) struct AutomaticUses {
    sessions: BTreeMap<ActorRef, ActorSession>,
    wake: Arc<dyn Fn() + Send + Sync>,
    pending: Mutex<Option<Candidates>>,
}
struct Candidate {
    id: String,
    actor: ActorRef,
    version: u64,
    workflow: WorkflowId,
    attempted: Option<u64>,
}
#[derive(Default)]
struct Candidates {
    entries: VecDeque<Candidate>,
    remaining: usize,
    retry: Option<Instant>,
}

impl AutomaticUses {
    pub(in crate::host) fn new(
        sessions: BTreeMap<ActorRef, ActorSession>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self {
            sessions,
            wake,
            pending: Mutex::new(None),
        }
    }
    pub(super) fn changed(&self) {
        *self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        (self.wake)();
    }
    pub(in crate::host) fn advance(
        &self,
        owner: &Owner,
        changed: bool,
    ) -> Result<Option<Instant>, PublicFailure> {
        let mut pending = self.pending.lock().map_err(|_| read_model::internal())?;
        if pending.is_none() {
            let entries = owner
                .methods()?
                .queued
                .into_values()
                .filter(|entry| entry.automatic && self.sessions.contains_key(&entry.actor))
                .map(|entry| Candidate {
                    id: entry.id,
                    actor: entry.actor,
                    workflow: entry.workflow,
                    version: entry.version,
                    attempted: None,
                })
                .collect::<VecDeque<_>>();
            *pending = Some(Candidates {
                remaining: entries.len(),
                entries,
                retry: None,
            });
        }
        let candidates = pending.as_mut().ok_or_else(read_model::internal)?;
        let now = Instant::now();
        if changed || candidates.retry.is_some_and(|at| at <= now) {
            candidates.retry = None;
            candidates.remaining = candidates.entries.len()
        }
        if candidates.remaining == 0 {
            return Ok(candidates.retry);
        }
        let candidate = candidates
            .entries
            .front_mut()
            .ok_or_else(read_model::internal)?;
        let generation = owner
            .store
            .workflow_header(&candidate.workflow)
            .map_err(read_model::public_persistence)?
            .map(|h| h.generation);
        let attempt = if generation != candidate.attempted {
            candidate.attempted = generation;
            Some((
                candidate.actor.clone(),
                candidate.id.clone(),
                candidate.version,
            ))
        } else {
            None
        };
        candidates.entries.rotate_left(1);
        candidates.remaining = candidates.remaining.saturating_sub(1);
        let mut next = if candidates.remaining != 0 {
            Some(now)
        } else {
            candidates.retry
        };
        drop(pending);
        if let Some((actor, id, version)) = attempt {
            let session = self.sessions.get(&actor).ok_or_else(read_model::internal)?;
            let request = MethodCommandRequest {
                request_id: id.clone(),
                command: MethodCommandDto::Activate {
                    use_id: id,
                    expected_version: version,
                },
            };
            let canonical = serde_json::to_value(&request)
                .and_then(|v| serde_json::to_vec(&v))
                .map_err(|_| read_model::internal())?;
            if let Err(failure) = owner.method_command(session, request, &canonical) {
                tracing::debug!(code=?failure.code,"Method use still pending");
                // A permit can be released by a different workflow. Retry on the
                // next wake, with a timed fallback for hosts without a release wake.
                if failure.retryable
                    && let Some(cache) = self
                        .pending
                        .lock()
                        .map_err(|_| read_model::internal())?
                        .as_mut()
                {
                    if let Some(last) = cache.entries.back_mut() {
                        last.attempted = None;
                    }
                    let retry = *cache.retry.get_or_insert(now + Duration::from_secs(2));
                    next = Some(next.map_or(retry, |at| at.min(retry)));
                }
            }
        }
        Ok(next)
    }
}
