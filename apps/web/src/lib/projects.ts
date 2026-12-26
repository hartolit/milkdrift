import type { ProjectCommandRequest, ProjectDto, ProjectEnvironmentDto, ProjectPageDto, ProjectSettingsDto, TaskExecutionDto } from './protocol.generated';
import { assertCapacity, assertEditable, copy, type CanvasState } from './canvas';

export interface ProjectCatalog extends ProjectPageDto {
  cursor?: string;
  loading: boolean;
  error: string;
}

export function emptyCatalog(): ProjectCatalog {
  return { items: [], next_cursor: null, loading: false, error: '' };
}

// One in-memory project edit per authenticated connection, including an unconfirmed POST.
export interface ProjectDraft {
  id: string;
  generation: number | null;
  name: string;
  folder: string;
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

export function environmentLabel(environment: ProjectEnvironmentDto) {
  return environment.kind === 'host' ? 'Host file tools'
    : `Host process · ${environment.capability} · ${environment.operation} · generation ${environment.generation}`;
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
  if (project && canvas.tasks.some(task => task.definition.paths.length || task.definition.tools.length))
    throw new Error('Remove the selected tools or subfolders before changing projects. Your drawing is intact.');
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
