//! Try future entries against the current account. A plan spends nothing
//! until each worker passes its own entry checks.
use super::{TASK_OUTPUT_BYTES, TaskRecord, TaskRuntime, WorkflowRecord, account, duration};
use crate::RuntimeError;
use milkdrift_authority::AuthorityBudget;
use milkdrift_blueprint::{
    MAX_TASK_BATCH_ACTIONS, ProjectEnvironment, TaskDefinition, TaskExecution, TaskInputBinding,
    TaskInputValue, TaskProjectAccess, TaskTool,
};
use milkdrift_capability::InvocationAdmissionEnvelope;

#[derive(Clone)]
pub(super) struct Forecast {
    committed: AuthorityBudget,
    currency: Option<String>,
}

impl Forecast {
    pub(super) fn new(workflow: &WorkflowRecord) -> Self {
        Self {
            committed: workflow.committed_allowance,
            currency: workflow.spending_currency.clone(),
        }
    }

    pub(super) fn charge(
        &mut self,
        workflow: &WorkflowRecord,
        envelope: &InvocationAdmissionEnvelope,
        minimum_ms: u64,
    ) -> Result<(), RuntimeError> {
        // The active clock charges elapsed time. Each new worker must fit
        // alongside live reservations, not all other hypothetical workers.
        let maximum_ms = duration::reserve(workflow, envelope)?;
        self.add(workflow.allowance, envelope, minimum_ms.max(maximum_ms))
    }

