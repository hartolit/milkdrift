use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

use milkdrift_authority::{AuthorityDecisionSnapshot, AuthorityEvaluator};
use milkdrift_capability::{
    CapabilityDescriptor, CapabilityDescriptorDocument, CapabilityId, CapabilityObservation,
    CapabilityRequirement, ResolvedCapabilitySnapshot,
};
use milkdrift_runtime::{CapabilityResolutionContext, ExecutorError, ResolvedCapability};

use super::{
    CapabilityHost, CapabilitySelectionPolicy, Generation, GenerationKey, HostConfig, HostCore,
    HostError, RegistrationOutcome, RegistryState,
    execution::{lifecycle_call, observation_available, update_current},
};
use crate::CapabilityAdapter;

impl CapabilityHost {
    /// Installs native claims with the daemon composition's canonical protected operator paths.
    /// These current inputs constrain project bindings, including accepted work resumed after
    /// restart; they do not change independent process-profile authority.
    ///
    /// # Errors
    /// Refuses a second installation, relative paths or more than 4,096 protected inputs.
    pub fn install_native_path_store(
        &self,
        store: Arc<dyn milkdrift_persistence::NativePathClaimStore>,
        protected_paths: Vec<std::path::PathBuf>,
    ) -> Result<(), HostError> {
        if protected_paths.len() > 4_096 || protected_paths.iter().any(|path| !path.is_absolute()) {
            return Err(HostError::InvalidConfig);
        }
        self.core
            .native_paths
            .set(
                crate::native_paths::NativePathClaims::new(store)
                    .with_project_protection(protected_paths),
            )
            .map_err(|_| HostError::InvalidConfig)
    }

    /// Constructs an empty host with admission open.
    ///
    /// # Errors
    /// Rejects invalid host bounds before constructing the registry.
    pub fn new(config: HostConfig, policy: CapabilitySelectionPolicy) -> Result<Self, HostError> {
        let config = config.validate()?;
        Ok(Self {
            core: Arc::new(HostCore {
                native_paths: std::sync::OnceLock::new(),
                config,
                policy,
                state: Mutex::new(RegistryState {
                    admission_open: true,
                    shutdown: false,
                    starting: BTreeSet::new(),
                    generations: BTreeMap::new(),
                    current: BTreeMap::new(),
                    in_flight: BTreeMap::new(),
                    pending: BTreeMap::new(),
                }),
            }),
        })
    }

    /// Registers one immutable descriptor generation and starts its adapter.
    ///
    /// Identical descriptor facts replay the existing registration without starting or replacing
    /// its adapter. A new generation is visible only after `start` succeeds. Registering a higher
    /// revision makes it current for new resolution while retaining older exact selections.
    ///
    /// # Errors
    /// Refuses closed/full registration, conflicting descriptors or mismatched observations,
    /// and returns adapter lifecycle or registry failures. Failed startup attempts shutdown;
    /// a cleanup failure takes precedence and explicitly leaves resource quiescence uncertain.
    pub fn register(
        &self,
        descriptor: CapabilityDescriptor,
        adapter: Arc<dyn CapabilityAdapter>,
        observation: Option<CapabilityObservation>,
    ) -> Result<RegistrationOutcome, HostError> {
        self.register_with_commit(descriptor, adapter, observation, || Ok::<_, HostError>(()))
            .map(|(outcome, ())| outcome)
    }

