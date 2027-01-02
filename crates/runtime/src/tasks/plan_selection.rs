//! Resolve future work once, whether checking a proposal, previewing a
//! method or estimating what the planner can spend. No permit is acquired.
use super::{TaskRecord, TaskRuntime, WorkflowRecord, planning::Forecast};
use crate::{ResolvedCapability, RuntimeError};
use milkdrift_authority::ExecutionAuthorityBasis;
use milkdrift_blueprint::{ProjectEnvironment, TaskDefinition};
use milkdrift_capability::{InvocationAdmissionEnvelope, ResolvedCapabilitySnapshot};

pub(super) struct Selection {
    resolved: ResolvedCapability,
    processes: Vec<ResolvedCapabilitySnapshot>,
}

impl super::ModelResponseSource {
    /// Check the step limit and project choices from the original planner
    /// request. Some endpoints return JSON without enforcing its schema.
    ///
    /// # Errors
    /// Refuses steps not offered at the frozen start, including a reply
    /// with workers when only an owner question was available.
    pub fn check_plan_steps(&self, steps: &[serde_json::Value]) -> Result<(), RuntimeError> {
        check_plan_steps(&self.task, steps)
    }
}

pub(super) fn check_plan_steps(
    planner: &TaskRecord,
    steps: &[serde_json::Value],
) -> Result<(), RuntimeError> {
    let schema = super::authoring::plan_schema(planner)?
        .ok_or_else(|| invalid("This planner needs edits against its current snapshot."))?;
    let offer = schema
        .schema()
        .value()
        .pointer("/oneOf/0/properties/steps")
        .ok_or_else(|| invalid("There is no room for workers. Ask the owner how to proceed."))?;
    let limit = offer
        .get("maxItems")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| invalid("Missing planner step limit."))?;
    if u64::try_from(steps.len()).map_err(invalid)? > limit {
        return Err(invalid(format!(
            "The current plan allows at most {limit} steps. Combine related work."
        )));
    }
    let modes = offer
        .pointer("/items/properties/use/enum")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| invalid("Missing planner access choices."))?;
    if steps
        .iter()
        .any(|step| !step.get("use").is_some_and(|access| modes.contains(access)))
    {
        return Err(invalid("Choose only the access offered for this plan."));
    }
    Ok(())
}

impl Selection {
    pub(super) fn effects(&self) -> (u64, Vec<String>) {
        let model = self.resolved.snapshot();
        let digests = std::iter::once(model)
            .chain(&self.processes)
            .map(|snapshot| snapshot.digest().to_owned())
            .collect();
        (model.descriptor_revision(), digests)
    }
}

impl TaskRuntime {
    pub(super) fn planning_default(
        &self,
        workflow: &WorkflowRecord,
        task: &TaskRecord,
    ) -> Option<TaskDefinition> {
        let mut worker = self.planning_project.as_ref()?(&workflow.id, &task.definition)?;
        // Project defaults always cover the registered root. Its reviewed
        // identity suffices for this estimate. Actual admission pins it again.
        if let milkdrift_blueprint::TaskExecution::Bound { binding } = &mut worker.execution {
            binding.scopes = vec![binding.folder.clone()];
        }
        Some(worker)
    }

    pub(super) fn planning_quote(
        &self,
        workflow: &WorkflowRecord,
        definition: &TaskDefinition,
    ) -> Option<(InvocationAdmissionEnvelope, u64)> {
        let selection = self
            .check_selection(
                &workflow.execution_authority,
                workflow.steering.as_ref(),
                definition,
                true,
            )
            .ok()?;
        self.quote_selection(workflow, definition, &selection)
    }

    fn quote_selection(
        &self,
        workflow: &WorkflowRecord,
        definition: &TaskDefinition,
        selection: &Selection,
    ) -> Option<(InvocationAdmissionEnvelope, u64)> {
        let calls = if definition.tools.is_empty() {
            0
        } else {
            workflow.limits.tool_calls_per_task
        };
        let attached = definition.execution.binding().is_some_and(|binding| {
            matches!(
                binding.settings.environment,
                ProjectEnvironment::Podman { .. }
            )
        });
        let envelope = self.executor.model_budget(
            selection.resolved.snapshot(),
            &selection.processes,
            calls,
            attached,
        )?;
        let minimum = selection
            .resolved
            .authorization()?
            .request()
            .budget
            .duration_ms
            .unwrap_or(0);
        Some((envelope, minimum))
    }

    pub(super) fn validate_future_definition(
        &self,
        record: &WorkflowRecord,
        definition: &TaskDefinition,
        forecast: Option<&mut Forecast>,
    ) -> Result<(), RuntimeError> {
        let selection = self.check_selection(
            &record.execution_authority,
            record.steering.as_ref(),
            definition,
            false,
        )?;
        if let Some(forecast) = forecast
            && let Some((envelope, minimum)) = self.quote_selection(record, definition, &selection)
        {
            forecast.charge(record, &envelope, minimum)?;
        }
        Ok(())
    }