    fn add(
        &mut self,
        ceiling: AuthorityBudget,
        envelope: &InvocationAdmissionEnvelope,
        duration_ms: u64,
    ) -> Result<(), RuntimeError> {
        (self.committed, self.currency) = account::accumulate(
            ceiling,
            self.committed,
            self.currency.as_deref(),
            envelope,
            duration_ms,
            TASK_OUTPUT_BYTES,
        )?;
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct Options {
    pub(super) limit: u64,
    pub(super) access: Vec<&'static str>,
    pub(super) uncertain: bool,
    pub(super) tools_exhausted: bool,
}

impl Options {
    // Any step can choose any offered access. Cap the whole plan at the
    // least number that fits across the choices still available.
    fn offer(
        &mut self,
        workflow: &WorkflowRecord,
        forecast: &Forecast,
        quote: Option<&(InvocationAdmissionEnvelope, u64)>,
        modes: &[&'static str],
    ) -> Result<(), RuntimeError> {
        if let Some((envelope, minimum)) = quote {
            let mut worker = forecast.clone();
            for count in 0..self.limit {
                match worker.charge(workflow, envelope, *minimum) {
                    Ok(()) => {}
                    Err(RuntimeError::Scheduling(_)) if count == 0 => {
                        self.tools_exhausted |= modes != ["answer"];
                        return Ok(());
                    }
                    Err(RuntimeError::Scheduling(_)) => {
                        self.limit = count;
                        break;
                    }
                    Err(error) => return Err(error),
                }
            }
        } else {
            self.uncertain = true;
        }
        self.access.extend_from_slice(modes);
        Ok(())
    }
}

pub(super) fn options(
    runtime: &TaskRuntime,
    workflow: &WorkflowRecord,
    task: &TaskRecord,
) -> Result<Options, RuntimeError> {
    let remaining = workflow
        .limits
        .tasks
        .saturating_sub(workflow.admitted_tasks);
    let mut options = Options {
        limit: remaining.min(MAX_TASK_BATCH_ACTIONS as u64),
        access: Vec::new(),
        uncertain: false,
        tools_exhausted: false,
    };
    if options.limit == 0 {
        return Ok(options);
    }

    // At authoring time this planner hasn't entered yet. Earlier attempts
    // are already charged, including replies rejected for their format.
    let source = &task.definition;
    let checked = source.requires_final_project_check();
    let planner = runtime.planning_quote(workflow, source);
    let mut forecast = Forecast::new(workflow);
    if let Some((envelope, minimum)) = &planner {
        match forecast.charge(workflow, envelope, *minimum) {
            Ok(()) => {}
            Err(RuntimeError::Scheduling(_)) => {
                options.limit = 0;
                return Ok(options);
            }
            Err(error) => return Err(error),
        }
    } else {
        options.uncertain = true;
    }

    let text_only = source.tools.is_empty()
        && source.paths.is_empty()
        && source.execution.binding().is_none_or(|binding| {
            binding.access == TaskProjectAccess::None
                && matches!(binding.settings.environment, ProjectEnvironment::Host)
                && !binding.settings.allow_changes
        });
    if text_only {
        options.offer(workflow, &forecast, planner.as_ref(), &["answer"])?;
    } else {
        let mut answer = source.clone();
        answer.actions = None;
        answer.paths.clear();
        answer.tools.clear();
        if let TaskExecution::Bound { binding } = &mut answer.execution {
            binding.tools.clear();
            binding.paths.clear();
            binding.scopes.clear();
            binding.access = TaskProjectAccess::None;
            binding.settings.environment = ProjectEnvironment::Host;
            binding.settings.allow_changes = false;
        }
        let quote = runtime.planning_quote(workflow, &answer);
        options.offer(workflow, &forecast, quote.as_ref(), &["answer"])?;
    }
    if !checked && !source.tools.is_empty() {
        options.offer(workflow, &forecast, planner.as_ref(), &["same"])?;
    }
    if source.execution.binding().is_some_and(|binding| {
        binding
            .paths
            .iter()
            .all(|path| path.path == binding.folder.requested)
    }) {
        let project = runtime.planning_default(workflow, task);
        if checked && project.is_none() {
            options.limit = 0;
            return Ok(options);
        }
        let quote = project
            .as_ref()
            .and_then(|worker| runtime.planning_quote(workflow, worker));
        let process = project.as_ref().is_some_and(|worker| {
            worker
                .tools
                .iter()
                .any(|tool| matches!(tool, TaskTool::Process { .. }))
        });
        let modes: &[_] = if quote.is_none() || process {
            &["project", "check"]
        } else {
            &["project"]
        };
        options.offer(workflow, &forecast, quote.as_ref(), modes)?;
        // Never propose a second model on an unknown estimate. For a
        // checked goal try the actual pair, including currency and tools,
        // and leave all existing choices intact if it cannot fit.
        if !options.uncertain
            && options.limit > u64::from(checked)
            && (!checked || options.access.contains(&"check"))
            && let Some((worker, minimum)) = quote
            && let Some(reader) = project
                .as_ref()
                .and_then(|worker| inspection(source, worker))
            && let Some(cost) = runtime.planning_quote(workflow, &reader)
        {
            if checked {
                forecast.charge(workflow, &worker, minimum)?;
            }
            let mut candidate = options.clone();
            candidate.limit -= u64::from(checked);
            candidate.offer(workflow, &forecast, Some(&cost), &["inspect"])?;
            if candidate.access.contains(&"inspect") {
                candidate.limit += u64::from(checked);
                options = candidate;
            }
        }
    }
    // A report alone can't satisfy a checked goal, even if it is affordable.
    if checked && options.limit == 1 {
        options.access.retain(|mode| *mode != "answer");
    }
    if options.access.is_empty() || (checked && !options.access.contains(&"check")) {
        options.limit = 0;
    }
    Ok(options)
}

// Use the same reviewed root and assistant for the forecast and for
// comparison with the actual worker resolved by control. No process,
// writable scope, previous response or check follows the planner here.
pub(super) fn inspection(
    source: &TaskDefinition,
    project: &TaskDefinition,
) -> Option<TaskDefinition> {
    let planner = source.execution.binding()?;
    let assistant = planner.settings.tool_assistant.as_ref()?;
    let mut reader = project.clone();
    let TaskExecution::Bound { binding } = &mut reader.execution else {
        return None;
    };
    if binding.settings.tool_assistant.as_ref() != Some(assistant)
        || binding.project_id != planner.project_id
        || binding.generation != planner.generation
        || binding.folder != planner.folder
        || planner
            .paths
            .iter()
            .any(|path| path.path != planner.folder.requested)
    {
        return None;
    }
    let [path] = reader.paths.as_mut_slice() else {
        return None;
    };
    if path.path != planner.folder.requested {
        return None;
    }
    let TaskExecution::Explicit {
        settings,
        access,
        tools,
        ..
    } = assistant.inspection(planner.generation)
    else {
        return None;
    };
    path.write = false;
    binding.paths.clone_from(&reader.paths);
    binding.settings = settings;
    binding.access = access;
    binding.tools.clone_from(&tools);
    reader.tools = tools;
    reader.capability = assistant.requirement().ok()?;
    reader.outputs.clear();
    reader.dependencies.clear();
    reader.dependency_predicates.clear();
    reader.inputs.clear();
    let text = if source.inputs.is_empty() {
        &source.instructions
    } else if let Some(TaskInputBinding::Inline {
        value: TaskInputValue::Text { text },
    }) = source.inputs.get("owner_goal")
    {
        text
    } else {
        return None;
    };
    reader.inputs.insert(
        "owner_goal".into(),
        TaskInputBinding::Inline {
            value: TaskInputValue::Text { text: text.clone() },
        },
    );
    Some(reader)
}

#[cfg(test)]
mod tests {
    use super::{AuthorityBudget, Forecast, InvocationAdmissionEnvelope};
    use milkdrift_capability::{AdmissionBound, AdmissionUnit, InvocationCounts};

    fn model() -> InvocationAdmissionEnvelope {
        InvocationAdmissionEnvelope::new(
            AdmissionUnit::Unknown,
            AdmissionBound::NotApplicable,
            AdmissionBound::NotApplicable,
            AdmissionBound::NotApplicable,
            AdmissionBound::NotApplicable,
        )
    }

    #[test]
    fn planner_and_five_full_workers_fit_but_a_sixth_exceeds_duration()
    -> Result<(), crate::RuntimeError> {
        let ceiling = AuthorityBudget {
            invocations: Some(1_000),
            duration_ms: Some(48_000_000),
            ..Default::default()
        };
        let mut forecast = Forecast {
            committed: AuthorityBudget::default(),
            currency: None,
        };
        forecast.add(ceiling, &model(), 360_000)?;
        let worker = model().with_nested_invocations(InvocationCounts::new(8, 8));
        for _ in 0..5 {
            forecast.add(ceiling, &worker, 9_498_040)?;
        }
        assert!(forecast.add(ceiling, &worker, 9_498_040).is_err());
        assert_eq!(forecast.committed.duration_ms, Some(47_850_200));
        assert_eq!(forecast.committed.invocations, Some(86));
        Ok(())
    }

    #[test]
    fn nested_work_must_fit_alongside_prior_entries() -> Result<(), crate::RuntimeError> {
        let ceiling = AuthorityBudget {
            invocations: Some(10),
            ..Default::default()
        };
        let mut forecast = Forecast {
            committed: AuthorityBudget {
                invocations: Some(2),
                ..Default::default()
            },
            currency: None,
        };
        let worker = model().with_nested_invocations(InvocationCounts::new(3, 4));
        forecast.add(ceiling, &worker, 0)?;
        assert_eq!(forecast.committed.invocations, Some(10));
        assert!(forecast.add(ceiling, &model(), 0).is_err());
        Ok(())
    }
}
