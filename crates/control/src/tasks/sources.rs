//! Selecting historical outputs uses stored publication metadata and the current editor's scope.

use super::TaskControlService;
use crate::{ActorAuthorityContext, ControlError};
use milkdrift_authority::{
    AuthorityBudget, AuthorityExecutionProvenance, AuthorityOperation, AuthorityRequest,
    BoundaryTimeMillis, DecisionId, RequestedResourceFacts,
};
use milkdrift_blueprint::{
    MAX_CORRECTION_REDIRECTS, MAX_TASK_BATCH_ACTIONS, MAX_TASK_INPUTS, TaskBatch, TaskChange,
    TaskDefinition, TaskId, TaskInputBinding, TaskInputValue, WorkflowId,
};
use milkdrift_capability::ArtifactReference;
use milkdrift_persistence::ArtifactReadRequest;
use milkdrift_runtime::{TaskRecord, TaskSelection};
use milkdrift_workspace::{ArtifactId, RunId};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct SourceSelection<'a> {
    outputs: BTreeSet<&'a str>,
    redirected_inputs: BTreeSet<&'a str>,
    correction: bool,
    outcome: bool,
}

/// A connection can point at a declared future output. An assessment
/// must also have read permission for every available publication it uses.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SourceUse {
    Connection,
    Assessment,
}

// Keep only the names and publication references needed by this batch. The output
// name for a correction may come from a consumer read later in the same selection.
struct SourceFacts {
    declared: BTreeSet<String>,
    published: BTreeMap<String, ArtifactReference>,
    redirected: BTreeMap<String, String>,
}

impl SourceSelection<'_> {
    fn select(&self, task: &TaskRecord) -> SourceFacts {
        let wanted = |name: &str| self.correction || self.outputs.contains(name);
        SourceFacts {
            declared: task
                .definition
                .outputs
                .keys()
                .filter(|name| wanted(name))
                .cloned()
                .collect(),
            published: task
                .effective_result()
                .into_iter()
                .flat_map(|result| &result.outputs)
                .filter(|(name, _)| wanted(name))
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect(),
            redirected: self
                .redirected_inputs
                .iter()
                .filter_map(|&input| {
                    output_name(&task.definition, input)
                        .map(|name| (input.to_owned(), name.to_owned()))
                })
                .collect(),
        }
    }
}

fn output_name<'a>(definition: &'a TaskDefinition, input: &str) -> Option<&'a str> {
    match definition.inputs.get(input)? {
        TaskInputBinding::TaskOutput { output, .. } => Some(output),
        _ => None,
    }
}

fn selections(
    batch: &TaskBatch,
    purpose: SourceUse,
) -> Result<BTreeMap<&TaskId, SourceSelection<'_>>, ControlError> {
    if batch.changes.len() > MAX_TASK_BATCH_ACTIONS {
        return Err(invalid("task batch exceeds its change limit"));
    }
    let mut selected = BTreeMap::<_, SourceSelection<'_>>::new();
    for change in &batch.changes {
        match change {
            TaskChange::Add { definition, .. } | TaskChange::Revise { definition, .. } => {
                if definition.inputs.len() > MAX_TASK_INPUTS {
                    return Err(invalid("task exceeds its input limit"));
                }
                for binding in definition.inputs.values() {
                    match binding {
                        TaskInputBinding::TaskOutput { task, output, .. } => {
                            selected.entry(task).or_default().outputs.insert(output);
                        }
                        TaskInputBinding::SettledOutcome { task }
                            if purpose == SourceUse::Assessment =>
                        {
                            selected.entry(task).or_default().outcome = true;
                        }
                        _ => {}
                    }
                }
            }
            TaskChange::AdoptCorrection {
                task,
                correction,
                redirects,
            } if !redirects.is_empty() => {
                if redirects.len() > MAX_CORRECTION_REDIRECTS {
                    return Err(invalid("correction exceeds its redirect limit"));
                }
                selected.entry(task).or_default().correction = true;
                selected.entry(correction).or_default().correction = true;
                for redirect in redirects {
                    selected
                        .entry(&redirect.consumer)
                        .or_default()
                        .redirected_inputs
                        .insert(&redirect.input);
                }
            }
            _ => {}
        }
    }
    // Runtime checks alias collisions and the prospective graph atomically.
    for change in &batch.changes {
        if let TaskChange::Add { alias, .. } = change {
            selected.remove(alias);
        }
    }
    Ok(selected)
}

