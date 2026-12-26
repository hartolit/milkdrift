import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { afterEach, expect, it, vi } from 'vitest';
import App from '../App.svelte';
import { acceptedTask, delayedRead, session, workflow } from '../lib/canvas.test-fixtures';
import type { CreateWorkflowRequest, ProjectCommandRequest, ProjectDto, ProjectPreviewRequest, TaskDefinitionDto } from '../lib/protocol.generated';
import { DaemonClient, DaemonError } from '../lib/transport';

afterEach(() => {
  cleanup(); vi.restoreAllMocks(); window.localStorage.clear(); window.history.replaceState(null, '');
});
const click = async (name: string | RegExp) => fireEvent.click(await screen.findByRole('button', { name }));
const change = async (label: string, value: string) => fireEvent.change(await screen.findByLabelText(label), { target: { value } });
const input = async (label: string, value: string) => fireEvent.input(await screen.findByLabelText(label), { target: { value } });
const title = 'Inspect the existing measurements';
const project: ProjectDto = {
  id: 'project:one', generation: 1, name: 'Research', folder: '/work/research',
  availability: 'available', can_manage: true, settings: { environment: { kind: 'host' }, allow_changes: true },
};
const selection = { kind: 'project', expected_generation: 1 };

function resolved(definition: TaskDefinitionDto, generation = 1): TaskDefinitionDto {
  const folder = { requested: project.folder, physical: '/physical/research', identity: 'fixture' };
  const empty = definition.execution?.kind === 'explicit' && definition.execution.access === 'none';
  const paths = empty ? [] : [{ path: project.folder, write: true }];
  const tools: TaskDefinitionDto['tools'] = empty ? [] : [{ kind: 'read_file' }, { kind: 'write_file' }];
  return { ...definition, paths, tools, execution: { kind: 'bound', binding: {
    generation, paths, scopes: empty ? [] : [folder], folder, project_id: project.id, tools, access: empty ? 'none' : 'write',
    settings: empty ? { environment: { kind: 'host' }, allow_changes: false } : project.settings,
  } } };
}

async function connect(handle: (path: string, body?: unknown) => unknown) {
  const configured = { ...session(), can_manage_projects: true, can_inspect_projects: true };
  const stream = vi.spyOn(DaemonClient.prototype, 'stream').mockImplementation(async (_path, _event, signal) =>
    new Promise<void>(resolve => signal.addEventListener('abort', () => resolve(), { once: true })));
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string, body?: unknown) => {
    if (path === '/v1/session') return configured as T;
    if (path === '/v1/project-environments') return { items: [{ label: 'Host file tools', environment: { kind: 'host' }, available: true, reason: null }] } as T;
    return (handle(path, body) ?? { items: path.startsWith('/v1/projects?') ? [project] : [], next_cursor: null, truncated: false }) as T;
  });
  render(App);
  await click('Connect a daemon');
  await input('Daemon URL', 'http://127.0.0.1:10001');
  await input('Bearer credential', 'private-test-credential');
  await click('Connect');
  await screen.findByRole('heading', { name: 'Your workflows' });
  return { configured, request, refresh: async () => {
    stream.mock.calls[0][1]({ event: 'workflow_changed', data: '{}' });
    await new Promise(resolve => setTimeout(resolve, 0));
  } };
}

async function newProjectTask() {
  await click('New workflow');
  await input('What should this task do?', title);
  await change('Workflow project', project.id);
}

it('keeps new work optional, checks every project selection with the daemon and submits only the original intent', async () => {
  const { request } = await connect((path, body) => {
    if (path === '/v1/project-preview') return resolved((body as ProjectPreviewRequest).definition);
    if (path === '/v1/workflows') throw new Error('Unconfirmed reply');
  });
  await click('New workflow');
  await input('What should this task do?', title);
  expect(screen.getByRole('button', { name: 'Start workflow' })).toBeTruthy();
  await change('Workflow project', project.id);
  await click('+ Add task');
  await input('What should this task do?', 'Review the report');
  await click('Review project access');
  await screen.findByRole('button', { name: 'Start workflow' });
  expect(screen.getAllByText('Effective access · Read & write')).toHaveLength(2);
  expect(screen.getAllByText('Read files, Write files')).toHaveLength(2);
  expect(screen.getAllByText(/Write · \/work\/research → \/physical\/research/)).toHaveLength(2);
  const previews = request.mock.calls.filter(([path]) => path === '/v1/project-preview');
  expect(previews).toHaveLength(2);
  expect(previews[0][1]).toMatchObject({ project_id: project.id, definition: { execution: selection, authoring_generation: 3 } });
  expect(request.mock.calls.some(([path]) => path === '/v1/workflows')).toBe(false);
  await click('Start workflow');
  await screen.findByRole('button', { name: 'Replay exact submission' });
  const create = request.mock.calls.find(([path]) => path === '/v1/workflows')![1] as CreateWorkflowRequest;
  expect(create.project_id).toBe(project.id);
  expect(create.tasks.map(item => item.definition.execution)).toEqual([selection, selection]);
  expect(create.tasks[0].definition.paths).toEqual([]);
  expect(create.tasks[0].definition.tools).toEqual([]);
  await click('Replay exact submission');
  expect(request.mock.calls.filter(([path]) => path === '/v1/workflows').map(([, request]) => request)).toEqual([create, create]);
  expect(request.mock.calls.filter(([path]) => path === '/v1/project-preview')).toHaveLength(2);
});