    /// Reserve capacity and start the adapter before committing a durable advertisement.
    /// The callback runs exactly once after validation, including identical registration replay.
    /// No new generation becomes visible if it fails. It must not reenter this host: the registry
    /// lock protects the commit-to-visibility boundary. Durable replay recovers a lost commit reply.
    ///
    /// # Errors
    /// Returns registration validation/lifecycle failures and the callback's error. If rollback
    /// shutdown also fails, returns that cleanup uncertainty through `E` instead of implying
    /// the failed registration stopped its adapter. No new generation is exposed on either error.
    pub fn register_with_commit<T, E: From<HostError>>(
        &self,
        descriptor: CapabilityDescriptor,
        adapter: Arc<dyn CapabilityAdapter>,
        observation: Option<CapabilityObservation>,
        commit: impl FnOnce() -> Result<T, E>,
    ) -> Result<(RegistrationOutcome, T), E> {
        if observation
            .as_ref()
            .is_some_and(|value| value.capability() != descriptor.identity())
        {
            return Err(HostError::ObservationMismatch.into());
        }
        let key = GenerationKey {
            capability: descriptor.identity().clone(),
            revision: descriptor.descriptor_revision(),
        };
        let bytes = CapabilityDescriptorDocument::new(descriptor.clone())
            .to_canonical_json()
            .map_err(|error| HostError::Descriptor(error.to_string()))?;
        let descriptor_digest = format!("b3_{}", blake3::hash(&bytes));
        let mut reservation = {
            let mut state = self.lock_state()?;
            if !state.admission_open || state.shutdown {
                return Err(HostError::RegistrationClosed.into());
            }
            if let Some(existing) = state.generations.get(&key) {
                if existing.descriptor != descriptor {
                    return Err(HostError::ConflictingRevision {
                        capability: key.capability,
                        descriptor_revision: key.revision,
                    }
                    .into());
                }
                let committed = commit()?;
                return Ok((RegistrationOutcome::Idempotent, committed));
            }
            if state.starting.contains(&key) {
                return Err(HostError::RegistrationInProgress(state.starting.len()).into());
            }
            self.validate_registration_capacity(&state, &key)?;
            state.starting.insert(key.clone());
            RegistrationReservation::new(self.core.clone(), key.clone())
        };
        let authority_requirements =
            lifecycle_call(|| Ok::<_, crate::AdapterError>(adapter.authority_requirements()))?;
        let task_authoring = lifecycle_call(|| {
            let contracts = adapter.task_authoring();
            crate::authoring::validate_contracts(&contracts, &descriptor)?;
            Ok(contracts)
        })?;
        let accepts_direct_inputs =
            lifecycle_call(|| Ok::<_, crate::AdapterError>(adapter.accepts_direct_inputs()))?;
        let pending_limit =
            lifecycle_call(|| Ok::<_, crate::AdapterError>(adapter.maximum_pending_workflows()))?;
        if pending_limit == Some(0) {
            return Err(HostError::InvalidConfig.into());
        }
        let permit_limit = descriptor
            .admission()
            .max_concurrent()
            .min(self.core.config.max_concurrent_per_generation);
        if let Err(error) = lifecycle_call(|| adapter.start()) {
            shutdown_failed_registration(adapter.as_ref())?;
            return Err(error.into());
        }
        let mut state = match self.lock_state() {
            Ok(state) => state,
            Err(error) => {
                shutdown_failed_registration(adapter.as_ref())?;
                return Err(error.into());
            }
        };
        if !state.admission_open || state.shutdown {
            drop(state);
            shutdown_failed_registration(adapter.as_ref())?;
            return Err(HostError::RegistrationClosed.into());
        }
        let committed = match commit() {
            Ok(value) => value,
            Err(error) => {
                drop(state);
                shutdown_failed_registration(adapter.as_ref())?;
                return Err(error);
            }
        };
        state.starting.remove(&key);
        state.generations.insert(
            key.clone(),
            Generation {
                task_authoring,
                accepts_direct_inputs,
                descriptor,
                descriptor_digest,
                adapter,
                authority_requirements,
                observation,
                draining: false,
                active: 0,
                pending: 0,
                pending_limit,
                permit_limit,
                last_failure: None,
            },
        );
        update_current(&mut state, &key.capability);
        reservation.complete();
        Ok((RegistrationOutcome::Registered, committed))
    }

    /// Replaces the live observation for one exact generation.
    ///
    /// # Errors
    /// Rejects mismatched capability identities, unavailable generations or registry state,
    /// and observations whose timestamp regresses.
    pub fn update_observation(
        &self,
        capability: &CapabilityId,
        descriptor_revision: u64,
        observation: CapabilityObservation,
    ) -> Result<(), HostError> {
        if observation.capability() != capability {
            return Err(HostError::ObservationMismatch);
        }
        let mut state = self.lock_state()?;
        let generation = state
            .generations
            .get_mut(&GenerationKey {
                capability: capability.clone(),
                revision: descriptor_revision,
            })
            .ok_or_else(|| HostError::GenerationUnavailable {
                capability: capability.clone(),
                descriptor_revision,
            })?;
        if generation
            .observation
            .as_ref()
            .is_some_and(|prior| prior.observed_at_unix_ms() > observation.observed_at_unix_ms())
        {
            return Err(HostError::ObservationRegressed);
        }
        generation.observation = Some(observation);
        Ok(())
    }

