import type { ProjectCommandRequest, ProjectDto, ProjectEnvironmentChoiceDto, ProjectEnvironmentDto, ProjectPageDto, ProjectSettingsDto, ProjectToolAssistantDto, TaskCapabilityAuthoringDto, TaskExecutionDto, TaskProjectAccessDto, TaskSessionDto, TaskToolDto } from './protocol.generated';
import { assertCapacity, assertEditable, copy, type CanvasState } from './canvas';

export interface ProjectCatalog extends ProjectPageDto {
  cursor?: string;
  loading: boolean;
  error: string;
  environments: ProjectEnvironmentChoiceDto[];
  environmentError: string;
}

export function emptyCatalog(): ProjectCatalog {
  return { items: [], next_cursor: null, loading: false, error: '', environments: [], environmentError: '' };
}

// One in-memory project edit per authenticated connection, including an unconfirmed POST.
export interface ProjectDraft {
  id: string;
  generation: number | null;
  name: string;
  folder: string;
  // Only folders returned by the daemon may be sent back for a read check.
  choice?: { path: string; name?: string; checked: boolean };
  settings: ProjectSettingsDto;
  dirty: boolean;
  pending: ProjectCommandRequest | null;
}

export function projectDraft(project?: ProjectDto): ProjectDraft {
  return {
    id: project?.id ?? '', generation: project?.generation ?? null, name: project?.name ?? '', folder: project?.folder ?? '',
    settings: project ? copy(project.settings) : { environment: { kind: 'host' }, allow_changes: false },
    dirty: false, pending: null,
  };
}

export function environmentKey(environment: ProjectEnvironmentDto) {
  return environment.kind === 'host' ? 'host'
    : JSON.stringify([environment.kind, environment.capability, environment.operation, environment.generation]);
}

export function assistantKey(assistant?: ProjectToolAssistantDto) {
  return assistant ? JSON.stringify([assistant.capability, assistant.generation]) : '';
}

export function toolAssistants(session: TaskSessionDto) {
  return session.authoring
    .filter(model => model.category === 'model' && model.capability.operation === 'model.generate' && model.supports_file_tools)
    .map(({ capability, generation, label }) => {
      const setting = { capability: capability.id, generation };
      return { setting, value: assistantKey(setting), label: label === capability.id ? label : `${label} · ${capability.id}` };
    });
}

export function environmentLabel(environment: ProjectEnvironmentDto, label?: string) {
  if (environment.kind === 'host') return 'Host file tools';
  const kind = environment.kind === 'podman' ? 'Podman worker' : 'Trusted host process';
  const name = !label || label === environment.capability ? kind : label.startsWith(kind) ? label : `${kind} · ${label}`;
  return `${name} · ${environment.capability} · ${environment.operation} · generation ${environment.generation}`;
}

export function accessLabel(access: TaskProjectAccessDto) {
  return access === 'write' ? 'Read & write' : access === 'read' ? 'Read only' : 'No files';
}

export function toolLabel(tool: TaskToolDto) {
  return tool.kind === 'process' ? `${tool.capability.id} · ${tool.capability.operation}`
    : tool.kind === 'read_file' ? 'Read files' : 'Write files';
}

export function sameTools(left: TaskToolDto[], right: TaskToolDto[]) {
  return left.length === right.length && left.every((tool, i) => {
    const other = right[i];
    return tool.kind === other.kind && (tool.kind !== 'process' || other.kind === 'process'
      && tool.capability.id === other.capability.id && tool.capability.operation === other.capability.operation);
  });
}

// Defaults are still a request. Preview must resolve them to the same
// writable worker that is available for this project and model.
export function writableWorker(selection: TaskExecutionDto | undefined, project: ProjectDto | undefined, catalog: ProjectCatalog) {
  if (!project?.settings.allow_changes || project.availability !== 'available' || catalog.environmentError) return false;
  if (selection?.kind !== 'project' && selection?.kind !== 'explicit' && selection?.kind !== 'bound') return false;
  if (selection.kind === 'bound') {
    if (selection.binding.project_id !== project.id || selection.binding.generation !== project.generation) return false;
  } else if (selection.expected_generation !== project.generation) return false;
  const resolved = selection.kind === 'bound' ? selection.binding : selection.kind === 'explicit' ? selection : undefined;
  const { environment, allow_changes } = resolved?.settings ?? project.settings;
  if (environment.kind !== 'podman' || !allow_changes) return false;
  if (resolved && (resolved.access !== 'write' || !sameTools(resolved.tools, [{
    kind: 'process', capability: { id: environment.capability, operation: environment.operation },
  }]))) return false;
  return catalog.environments.some(item => item.available && environmentKey(item.environment) === environmentKey(environment));
}