it('refuses mismatched previews, invalidates a reviewed generation and retains explicit empty access on retry', async () => {
  let generation = 1, mismatch = true;
  const { request, refresh } = await connect((path, body) => {
    if (path.startsWith('/v1/projects?')) return { items: [{ ...project, generation }], next_cursor: null };
    if (path === '/v1/project-preview') return resolved((body as ProjectPreviewRequest).definition, mismatch ? 9 : generation);
  });
  await newProjectTask();
  await click('Review project access');
  await screen.findByText(/did not confirm the requested project/);
  expect(screen.queryByRole('button', { name: 'Start workflow' })).toBeNull();
  mismatch = false;
  await click('Back to draft');
  await change('Task access', 'none');
  await click('Review project access');
  await screen.findByRole('button', { name: 'Start workflow' });
  generation = 2;
  await refresh();
  await screen.findByText(/Project settings changed/);
  expect(screen.queryByRole('button', { name: 'Start workflow' })).toBeNull();
  await click('Back to draft');
  expect(screen.getByLabelText('What should this task do?')).toHaveProperty('value', title);
  await click('Use current project generation');
  await click('Review project access');
  const previews = request.mock.calls.filter(([path]) => path === '/v1/project-preview');
  expect(previews.at(-1)?.[1]).toMatchObject({ definition: { tools: [], paths: [], execution: {
    kind: 'explicit', expected_generation: 2, access: 'none', tools: [], settings: { environment: { kind: 'host' }, allow_changes: false },
  } } });
  expect(request.mock.calls.some(([path]) => path === '/v1/workflows')).toBe(false);
});

it('never carries an explicit subfolder grant into an unassociated workflow', async () => {
  const { request } = await connect((path) => {
    if (path === '/v1/project-preview') throw new DaemonError('forbidden', 'This scope is no longer available.', 403);
    if (path === '/v1/workflows') throw new Error('Unconfirmed reply');
  });
  await newProjectTask();
  await change('Task access', 'read');
  await input('Project subfolder', 'reports');
  await click('Review project access');
  await screen.findByText(/This scope is no longer available/);
  expect(request.mock.calls.find(([path]) => path === '/v1/project-preview')?.[1]).toMatchObject({
    definition: { paths: [{ path: '/work/research/reports', write: false }], execution: { access: 'read', tools: [{ kind: 'read_file' }] } },
  });
  await click('Back to draft');
  await change('Workflow project', '');
  await click('Start workflow');
  await screen.findByRole('button', { name: 'Replay exact submission' });
  const create = request.mock.calls.find(([path]) => path === '/v1/workflows')![1] as CreateWorkflowRequest;
  expect(create.project_id).toBeUndefined();
  expect(create.tasks[0].definition.execution).toBeUndefined();
  expect(create.tasks[0].definition.paths).toEqual([]);
  expect(create.tasks[0].definition.tools).toEqual([]);
});

it('preserves the guarded association for exact replay across navigation and sends no workflow edit', async () => {
  const existing = workflow();
  let replies = 0;
  const { request } = await connect((path, body) => {
    if (path.startsWith('/v1/workflows?')) return { items: [existing], next_cursor: null, truncated: false };
    if (path === '/v1/workflows/workflow-a') return { ...existing };
    if (path === '/v1/project-commands') {
      if (++replies === 1) throw new Error('Lost reply');
      existing.project_id = project.id;
      return { request_id: (body as ProjectCommandRequest).request_id, project, workflow_id: existing.id };
    }
    if (path.startsWith('/v1/project-receipts/')) throw new DaemonError('not_found', 'No receipt seen', 404);
  });
  await fireEvent.click(screen.getByRole('heading', { name: existing.title }).closest('button')!);
  await click('Workflow');
  await click('Group with a project');
  await change('Project', project.id);
  await click('Add workflow to project');
  await screen.findByText('Lost reply');
  await click('Back to work');
  await click(/Projects · Reply unconfirmed/);
  await click('Find project receipt');
  await screen.findByText('No receipt seen');
  await click('Replay exact project request');
  await screen.findByText(/Earlier tasks keep their permissions/);
  const writes = request.mock.calls.filter(([, body]) => body);
  expect(writes).toHaveLength(2);
  expect(writes[0][1]).toMatchObject({ command: { kind: 'associate', workflow_id: existing.id, project_id: project.id, expected_generation: 1 } });
  expect(writes[1][1]).toEqual(writes[0][1]);
  await click('Back to work');
  await screen.findByText('Project · Research');
});