    /// Pulls one bounded health observation from the exact adapter generation.
    ///
    /// # Errors
    /// Returns registry/generation failures, adapter errors or panics, and observations with
    /// mismatched identity, boundary time, or regressing timestamps.
    pub fn refresh_health(
        &self,
        capability: &CapabilityId,
        descriptor_revision: u64,
        observed_at_unix_ms: u64,
    ) -> Result<(), HostError> {
        let adapter = {
            let state = self.lock_state()?;
            state
                .generations
                .get(&GenerationKey {
                    capability: capability.clone(),
                    revision: descriptor_revision,
                })
                .ok_or_else(|| HostError::GenerationUnavailable {
                    capability: capability.clone(),
                    descriptor_revision,
                })?
                .adapter
                .clone()
        };
        let observation = lifecycle_call(|| adapter.health(observed_at_unix_ms))?;
        if observation.observed_at_unix_ms() != observed_at_unix_ms {
            return Err(HostError::ObservationTimeMismatch);
        }
        self.update_observation(capability, descriptor_revision, observation)
    }

    /// Selects a matching current generation under the supplied authority.
    ///
    /// Authority is evaluated before mutable availability so denial is not presented as absence.
    /// A method preview can inspect a busy named generation after the normal
    /// authority, project, compatibility and health checks.
    /// The returned selection holds no permit; exact entry can still fail after this call.
    ///
    /// # Errors
    /// Returns closed-admission, semantic mismatch, authority refusal, unavailable health,
    /// capacity, or registry failures. Authority evaluation failures remain refusals.
    pub fn resolve_authorized_at(
        &self,
        requirement: &CapabilityRequirement,
        authority: &CapabilityResolutionContext,
        evaluator: &dyn AuthorityEvaluator,
        observed_at_unix_ms: u64,
    ) -> Result<ResolvedCapability, ExecutorError> {
        if let Some(binding) = authority.project_binding() {
            self.verify_current_project(binding)?;
        }
        let state = self.core.state.lock().map_err(|_error| {
            ExecutorError::BoundaryBeforeEntry("registry unavailable".to_owned())
        })?;
        if !state.admission_open || state.shutdown {
            return Err(ExecutorError::AdmissionClosed);
        }
        let mut candidates = Vec::new();
        let mut semantic_match = false;
        let mut project_refusal = None;
        let mut authority_match = false;
        let mut denied_decision: Option<AuthorityDecisionSnapshot> = None;
        let mut availability_match = false;
        let mut capacity_match = false;
        let mut mismatch_reasons = BTreeSet::new();
        for (key, generation) in &state.generations {
            if state.current.get(&key.capability) != Some(&key.revision) || generation.draining {
                continue;
            }
            let matched = generation.descriptor.matches(requirement);
            if !matched.is_match() {
                mismatch_reasons.extend(matched.mismatch_reasons().iter().cloned());
                continue;
            }
            semantic_match = true;
            let Some(_contract) = generation.descriptor.operation(requirement.operation()) else {
                continue;
            };
            let request = authority.candidate_request(
                &generation.descriptor,
                requirement.operation(),
                &generation.authority_requirements,
                observed_at_unix_ms,
                "resolve",
            )?;
            let decision = evaluator
                .evaluate(&request)
                .map_err(|error| ExecutorError::BoundaryBeforeEntry(error.to_string()))?;
            if !decision.is_allowed() {
                denied_decision.get_or_insert(decision);
                continue;
            }
            if let Some(binding) = authority.project_binding()
                && let Err(error) =
                    validate_project_candidate(binding, &generation.descriptor, requirement)
                        .and_then(|()| {
                            generation.validate_project_tools(binding, requirement.operation())
                        })
            {
                project_refusal.get_or_insert(error);
                continue;
            }
            authority_match = true;
            if !observation_available(
                generation.observation.as_ref(),
                observed_at_unix_ms,
                self.core.config.observation_stale_after_ms,
            ) {
                continue;
            }
            availability_match = true;
            let busy = generation.active >= generation.permit_limit
                || generation.pending_limit.is_some_and(|limit| {
                    generation.active.saturating_add(generation.pending) >= limit
                });
            if busy && !(authority.is_preview() && requirement.exact_capability().is_some()) {
                continue;
            }
            capacity_match = true;
            candidates.push((
                self.core
                    .policy
                    .priorities
                    .get(&key.capability)
                    .copied()
                    .unwrap_or(0),
                key.clone(),
                generation.descriptor.clone(),
                decision,
            ));
        }
        if candidates.is_empty() {
            if !semantic_match {
                return Err(ExecutorError::ResolutionMismatch {
                    // A constrained task must not learn which dimensions of an
                    // unrelated, potentially forbidden catalog entry almost matched.
                    reasons: if requirement.placement().is_some() {
                        vec!["placement_requirements_unsatisfied".to_owned()]
                    } else {
                        mismatch_reasons.into_iter().collect()
                    },
                });
            }
            if !authority_match {
                if let Some(error) = project_refusal {
                    return Err(error);
                }
                let decision = denied_decision.ok_or_else(|| {
                    ExecutorError::BoundaryBeforeEntry(
                        "authority denial had no exact candidate decision".to_owned(),
                    )
                })?;
                return Err(ExecutorError::AuthorityDenied {
                    reasons: decision.reason_codes().to_vec(),
                    decision: Box::new(decision),
                });
            }
            if !availability_match {
                return Err(ExecutorError::Unavailable(
                    "matching generations are unavailable or stale".to_owned(),
                ));
            }
            if !capacity_match {
                return Err(ExecutorError::CapacityUnavailable(
                    "matching generations have no immediate permit".to_owned(),
                ));
            }
        }
        candidates.sort_by(|left, right| {
            right
                .0
                .cmp(&left.0)
                .then_with(|| left.1.capability.cmp(&right.1.capability))
                .then_with(|| right.1.revision.cmp(&left.1.revision))
        });
        let (_priority, _key, descriptor, authorization) = candidates
            .into_iter()
            .next()
            .ok_or_else(|| ExecutorError::BoundaryBeforeEntry("candidate vanished".to_owned()))?;
        let snapshot =
            ResolvedCapabilitySnapshot::from_descriptor(&descriptor, requirement.operation())?;
        ResolvedCapability::new_authorized(descriptor, snapshot, authorization)
    }

