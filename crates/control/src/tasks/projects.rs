//! Resolve project intent once, before the ordinary task transaction accepts immutable content.

use super::TaskControlService;
use crate::{ActorAuthorityContext, ControlError};
use milkdrift_blueprint::{
    ProjectEnvironment, TaskBatch, TaskChange, TaskDefinition, TaskExecution,
    TaskOutputDeclaration, TaskPathAccess, TaskProjectAccess, TaskProjectBinding,
    TaskProjectFolder, TaskTool, WorkflowId,
};
use milkdrift_capability::{CapabilityId, CapabilityRequirement, OperationId};
use milkdrift_persistence::{ProjectRecord, ProjectStore};
use milkdrift_runtime::TaskSelection;
use std::sync::Arc;

impl TaskControlService {
    /// Look up the worker tools for a planner that may itself have no tools.
    /// Only the reviewed project can inform the estimate. Paths and authority
    /// must still be checked when the proposed tasks are admitted.
    pub fn planning_project(
        store: Arc<dyn ProjectStore>,
    ) -> impl Fn(&WorkflowId, &TaskDefinition) -> Option<TaskDefinition> + Send + Sync + 'static
    {
        move |workflow, planner| {
            let binding = planner.execution.binding()?;
            let project = store.project_for_workflow(workflow).ok()??;
            if project.id != binding.project_id || project.generation != binding.generation {
                return None;
            }
            let mut worker = project_worker(planner, binding.generation);
            resolve_definition(&mut worker, Some(&project), None).ok()?;
            (worker.execution.binding()?.folder == binding.folder).then_some(worker)
        }
    }

    /// Resolve a prospective selection without reserving work or accepting a command.
    ///
    /// # Errors
    /// Refuses stale defaults, missing authority, invalid tools and replaced directories.
    pub fn preview_project(
        &self,
        context: &ActorAuthorityContext,
        project_id: &str,
        mut definition: TaskDefinition,
    ) -> Result<TaskDefinition, ControlError> {
        let project = self.project(Some(project_id))?;
        self.resolve_new_task(context, project.as_ref(), &mut definition)?;
        let key = format!(
            "preview:{}",
            blake3::hash(&serde_json::to_vec(&definition)?)
        );
        let workflow =
            milkdrift_runtime::TaskRuntime::workflow_identity(context.actor().as_str(), &key)?;
        let decision = self.authorize(
            context,
            &workflow,
            milkdrift_authority::AuthorityOperation::StartRun,
            &key,
        )?;
        self.check_delegated_worker(context, &decision, &workflow, project.as_ref(), &definition)?;
        self.runtime
            .preview_selection(&decision, &workflow, &definition)?;
        Ok(definition)
    }

    // A planner can have no tools of its own. Check the future worker
    // against the same grant and project before spending a planning turn.
    pub(super) fn check_delegated_worker(
        &self,
        context: &ActorAuthorityContext,
        decision: &milkdrift_authority::AuthorityDecisionSnapshot,
        workflow: &WorkflowId,
        project: Option<&ProjectRecord>,
        planner: &TaskDefinition,
    ) -> Result<(), ControlError> {
        if !planner.requires_final_project_check() {
            return Ok(());
        }
        let binding = planner.execution.binding().ok_or_else(|| {
            invalid("Choose a writable Podman project to run the final project check.")
        })?;
        let mut worker = project_worker(planner, binding.generation);
        self.resolve_new_task(context, project, &mut worker)?;
        self.runtime
            .preview_selection(decision, workflow, &worker)?;
        Ok(())
    }