it('preserves a queued project binding on a text edit even after defaults changed', async () => {
  const queued = acceptedTask();
  queued.definition = resolved(queued.definition);
  const existing = { ...workflow([queued]), project_id: project.id };
  const { request } = await connect(path => {
    if (path.startsWith('/v1/projects?')) return { items: [{ ...project, generation: 3 }], next_cursor: null };
    if (path.startsWith('/v1/workflows?')) return { items: [existing], next_cursor: null, truncated: false };
    if (path === '/v1/workflows/workflow-a') return existing;
    if (path.endsWith('/tasks/accepted-task')) return queued;
    if (path.endsWith('/changes')) throw new Error('Unconfirmed reply');
  });
  await fireEvent.click(screen.getByRole('heading', { name: existing.title }).closest('button')!);
  await click('Accepted task · queued');
  await click('Edit task');
  await input('What should this task do?', title);
  await click('Apply changes');
  await screen.findByRole('button', { name: 'Replay exact submission' });
  expect(request.mock.calls.some(([path]) => path === '/v1/project-preview')).toBe(false);
  expect(request.mock.calls.find(([path]) => path.endsWith('/changes'))?.[1]).toMatchObject({
    changes: [{ kind: 'revise', expected_version: queued.version, definition: {
      instructions: title, paths: queued.definition.paths, tools: queued.definition.tools, execution: queued.definition.execution,
    } }],
  });
});

it('drops project discovery and an unfinished edit immediately when the daemon withdraws access', async () => {
  const delayed = delayedRead<unknown>();
  let wait = false;
  const { configured, refresh } = await connect(path => {
    if (path.startsWith('/v1/projects?') && wait) return delayed.promise;
  });
  await click('Projects');
  await change('Project', project.id);
  await input('Project name', 'Updated selection');
  wait = true;
  await click('Refresh project choices');
  configured.can_manage_projects = false;
  configured.can_inspect_projects = false;
  await refresh();
  await waitFor(() => expect(screen.queryByRole('heading', { name: 'Projects' })).toBeNull());
  delayed.resolve({ items: [project], next_cursor: null });
  await waitFor(() => expect(screen.queryByText(/research|updated selection/i)).toBeNull());
  expect(screen.queryByLabelText('Filter by project')).toBeNull();
  expect(window.localStorage.getItem('milkdrift.connections.v1')).not.toContain(project.folder);
});

it('retains the unsaved defaults through a rename and rechecks them against the current generation', async () => {
  let current = project;
  const { request, refresh } = await connect((path, body) => {
    if (path.startsWith('/v1/projects?')) return { items: [current], next_cursor: null };
    if (path === '/v1/project-commands') {
      const { command, request_id } = body as ProjectCommandRequest;
      if (command.kind === 'rename') current = { ...current, generation: 2, name: command.name };
      else if (command.kind === 'settings') current = { ...current, generation: 4, settings: command.settings };
      return { request_id, project: current, workflow_id: null };
    }
  });
  await click('Projects');
  await change('Project', project.id);
  await input('Project name', 'Updated selection');
  await fireEvent.click(screen.getByLabelText('Allow project changes'));
  await click('Rename project');
  await screen.findByText('Saved Updated selection at generation 2.');
  expect(screen.getByLabelText('Allow project changes')).toHaveProperty('checked', false);
  current = { ...current, generation: 3, name: 'Another client' };
  await refresh();
  await screen.findByText(/This project changed while you were editing/);
  expect(screen.getByRole('button', { name: 'Save project settings' })).toHaveProperty('disabled', true);
  await click('Keep my choices for the current generation');
  await click('Save project settings');
  await screen.findByText('Saved Another client at generation 4.');
  const commands = request.mock.calls.filter(([path]) => path === '/v1/project-commands').map(([, body]) => (body as ProjectCommandRequest).command);
  expect(commands).toEqual([
    { kind: 'rename', expected_generation: 1, project_id: project.id, name: 'Updated selection' },
    { kind: 'settings', expected_generation: 3, project_id: project.id, settings: { environment: { kind: 'host' }, allow_changes: false } },
  ]);
});

it('loads the authorized project page and starts a fresh workflow search for each filter', async () => {
  const { request } = await connect(path => {
    if (path === '/v1/projects?limit=30') return { items: [], next_cursor: 'more' };
    if (path === '/v1/projects?limit=30&cursor=more') return { items: [project], next_cursor: null };
    if (path.startsWith('/v1/workflows?')) return { items: [], next_cursor: 'second', truncated: true };
  });
  await click('Next projects');
  await click('Next page');
  await change('Filter by project', project.id);
  expect(request.mock.calls.some(([path]) => path === '/v1/workflows?limit=50&search=&project_id=project%3Aone')).toBe(true);
  await change('Filter by project', 'unassociated');
  expect(request.mock.calls.some(([path]) => path === '/v1/workflows?limit=50&search=&earlier=true')).toBe(true);
});