fn add_correction_outputs<'a>(
    batch: &'a TaskBatch,
    facts: &'a BTreeMap<&'a TaskId, SourceFacts>,
    sources: &mut BTreeSet<(&'a TaskId, &'a str)>,
) {
    let mut revised = BTreeMap::new();
    for change in &batch.changes {
        match change {
            TaskChange::Revise {
                task, definition, ..
            } => {
                revised.insert(task, definition);
            }
            TaskChange::AdoptCorrection {
                task,
                correction,
                redirects,
            } => {
                for redirect in redirects {
                    // Adoption sees any earlier revision in this same atomic batch.
                    let output = match revised.get(&redirect.consumer) {
                        Some(definition) => output_name(definition, &redirect.input),
                        None => facts
                            .get(&redirect.consumer)
                            .and_then(|consumer| consumer.redirected.get(&redirect.input))
                            .map(String::as_str),
                    };
                    if let Some(output) = output
                        && facts
                            .get(task)
                            .is_some_and(|source| !source.declared.contains(output))
                    {
                        sources.insert((task, output));
                        sources.insert((correction, output));
                    }
                }
            }
            _ => {}
        }
    }
}

impl TaskControlService {
    pub(super) fn authorize_sources(
        &self,
        context: &ActorAuthorityContext,
        workflow: &WorkflowId,
        generation: u64,
        batch: &TaskBatch,
        purpose: SourceUse,
    ) -> Result<(), ControlError> {
        let mut facts = BTreeMap::new();
        let mut sources = BTreeSet::new();
        let selected = selections(batch, purpose)?;
        if purpose == SourceUse::Assessment {
            for change in &batch.changes {
                if let TaskChange::Add {
                    alias: task,
                    definition,
                }
                | TaskChange::Revise {
                    task, definition, ..
                } = change
                {
                    for (name, binding) in &definition.inputs {
                        if let TaskInputBinding::Inline {
                            value: TaskInputValue::Artifact { reference },
                        } = binding
                        {
                            self.authorize_published_output(
                                context, workflow, task, name, reference,
                            )?;
                        }
                    }
                }
            }
        }
        for (id, selection) in selected {
            let rows = self
                .runtime
                .task_rows(workflow, Some(generation), TaskSelection::One(id))?
                .ok_or_else(|| invalid("source workflow is unavailable"))?;
            if let Some(task) = rows.tasks.get(id) {
                if selection.outcome {
                    self.authorize_outcome(context, workflow, task)?;
                }
                for &output in &selection.outputs {
                    if !task.definition.outputs.contains_key(output)
                        || purpose == SourceUse::Assessment
                            && task
                                .effective_result()
                                .is_some_and(|result| result.outputs.contains_key(output))
                    {
                        sources.insert((id, output));
                    }
                }
                facts.insert(id, selection.select(task));
            }
        }
        add_correction_outputs(batch, &facts, &mut sources);
        for (task, output) in sources {
            let Some(producer) = facts.get(task) else {
                // New aliases and absent producers are decided atomically by runtime validation.
                continue;
            };
            // Denied scope is resolved before looking for publication metadata or revealing it.
            self.authorize(
                context,
                workflow,
                AuthorityOperation::InspectRun,
                "connect-output",
            )?;
            let reference = producer
                .published
                .get(output)
                .ok_or_else(|| invalid("selected output is unavailable"))?;
            self.authorize_published_output(context, workflow, task, output, reference)?;
        }
        Ok(())
    }

