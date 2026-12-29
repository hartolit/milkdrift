//! A use retains the consumer's reviewed choices. Resolve source text only from the
//! current, guarded catalog. Task admission owns the final budget and graph checks.
use super::{TaskControlService, sources::SourceUse};
use crate::{ActorAuthorityContext, ControlError};
use milkdrift_authority::AuthorityOperation;
use milkdrift_blueprint::{
    DependencyPredicate, TaskBatch, TaskChange, TaskId, TaskInputBinding, TaskInputValue,
    method::{ParameterKind, expand},
};
use milkdrift_persistence::{
    WorkflowCommandReceipt,
    method::{MAX_REVIEW_METHODS, MethodActivation, MethodCatalog, MethodUse},
};
use milkdrift_runtime::{TaskSelection, TaskState, TaskWindow};
use std::collections::BTreeMap;

/// A current resolution, never confirmation that any task has been admitted.
pub struct MethodPreview {
    /// Source versions, reviewed interface and effects before task IDs are allocated.
    pub activation: MethodActivation,
    /// Ordinary tasks with effective project choices.
    pub batch: TaskBatch,
    /// Executor generation for each qualified alias.
    pub generations: BTreeMap<TaskId, u64>,
    /// Current unmet prerequisite, if any.
    pub blocked: Option<String>,
}

fn invalid(message: impl ToString) -> ControlError {
    ControlError::InvalidContract(message.to_string())
}

impl TaskControlService {
    /// Resolve a candidate use under the consumer's own current authority.
    /// # Errors
    /// Refuses unreviewable choices, inaccessible resources or invalid source graphs.
    pub fn preview_method(
        &self,
        context: &ActorAuthorityContext,
        catalog: &MethodCatalog,
        selection: MethodUse,
    ) -> Result<MethodPreview, ControlError> {
        self.resolve_method(context, catalog, selection, true)
    }

