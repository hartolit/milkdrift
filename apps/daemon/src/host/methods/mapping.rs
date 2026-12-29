//! Keep task conversion shared with ordinary authoring. Structural fields with identical
//! wire and domain names still pass through their checked ID and enum readers.
use super::{ActorSession, AuthorityOperation, Owner, PublicFailure, read_model};
use crate::host::tasks::mapping::definition;
use milkdrift_blueprint::{NewTask, TaskChange, TaskId, WorkflowId, method::MethodTemplate};
use milkdrift_control::MethodPreview;
use milkdrift_control_protocol::{
    methods::{
        MethodDto, MethodOriginDto, MethodPreviewDto, MethodSelectionDto, MethodSummaryDto,
        MethodTemplateDto,
    },
    tasks::{InputBinding, InputValue, NewTaskDto},
};
use milkdrift_persistence::method::{MethodRecord, MethodStore, MethodUse};
use std::collections::BTreeMap;

pub(super) fn convert<T: serde::de::DeserializeOwned>(
    value: impl serde::Serialize,
) -> Result<T, PublicFailure> {
    serde_json::to_value(value)
        .and_then(serde_json::from_value)
        .map_err(|e| read_model::invalid(&e.to_string()))
}
pub(super) fn summary(session: &ActorSession, r: &MethodRecord) -> MethodSummaryDto {
    MethodSummaryDto {
        id: r.id.clone(),
        name: r.template.name.clone(),
        generation: r.generation,
        can_edit: r.owner == session.actor
            && session
                .grant
                .operations()
                .contains(&AuthorityOperation::EditMethod),
    }
}
fn public_task(
    alias: &TaskId,
    task: &milkdrift_blueprint::TaskDefinition,
    generations: &BTreeMap<TaskId, u64>,
) -> Result<NewTaskDto, PublicFailure> {
    let mut definition = definition(task)?;
    definition.authoring_generation =
        Some(*generations.get(alias).ok_or_else(read_model::internal)?);
    Ok(NewTaskDto {
        alias: alias.to_string(),
        definition,
    })
}
pub(super) fn source(session: &ActorSession, r: &MethodRecord) -> Result<MethodDto, PublicFailure> {
    let src = &r.template;
    Ok(MethodDto {
        id: r.id.clone(),
        owner: r.owner.to_string(),
        generation: r.generation,
        can_edit: summary(session, r).can_edit,
        template: MethodTemplateDto {
            name: src.name.clone(),
            parameters: convert(&src.parameters)?,
            instructions: src.instructions.clone(),
            apply_instructions: convert(&src.apply_instructions)?,
            calls: convert(&src.calls)?,
            exports: convert(&src.exports)?,
            tasks: src
                .tasks
                .iter()
                .map(|t| public_task(&t.alias, &t.definition, &r.generations))
                .collect::<Result<_, _>>()?,
        },
    })
}
pub(super) fn selection(
    session: &ActorSession,
    dto: MethodSelectionDto,
    id: String,
    version: u64,
) -> Result<MethodUse, PublicFailure> {
    if dto.bindings.values().any(|binding| {
        !matches!(
            binding,
            InputBinding::Supplied {
                optional: false,
                ..
            } | InputBinding::Inline {
                value: InputValue::Text { .. }
            }
        )
    }) {
        return Err(read_model::invalid(
            "Bind each parameter to text or a required workflow input.",
        ));
    }
    Ok(MethodUse {
        id,
        version,
        actor: session.actor.clone(),
        grant_digest: session
            .context
            .authority()
            .grant_digest()
            .as_str()
            .to_owned(),
        workflow: WorkflowId::new(dto.workflow_id)
            .map_err(|e| read_model::invalid(&e.to_string()))?,
        method_id: dto.method_id,
        purpose: dto.purpose,
        automatic: dto.automatic,
        reviewer: dto.reviewer,
        bindings: convert(dto.bindings)?,
        prerequisites: convert(dto.prerequisites)?,
        direction: 0,
        interface: String::new(),
        envelope: String::new(),
    })
}
pub(super) fn preview(
    session: &ActorSession,
    resolved: &MethodPreview,
) -> Result<MethodPreviewDto, PublicFailure> {
    let a = &resolved.activation;
    Ok(MethodPreviewDto {
        interface: a.selection.interface.clone(),
        envelope: a.selection.envelope.clone(),
        blocked: resolved.blocked.clone(),
        exports: convert(&a.exports)?,
        sources: a.sources.values().map(|r| summary(session, r)).collect(),
        tasks: resolved
            .batch
            .changes
            .iter()
            .map(|c| match c {
                TaskChange::Add { alias, definition } => {
                    public_task(alias, definition, &resolved.generations)
                }
                _ => Err(read_model::internal()),
            })
            .collect::<Result<_, _>>()?,
    })
}
impl Owner {
    pub(super) fn method_record(
        &self,
        session: &ActorSession,
        id: String,
        generation: u64,
        dto: MethodTemplateDto,
    ) -> Result<MethodRecord, PublicFailure> {
        let mut generations = BTreeMap::new();
        let mut tasks = Vec::new();
        let contracts = self.task_authoring(session)?;
        for task in dto.tasks {
            let alias = TaskId::new(task.alias).map_err(|e| read_model::invalid(&e.to_string()))?;
            let d = task.definition;
            let contract = contracts
                .iter()
                .find(|c| {
                    c.capability == d.capability && Some(c.generation) == d.authoring_generation
                })
                .ok_or_else(|| {
                    read_model::conflict("Choose a current executor generation for each task.")
                })?;
            if d.outputs.iter().any(|(name, output)| {
                !contract.outputs.iter().any(|p| {
                    &p.name == name
                        && output.max_bytes <= p.max_bytes
                        && output
                            .media_type
                            .as_ref()
                            .is_none_or(|v| Some(v) == p.media_type.as_ref())
                })
            }) || contract
                .inputs
                .iter()
                .any(|p| p.required && !d.inputs.contains_key(&p.name))
                || d.inputs.iter().any(|(name, binding)| {
                    match contract.inputs.iter().find(|p| &p.name == name) {
                        Some(slot) => {
                            !slot.accepts_artifacts
                                && matches!(binding, InputBinding::TaskOutput { .. })
                        }
                        None => !contract.allows_additional_inputs,
                    }
                })
            {
                return Err(read_model::invalid(&format!(
                    "Review the input and result ports on {alias}."
                )));
            }
            generations.insert(alias.clone(), contract.generation);
            tasks.push(NewTask {
                alias,
                definition: self.task_definition(session, d)?,
            });
        }
        let template = MethodTemplate {
            name: dto.name,
            parameters: convert(dto.parameters)?,
            tasks,
            instructions: dto.instructions,
            apply_instructions: convert(dto.apply_instructions)?,
            calls: convert(dto.calls)?,
            exports: convert(dto.exports)?,
        };
        Ok(MethodRecord {
            id,
            owner: session.actor.clone(),
            generation,
            template,
            generations,
        })
    }
    pub(in crate::host) fn method_origin(
        &self,
        session: &ActorSession,
        workflow: &WorkflowId,
        task: &milkdrift_runtime::TaskRecord,
    ) -> Result<Option<MethodOriginDto>, PublicFailure> {
        let Some(origin) = self
            .store
            .method_origin(workflow, &task.id)
            .map_err(read_model::public_persistence)?
        else {
            return Ok(None);
        };
        let alias = origin
            .aliases
            .iter()
            .find(|(_, id)| **id == task.id)
            .ok_or_else(read_model::internal)?
            .0
            .to_string();
        Ok(Some(MethodOriginDto {
            alias,
            use_id: origin.selection.id,
            purpose: origin.selection.purpose,
            local_changes: !task.previous_definitions.is_empty(),
            sources: origin
                .sources
                .values()
                .map(|r| summary(session, r))
                .collect(),
            aliases: convert(origin.aliases)?,
            exports: convert(origin.exports)?,
        }))
    }
}
