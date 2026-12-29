//! Authorized projections of adapter-owned authoring facts and captured shared inputs.

use super::{ActorSession, Owner, PublicFailure, failure};
use milkdrift_authority::{AccessMode, AuthorityOperation};
use milkdrift_blueprint::TaskInputValue;
use milkdrift_capability::{CapabilityCategory, OperationId};
use milkdrift_capability_host::{GenerationView, TaskAuthoringContract};
use milkdrift_control_protocol::{
    ErrorCode,
    tasks::{
        FrozenInputDto, TaskCapability, TaskCapabilityAuthoringDto, TaskFilesystemRootDto,
        TaskInputSlotDto, TaskOutputPortDto, TaskSuppliedInputDto,
    },
};
use milkdrift_persistence::ArtifactStore;
use milkdrift_runtime::Steering;
use milkdrift_workspace::ArtifactId;
use std::collections::BTreeMap;

// A review requests a structured proposal. An answer-only model can still
// participate in the direction as an ordinary executor.
pub(super) fn supports_assessment(
    category: &CapabilityCategory,
    operation: &OperationId,
    authoring: &TaskAuthoringContract,
) -> bool {
    *category == CapabilityCategory::Model
        && operation.as_str() == "model.generate"
        && authoring.supports_actions
}

impl Owner {
    pub(in crate::host) fn task_authoring(
        &self,
        session: &ActorSession,
    ) -> Result<Vec<TaskCapabilityAuthoringDto>, PublicFailure> {
        Ok(Self::authoring_for(self.task_generations(session)?))
    }

    pub(super) fn task_generations(
        &self,
        session: &ActorSession,
    ) -> Result<Vec<GenerationView>, PublicFailure> {
        let mut generations = self.capability_generations(session)?;
        generations.retain(|generation| generation.current && !generation.draining);
        Ok(generations)
    }

    pub(super) fn authoring_for(
        generations: Vec<GenerationView>,
    ) -> Vec<TaskCapabilityAuthoringDto> {
        generations
            .into_iter()
            .flat_map(|generation| {
                generation
                    .task_authoring
                    .into_iter()
                    .filter_map(move |(operation, contract)| {
                        let effect = generation
                            .operation_contracts
                            .get(&operation)?
                            .side_effect();
                        Some(TaskCapabilityAuthoringDto {
                            capability: TaskCapability {
                                id: generation.capability.to_string(),
                                operation: operation.to_string(),
                            },
                            generation: generation.descriptor_revision,
                            category: super::super::read_model::snake_debug(&generation.category),
                            side_effect: super::super::read_model::snake_debug(&effect),
                            requires_allow_writes: Steering::write_requirement(effect).is_some(),
                            supports_assessment: supports_assessment(
                                &generation.category,
                                &operation,
                                &contract,
                            ),
                            label: contract.label,
                            inputs: contract
                                .inputs
                                .into_iter()
                                .map(|port| TaskInputSlotDto {
                                    name: port.name,
                                    label: port.label,
                                    required: port.required,
                                    accepts_artifacts: port.accepts_artifacts,
                                    media_type: port.media_type,
                                    max_bytes: port.max_bytes,
                                })
                                .collect(),
                            allows_additional_inputs: contract.allows_additional_inputs,
                            supports_actions: contract.supports_actions,
                            supports_tools: contract.supports_tools,
                            supports_file_tools: contract.supports_file_tools,
                            outputs: contract
                                .outputs
                                .into_iter()
                                .map(|port| TaskOutputPortDto {
                                    name: port.name,
                                    label: port.label,
                                    required: port.required,
                                    media_type: port.media_type,
                                    max_bytes: port
                                        .max_bytes
                                        .min(milkdrift_blueprint::MAX_TASK_OUTPUT_BYTES),
                                })
                                .collect(),
                            default_output: contract.default_output,
                        })
                    })
            })
            .collect()
    }

    pub(super) fn task_filesystem_roots(session: &ActorSession) -> Vec<TaskFilesystemRootDto> {
        session
            .grant
            .resources()
            .filesystem
            .iter()
            .filter_map(|scope| {
                let read = scope.access().contains(&AccessMode::Read);
                let write = scope.access().contains(&AccessMode::Write);
                (read || write).then(|| TaskFilesystemRootDto {
                    path: scope.root().into(),
                    label: scope
                        .root()
                        .rsplit('/')
                        .find(|part| !part.is_empty())
                        .unwrap_or("Filesystem root")
                        .into(),
                    read,
                    write,
                })
            })
            .collect()
    }