    fn resolve_method(
        &self,
        context: &ActorAuthorityContext,
        catalog: &MethodCatalog,
        mut selection: MethodUse,
        allow_waiting: bool,
    ) -> Result<MethodPreview, ControlError> {
        let id = &selection.workflow;
        for operation in [
            AuthorityOperation::InspectRun,
            AuthorityOperation::Apply,
            AuthorityOperation::UseMethod,
        ] {
            self.authorize(context, id, operation, &selection.id)?;
        }
        if context.actor() != &selection.actor
            || context.authority().grant_digest().as_str() != selection.grant_digest
        {
            return Err(invalid(
                "The original consumer grant has changed. Review and replace this use.",
            ));
        }
        if selection.purpose.trim().is_empty()
            || selection.purpose.len() > 512
            || selection.prerequisites.len() > 32
        {
            return Err(invalid(
                "Describe the purpose in 1–512 bytes and select up to 32 prerequisites.",
            ));
        }
        let window = self
            .runtime
            .task_window(
                id,
                TaskSelection::Page {
                    after: None,
                    limit: 1,
                },
            )?
            .ok_or_else(|| invalid("Workflow unavailable"))?;
        let generation = window.header.generation;
        selection.direction = window.steering.as_ref().map_or(0, |s| s.version);
        if let Some(reviewer) = &selection.reviewer {
            self.authorize(context, id, AuthorityOperation::AssessWorkflow, "assess")?;
            if selection.automatic
                || window.owner_actor != context.actor().as_str()
                || window.execution_authority.actor() != context.actor()
                || window.execution_authority.grant_digest().as_str() != selection.grant_digest
                || window.steering.as_ref().is_none_or(|s| {
                    !s.checks.is_empty()
                        || !s.operations.iter().any(|op| {
                            op.capability == *reviewer && op.operation == "model.generate"
                        })
                })
            {
                return Err(invalid(
                    "Only the workflow owner can offer a manual use to a permitted objective reviewer.",
                ));
            }
            if catalog
                .queued
                .values()
                .filter(|other| {
                    other.id != selection.id
                        && other.workflow == selection.workflow
                        && other.direction == selection.direction
                        && other.actor == selection.actor
                        && other.grant_digest == selection.grant_digest
                        && other.reviewer == selection.reviewer
                })
                .count()
                >= MAX_REVIEW_METHODS
            {
                return Err(invalid(
                    "Offer at most eight methods per reviewer. Withdraw an offer or keep this use manual.",
                ));
            }
            if selection
                .bindings
                .values()
                .any(|v| !matches!(v, TaskInputBinding::Inline { .. }))
            {
                return Err(invalid(
                    "Enter the method inputs as text before offering this use to the reviewer.",
                ));
            }
        }
        // A consumer cannot borrow a broader workflow owner's execution grant.
        let consumer = self.authorize(context, id, AuthorityOperation::StartRun, &selection.id)?;
        let expanded = expand(
            &selection.method_id,
            |key| catalog.templates.get(key).map(|r| &r.template),
            &selection.bindings,
        )
        .map_err(invalid)?;
        let mut blocked = self.waiting(&window, catalog, &selection)?;
        let mut batch = TaskBatch {
            expected_generation: generation,
            changes: expanded
                .tasks
                .into_iter()
                .map(|t| TaskChange::Add {
                    alias: t.alias,
                    definition: t.definition,
                })
                .collect(),
        };
        self.authorize_sources(context, id, generation, &batch, SourceUse::Connection)?;
        self.resolve_project_batch(context, id, generation, &mut batch, false)?;
        let mut generations = BTreeMap::new();
        let mut effects = blake3::Hasher::new_derive_key("milkdrift.method.effects.v1");
        effects.update(&serde_json::to_vec(&(
            window.execution_authority.digest(),
            selection.direction,
            &selection.grant_digest,
            &selection.method_id,
            &selection.prerequisites,
            selection.automatic,
            &expanded.exports,
        ))?);
        if let Some(reviewer) = &selection.reviewer {
            effects.update(&serde_json::to_vec(&("objective reviewer", reviewer))?);
        }
        for change in &batch.changes {
            let TaskChange::Add { alias, definition } = change else {
                return Err(invalid("Expected a method member"));
            };
            if selection.reviewer.is_some()
                && (definition.actions.is_some() || definition.corrective_of.is_some())
            {
                return Err(invalid(
                    "Offer investigation tasks without automatic proposals or correction targets.",
                ));
            }
            // A queued reference can wait for a busy executor. Recheck both
            // grants and every tool before showing any effects. The normal
            // activation path keeps its typed capacity refusal.
            let check_effects = |preview| {
                self.runtime
                    .method_effects(&window, &consumer, definition, preview)
            };
            let (current, digests) = match check_effects(false) {
                Err(milkdrift_runtime::RuntimeError::Executor(
                    milkdrift_runtime::ExecutorError::CapacityUnavailable(_),
                )) if allow_waiting => {
                    blocked.get_or_insert_with(|| {
                        "The executor is busy. You can queue this method while you wait for capacity."
                            .to_owned()
                    });
                    check_effects(true)?
                }
                result => result?,
            };
            if generation_for(catalog, &selection.method_id, alias) != Some(current) {
                return Err(invalid(format!(
                    "Review the executor generation of {alias} in the shared method."
                )));
            }
            generations.insert(alias.clone(), current);
            // Include every executable choice by default. Only shared wording can
            // change without asking the consumer to review the effects again.
            let mut effect = definition.clone();
            effect.title.clear();
            effect.description.clear();
            effect.instructions.clear();
            effects.update(&serde_json::to_vec(&(alias, effect, digests))?);
        }
        selection.interface = expanded.interface;
        selection.envelope = effects.finalize().to_string();
        let sources = expanded
            .sources
            .keys()
            .map(|key| {
                catalog
                    .templates
                    .get(key)
                    .map(|record| (key.clone(), record.clone()))
                    .ok_or_else(|| invalid("Missing source"))
            })
            .collect::<Result<_, _>>()?;
        Ok(MethodPreview {
            activation: MethodActivation {
                revision: catalog.revision,
                generation,
                receipt_key: selection.id.clone(),
                selection,
                sources,
                aliases: BTreeMap::new(),
                exports: expanded.exports,
            },
            batch,
            generations,
            blocked,
        })
    }