    pub(super) fn resolve_new_task(
        &self,
        context: &ActorAuthorityContext,
        project: Option<&ProjectRecord>,
        definition: &mut TaskDefinition,
    ) -> Result<(), ControlError> {
        if let Some(record) = project {
            self.authorize_requested_paths(context, record, definition)?;
        }
        if definition.requires_final_project_check()
            && !matches!(definition.execution, TaskExecution::Project { .. })
            && !matches!(&definition.execution, TaskExecution::Explicit {
                settings, access: TaskProjectAccess::None, tools, ..
            } if !settings.allow_changes && settings.environment == ProjectEnvironment::Host && tools.is_empty())
        {
            return Err(invalid(
                "For a final project check, select the reviewed project settings or give the planner no folder or tools.",
            ));
        }
        resolve_definition(definition, project, None)?;
        self.runtime.pin_project_paths(definition)?;
        self.authorize_project_definition(context, definition)
    }
    pub(super) fn project(&self, id: Option<&str>) -> Result<Option<ProjectRecord>, ControlError> {
        id.map(|id| {
            self.projects
                .as_ref()
                .ok_or_else(|| invalid("project owner is not configured"))?
                .project(id)?
                .ok_or_else(|| invalid("project is unavailable"))
        })
        .transpose()
    }

