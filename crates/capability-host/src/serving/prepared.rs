//! Preparation shared by serving acceptance and the runtime executor bridge.

use milkdrift_capability::{
    IdempotencyKey, InvocationEvent, InvocationId, InvocationRequest, InvocationValueReference,
};
use milkdrift_model::{MODEL_TASK_INPUT_NAME, MODEL_TASK_SCHEMA_ID, ModelTaskRequestDocument};
use milkdrift_peer_protocol::{ServingAuthorization, ServingInvocationRequest};
use milkdrift_persistence::{
    ArtifactReadAuthority, EvidenceId, PeerExecutionPhase, PeerExecutionRecord,
};
use milkdrift_runtime::ExecutorError;

use super::{PeerService, ServingError, map_execution_persistence};
use crate::registry::PreparedHostInvocation;
use crate::{AdapterError, AdapterExecutionContext, AdapterReporter, CapabilityHost};

pub(super) struct InputRefusal {
    pub(super) code: &'static str,
    pub(super) detail: &'static str,
}

impl PeerService {
    // Match the exact input contract. Other operations on the same descriptor,
    // such as candidate evaluation, may consume a different shape.
    pub(super) fn check_serving_input(
        &self,
        request: &ServingInvocationRequest,
        decision: &milkdrift_authority::AuthorityDecisionSnapshot,
    ) -> Result<Option<InputRefusal>, ServingError> {
        let schema = request.selection.operation_contract().input();
        match (schema.id().as_str(), request.selection.operation().as_str()) {
            (MODEL_TASK_SCHEMA_ID, milkdrift_model::MODEL_GENERATE_OPERATION) => {
                let valid = self.input_matches(
                    request,
                    decision,
                    MODEL_TASK_INPUT_NAME,
                    crate::model_loop::limits(),
                    |bytes| {
                        ModelTaskRequestDocument::from_json(bytes)
                            .is_ok_and(|document| document.schema_version() == schema.version())
                    },
                )?;
                Ok((!valid).then_some(InputRefusal {
                    code: "invalid_model_input",
                    detail: "Supply a fresh model task with text or image parts. Use named inputs for captured text and prior answers",
                }))
            }
            (crate::managed::MANAGED_COMMAND_SCHEMA_ID, "resource.manage") => {
                let valid = self.input_matches(
                    request,
                    decision,
                    "request",
                    crate::managed::managed_command_limits(),
                    |bytes| {
                        milkdrift_contracts::parse_json_without_duplicates(bytes)
                            .is_ok_and(|value| crate::managed::parse_managed_request(value).is_ok())
                    },
                )?;
                Ok((!valid).then_some(InputRefusal {
                    code: "invalid_managed_input",
                    detail: "Supply a supported resource management request",
                }))
            }
            _ => Ok(None),
        }
    }

    // Both callers have authorized the selection and any local input reads. A peer can
    // stage its artifacts only after acceptance, so the adapter still checks every
    // document at preparation, before committing entry.
    fn input_matches(
        &self,
        request: &ServingInvocationRequest,
        decision: &milkdrift_authority::AuthorityDecisionSnapshot,
        name: &str,
        limits: crate::MaterializationLimits,
        validate: impl FnOnce(&[u8]) -> bool,
    ) -> Result<bool, ServingError> {
        let Some(input) = request
            .request
            .inputs()
            .iter()
            .find(|input| input.name() == name)
        else {
            return Ok(false);
        };
        let bytes = match input.value() {
            InvocationValueReference::Inline { value } => serde_json::to_vec(value.value())
                .map_err(|_| ServingError::Protocol("invocation input cannot be encoded".into()))?,
            InvocationValueReference::Artifact { reference } => {
                let Ok(reference) = crate::materialization::durable_artifact_reference(reference)
                else {
                    return Ok(false);
                };
                if reference.size_bytes() > limits.max_file_bytes {
                    return Ok(false);
                }
                let ServingAuthorization::Client(client) = &request.authorization else {
                    return Ok(true);
                };
                let authority = ArtifactReadAuthority::Authorized {
                    actor: client.actor.clone(),
                    evidence: EvidenceId::new(decision.request().decision.as_str())
                        .map_err(map_execution_persistence)?,
                };
                crate::materialization::read_verified_artifact(
                    &reference,
                    &authority,
                    limits.max_file_bytes,
                    limits.chunk_bytes,
                    |range| self.artifacts.read_input_chunk(range),
                )
                .map_err(|_| {
                    ServingError::Persistence("invocation input could not be verified".into())
                })?
            }
        };
        Ok(validate(&bytes))
    }
}

/// Holds an exact generation while its serving owner commits the final entry decision.
/// Dropping it before entry releases the permit and all prepared data without an effect.
pub(crate) struct PreparedServingExecution {
    host: CapabilityHost,
    native_owner: Option<String>,
    accepted: PeerExecutionRecord,
    context: AdapterExecutionContext,
    prepared: PreparedHostInvocation,
}