    /// Resolves semantic/health/capacity state for registry inspection only.
    ///
    /// The returned value has no authority decision and cannot be dispatched by the runtime.
    ///
    /// # Errors
    /// Returns closed-admission, semantic mismatch, unavailable health, exhausted capacity,
    /// or registry failures; successful inspection grants no execution authority.
    pub fn resolve_at(
        &self,
        requirement: &CapabilityRequirement,
        observed_at_unix_ms: u64,
    ) -> Result<ResolvedCapability, ExecutorError> {
        let state = self.core.state.lock().map_err(|_error| {
            ExecutorError::BoundaryBeforeEntry("registry unavailable".to_owned())
        })?;
        if !state.admission_open || state.shutdown {
            return Err(ExecutorError::AdmissionClosed);
        }
        let mut candidates = Vec::new();
        let mut mismatch_reasons = BTreeSet::new();
        let mut semantic_match = false;
        let mut availability_match = false;
        for (key, generation) in &state.generations {
            if state.current.get(&key.capability) != Some(&key.revision) || generation.draining {
                continue;
            }
            let matched = generation.descriptor.matches(requirement);
            if !matched.is_match() {
                mismatch_reasons.extend(matched.mismatch_reasons().iter().cloned());
                continue;
            }
            semantic_match = true;
            if !observation_available(
                generation.observation.as_ref(),
                observed_at_unix_ms,
                self.core.config.observation_stale_after_ms,
            ) {
                continue;
            }
            availability_match = true;
            if generation.active >= generation.permit_limit
                || generation.pending_limit.is_some_and(|limit| {
                    generation.active.saturating_add(generation.pending) >= limit
                })
            {
                continue;
            }
            candidates.push((
                self.core
                    .policy
                    .priorities
                    .get(&key.capability)
                    .copied()
                    .unwrap_or(0),
                key.clone(),
                generation.descriptor.clone(),
            ));
        }
        if candidates.is_empty() {
            if !semantic_match {
                return Err(ExecutorError::ResolutionMismatch {
                    reasons: mismatch_reasons.into_iter().collect(),
                });
            }
            if !availability_match {
                return Err(ExecutorError::Unavailable(
                    "matching generations are unavailable or stale".to_owned(),
                ));
            }
            return Err(ExecutorError::CapacityUnavailable(
                "matching generations have no immediate permit".to_owned(),
            ));
        }
        candidates.sort_by(|left, right| {
            right
                .0
                .cmp(&left.0)
                .then_with(|| left.1.capability.cmp(&right.1.capability))
                .then_with(|| right.1.revision.cmp(&left.1.revision))
        });
        let (_priority, _key, descriptor) = candidates
            .into_iter()
            .next()
            .ok_or_else(|| ExecutorError::BoundaryBeforeEntry("candidate vanished".to_owned()))?;
        let snapshot =
            ResolvedCapabilitySnapshot::from_descriptor(&descriptor, requirement.operation())?;
        ResolvedCapability::new(descriptor, snapshot)
    }
}