    pub(super) fn supplied_input_reads<'a>(
        &self,
        session: &ActorSession,
        inputs: impl Iterator<Item = (&'a String, &'a TaskInputValue)>,
        maximum_text: usize,
    ) -> Result<BTreeMap<String, TaskSuppliedInputDto>, PublicFailure> {
        let mut remaining = maximum_text;
        inputs
            .map(|(name, value)| {
                let artifact = match value {
                    TaskInputValue::TextFile {
                        source_artifact, ..
                    } => source_artifact.as_deref(),
                    TaskInputValue::Artifact { reference } => Some(reference.identity()),
                    _ => None,
                };
                if let Some(artifact) = artifact {
                    let identity = ArtifactId::new(artifact).map_err(failure)?;
                    // The workflow already owns this source reference. Classify its availability
                    // without returning the protected artifact's metadata, digest, or content.
                    if super::super::artifacts::preauthorize_artifact_identity(
                        session,
                        &identity,
                        AuthorityOperation::ReadArtifactContent,
                    )
                    .is_err()
                    {
                        return Ok((
                            name.clone(),
                            TaskSuppliedInputDto {
                                availability: "restricted".into(),
                                value: None,
                            },
                        ));
                    }
                    let metadata = self
                        .store
                        .metadata(&identity)
                        .map_err(super::super::read_model::public_persistence)?;
                    let Some(metadata) = metadata else {
                        return Ok((
                            name.clone(),
                            TaskSuppliedInputDto {
                                availability: "expired".into(),
                                value: None,
                            },
                        ));
                    };
                    if !session
                        .grant
                        .resources()
                        .artifacts
                        .sensitivities()
                        .is_some_and(|allowed| allowed.contains(&metadata.sensitivity()))
                    {
                        return Ok((
                            name.clone(),
                            TaskSuppliedInputDto {
                                availability: "restricted".into(),
                                value: None,
                            },
                        ));
                    }
                    match self.artifact_range(session, artifact, 0, 1, "task-supplied-input") {
                        Ok(_) => {}
                        Err(error) if error.code == ErrorCode::NotFound => {
                            return Ok((
                                name.clone(),
                                TaskSuppliedInputDto {
                                    availability: "expired".into(),
                                    value: None,
                                },
                            ));
                        }
                        Err(error)
                            if matches!(
                                error.code,
                                ErrorCode::Unauthorized | ErrorCode::Unauthenticated
                            ) =>
                        {
                            return Ok((
                                name.clone(),
                                TaskSuppliedInputDto {
                                    availability: "restricted".into(),
                                    value: None,
                                },
                            ));
                        }
                        Err(error) => return Err(error),
                    }
                }
                let (kind, filename, text, digest, artifact_id) = match value {
                    TaskInputValue::Text { text } => (
                        "text",
                        None,
                        Some(text.clone()),
                        Some(format!("b3_{}", blake3::hash(text.as_bytes()))),
                        None,
                    ),
                    TaskInputValue::TextFile {
                        name,
                        text,
                        digest,
                        source_artifact,
                    } => (
                        "text_file",
                        Some(name.clone()),
                        Some(text.clone()),
                        Some(digest.clone()),
                        source_artifact.clone(),
                    ),
                    TaskInputValue::Json { value } => {
                        let text = serde_json::to_string(value).map_err(failure)?;
                        let digest = format!("b3_{}", blake3::hash(text.as_bytes()));
                        ("json", None, Some(text), Some(digest), None)
                    }
                    TaskInputValue::Artifact { reference } => (
                        "artifact",
                        None,
                        None,
                        Some(reference.digest().into()),
                        Some(reference.identity().into()),
                    ),
                    TaskInputValue::Absent => ("absent", None, None, None, None),
                };
                let mut text_truncated = false;
                let text = text.map(|text| {
                    let bounded =
                        milkdrift_contracts::truncate_utf8(&text, remaining.min(16_384)).to_owned();
                    text_truncated = bounded.len() != text.len();
                    remaining = remaining.saturating_sub(bounded.len());
                    bounded
                });
                Ok((
                    name.clone(),
                    TaskSuppliedInputDto {
                        availability: "available".into(),
                        value: Some(FrozenInputDto {
                            restricted: false,
                            kind: kind.into(),
                            name: filename,
                            text,
                            text_truncated,
                            digest,
                            artifact_id,
                        }),
                    },
                ))
            })
            .collect()
    }
}