    fn waiting(
        &self,
        window: &TaskWindow,
        catalog: &MethodCatalog,
        selection: &MethodUse,
    ) -> Result<Option<String>, ControlError> {
        let mut blocked = window
            .pause
            .as_ref()
            .map(|_| "Resume this workflow before activation.".to_owned());
        if window.steering.as_ref().is_some_and(|s| s.stopped) {
            return Err(invalid("The workflow has stopped."));
        }
        let root = catalog
            .templates
            .get(&selection.method_id)
            .ok_or_else(|| invalid("Missing root method"))?;
        for (parameter, binding) in &selection.bindings {
            if let TaskInputBinding::Supplied { name, .. } = binding {
                match window.inputs.get(name) {
                    None | Some(TaskInputValue::Absent) => {
                        if root.template.parameters.get(parameter) == Some(&ParameterKind::Text) {
                            blocked = Some(format!(
                                "Supply text for {parameter} in workflow input {name}, or repair this use."
                            ));
                        }
                    }
                    Some(TaskInputValue::Text { .. } | TaskInputValue::TextFile { .. }) => {}
                    _ => return Err(invalid(format!("Parameter {parameter} requires text."))),
                }
            }
        }
        for (id, predicate) in &selection.prerequisites {
            let rows = self
                .runtime
                .task_rows(
                    &selection.workflow,
                    Some(window.header.generation),
                    TaskSelection::One(id),
                )?
                .ok_or_else(|| invalid("Workflow unavailable"))?;
            let task = rows
                .tasks
                .get(id)
                .filter(|t| !t.removed && window.steering.as_ref().is_none_or(|s| s.permits(t)))
                .ok_or_else(|| invalid(format!("Replace the unavailable prerequisite {id}.")))?;
            if !task.state.is_settled()
                || (*predicate == DependencyPredicate::Success
                    && task.state != TaskState::Completed)
            {
                blocked = Some(format!(
                    "Waiting for {predicate:?} of {id}. Review the prerequisite or replace this use."
                ));
            }
        }
        Ok(blocked)
    }

    /// Check the exact outstanding selection without rebinding a changed interface.
    /// # Errors
    /// Refuses stale grants, changed effects or an incompatible current interface.
    pub fn review_method(
        &self,
        context: &ActorAuthorityContext,
        catalog: &MethodCatalog,
        selection: &MethodUse,
    ) -> Result<MethodPreview, ControlError> {
        let preview = self.resolve_method(context, catalog, selection.clone(), false)?;
        let current = &preview.activation.selection;
        if current.interface != selection.interface
            || current.direction != selection.direction
            || current.envelope != selection.envelope
        {
            return Err(invalid(
                "The interface, direction or effects changed. Review the current preview and replace this use.",
            ));
        }
        Ok(preview)
    }

    /// Resolve and admit the guarded use in the ordinary workflow transaction.
    /// The transport checks exact replay before loading the current catalog.
    /// # Errors
    /// Refuses a stale, blocked, unauthorized or over-budget use without admitting children.
    pub fn activate_method(
        &self,
        context: &ActorAuthorityContext,
        catalog: &MethodCatalog,
        id: &str,
        version: u64,
        canonical: &[u8],
    ) -> Result<WorkflowCommandReceipt, ControlError> {
        let selection = catalog
            .queued
            .get(id)
            .filter(|s| s.version == version)
            .ok_or_else(|| invalid("Refresh the queued use before activating it."))?;
        let preview = self.review_method(context, catalog, selection)?;
        if let Some(reason) = preview.blocked {
            return Err(invalid(reason));
        }
        Ok(self
            .runtime
            .activate_method(&preview.activation, preview.batch, canonical)?)
    }
}

fn generation_for<'a>(catalog: &'a MethodCatalog, root: &'a str, alias: &TaskId) -> Option<u64> {
    let mut source = catalog.templates.get(root)?;
    let mut path = alias.as_str().split(':').peekable();
    while let Some(part) = path.next() {
        if path.peek().is_none() {
            return source.generations.get(&TaskId::new(part).ok()?).copied();
        }
        let call = source
            .template
            .calls
            .iter()
            .find(|call| call.alias.as_str() == part)?;
        source = catalog.templates.get(&call.method_id)?;
    }
    None
}