    pub(super) fn resolve_project_batch(
        &self,
        context: &ActorAuthorityContext,
        workflow: &WorkflowId,
        generation: u64,
        batch: &mut TaskBatch,
        feedback: bool,
    ) -> Result<(), ControlError> {
        if !batch
            .changes
            .iter()
            .any(|change| matches!(change, TaskChange::Add { .. } | TaskChange::Revise { .. }))
        {
            return Ok(());
        }
        let project = self
            .projects
            .as_ref()
            .map(|store| store.project_for_workflow(workflow))
            .transpose()?
            .flatten();
        for change in &mut batch.changes {
            match change {
                TaskChange::Add { definition, .. } => {
                    // Feedback retains the source's already admitted binding and permissions.
                    if feedback && definition.execution.binding().is_some() {
                        self.authorize_project_definition(context, definition)?;
                        continue;
                    }
                    self.resolve_new_task(context, project.as_ref(), definition)?;
                }
                TaskChange::Revise {
                    task, definition, ..
                } => {
                    let Some(recorded_project) = &project else {
                        resolve_definition(definition, None, None)?;
                        continue;
                    };
                    self.authorize_requested_paths(context, recorded_project, definition)?;
                    let record = self
                        .runtime
                        .task_rows(workflow, Some(generation), TaskSelection::One(task))?
                        .ok_or_else(|| invalid("workflow unavailable"))?;
                    let previous = record.tasks.get(task).map(|task| &task.definition);
                    let preserved =
                        previous.is_some_and(|old| old.execution == definition.execution);
                    resolve_definition(definition, project.as_ref(), previous)?;
                    if !preserved {
                        self.runtime.pin_project_paths(definition)?;
                    }
                    self.authorize_project_definition(context, definition)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn authorize_requested_paths(
        &self,
        context: &ActorAuthorityContext,
        project: &ProjectRecord,
        definition: &TaskDefinition,
    ) -> Result<(), ControlError> {
        // Check the requested spellings before comparing versions or probing the filesystem.
        let paths = [
            (project.folder.requested.as_path(), false),
            (project.folder.physical.as_path(), false),
        ]
        .into_iter()
        .chain(
            definition
                .paths
                .iter()
                .map(|p| (std::path::Path::new(&p.path), p.write)),
        );
        self.authorize_project_paths(context, paths)
    }

    fn authorize_project_definition(
        &self,
        context: &ActorAuthorityContext,
        definition: &TaskDefinition,
    ) -> Result<(), ControlError> {
        let Some(binding) = definition.execution.binding() else {
            return Ok(());
        };
        let roots = [&binding.folder.requested, &binding.folder.physical]
            .into_iter()
            .map(|path| (std::path::Path::new(path), false));
        let scopes = binding
            .paths
            .iter()
            .zip(&binding.scopes)
            .flat_map(|(path, scope)| {
                [&scope.requested, &scope.physical]
                    .into_iter()
                    .map(move |root| (std::path::Path::new(root), path.write))
            });
        self.authorize_project_paths(context, roots.chain(scopes))
    }

    fn authorize_project_paths<'a>(
        &self,
        context: &ActorAuthorityContext,
        paths: impl Iterator<Item = (&'a std::path::Path, bool)>,
    ) -> Result<(), ControlError> {
        use milkdrift_authority::{
            AccessMode, AuthorityBudget, AuthorityExecutionProvenance, AuthorityOperation,
            AuthorityRequest, BoundaryTimeMillis, DecisionId, FilesystemScope,
            RequestedResourceFacts,
        };
        let mut resources = RequestedResourceFacts::empty();
        for (root, write) in paths {
            let access = if write {
                std::collections::BTreeSet::from([AccessMode::Read, AccessMode::Write])
            } else {
                std::collections::BTreeSet::from([AccessMode::Read])
            };
            resources
                .filesystem
                .push(FilesystemScope::from_canonical_host_path(root, access)?);
        }
        let claim = context.authority();
        let identity = serde_json::to_vec(&(context.actor(), &resources))?;
        let request = AuthorityRequest {
            decision: DecisionId::new(format!("project-task:{}", blake3::hash(&identity)))?,
            actor: context.actor().clone(),
            grant: claim.grant().clone(),
            grant_revision: claim.grant_revision(),
            grant_digest: claim.grant_digest().clone(),
            revocation_generation: claim.revocation_generation(),
            operation: AuthorityOperation::InspectProject,
            resources,
            budget: AuthorityBudget::default(),
            evaluated_at: BoundaryTimeMillis::new(self.clock.now()?.get()),
            provenance: AuthorityExecutionProvenance::default(),
        };
        let decision = self.authority.evaluate(&request)?;
        if !decision.is_allowed() || decision.request() != &request {
            return Err(ControlError::AuthorizationDenied {
                reasons: decision.reason_codes().to_vec(),
                decision_digest: Some(decision.digest().to_owned()),
            });
        }
        Ok(())
    }
}

fn project_worker(planner: &TaskDefinition, generation: u64) -> TaskDefinition {
    let mut worker = planner.clone();
    worker.actions = None;
    worker.paths.clear();
    worker.tools.clear();
    worker.execution = TaskExecution::Project {
        expected_generation: generation,
    };
    if planner.requires_final_project_check() {
        worker.outputs.clear();
        worker.outputs.insert(
            milkdrift_capability::PROJECT_CHECK.into(),
            TaskOutputDeclaration::project_check(),
        );
    }
    worker
}

pub(super) fn resolve_definition(
    definition: &mut TaskDefinition,
    project: Option<&ProjectRecord>,
    previous: Option<&TaskDefinition>,
) -> Result<(), ControlError> {
    if let Some(previous) = previous
        && definition.execution == previous.execution
        && definition.paths == previous.paths
        && definition.tools == previous.tools
        && definition.capability == previous.capability
    {
        return Ok(());
    }
    if matches!(definition.execution, TaskExecution::Bound { .. }) {
        return Err(invalid(
            "accepted execution bindings can only be retained unchanged; select reviewed project or explicit settings to change execution",
        ));
    }
    if !definition.execution.is_standalone() && !definition.tools.is_empty() {
        return Err(invalid(
            "project execution uses its typed tool selection; remove the separate standalone tool field",
        ));
    }
    if matches!(definition.execution, TaskExecution::Project { .. }) && !definition.paths.is_empty()
    {
        return Err(invalid(
            "inherited settings claim the project root; choose explicit settings to narrow file scope",
        ));
    }
    let Some(project) = project else {
        return if definition.execution.is_standalone() {
            Ok(())
        } else {
            Err(invalid(
                "associate this workflow with a project before selecting project settings",
            ))
        };
    };
    let (expected, mut settings, access, mut tools) = match &definition.execution {
        TaskExecution::Project {
            expected_generation,
        } => {
            let settings = project.settings.clone();
            let access = if settings.allow_changes {
                TaskProjectAccess::Write
            } else {
                TaskProjectAccess::Read
            };
            let worker = matches!(settings.environment, ProjectEnvironment::Podman { .. });
            let mut tools = if worker {
                Vec::new()
            } else {
                vec![TaskTool::ReadFile]
            };
            if settings.allow_changes && !worker {
                tools.push(TaskTool::WriteFile);
            }
            if let Some(tool) = process_tool(&settings.environment)? {
                tools.push(tool);
            }
            (*expected_generation, settings, access, tools)
        }
        TaskExecution::Explicit {
            expected_generation,
            settings,
            access,
            tools,
        } => (
            *expected_generation,
            settings.clone(),
            *access,
            tools.clone(),
        ),
        TaskExecution::Standalone => {
            return Err(invalid(
                "new project work must explicitly use the reviewed project settings or complete task settings",
            ));
        }
        TaskExecution::Bound { .. } => {
            return Err(invalid(
                "new task cannot assert an accepted execution binding",
            ));
        }
    };
    if expected != project.generation {
        return Err(ControlError::Persistence(
            milkdrift_persistence::PersistenceError::ProjectGenerationConflict {
                expected,
                actual: project.generation,
            },
        ));
    }
    if settings.tool_assistant.is_some()
        && settings.tool_assistant != project.settings.tool_assistant
    {
        return Err(invalid(
            "The tool assistant must match the model and version selected for this project.",
        ));
    }
    if access == TaskProjectAccess::Write && !project.settings.allow_changes {
        return Err(invalid(
            "Project is read-only. Review its settings before selecting writable access.",
        ));
    }
    if access == TaskProjectAccess::Write && !settings.allow_changes {
        return Err(invalid(
            "writable task access requires explicit project changes consent",
        ));
    }
    for tool in &tools {
        match tool {
            TaskTool::ReadFile if access == TaskProjectAccess::None => {
                return Err(invalid("file tools require project access"));
            }
            TaskTool::WriteFile if access != TaskProjectAccess::Write => {
                return Err(invalid("file writes require writable project access"));
            }
            TaskTool::Process { .. } if access == TaskProjectAccess::None => {
                return Err(invalid("process tools require project access"));
            }
            TaskTool::Process { .. }
                if Some(tool) != process_tool(&settings.environment)?.as_ref() =>
            {
                return Err(invalid(
                    "process tool differs from the selected project environment",
                ));
            }
            TaskTool::Process { .. }
                if matches!(settings.environment, ProjectEnvironment::Process { .. })
                    && access != TaskProjectAccess::Write =>
            {
                return Err(invalid(
                    "trusted host processes require writable project access",
                ));
            }
            _ => {}
        }
    }
    let direct=process_tool(&settings.environment)?.as_ref().is_some_and(|tool| {
        matches!(tool, TaskTool::Process { capability } if capability == &definition.capability)
    });
    if matches!(settings.environment, ProjectEnvironment::Podman { .. })
        && (access == TaskProjectAccess::None
            || !(direct && tools.is_empty()
                || matches!(tools.as_slice(), [TaskTool::Process { .. }])))
    {
        return Err(invalid(
            "Select the installed worker directly or as the only model tool. Choose read or write access for /project.",
        ));
    }
    // A process selected as the task executor consumes the binding itself, without a model loop.
    if direct {
        if matches!(definition.execution, TaskExecution::Explicit { .. }) && !tools.is_empty() {
            return Err(invalid(
                "direct process tasks cannot use a model tool catalog; select an explicit empty tool list",
            ));
        }
        tools.clear();
    }
    let whole_project = match access {
        TaskProjectAccess::None => Vec::new(),
        TaskProjectAccess::Read | TaskProjectAccess::Write => vec![TaskPathAccess {
            path: project.folder.requested.to_string_lossy().into_owned(),
            write: access == TaskProjectAccess::Write,
        }],
    };
    if matches!(definition.execution, TaskExecution::Explicit { .. })
        && definition.actions.is_some()
        && definition.inputs.is_empty()
    {
        // A planner can delegate a project read without receiving tools itself.
        // A narrower folder selection must never turn into a whole-project read.
        settings.tool_assistant =
            if definition.paths.is_empty() || definition.paths == whole_project {
                project.settings.tool_assistant.clone()
            } else {
                None
            };
    }
    if !definition.paths.is_empty() {
        if access == TaskProjectAccess::None
            || definition
                .paths
                .iter()
                .any(|path| path.write && access != TaskProjectAccess::Write)
        {
            return Err(invalid(
                "explicit native scope exceeds the task's selected project access",
            ));
        }
        if (tools.iter().any(|tool| matches!(tool, TaskTool::Process { .. }))
            || process_tool(&settings.environment)?.as_ref().is_some_and(|tool| matches!(tool, TaskTool::Process { capability } if capability == &definition.capability)))
            && definition.paths != whole_project
        {
            return Err(invalid("process tools require the whole selected project directory; use file-only tools for narrower research scopes"));
        }
    } else {
        definition.paths = whole_project;
    }
    definition.tools.clone_from(&tools);
    definition.execution = TaskExecution::Bound {
        binding: TaskProjectBinding {
            paths: definition.paths.clone(),
            scopes: Vec::new(),
            project_id: project.id.clone(),
            generation: project.generation,
            folder: TaskProjectFolder {
                requested: project.folder.requested.to_string_lossy().into_owned(),
                physical: project.folder.physical.to_string_lossy().into_owned(),
                identity: project.folder.identity.clone(),
            },
            settings,
            access,
            tools,
        },
    };
    Ok(())
}

fn process_tool(environment: &ProjectEnvironment) -> Result<Option<TaskTool>, ControlError> {
    match environment {
        ProjectEnvironment::Host => Ok(None),
        ProjectEnvironment::Podman { operation, .. } if operation != "workspace.execute" => {
            Err(invalid("Only the installed worker can mount a project."))
        }
        ProjectEnvironment::Podman {
            capability,
            operation,
            generation,
        }
        | ProjectEnvironment::Process {
            capability,
            operation,
            generation,
        } => {
            if *generation == 0 {
                return Err(invalid("project environment generation must be nonzero"));
            }
            Ok(Some(TaskTool::Process {
                capability: CapabilityRequirement::new(
                    OperationId::new(operation).map_err(|error| invalid(error.to_string()))?,
                )
                .exact(CapabilityId::new(capability).map_err(|error| invalid(error.to_string()))?),
            }))
        }
    }
}

fn invalid(message: impl Into<String>) -> ControlError {
    ControlError::InvalidContract(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use milkdrift_blueprint::{ProjectSettings, ProjectToolAssistant, TaskActionPolicy};
    use milkdrift_persistence::{DaemonDisplayName, NativePathRoot};

    fn project() -> Result<ProjectRecord, Box<dyn std::error::Error>> {
        Ok(ProjectRecord {
            id: "project:settings".into(),
            name: DaemonDisplayName::new("Project")?,
            generation: 4,
            folder: NativePathRoot {
                requested: "/projects/work".into(),
                physical: "/projects/work".into(),
                identity: "unix:1:2".into(),
                write: true,
            },
            settings: ProjectSettings {
                environment: ProjectEnvironment::Host,
                allow_changes: true,
                tool_assistant: None,
            },
        })
    }
    fn definition(execution: TaskExecution) -> Result<TaskDefinition, Box<dyn std::error::Error>> {
        Ok(TaskDefinition {
            execution,
            actions: None,
            title: "Inspect".into(),
            description: String::new(),
            instructions: "Inspect the project".into(),
            capability: CapabilityRequirement::new(OperationId::new("model.generate")?)
                .exact(CapabilityId::new("model:fixture")?),
            inputs: Default::default(),
            outputs: Default::default(),
            dependencies: Default::default(),
            dependency_predicates: Default::default(),
            required: true,
            corrective_of: None,
            paths: Vec::new(),
            tools: Vec::new(),
        })
    }

    #[test]
    fn inherited_choices_are_frozen_and_text_edits_retain_them()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut project = project()?;
        let mut original = definition(TaskExecution::Project {
            expected_generation: 4,
        })?;
        resolve_definition(&mut original, Some(&project), None)?;
        assert_eq!(
            original.paths,
            vec![TaskPathAccess {
                path: "/projects/work".into(),
                write: true
            }]
        );
        assert_eq!(
            original.tools,
            vec![TaskTool::ReadFile, TaskTool::WriteFile]
        );
        let mut edited = original.clone();
        edited.title = "Changed title".into();
        edited.instructions = "Changed instructions".into();
        project.generation = 5;
        project.settings.allow_changes = false;
        resolve_definition(&mut edited, Some(&project), Some(&original))?;
        assert_eq!(edited.execution, original.execution);
        assert_eq!(edited.paths, original.paths);
        assert_eq!(edited.tools, original.tools);
        let mut stale = definition(TaskExecution::Project {
            expected_generation: 4,
        })?;
        assert!(resolve_definition(&mut stale, Some(&project), None).is_err());
        Ok(())
    }

    #[test]
    fn explicit_empty_permissions_remain_empty_after_defaults_change()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut project = project()?;
        let mut original = definition(TaskExecution::Explicit {
            expected_generation: 4,
            settings: project.settings.clone(),
            access: TaskProjectAccess::None,
            tools: Vec::new(),
        })?;
        resolve_definition(&mut original, Some(&project), None)?;
        assert!(original.paths.is_empty());
        assert!(original.tools.is_empty());
        project.generation = 5;
        let mut edited = original.clone();
        edited.title = "Still no tools".into();
        resolve_definition(&mut edited, Some(&project), Some(&original))?;
        assert_eq!(edited.execution, original.execution);
        let mut forged = original;
        assert!(resolve_definition(&mut forged, Some(&project), None).is_err());
        Ok(())
    }

    #[test]
    fn a_planner_cannot_override_the_assistant_or_widen_a_narrow_scope()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut project = project()?;
        let assistant = ProjectToolAssistant {
            capability: "model:inspector".into(),
            generation: 3,
        };
        let mut planner = definition(assistant.inspection(project.generation))?;
        planner.actions = Some(TaskActionPolicy {
            automatic_repair: true,
            require_project_check: false,
        });
        for selected in [
            None,
            Some(ProjectToolAssistant {
                capability: "model:other".into(),
                ..assistant.clone()
            }),
            Some(ProjectToolAssistant {
                generation: 4,
                ..assistant.clone()
            }),
        ] {
            project.settings.tool_assistant = selected;
            let error = resolve_definition(&mut planner, Some(&project), None)
                .err()
                .ok_or("accepted an unreviewed assistant")?;
            assert!(error.to_string().contains("tool assistant"));
        }
        project.settings.tool_assistant = Some(assistant);
        planner.paths = vec![TaskPathAccess {
            path: "/projects/work/notes".into(),
            write: false,
        }];
        resolve_definition(&mut planner, Some(&project), None)?;
        let binding = planner.execution.binding().ok_or("missing binding")?;
        assert!(binding.settings.tool_assistant.is_none());
        assert_eq!(binding.paths, planner.paths);
        Ok(())
    }

    #[test]
    fn coupled_overrides_refuse_readonly_host_process_and_wrong_tools()
    -> Result<(), Box<dyn std::error::Error>> {
        let project = project()?;
        let settings = ProjectSettings {
            environment: ProjectEnvironment::Process {
                capability: "cargo".into(),
                operation: "process.execute".into(),
                generation: 1,
            },
            allow_changes: false,
            tool_assistant: None,
        };
        let mut task = definition(TaskExecution::Explicit {
            expected_generation: 4,
            tools: vec![process_tool(&settings.environment)?.ok_or("process missing")?],
            settings,
            access: TaskProjectAccess::Read,
        })?;
        assert!(resolve_definition(&mut task, Some(&project), None).is_err());
        let mut task = definition(TaskExecution::Explicit {
            expected_generation: 4,
            settings: project.settings.clone(),
            access: TaskProjectAccess::Read,
            tools: vec![TaskTool::WriteFile],
        })?;
        assert!(resolve_definition(&mut task, Some(&project), None).is_err());
        Ok(())
    }

    #[test]
    fn file_only_scopes_preserve_separate_prepared_research_directories()
    -> Result<(), Box<dyn std::error::Error>> {
        let project = project()?;
        let mut task = definition(TaskExecution::Explicit {
            expected_generation: 4,
            settings: project.settings.clone(),
            access: TaskProjectAccess::Write,
            tools: vec![TaskTool::ReadFile, TaskTool::WriteFile],
        })?;
        task.paths = vec![TaskPathAccess {
            path: "/projects/work/research-a".into(),
            write: true,
        }];
        resolve_definition(&mut task, Some(&project), None)?;
        assert_eq!(
            task.paths.first().ok_or("scope absent")?.path,
            "/projects/work/research-a"
        );
        assert_eq!(
            task.execution.binding().ok_or("binding missing")?.paths,
            task.paths
        );
        let mut standalone = definition(TaskExecution::Standalone)?;
        assert!(resolve_definition(&mut standalone, Some(&project), None).is_err());
        Ok(())
    }

    #[test]
    fn podman_pins_the_selected_worker_without_native_access_tools()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut project = project()?;
        project.settings = ProjectSettings {
            environment: ProjectEnvironment::Podman {
                capability: "managed.fixture.worker".into(),
                operation: "workspace.execute".into(),
                generation: 2,
            },
            allow_changes: false,
            tool_assistant: None,
        };
        let inherited = TaskExecution::Project {
            expected_generation: 4,
        };
        let mut model = definition(inherited.clone())?;
        resolve_definition(&mut model, Some(&project), None)?;
        let [TaskTool::Process { capability }] = model.tools.as_slice() else {
            return Err("expected only the chosen worker".into());
        };
        assert!(
            matches!(model.paths.as_slice(),[path] if !path.write && path.path=="/projects/work")
        );
        let mut direct = definition(inherited.clone())?;
        direct.capability = capability.clone();
        resolve_definition(&mut direct, Some(&project), None)?;
        assert!(direct.tools.is_empty());
        assert_eq!(
            direct
                .execution
                .binding()
                .ok_or("missing worker binding")?
                .access,
            TaskProjectAccess::Read
        );
        let mut explicit = definition(TaskExecution::Explicit {
            expected_generation: 4,
            settings: project.settings.clone(),
            access: TaskProjectAccess::Read,
            tools: model.tools.clone(),
        })?;
        explicit.paths = vec![TaskPathAccess {
            path: "/projects/work/narrow".into(),
            write: false,
        }];
        assert!(resolve_definition(&mut explicit, Some(&project), None).is_err());
        let mut mixed = definition(TaskExecution::Explicit {
            expected_generation: 4,
            settings: project.settings.clone(),
            access: TaskProjectAccess::Read,
            tools: model
                .tools
                .iter()
                .cloned()
                .chain([TaskTool::ReadFile])
                .collect(),
        })?;
        assert!(resolve_definition(&mut mixed, Some(&project), None).is_err());
        project.settings.allow_changes = true;
        let mut writer = definition(inherited.clone())?;
        resolve_definition(&mut writer, Some(&project), None)?;
        assert!(matches!(writer.paths.as_slice(),[path] if path.write));
        if let ProjectEnvironment::Podman { operation, .. } = &mut project.settings.environment {
            *operation = "resource.manage".into();
        }
        assert!(resolve_definition(&mut definition(inherited)?, Some(&project), None).is_err());
        Ok(())
    }

    #[test]
    fn direct_process_does_not_silently_discard_an_explicit_tool_catalog()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut project = project()?;
        project.settings.environment = ProjectEnvironment::Process {
            capability: "cargo".into(),
            operation: "process.execute".into(),
            generation: 1,
        };
        let Some(TaskTool::Process { capability }) = process_tool(&project.settings.environment)?
        else {
            return Err("process capability absent".into());
        };
        let mut explicit = definition(TaskExecution::Explicit {
            expected_generation: 4,
            settings: project.settings.clone(),
            access: TaskProjectAccess::Write,
            tools: vec![TaskTool::WriteFile],
        })?;
        explicit.capability = capability.clone();
        assert!(resolve_definition(&mut explicit, Some(&project), None).is_err());
        let mut inherited = definition(TaskExecution::Project {
            expected_generation: 4,
        })?;
        inherited.capability = capability;
        resolve_definition(&mut inherited, Some(&project), None)?;
        assert!(inherited.tools.is_empty());
        assert_eq!(
            inherited
                .execution
                .binding()
                .ok_or("binding absent")?
                .access,
            TaskProjectAccess::Write
        );
        Ok(())
    }
}