// Delegation uses the project's worker even when the planner itself has no tools.
export function delegatedWorker(selection: TaskExecutionDto | undefined, project: ProjectDto | undefined, catalog: ProjectCatalog) {
  if (!project || !writableWorker(projectAccess(project.generation, 'project'), project, catalog)) return false;
  if (selection?.kind === 'project') return selection.expected_generation === project.generation;
  if (selection?.kind === 'bound') {
    const binding = selection.binding;
    if (binding.project_id !== project.id || binding.generation !== project.generation) return false;
    if (binding.access === 'write') return environmentKey(binding.settings.environment) === environmentKey(project.settings.environment)
      && writableWorker(selection, project, catalog);
  } else if (selection?.kind !== 'explicit' || selection.expected_generation !== project.generation) return false;
  const planner = selection.kind === 'bound' ? selection.binding : selection;
  return planner.access === 'none' && planner.settings.environment.kind === 'host'
    && !planner.settings.allow_changes && !planner.tools.length;
}
// A direct command has no model tools. A model receives just the selected worker.
export function workerChoices(offers: ProjectEnvironmentChoiceDto[], project: ProjectDto, executor?: TaskCapabilityAuthoringDto) {
  const modes = project.settings.allow_changes ? ['read', 'write'] as const : ['read'] as const;
  return offers.flatMap(({ environment, label, available, reason }) => {
    if (environment.kind !== 'podman') return [];
    const capability = { id: environment.capability, operation: environment.operation };
    const direct = executor?.capability.id === capability.id && executor.capability.operation === capability.operation
      && executor.generation === environment.generation;
    const compatible = direct || executor?.category === 'model' && executor.supports_tools;
    return modes.map(access => ({
      value: access + environmentKey(environment), label: `${accessLabel(access)} · ${environmentLabel(environment, label)}`,
      available: available && compatible, reason: !available ? reason ?? 'This worker is unavailable.'
        : !compatible ? 'Choose this worker or a model that supports tools as the executor.' : reason,
      selection: {
        kind: 'explicit', expected_generation: project.generation, access,
        settings: { environment: copy(environment), allow_changes: access === 'write' },
        tools: direct ? [] : [{ kind: 'process', capability }],
      } satisfies TaskExecutionDto,
    }));
  });
}

export function projectAccess(generation: number, mode: 'project' | 'none' | 'read' | 'write'): TaskExecutionDto {
  if (mode === 'project') return { kind: 'project', expected_generation: generation };
  return {
    kind: 'explicit', expected_generation: generation, access: mode,
    settings: { environment: { kind: 'host' }, allow_changes: mode === 'write' },
    tools: mode === 'write' ? [{ kind: 'read_file' }, { kind: 'write_file' }] : mode === 'read' ? [{ kind: 'read_file' }] : [],
  };
}

export function selectProject(canvas: CanvasState, catalog: ProjectCatalog, id: string) {
  assertEditable(canvas);
  if (canvas.target.kind !== 'new' || canvas.target.projectId === id) return;
  const project = catalog.items.find(item => item.id === id);
  if (id && !project) throw new Error('Refresh the project choices and choose an available folder.');
  if (project && canvas.tasks.some(({ definition }) => definition.paths.length || definition.tools.length
      || definition.execution?.kind === 'explicit' && definition.execution.settings.environment.kind === 'podman'))
    throw new Error('Remove the selected tools or subfolders before changing projects. Your drawing is intact.');
  if (project && !project.settings.allow_changes && canvas.tasks.some(({ definition }) =>
    definition.execution?.kind === 'explicit' && definition.execution.access === 'write'))
    throw new Error(`${project.name} is read-only. Change task access to read only or no project folder before switching. Your current project is unchanged.`);
  const tasks = canvas.tasks.map(task => {
    const definition = { ...task.definition };
    if (project) {
      // Changing a group must not opt a different draft into writing files.
      const previous = definition.execution;
      definition.execution = previous?.kind === 'explicit' ? { ...previous, expected_generation: project.generation }
        : projectAccess(project.generation, canvas.tasks.length > 1 ? 'none' : 'project');
    } else {
      delete definition.execution;
      definition.paths = [];
      definition.tools = [];
    }
    return { ...task, definition };
  });
  assertCapacity({ ...canvas, tasks });
  canvas.tasks = tasks;
  canvas.target.projectId = project?.id;
}