    pub(super) fn check_selection(
        &self,
        basis: &ExecutionAuthorityBasis,
        steering: Option<&super::Steering>,
        definition: &TaskDefinition,
        preview: bool,
    ) -> Result<Selection, RuntimeError> {
        definition.validate().map_err(invalid)?;
        check_project_verification(definition)?;
        if matches!(
            definition.execution,
            milkdrift_blueprint::TaskExecution::Project { .. }
                | milkdrift_blueprint::TaskExecution::Explicit { .. }
        ) {
            return Err(invalid(
                "project choices must be resolved by shared control admission",
            ));
        }
        let context = crate::CapabilityResolutionContext::new(
            basis.clone(),
            super::admission::revision_identity(&serde_json::to_vec(definition)?)?,
            milkdrift_blueprint::NodeId::new("future-admission").map_err(invalid)?,
            milkdrift_persistence::NodeExecutionId::new("future-admission").map_err(invalid)?,
            milkdrift_persistence::AttemptId::new("future-admission").map_err(invalid)?,
        )
        .with_project_binding(definition.execution.binding().cloned())
        .with_filesystem(super::scheduling::filesystem(definition)?);
        let context = if preview {
            context.for_preview()
        } else {
            context
        };
        let resolved = self.executor.resolve_authorized(
            &definition.capability,
            &context,
            self.authority.as_ref(),
            self.clock.now()?.get(),
        )?;
        if let Some(direction) = steering {
            direction
                .check_executor(resolved.snapshot())
                .map_err(invalid)?;
        }
        if !definition.tools.is_empty()
            && resolved.descriptor().category() != &milkdrift_capability::CapabilityCategory::Model
        {
            return Err(invalid(
                "only model task capabilities may select a model/tool catalog",
            ));
        }
        if definition.actions.is_some()
            && resolved.descriptor().category() != &milkdrift_capability::CapabilityCategory::Model
        {
            return Err(invalid(
                "only model task capabilities may publish structured actions or request automatic feedback",
            ));
        }
        let mut processes = Vec::new();
        for tool in &definition.tools {
            if let milkdrift_blueprint::TaskTool::Process { capability } = tool {
                let tool = self.executor.resolve_authorized(
                    capability,
                    &context,
                    self.authority.as_ref(),
                    self.clock.now()?.get(),
                )?;
                processes.push(tool.snapshot().clone());
                if let Some(direction) = steering {
                    direction
                        .check_executor(tool.snapshot())
                        .map_err(|reason| invalid(format!("process tool: {reason}")))?;
                }
                if tool.descriptor().category()
                    != &milkdrift_capability::CapabilityCategory::Process
                {
                    return Err(invalid(
                        "process tools must select an ordinary process capability",
                    ));
                }
            }
        }
        Ok(Selection {
            resolved,
            processes,
        })
    }
}

// This choice grants no tools. Only an existing Podman selection can run
// the checker installed in that image, alongside its normal project claim.
fn check_project_verification(definition: &TaskDefinition) -> Result<(), RuntimeError> {
    use crate::ExecutionDispatch;
    use milkdrift_blueprint::{TaskProjectAccess, TaskTool};

    let writable_worker = matches!(definition.tools.as_slice(), [TaskTool::Process { .. }])
        && definition.execution.binding().is_some_and(|binding| {
            binding.access == TaskProjectAccess::Write
                && matches!(
                    binding.settings.environment,
                    ProjectEnvironment::Podman { .. }
                )
        });
    if definition.requires_final_project_check() {
        let text_only = definition.execution.binding().is_some_and(|binding| {
            binding.access == TaskProjectAccess::None
                && binding.settings.environment == ProjectEnvironment::Host
                && !binding.settings.allow_changes
                && definition.tools.is_empty()
        });
        if !(text_only || writable_worker) || !definition.outputs.is_empty() {
            return Err(invalid(
                "Choose project defaults or no tools for the planner. The final project worker must provide the check result.",
            ));
        }
        return Ok(());
    }
    if !definition
        .outputs
        .contains_key(milkdrift_capability::PROJECT_CHECK)
    {
        return Ok(());
    }
    if !ExecutionDispatch::requires_project_check(definition)
        || definition.actions.is_some()
        || definition
            .outputs
            .contains_key(ExecutionDispatch::SUCCESSFUL_COMMAND)
        || !writable_worker
    {
        return Err(invalid(
            "Project checks require a writable Podman project, its single worker tool and a required project check result on a model task without proposal permissions.",
        ));
    }
    Ok(())
}

fn invalid(message: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::InvalidTransition(message.to_string())
}