impl CapabilityHost {
    /// Prepares a claimed operation without crossing its external boundary.
    /// The caller must recheck current authorization and commit entry after this returns.
    pub(crate) fn prepare_serving_execution(
        &self,
        accepted: &PeerExecutionRecord,
        context: AdapterExecutionContext,
    ) -> Result<PreparedServingExecution, ExecutorError> {
        if !matches!(accepted.phase, PeerExecutionPhase::DispatchClaimed { .. }) {
            return Err(ExecutorError::InvalidDispatch(
                "serving preparation requires an exact pre-entry claim".to_owned(),
            ));
        }
        let context = context.with_serving_preparation(accepted);
        let request = serving_request(accepted)?;
        let paths = self.declared_native_paths(&accepted.request.selection, &request, &context)?;
        let native_owner = self.claim_serving_paths(accepted, &paths)?;
        let prepared =
            self.prepare_invocation(&accepted.request.selection, &request, Some(&context))?;
        let input_bytes = accepted
            .request
            .input_artifact_bytes()
            .map_err(|error| ExecutorError::InvalidDispatch(error.to_string()))?;
        if !accepted
            .request
            .limits
            .permits_prepared(prepared.envelope(), input_bytes)
        {
            return Err(ExecutorError::InvalidDispatch(
                "prepared resources are unknown or exceed the accepted serving allowance"
                    .to_owned(),
            ));
        }
        Ok(PreparedServingExecution {
            host: self.clone(),
            native_owner,
            accepted: accepted.clone(),
            context,
            prepared,
        })
    }
}

impl PreparedServingExecution {
    /// Consumes prepared bytes only for the exact claim's committed entry record.
    pub(crate) fn enter(
        self,
        entered: &PeerExecutionRecord,
        reporter: &dyn AdapterReporter,
    ) -> Result<(), ExecutorError> {
        if entered.caller != self.accepted.caller
            || entered.execution != self.accepted.execution
            || entered.request != self.accepted.request
            || entered.phase.claim() != self.accepted.phase.claim()
            || !matches!(entered.phase, PeerExecutionPhase::Entered { .. })
        {
            return Err(ExecutorError::InvalidDispatch(
                "serving entry does not match its prepared acceptance and claim".to_owned(),
            ));
        }
        let context = self
            .context
            .with_serving_execution(entered)
            .map_err(|error| ExecutorError::InvalidDispatch(error.to_string()))?;
        let bridge = ServingReporter {
            local: serving_invocation(entered)?,
            original: entered.request.request.invocation(),
            reporter,
        };
        if let Some(owner) = &self.native_owner {
            self.host.revalidate_native_owner(owner)?;
        }
        self.prepared.enter(Some(&context), &bridge)
    }
}

/// Caller-controlled invocation names never enter the local registry or adapter namespace.
/// The persisted acceptance remains unchanged; the same acceptance recreates this identity.
pub(crate) fn serving_invocation(
    record: &PeerExecutionRecord,
) -> Result<InvocationId, ExecutorError> {
    record
        .managed_invocation()
        .map_err(|error| ExecutorError::InvalidDispatch(error.to_string()))
}

fn serving_request(record: &PeerExecutionRecord) -> Result<InvocationRequest, ExecutorError> {
    let original = &record.request.request;
    let identity = serving_invocation(record)?;
    let key = original
        .idempotency_key()
        .map(|_| IdempotencyKey::new(identity.as_str()))
        .transpose()
        .map_err(|error| ExecutorError::InvalidDispatch(error.to_string()))?;
    let request = InvocationRequest::new(
        identity,
        original.capability().clone(),
        original.operation().clone(),
        original.provider_profile().cloned(),
        key,
        original.inputs().to_vec(),
        original.extensions().clone(),
    )
    .map_err(|error| ExecutorError::InvalidDispatch(error.to_string()))?;
    Ok(request)
}

struct ServingReporter<'a> {
    local: InvocationId,
    original: &'a InvocationId,
    reporter: &'a dyn AdapterReporter,
}

impl AdapterReporter for ServingReporter<'_> {
    fn invocation(&self, event: InvocationEvent) -> Result<(), AdapterError> {
        if event.invocation() != &self.local {
            return Err(AdapterError::external_failure(
                "adapter reported another serving invocation",
            ));
        }
        let event = InvocationEvent::new(
            self.original.clone(),
            event.sequence(),
            event.kind().clone(),
        )
        .map_err(|error| AdapterError::external_failure(error.to_string()))?;
        self.reporter.invocation(event)
    }

    fn heartbeat(&self) -> Result<(), AdapterError> {
        self.reporter.heartbeat()
    }
}