impl Generation {
    pub(super) fn validate_project_tools(
        &self,
        binding: &milkdrift_blueprint::TaskProjectBinding,
        operation: &milkdrift_capability::OperationId,
    ) -> Result<(), ExecutorError> {
        use milkdrift_blueprint::TaskTool;
        if let milkdrift_blueprint::ProjectEnvironment::Podman {
            capability,
            operation,
            ..
        } = &binding.settings.environment
            && self.descriptor.category() == &milkdrift_capability::CapabilityCategory::Model
            && !matches!(binding.tools.as_slice(), [TaskTool::Process { capability: requirement }]
                if requirement.exact_capability().is_some_and(|id| id.as_str() == capability)
                && requirement.operation().as_str() == operation)
        {
            return Err(ExecutorError::BoundaryBeforeEntry(
                "select the exact managed Podman worker as the only model tool".into(),
            ));
        }
        if binding.tools.is_empty()
            || self.descriptor.category() != &milkdrift_capability::CapabilityCategory::Model
        {
            return Ok(());
        }
        let Some(contract) = self
            .task_authoring
            .get(operation)
            .filter(|contract| contract.supports_tools)
        else {
            return Err(ExecutorError::BoundaryBeforeEntry(
                "selected model operation does not support project tool calls".into(),
            ));
        };
        if !contract.supports_file_tools
            && binding
                .tools
                .iter()
                .any(|tool| matches!(tool, TaskTool::ReadFile | TaskTool::WriteFile))
        {
            return Err(ExecutorError::BoundaryBeforeEntry(
                "selected model operation does not support native file tools on this host".into(),
            ));
        }
        Ok(())
    }
}

fn validate_project_candidate(
    binding: &milkdrift_blueprint::TaskProjectBinding,
    descriptor: &CapabilityDescriptor,
    requirement: &CapabilityRequirement,
) -> Result<(), ExecutorError> {
    use milkdrift_blueprint::TaskProjectAccess;
    use milkdrift_capability::{CapabilityCategory, Locality};
    let refused = |message: &str| ExecutorError::BoundaryBeforeEntry(message.to_owned());
    if descriptor.locality() == Locality::Peer {
        if matches!(
            binding.settings.environment,
            milkdrift_blueprint::ProjectEnvironment::Podman { .. }
        ) || binding.access != TaskProjectAccess::None
            || !binding.tools.is_empty()
            || !binding.paths.is_empty()
        {
            return Err(refused(
                "a peer receives explicit inputs only. Select no project access or run the tools on this daemon",
            ));
        }
        if descriptor.category() == &CapabilityCategory::Process {
            if requirement.exact_capability() != Some(descriptor.identity())
                && !requirement.placement().is_some_and(|placement| {
                    placement.peers().is_some()
                        || placement
                            .localities()
                            .is_some_and(|allowed| allowed.contains(&Locality::Peer))
                })
            {
                return Err(refused(
                    "select the peer process or explicitly allow peer placement",
                ));
            }
            return Ok(());
        }
    }
    match descriptor.category() {
        CapabilityCategory::Model => Ok(()),
        CapabilityCategory::Process
            if matches!(
                binding.settings.environment,
                milkdrift_blueprint::ProjectEnvironment::Podman { .. }
            ) =>
        {
            if requirement.exact_capability() != Some(descriptor.identity()) {
                return Err(refused(
                    "select the specific Podman worker for this project",
                ));
            }
            crate::native_paths::validate_podman_project(
                binding,
                descriptor,
                requirement.operation(),
            )
            .map(drop)
        }
        CapabilityCategory::Process => crate::native_paths::validate_local_process(
            binding,
            descriptor,
            requirement.operation(),
        ),
        _ => Err(refused(
            "project tasks require a configured model or process",
        )),
    }
}