    fn authorize_outcome(
        &self,
        context: &ActorAuthorityContext,
        workflow: &WorkflowId,
        task: &TaskRecord,
    ) -> Result<(), ControlError> {
        if let Some(result) = task.effective_result() {
            for (output, reference) in &result.outputs {
                self.authorize_published_output(context, workflow, &task.id, output, reference)?;
            }
            // The settled JSON includes the terminal as well as the named
            // output events. Neither can disclose an unchecked publication.
            for (index, reference) in result.terminal.outputs().iter().enumerate() {
                if !result.outputs.values().any(|named| named == reference) {
                    self.authorize_published_output(
                        context,
                        workflow,
                        &task.id,
                        &format!("terminal_{index}"),
                        reference,
                    )?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn authorize_review_inputs(
        &self,
        context: &ActorAuthorityContext,
        record: &milkdrift_runtime::ModelResponseSource,
    ) -> Result<(), ControlError> {
        let start = record
            .task
            .frozen
            .as_ref()
            .ok_or_else(|| invalid("missing review start"))?;
        // Check the actual frozen inputs, including optional and supplied
        // artifacts. Settled outcomes include references inside their JSON.
        let mut outcomes = BTreeSet::new();
        for (name, value) in &start.inputs {
            if let TaskInputValue::Artifact { reference } = value {
                self.authorize_published_output(
                    context,
                    &record.id,
                    &record.task.id,
                    name,
                    reference,
                )?;
            }
            if let Some(TaskInputBinding::SettledOutcome { task }) =
                start.definition.inputs.get(name)
            {
                outcomes.insert(task);
            }
        }
        for id in outcomes {
            let rows = self
                .runtime
                .task_rows(&record.id, Some(record.generation), TaskSelection::One(id))?
                .ok_or_else(|| invalid("review workflow unavailable"))?;
            let task = rows
                .tasks
                .get(id)
                .filter(|task| task.state.is_settled())
                .ok_or_else(|| invalid("review outcome unavailable"))?;
            self.authorize_outcome(context, &record.id, task)?;
        }
        Ok(())
    }

    pub(super) fn authorize_published_output(
        &self,
        context: &ActorAuthorityContext,
        workflow: &WorkflowId,
        task: &TaskId,
        output: &str,
        reference: &ArtifactReference,
    ) -> Result<ArtifactReadRequest, ControlError> {
        let artifact = ArtifactId::new(reference.identity())
            .map_err(|_| invalid("selected output is unavailable"))?;
        let metadata = self.artifacts.metadata(&artifact)?.ok_or_else(|| {
            ControlError::AuthorizationDenied {
                reasons: vec![milkdrift_authority::DecisionReasonCode::ArtifactScopeMismatch],
                decision_digest: None,
            }
        })?;
        let mut resources = RequestedResourceFacts::empty();
        resources.workflow = Some(workflow.clone());
        resources.run =
            Some(RunId::new(workflow.as_str()).map_err(|error| invalid(error.to_string()))?);
        resources.artifact = Some(artifact);
        resources.artifact_sensitivity = Some(metadata.sensitivity());
        let claim = context.authority();
        let mut content = None;
        for operation in [
            AuthorityOperation::ReadArtifactMetadata,
            AuthorityOperation::ReadArtifactContent,
        ] {
            let identity =
                serde_json::to_vec(&(context.actor(), workflow, task, output, operation))?;
            let request = AuthorityRequest {
                decision: DecisionId::new(format!("task_source_{}", blake3::hash(&identity)))?,
                actor: context.actor().clone(),
                grant: claim.grant().clone(),
                grant_revision: claim.grant_revision(),
                grant_digest: claim.grant_digest().clone(),
                revocation_generation: claim.revocation_generation(),
                operation,
                resources: resources.clone(),
                budget: AuthorityBudget {
                    artifact_bytes: Some(metadata.reference().size_bytes()),
                    ..AuthorityBudget::default()
                },
                evaluated_at: BoundaryTimeMillis::new(self.clock.now()?.get()),
                provenance: AuthorityExecutionProvenance::default(),
            };
            let decision = self.authority.evaluate(&request)?;
            if !decision.is_allowed() {
                return Err(ControlError::AuthorizationDenied {
                    reasons: decision.reason_codes().to_vec(),
                    decision_digest: Some(decision.digest().to_owned()),
                });
            }
            if operation == AuthorityOperation::ReadArtifactContent {
                content = Some(milkdrift_persistence::ArtifactReadAuthority::Authorized {
                    actor: context.actor().clone(),
                    evidence: milkdrift_persistence::EvidenceId::new(format!(
                        "task-read-{}",
                        decision.digest()
                    ))?,
                });
            }
        }
        let stored = metadata.reference();
        if stored.artifact().as_str() != reference.identity()
            || stored.digest().to_hex() != reference.digest()
            || Some(stored.media_type().as_str()) != reference.media_type()
            || Some(stored.size_bytes()) != reference.size_bytes()
        {
            return Err(invalid(
                "selected output differs from its retained publication",
            ));
        }
        Ok(ArtifactReadRequest::new(
            stored.clone(),
            0,
            262_144,
            content.ok_or_else(|| invalid("content approval absent"))?,
        )?)
    }

    // The caller must bound the intended read before the first chunk and
    // can use the bytes only after the final digest check succeeds.
    pub(super) fn read_publication(
        &self,
        mut read: ArtifactReadRequest,
        mut collect: impl FnMut(&[u8]),
    ) -> Result<(), ControlError> {
        let mut hash = blake3::Hasher::new();
        loop {
            let chunk = self.artifacts.read_chunk(&read)?;
            let offset = read
                .offset()
                .checked_add(
                    u64::try_from(chunk.bytes.len()).map_err(|_| invalid("evidence too large"))?,
                )
                .filter(|&offset| offset <= read.reference().size_bytes())
                .ok_or_else(|| invalid("evidence overflow"))?;
            hash.update(&chunk.bytes);
            collect(&chunk.bytes);
            if chunk.end_of_artifact {
                if offset != read.reference().size_bytes()
                    || hash.finalize().as_bytes() != read.reference().digest().as_bytes()
                {
                    return Err(invalid(
                        "publication no longer matches the reviewed evidence",
                    ));
                }
                return Ok(());
            }
            if chunk.bytes.is_empty() {
                return Err(invalid("evidence read made no progress"));
            }
            read = ArtifactReadRequest::new(
                read.reference().clone(),
                offset,
                read.maximum_bytes(),
                read.authority().clone(),
            )?;
        }
    }
}

fn invalid(message: impl Into<String>) -> ControlError {
    ControlError::InvalidContract(message.into())
}

#[cfg(test)]
mod tests {
    use super::{SourceFacts, SourceUse, add_correction_outputs, selections};
    use milkdrift_blueprint::{TaskBatch, TaskId};
    use milkdrift_capability::{CapabilityRequirement, OperationId};
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn repeated_references_share_a_read_and_redirects_use_the_revised_output()
    -> Result<(), Box<dyn std::error::Error>> {
        let capability = CapabilityRequirement::new(OperationId::new("model.generate")?);
        let batch: TaskBatch = serde_json::from_value(serde_json::json!({
            "expected_generation": 7,
            "changes": [
                {"kind":"revise", "task":"consumer", "expected_version":1, "definition":{
                    "title":"Inspect", "instructions":"Inspect the updated report",
                    "capability":capability, "dependencies":["original", "future"],
                    "inputs":{
                        "brief":{"kind":"task_output","task":"original","output":"updated"},
                        "copy":{"kind":"task_output","task":"original","output":"updated"},
                        "extra":{"kind":"task_output","task":"future","output":"extra"}
                    }
                }},
                {"kind":"adopt_correction","task":"original","correction":"correction",
                 "redirects":[{"consumer":"consumer","expected_version":2,"input":"brief"}]},
                {"kind":"add","alias":"future","definition":{
                    "title":"More", "instructions":"Prepare more evidence",
                    "capability":capability, "outputs":{"extra":{"max_bytes":512}}
                }}
            ]
        }))?;
        let original = TaskId::new("original")?;
        let correction = TaskId::new("correction")?;
        let selected = selections(&batch, SourceUse::Connection)?;
        assert_eq!(selected.len(), 3);
        assert!(!selected.contains_key(&TaskId::new("future")?));
        let producer = selected.get(&original).ok_or("missing producer")?;
        assert_eq!(producer.outputs, BTreeSet::from(["updated"]));
        assert!(producer.correction);
        let facts = BTreeMap::from([(
            &original,
            SourceFacts {
                declared: BTreeSet::from(["old".to_owned()]),
                published: BTreeMap::new(),
                redirected: BTreeMap::new(),
            },
        )]);
        let mut sources = BTreeSet::new();
        add_correction_outputs(&batch, &facts, &mut sources);
        assert_eq!(
            sources,
            BTreeSet::from([(&original, "updated"), (&correction, "updated")])
        );
        Ok(())
    }
}