#[cfg(test)]
#[test]
fn remote_process_requires_explicit_no_project_access() -> Result<(), Box<dyn std::error::Error>> {
    use milkdrift_blueprint::{
        ProjectEnvironment, ProjectSettings, TaskProjectAccess, TaskProjectBinding,
        TaskProjectFolder,
    };
    let mut document: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../capability/tests/fixtures/descriptor-v1.json"
    ))?;
    *document
        .pointer_mut("/descriptor/category")
        .ok_or("category absent")? = serde_json::json!({"type":"process"});
    let descriptor = CapabilityDescriptorDocument::from_json(&serde_json::to_vec(&document)?)?;
    let requirement =
        CapabilityRequirement::new(milkdrift_capability::OperationId::new("model.generate")?);
    let mut binding = TaskProjectBinding {
        project_id: "project:organization".into(),
        generation: 1,
        folder: TaskProjectFolder {
            requested: "/project".into(),
            physical: "/project".into(),
            identity: "unix:1:1".into(),
        },
        settings: ProjectSettings {
            tool_assistant: None,
            environment: ProjectEnvironment::Host,
            allow_changes: false,
        },
        access: TaskProjectAccess::None,
        paths: Vec::new(),
        scopes: Vec::new(),
        tools: Vec::new(),
    };
    assert!(validate_project_candidate(&binding, descriptor.body(), &requirement).is_err());
    let descriptor = document
        .get_mut("descriptor")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or("descriptor absent")?;
    descriptor.insert("locality".into(), serde_json::json!("peer"));
    descriptor.insert("peer".into(), serde_json::json!("independent-executor"));
    let peer = CapabilityDescriptorDocument::from_json(&serde_json::to_vec(&document)?)?;
    assert!(validate_project_candidate(&binding, peer.body(), &requirement).is_err());
    let placed =
        requirement
            .clone()
            .with_placement(milkdrift_capability::PlacementRequirement::new(
                Some(BTreeSet::from([milkdrift_capability::Locality::Peer])),
                None,
            )?);
    validate_project_candidate(&binding, peer.body(), &placed)?;
    let exact = requirement.exact(peer.body().identity().clone());
    validate_project_candidate(&binding, peer.body(), &exact)?;
    binding.access = TaskProjectAccess::Read;
    assert!(validate_project_candidate(&binding, peer.body(), &exact).is_err());
    binding.access = TaskProjectAccess::Write;
    assert!(validate_project_candidate(&binding, peer.body(), &exact).is_err());
    Ok(())
}

fn shutdown_failed_registration(adapter: &dyn CapabilityAdapter) -> Result<(), HostError> {
    lifecycle_call(|| adapter.shutdown()).map_err(|error| {
        HostError::Adapter(crate::AdapterError::external_failure(format!(
            "registration failed and adapter cleanup failed; resources may remain active: {error}"
        )))
    })
}

struct RegistrationReservation {
    core: Arc<HostCore>,
    key: GenerationKey,
    active: bool,
}

impl RegistrationReservation {
    fn new(core: Arc<HostCore>, key: GenerationKey) -> Self {
        Self {
            core,
            key,
            active: true,
        }
    }

    fn complete(&mut self) {
        self.active = false;
    }
}

impl Drop for RegistrationReservation {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        if let Ok(mut state) = self.core.state.lock() {
            state.starting.remove(&self.key);
        }
    }
}
