import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import { afterEach, expect, it, vi } from 'vitest';
import App from '../App.svelte';
import { acceptedTask, checkPort, delayedRead, session, worker, workerEnvironment, workerOffer, workflow } from '../lib/canvas.test-fixtures';
import type { CreateWorkflowRequest, ProjectCommandRequest, ProjectDto, ProjectPreviewRequest, TaskDefinitionDto, TaskSessionDto } from '../lib/protocol.generated';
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
const reader = { ...session().authoring[0], capability: { id: 'reader', operation: 'model.generate' },
  supports_actions: false, generation: 7, label: 'Small model' };
const assistant = { capability: reader.capability.id, generation: reader.generation };
const host = { label: 'Host file tools', environment: { kind: 'host' }, available: true, reason: null };
const selectOption = async (label: string, name: RegExp) => change(label, (await screen.findByRole('option', { name }) as HTMLOptionElement).value);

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

async function connect(handle: (path: string, body?: unknown) => unknown, choices: Partial<TaskSessionDto> = {}) {
  const configured = { ...session(), can_manage_projects: true, can_inspect_projects: true, ...choices };
  const stream = vi.spyOn(DaemonClient.prototype, 'stream').mockImplementation(async (_path, _event, signal) =>
    new Promise<void>(resolve => signal.addEventListener('abort', () => resolve(), { once: true })));
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string, body?: unknown) => {
    if (path === '/v1/session') return { ...configured } as T;
    if (path === '/v1/project-environments') return (handle(path) ?? { items: [host] }) as T;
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

const workerProject = { ...project, settings: { environment: workerEnvironment, allow_changes: true } };

it('offers only file-capable models and keeps the selected assistant through an unconfirmed reply and other edits', async () => {
  let current = project;
  const { request } = await connect((path, body) => {
    if (path.startsWith('/v1/projects?')) return { items: [current], next_cursor: null };
    if (path !== '/v1/project-commands') return;
    const { command, request_id } = body as ProjectCommandRequest;
    if (command.kind !== 'settings') throw new Error('Expected project settings');
    if (current.generation === 1) {
      current = { ...current, generation: 2, settings: command.settings };
      return { request_id, project: { ...current, settings: project.settings }, workflow_id: null };
    }
    if (command.expected_generation === current.generation) current = { ...current, generation: current.generation + 1, settings: command.settings };
    return { request_id, project: current, workflow_id: null };
  }, { authoring: [reader, worker, { ...session().authoring[0], supports_file_tools: false }] });
  await click('Projects');
  await change('Project', project.id);
  const choices = screen.getByLabelText('Tool assistant');
  expect(choices).toHaveProperty('value', '');
  expect(within(choices).getAllByRole('option').map(item => item.textContent)).toEqual(['Off', 'Small model · reader']);
  await selectOption('Tool assistant', /Small model/);
  expect(screen.getByText(/read the project folder directly on Studio A/)).toBeTruthy();
  await click('Save project settings');
  await screen.findByText(/reply did not confirm this project request/);
  expect(choices).toHaveProperty('disabled', true);
  await click('Replay exact project request');
  await screen.findByText('Saved Research at generation 2.');
  await waitFor(() => expect(screen.getByLabelText('Allow project changes')).toHaveProperty('disabled', false));
  await fireEvent.click(screen.getByLabelText('Allow project changes'));
  await click('Save project settings');
  await screen.findByText('Saved Research at generation 3.');
  await waitFor(() => expect(screen.getByLabelText('Tool assistant')).toHaveProperty('disabled', false));
  await change('Tool assistant', '');
  await click('Save project settings');
  await screen.findByText('Saved Research at generation 4.');
  const saved = request.mock.calls.filter(([path]) => path === '/v1/project-commands').map(([, body]) => body as ProjectCommandRequest);
  expect(saved[0]).toEqual(saved[1]);
  expect(saved[0].command).toMatchObject({ settings: { ...project.settings, tool_assistant: assistant } });
  expect(saved[2].command).toMatchObject({ settings: { ...project.settings, allow_changes: false, tool_assistant: assistant } });
  expect(current.settings).toEqual({ ...project.settings, allow_changes: false });
});

it.each([true, false])('keeps an unavailable assistant until the owner changes it (replacement available: %s)', async replacement => {
  const stale = { ...project, settings: { ...project.settings, tool_assistant: { ...assistant, generation: 6 } } };
  await connect(path => path.startsWith('/v1/projects?') ? { items: [stale], next_cursor: null } : undefined,
    { authoring: replacement ? [reader] : [worker] });
  await click('Projects');
  await change('Project', project.id);
  expect(screen.getByRole('option', { name: /reader · generation 6 · unavailable/ })).toHaveProperty('selected', true);
  await fireEvent.click(screen.getByLabelText('Allow project changes'));
  expect(screen.getByRole('button', { name: 'Save project settings' })).toHaveProperty('disabled', true);
  await selectOption('Tool assistant', replacement ? /Small model/ : /^Off$/);
  expect(screen.getByLabelText('Tool assistant')).toHaveProperty('value', replacement ? JSON.stringify(['reader', 7]) : '');
  expect(screen.getByRole('button', { name: 'Save project settings' })).toHaveProperty('disabled', false);
});

function workerPreview(body: unknown) {
  const { definition } = body as ProjectPreviewRequest;
  const { execution } = resolved(definition);
  if (execution?.kind !== 'bound') throw new Error('Missing fixture binding');
  const tools = [{ kind: 'process' as const, capability: worker.capability }];
  return { ...definition, paths: execution.binding.paths, tools, execution: { kind: 'bound' as const,
    binding: { ...execution.binding, settings: workerProject.settings, tools } } };
}

it('runs checks directly by request, keeps the goal and refuses a preview missing the check', async () => {
  const model = session().authoring[0];
  model.outputs.push(checkPort);
  let mismatch = true;
  const { request } = await connect((path, body) => {
    if (path.startsWith('/v1/projects?')) return { items: [workerProject], next_cursor: null };
    if (path === '/v1/project-environments') return { items: [workerOffer] };
    if (path === '/v1/project-preview') {
      const preview = workerPreview(body);
      if (mismatch) preview.outputs = {};
      return preview;
    }
    if (path === '/v1/workflows') throw new Error('Lost reply');
  }, { authoring: [model] });
  await newProjectTask();
  const checks = () => screen.getByRole('checkbox', { name: 'Run project checks' });
  const delegate = () => screen.getByLabelText('Delegate this workflow');
  expect(checks()).toHaveProperty('checked', false);
  await fireEvent.click(delegate());
  await fireEvent.click(checks());
  expect(checks()).toHaveProperty('checked', true);
  await fireEvent.click(delegate());
  expect(checks()).toHaveProperty('checked', true);
  expect(screen.getByText(/worker image needs the Milkdrift project helper/)).toBeTruthy();
  await click('Review project access');
  await screen.findByText(/did not confirm the requested project/);
  expect(screen.queryByRole('button', { name: 'Start workflow' })).toBeNull();
  await click('Back to draft');
  expect(checks()).toHaveProperty('checked', true);
  mismatch = false;
  await click('Review project access');
  await screen.findByText(/Project checks must pass/);
  await click('Start workflow');
  await screen.findByRole('button', { name: 'Replay exact submission' });
  const requestBody = request.mock.calls.find(([path]) => path === '/v1/workflows')![1] as CreateWorkflowRequest;
  expect(requestBody.tasks).toHaveLength(1);
  expect(requestBody.tasks[0].definition).toMatchObject({
    instructions: title, actions: null, execution: selection, inputs: {}, tools: [],
    outputs: { project_check: { required: true, media_type: 'application/vnd.milkdrift.project-check.v1+json', max_bytes: 1024 } },
  });
});

it.each(['project', 'none'])('requires the final check without giving the planner a receipt, with %s access', async access => {
  const model = session().authoring[0];
  model.outputs.push(checkPort);
  let mismatch = true;
  const { request } = await connect((path, body) => {
    if (path.startsWith('/v1/projects?')) return { items: [{ ...workerProject, settings: { ...workerProject.settings, tool_assistant: assistant } }], next_cursor: null };
    if (path === '/v1/project-environments') return { items: [workerOffer] };
    if (path === '/v1/project-preview') {
      const { definition } = body as ProjectPreviewRequest;
      const preview = access === 'none' ? resolved(definition) : workerPreview(body);
      if (preview.execution?.kind === 'bound') preview.execution.binding.settings = { ...preview.execution.binding.settings, tool_assistant: assistant };
      if (mismatch) preview.actions = { automatic_repair: true };
      return preview;
    }
    if (path === '/v1/workflows') throw new Error('Lost reply');
  }, { authoring: [model, reader] });
  await newProjectTask();
  const checks = () => screen.getByLabelText('Run project checks');
  const delegate = () => screen.getByLabelText('Delegate this workflow');
  if (access === 'none') {
    await change('Task access', 'none');
    expect(screen.queryByLabelText('Run project checks')).toBeNull();
    await fireEvent.click(delegate());
    await fireEvent.click(checks());
  } else {
    await fireEvent.click(checks());
    await fireEvent.click(delegate());
  }
  expect(checks()).toHaveProperty('checked', true);
  expect(screen.getByText(/The final task can edit the project/)).toBeTruthy();
  await click('Review project access');
  await screen.findByText(/did not confirm the requested project/);
  expect(screen.queryByRole('button', { name: 'Start workflow' })).toBeNull();
  await click('Back to draft');
  expect(checks()).toHaveProperty('checked', true);
  mismatch = false;
  await click('Review project access');
  const notice = await screen.findByText(/It must pass the installed project check/);
  const disclosure = screen.getByText(/The planner can send it the goal/);
  expect(disclosure.textContent).toContain(reader.label);
  expect(disclosure.textContent).toContain(project.folder);
  expect(disclosure.textContent).toContain('directly on Studio A, even with Podman');
  expect(disclosure.textContent).toContain('cannot run commands, edit files or sign off on checks');
  expect(notice.textContent).toContain(project.folder);
  expect(notice.textContent).toContain(worker.capability.id);
  await click('Start workflow');
  await screen.findByRole('button', { name: 'Replay exact submission' });
  const submitted = request.mock.calls.find(([path]) => path === '/v1/workflows')![1] as CreateWorkflowRequest;
  const preview = request.mock.calls.find(([path]) => path === '/v1/project-preview')![1] as ProjectPreviewRequest;
  expect(submitted.tasks).toHaveLength(1);
  expect(submitted.finish_when_settled).toBe(true);
  const planner = submitted.tasks[0].definition;
  expect(planner).toEqual(preview.definition);
  expect(planner.actions).toEqual({ automatic_repair: true, require_project_check: true });
  expect(planner.outputs).toEqual({});
  expect(planner.execution).toEqual(access === 'project' ? selection : {
    kind: 'explicit', expected_generation: 1, tools: [], access: 'none',
    settings: { environment: { kind: 'host' }, allow_changes: false },
  });
});

it('preserves delegated checks when the planner access changes and lets the author remove only the check', async () => {
  const model = session().authoring[0];
  model.outputs.push(checkPort);
  const { request } = await connect((path, body) => {
    if (path.startsWith('/v1/projects?')) return { items: [workerProject], next_cursor: null };
    if (path === '/v1/project-environments') return { items: [workerOffer] };
    if (path === '/v1/project-preview') return workerPreview(body);
  }, { authoring: [model] });
  await newProjectTask();
  await fireEvent.click(screen.getByLabelText('Delegate this workflow'));
  await fireEvent.click(screen.getByLabelText('Run project checks'));
  await selectOption('Task access', /Read only · Podman worker/);
  expect(screen.getByLabelText('Run project checks')).toHaveProperty('checked', true);
  await click('Review project access');
  expect(screen.getByRole('alert').textContent).toContain('Project defaults');
  expect(request.mock.calls.some(([path]) => path === '/v1/project-preview')).toBe(false);
  await fireEvent.click(screen.getByLabelText('Run project checks'));
  await change('Task access', 'project');
  await click('Review project access');
  await screen.findByRole('button', { name: 'Start workflow' });
  const preview = request.mock.calls.find(([path]) => path === '/v1/project-preview')![1] as ProjectPreviewRequest;
  expect(preview.definition.actions).toEqual({ automatic_repair: true });
  expect(preview.definition.outputs).toEqual({});
});

it('keeps checks visible through incompatible access or model changes and permits explicit recovery', async () => {
  const model = session().authoring[0];
  model.outputs.push(checkPort);
  const other = { ...model, capability: { ...model.capability, id: 'plain' }, label: 'Plain model', supports_tools: false };
  const { request } = await connect((path, body) => {
    if (path === '/v1/project-environments') return { items: [workerOffer] };
    if (path === '/v1/project-preview') return workerPreview(body);
  }, { authoring: [model, other], capabilities: [model.capability, other.capability] });
  await newProjectTask();
  await selectOption('Model or agent', /Research model/);
  expect(screen.queryByLabelText('Run project checks')).toBeNull();
  await selectOption('Task access', /Read only · Podman worker/);
  expect(screen.queryByLabelText('Run project checks')).toBeNull();
  await selectOption('Task access', /Read & write · Podman worker/);
  await fireEvent.click(screen.getByLabelText('Run project checks'));
  await selectOption('Model or agent', /Plain model/);
  expect(screen.getByLabelText('Run project checks')).toHaveProperty('checked', true);
  await click('Review project access');
  expect(screen.getByRole('alert').textContent).toContain('Choose a model');
  await selectOption('Model or agent', /Research model/);
  await change('Task access', 'none');
  await click('Review project access');
  expect(screen.getByRole('alert').textContent).toContain('read and write');
  expect(request.mock.calls.some(([path]) => path === '/v1/project-preview')).toBe(false);
  await selectOption('Task access', /Read & write · Podman worker/);
  expect(screen.getByLabelText('Run project checks')).toHaveProperty('checked', true);
  await fireEvent.click(screen.getByLabelText('Run project checks'));
  await click('Review project access');
  await screen.findByRole('button', { name: 'Start workflow' });
  const preview = request.mock.calls.find(([path]) => path === '/v1/project-preview')![1] as ProjectPreviewRequest;
  expect(preview.definition.outputs).toEqual({});
  expect(preview.definition.instructions).toBe(title);
});

it('cannot start checks by connecting results or stop them by removing the last connection', async () => {
  const model = session().authoring[0];
  model.outputs.push(checkPort);
  const { request } = await connect((path, body) => {
    if (path.startsWith('/v1/projects?')) return { items: [workerProject], next_cursor: null };
    if (path === '/v1/project-environments') return { items: [workerOffer] };
    if (path === '/v1/project-preview') return workerPreview(body);
  }, { authoring: [model] });
  await newProjectTask();
  await click('New task');
  await input('What should this task do?', 'Review measurements');
  await click(`Connect from ${title}`);
  expect(screen.queryByRole('option', { name: /project check/i })).toBeNull();
  await click(`${title} · Unsaved changes`);
  await fireEvent.click(screen.getByLabelText('Run project checks'));
  await click(`Connect from ${title}`);
  await selectOption('Destination task', /Review measurements/);
  await change('Result to use', 'final_text');
  await fireEvent.click(screen.getByLabelText('Continue if this optional result is absent'));
  await selectOption('Result to use', /Project check receipt/);
  expect(screen.queryByLabelText('Continue if this optional result is absent')).toBeNull();
  await click('Connect');
  await click(`${title} · Unsaved changes`);
  expect(screen.getByLabelText('Run project checks')).toHaveProperty('disabled', true);
  await click('Review measurements · Unsaved changes');
  await fireEvent.click(screen.getByText('Required result'));
  await click('Remove connection');
  await click(`${title} · Unsaved changes`);
  expect(screen.getByLabelText('Run project checks')).toHaveProperty('disabled', false);
  expect(screen.getByLabelText('Run project checks')).toHaveProperty('checked', true);
  await click('Review project access');
  await screen.findByRole('button', { name: 'Start workflow' });
  const previews = request.mock.calls.filter(([path]) => path === '/v1/project-preview').map(([, body]) => (body as ProjectPreviewRequest).definition);
  expect(previews[0].outputs.project_check).toMatchObject({ required: true, max_bytes: 1024 });
  expect(previews[1].outputs).toEqual({});
});

it('retains the request when a worker disappears and offers a way back to ordinary work', async () => {
  const model = session().authoring[0];
  model.outputs.push(checkPort);
  let available = true;
  const { request, refresh } = await connect(path => {
    if (path.startsWith('/v1/projects?')) return { items: [workerProject], next_cursor: null };
    if (path === '/v1/project-environments') return { items: available ? [workerOffer] : [] };
  }, { authoring: [model] });
  await newProjectTask();
  await fireEvent.click(screen.getByLabelText('Run project checks'));
  available = false;
  await refresh();
  await screen.findByText(/This worker generation or access mode is unavailable/);
  await click('Review project access');
  expect(screen.getByRole('alert').textContent).toContain('read and write');
  expect(screen.getByLabelText('Run project checks')).toHaveProperty('checked', true);
  expect(request.mock.calls.some(([path]) => path === '/v1/project-preview')).toBe(false);
  await fireEvent.click(screen.getByLabelText('Run project checks'));
  expect(screen.queryByLabelText('Run project checks')).toBeNull();
  expect(screen.getByLabelText('Delegate this workflow')).toHaveProperty('disabled', false);
  expect(screen.getByLabelText('What should this task do?')).toHaveProperty('value', title);
});

it('starts a draft from a saved project and still requires a review before sending it', async () => {
  const { request } = await connect((path, body) => {
    if (path === '/v1/project-preview') return resolved((body as ProjectPreviewRequest).definition);
  });
  await click('Projects');
  await change('Project', project.id);
  await click('New workflow in this project');
  expect(await screen.findByLabelText('Workflow project')).toHaveProperty('value', project.id);
  expect(screen.getByLabelText('Task access')).toHaveProperty('value', 'project');
  expect(document.activeElement).toBe(screen.getByLabelText('What should this task do?'));
  await input('What should this task do?', title);
  await click('Review project access');
  await screen.findByText('Effective access · Read & write');
  expect(request.mock.calls.find(([path]) => path === '/v1/project-preview')?.[1]).toMatchObject({
    project_id: project.id, definition: { execution: selection, instructions: title },
  });
  expect(request.mock.calls.some(([path]) => path === '/v1/workflows')).toBe(false);
  await click('Back to draft');
  await change('Task access', 'none');
  await click('Projects');
  await click('Resume workflow draft');
  expect(await screen.findByLabelText('Task access')).toHaveProperty('value', 'none');
  expect(screen.getByLabelText('What should this task do?')).toHaveProperty('value', title);
});

it('distinguishes each task’s attached copies and answers from its project folder permissions', async () => {
  const { request } = await connect((path, body) => {
    if (path === '/v1/task-inputs') return { input_id: 'uploaded-notes', name: 'workshop-notes.md' };
    if (path === '/v1/project-preview') return resolved((body as ProjectPreviewRequest).definition);
  });
  await newProjectTask();
  await change('Task access', 'none');
  expect(screen.getByText(/Attached inputs still go to this task/)).toBeTruthy();
  await click('Attach file');
  const file = { name: 'workshop-notes.md', size: 5, arrayBuffer: async () => new TextEncoder().encode('Notes').buffer };
  await fireEvent.change(screen.getByLabelText('Attach text file'), { target: { files: [file] } });
  await screen.findByRole('button', { name: 'Connect from workshop-notes.md' });
  await click('New task');
  await input('What should this task do?', 'Write the report');
  await click(`Connect from ${title}`);
  await selectOption('Destination task', /Write the report/);
  await change('Result to use', 'final_text');
  await click('Connect');
  await click('Review project access');
  const first = within(await screen.findByRole('region', { name: title }));
  const second = within(screen.getByRole('region', { name: 'Write the report' }));
  expect(first.getByText('Copy of workshop-notes.md')).toBeTruthy();
  expect(first.getByText('Effective access · No project folder access')).toBeTruthy();
  expect(first.getByText('Technical details').closest('details')?.open).toBe(false);
  expect(first.getByText(/model.generate/).closest('details')).toBeTruthy();
  expect(second.queryByText(/workshop-notes.md/)).toBeNull();
  expect(second.getByText(`Answer from “${title}”`)).toBeTruthy();
  expect(second.getByText('Effective access · Read & write')).toBeTruthy();
  expect(second.getByText(/can change real files/).closest('details')).toBeNull();
  expect(request.mock.calls.some(([path]) => path === '/v1/workflows')).toBe(false);
});

it('reviews the correction’s retained permissions and only names readable captured files', async () => {
  const original = acceptedTask();
  original.state = 'completed';
  original.definition = resolved(original.definition);
  const accepted = original.definition.execution;
  if (accepted?.kind === 'bound') accepted.binding.settings = { ...accepted.binding.settings, tool_assistant: assistant };
  original.definition.actions = { automatic_repair: true };
  original.definition.inputs = {
    file: { kind: 'inline', value: { kind: 'uploaded', input_id: 'accepted-file' } },
    hidden: { kind: 'inline', value: { kind: 'uploaded', input_id: 'other-file' } },
  };
  original.inline_inputs.file = { availability: 'available', value: { restricted: false, kind: 'text_file',
    name: 'schedule.md', text: 'Original schedule', text_truncated: false, digest: 'file-digest', artifact_id: null } };
  original.inline_inputs.hidden = { availability: 'restricted', value: null };
  const existing = { ...workflow([original]), project_id: project.id };
  const { request } = await connect((path, body) => {
    if (path.startsWith('/v1/workflows?')) return { items: [existing], next_cursor: null, truncated: false };
    if (path === '/v1/workflows/workflow-a') return existing;
    if (path.endsWith('/tasks/accepted-task')) return original;
    if (path === '/v1/project-preview') return resolved((body as ProjectPreviewRequest).definition);
  });
  await fireEvent.click(screen.getByRole('heading', { name: existing.title }).closest('button')!);
  await click('Accepted task · completed');
  await click('Create correction');
  expect(screen.getByText(/Can change files in/).textContent).toContain(project.folder);
  expect(screen.getByText(/Accepted proposals can run automatically/).textContent).toContain('Automatic format retries');
  await input('What should this task do?', 'Check the start time again');
  await click('Review project access');
  await screen.findByRole('button', { name: 'Run correction' });
  const sent = request.mock.calls.find(([path]) => path === '/v1/project-preview')![1] as ProjectPreviewRequest;
  expect(sent.definition.execution).not.toHaveProperty('settings.tool_assistant');
  const review = within(screen.getByRole('region', { name: 'Correction: Accepted task' }));
  expect(review.getByText('Copy of schedule.md')).toBeTruthy();
  expect(review.getByText('Attached input · Name unavailable')).toBeTruthy();
  expect(review.queryByText(/other-file|Original schedule/)).toBeNull();
  expect(review.getByText('Effective access · Read & write')).toBeTruthy();
  expect(request.mock.calls.some(([path]) => path.endsWith('/changes'))).toBe(false);
});

it('explains how to use attached inputs when the model cannot use project file tools', async () => {
  const [model] = session().authoring;
  const { request } = await connect((path, body) => {
    if (path === '/v1/project-preview') return resolved((body as ProjectPreviewRequest).definition);
  }, { authoring: [{ ...model, supports_actions: false, supports_tools: false, supports_file_tools: false }] });
  await newProjectTask();
  expect(screen.getByText(/This model cannot use host file tools/)).toBeTruthy();
  expect(screen.getByRole('option', { name: /Read files only/ })).toHaveProperty('disabled', true);
  expect(screen.queryByText('Tools & autonomy')).toBeNull();
  await change('Task access', 'none');
  await click('Review project access');
  await screen.findByText('Effective access · No project folder access');
  expect(request.mock.calls.find(([path]) => path === '/v1/project-preview')?.[1]).toMatchObject({
    definition: { execution: { kind: 'explicit', access: 'none', tools: [] } },
  });
});

it('refuses a substituted assistant for a no-tools planner and keeps the assistant out of explicit task settings', async () => {
  const configured = { ...project, settings: { ...project.settings, tool_assistant: assistant } };
  const { request } = await connect((path, body) => {
    if (path.startsWith('/v1/projects?')) return { items: [configured], next_cursor: null };
    if (path !== '/v1/project-preview') return;
    const preview = resolved((body as ProjectPreviewRequest).definition);
    if (preview.actions && preview.execution?.kind === 'bound') preview.execution.binding.settings.tool_assistant = { ...assistant, generation: 8 };
    return preview;
  }, { authoring: [session().authoring[0], reader] });
  await newProjectTask();
  await change('Task access', 'none');
  await click('Review project access');
  await screen.findByRole('button', { name: 'Start workflow' });
  expect(screen.queryByText(/Tool assistant/)).toBeNull();
  await click('Back to draft');
  await fireEvent.click(screen.getByLabelText('Delegate this workflow'));
  await click('Review project access');
  await screen.findByText(/did not confirm the project’s tool assistant/);
  expect(screen.queryByRole('button', { name: 'Start workflow' })).toBeNull();
  const previews = request.mock.calls.filter(([path]) => path === '/v1/project-preview');
  expect(previews).toHaveLength(2);
  for (const [, body] of previews) expect((body as ProjectPreviewRequest).definition.execution).not.toHaveProperty('settings.tool_assistant');
});

it('flags an unavailable assistant at delegation review and keeps it out of a narrower folder', async () => {
  const configured = { ...project, settings: { ...project.settings, tool_assistant: assistant } };
  await connect((path, body) => {
    if (path.startsWith('/v1/projects?')) return { items: [configured], next_cursor: null };
    if (path !== '/v1/project-preview') return;
    const { definition } = body as ProjectPreviewRequest;
    const preview = resolved(definition);
    if (preview.execution?.kind === 'bound') {
      if (definition.paths.length) preview.execution.binding.paths = preview.paths = definition.paths;
      else preview.execution.binding.settings = configured.settings;
    }
    return preview;
  });
  await newProjectTask();
  await fireEvent.click(screen.getByLabelText('Delegate this workflow'));
  await click('Review project access');
  await screen.findByText(/tool assistant is unavailable/);
  expect(screen.queryByRole('button', { name: 'Start workflow' })).toBeNull();
  await click('Back to draft');
  await change('Task access', 'write');
  await input('Project subfolder', 'reports');
  await click('Review project access');
  await screen.findByRole('button', { name: 'Start workflow' });
  expect(screen.queryByText(/tool assistant/i)).toBeNull();
  expect(screen.getByText(/Write · .*reports/)).toBeTruthy();
});

it('reviews proposal authority separately from file access and refuses a changed repair setting', async () => {
  let mismatch = false;
  const { request } = await connect((path, body) => {
    if (path !== '/v1/project-preview') return;
    const result = resolved((body as ProjectPreviewRequest).definition);
    if (mismatch) result.actions = { automatic_repair: false };
    return result;
  });
  await newProjectTask();
  await change('Task access', 'none');
  await fireEvent.click(screen.getByLabelText('Delegate this workflow'));
  expect(screen.queryByText('Tools & autonomy')).toBeNull();
  expect(screen.getByLabelText('Task access')).toHaveProperty('value', 'none');
  await fireEvent.click(screen.getByLabelText('Retry proposals with an invalid format'));
  await click('Review project access');
  await screen.findByText(/Automatic format retries are off/);
  expect(request.mock.calls.find(([path]) => path === '/v1/project-preview')?.[1]).toMatchObject({
    definition: { actions: { automatic_repair: false }, paths: [], tools: [],
      execution: { kind: 'explicit', access: 'none', tools: [] } },
  });
  await click('Back to draft');
  await fireEvent.click(screen.getByLabelText('Retry proposals with an invalid format'));
  await click('Review project access');
  await screen.findByText(/Automatic format retries are on/);
  await click('Back to draft');
  mismatch = true;
  await click('Review project access');
  await screen.findByText(/did not confirm the requested project/);
  expect(screen.queryByRole('button', { name: 'Start workflow' })).toBeNull();
  expect(request.mock.calls.some(([path]) => path === '/v1/workflows')).toBe(false);
});

it('adds a project to an unassigned draft only by request and never redirects it to another folder', async () => {
  const second = { ...project, id: 'two', name: 'Another project', folder: '/work/other' };
  await connect(path => {
    if (path.startsWith('/v1/projects?')) return { items: [project, second], next_cursor: null };
  });
  await click('New workflow');
  await input('What should this task do?', title);
  await click('Projects');
  await change('Project', project.id);
  await click('Back to work');
  expect(screen.getByLabelText('Workflow project')).toHaveProperty('value', '');
  await click('Projects');
  await click('Use this project in draft');
  expect(screen.getByLabelText('Workflow project')).toHaveProperty('value', project.id);
  await click('Projects');
  await change('Project', second.id);
  expect(screen.queryByRole('button', { name: 'Use this project in draft' })).toBeNull();
  await click('Resume workflow draft');
  expect(screen.getByLabelText('Workflow project')).toHaveProperty('value', project.id);
  expect(screen.getByLabelText('What should this task do?')).toHaveProperty('value', title);
});

it('does not offer project authoring without permission to create workflows', async () => {
  await connect(() => undefined, { can_create: false });
  await click('Projects');
  await change('Project', project.id);
  expect(screen.queryByRole('button', { name: 'New workflow in this project' })).toBeNull();
});

it('distinguishes a read-only Podman attachment from a trusted process and explains unavailable generations', async () => {
  let offered = true;
  const { request } = await connect(path => {
    if (path === '/v1/project-environments') return { items: [host, {
      label: 'Analysis', available: true, reason: null, environment: { kind: 'process', capability: 'lab', operation: 'process.execute', generation: 3 },
    }, offered ? workerOffer : { ...workerOffer, available: false, reason: 'The worker is draining.' }] };
    if (path === '/v1/project-commands') throw new DaemonError('unavailable', 'Check the worker installation.', 409);
  });
  await click('Projects');
  await input('Existing daemon folder', project.folder);
  await input('Project name', 'Lab');
  await selectOption('Execution environment', /Trusted host process.*generation 3/);
  expect(screen.getByRole('button', { name: 'Attach project' })).toHaveProperty('disabled', true);
  await selectOption('Execution environment', /Podman worker.*generation 7/);
  expect(screen.getByText(workerOffer.reason)).toBeTruthy();
  expect(screen.getByText('/project').parentElement?.textContent).toContain('mounted read only');
  await click('Attach project');
  await screen.findByText('Check the worker installation.');
  expect(request.mock.calls.find(([path]) => path === '/v1/project-commands')?.[1]).toMatchObject({
    command: { kind: 'attach', folder: project.folder, settings: { environment: workerEnvironment, allow_changes: false } },
  });
  await fireEvent.click(screen.getByLabelText('Allow project changes'));
  expect(screen.getByText('/project').parentElement?.textContent).toContain('mounted read and write');
  expect(screen.getByText(/can change real files on Studio A/)).toBeTruthy();
  offered = false;
  await click('Refresh project choices');
  await screen.findByText(/The worker is draining/);
  expect(screen.getByRole('option', { name: /Podman worker.*unavailable/ })).toHaveProperty('disabled', true);
  expect(screen.getByRole('button', { name: 'Attach project' })).toHaveProperty('disabled', true);
  await selectOption('Execution environment', /Host file tools/);
  expect(screen.getByRole('button', { name: 'Attach project' })).toHaveProperty('disabled', false);
});

it('narrows a writable project to the worker alone and rejects a substituted worker generation or lost offer', async () => {
  let changed = true, available = true;
  const { request, refresh } = await connect((path, body) => {
    if (path.startsWith('/v1/projects?')) return { items: [{ ...project, settings: { environment: workerEnvironment, allow_changes: true } }], next_cursor: null };
    if (path === '/v1/project-environments') return { items: [host, { ...workerOffer, available, reason: available ? null : 'Worker permission removed.' }] };
    if (path === '/v1/project-preview') {
      const { definition: draft } = body as ProjectPreviewRequest;
      const { execution } = resolved(draft);
      if (execution?.kind !== 'bound') throw new Error('Missing fixture binding');
      const tools = [{ kind: 'process', capability: worker.capability }];
      const settings = { environment: { ...workerEnvironment, generation: changed ? 8 : 7 }, allow_changes: false };
      const paths = [{ path: project.folder, write: false }];
      return { ...draft, tools, paths, execution: { kind: 'bound', binding: { ...execution.binding, settings, tools, paths, access: 'read' } } };
    }
  });
  await newProjectTask();
  await selectOption('Task access', /Read only · Podman worker.*generation 7/);
  expect(screen.queryByLabelText('Project subfolder')).toBeNull();
  await click('Review project access');
  await screen.findByText(/did not confirm the requested project/);
  expect(screen.queryByRole('button', { name: 'Start workflow' })).toBeNull();
  await click('Back to draft');
  changed = false;
  await click('Review project access');
  await screen.findByText('Effective access · Read only · Podman worker');
  expect(screen.getByText('Available to the model on request')).toBeTruthy();
  expect(screen.getByText(/Podman worker · managed.lab.worker · workspace.execute · generation 7 on Studio A/)).toBeTruthy();
  expect(screen.queryByText(/Write files|Read files/)).toBeNull();
  expect(request.mock.calls.find(([path]) => path === '/v1/project-preview')?.[1]).toMatchObject({
    definition: { tools: [], paths: [], execution: { kind: 'explicit', expected_generation: 1, access: 'read',
      settings: { environment: workerEnvironment, allow_changes: false }, tools: [{ kind: 'process', capability: worker.capability }] } },
  });
  available = false;
  await refresh();
  await screen.findByText(/Worker permission removed/);
  expect(screen.queryByRole('button', { name: 'Start workflow' })).toBeNull();
  await click('Back to draft');
  expect(screen.getByLabelText('What should this task do?')).toHaveProperty('value', title);
  expect(screen.getByRole('option', { name: /Project defaults/ })).toHaveProperty('disabled', true);
  await change('Task access', 'none');
  expect(screen.queryByText('/project')).toBeNull();
  expect(request.mock.calls.some(([path]) => path === '/v1/workflows')).toBe(false);
});

it('sends an explicit worker command as an ordinary task with no model tools and preserves it on a refused preview', async () => {
  let denied = true;
  const { request } = await connect((path, body) => {
    if (path === '/v1/project-environments') return { items: [host, workerOffer] };
    if (path === '/v1/project-preview') {
      if (denied) throw new DaemonError('invalid', 'The attached folder was replaced.', 400);
      const { definition: draft } = body as ProjectPreviewRequest;
      const { execution } = resolved(draft);
      if (execution?.kind !== 'bound') throw new Error('Missing fixture binding');
      const settings = { environment: workerEnvironment, allow_changes: true };
      return { ...draft, paths: execution.binding.paths, execution: { kind: 'bound', binding: { ...execution.binding, settings, tools: [] } } };
    }
    if (path === '/v1/workflows') throw new Error('Lost reply');
  }, { capabilities: [worker.capability], authoring: [worker] });
  await click('New workflow');
  await input('What should this task do?', title);
  expect(screen.getByText('/workspace')).toBeTruthy();
  await input('Worker command', '/usr/bin/cat\nbrief with spaces.txt');
  await change('Workflow project', project.id);
  await selectOption('Task access', /Read & write · Podman worker/);
  await click('Review project access');
  await screen.findByText(/The attached folder was replaced/);
  await click('Back to draft');
  expect(screen.getByLabelText('Worker command')).toHaveProperty('value', '/usr/bin/cat\nbrief with spaces.txt');
  denied = false;
  await click('Review project access');
  await screen.findByText('Effective access · Read & write · Podman worker');
  expect(screen.getByText('Task executor')).toBeTruthy();
  expect(screen.getByText('{"argv":["/usr/bin/cat","brief with spaces.txt"]}', { selector: 'code' })).toBeTruthy();
  await click('Start workflow');
  await screen.findByRole('button', { name: 'Replay exact submission' });
  const create = request.mock.calls.find(([path]) => path === '/v1/workflows')![1] as CreateWorkflowRequest;
  expect(create.tasks[0].definition).toMatchObject({
    capability: worker.capability, authoring_generation: 7, tools: [], paths: [],
    inputs: { command: { kind: 'inline', value: { kind: 'text', text: '{"argv":["/usr/bin/cat","brief with spaces.txt"]}' } } },
    execution: { kind: 'explicit', expected_generation: 1, access: 'write', tools: [],
      settings: { environment: workerEnvironment, allow_changes: true } },
  });
});

it('retries a busy project preview without changing the drawing or submitting a task', async () => {
  let attempts = 0;
  const { request } = await connect((path, body) => {
    if (path !== '/v1/project-preview') return;
    if (!attempts++) throw new DaemonError('invalid_input', 'capability capacity unavailable before entry: no immediate permit', 400);
    return resolved((body as ProjectPreviewRequest).definition);
  });
  await click('New workflow');
  await input('What should this task do?', title);
  await change('Workflow project', project.id);
  await click('Review project access');
  await screen.findByText(/The executor is busy/);
  expect(screen.queryByRole('button', { name: 'Start workflow' })).toBeNull();
  await click('Retry preview');
  await screen.findByRole('button', { name: 'Start workflow' });
  const reads = request.mock.calls.filter(([path]) => path === '/v1/project-preview');
  expect(reads).toHaveLength(2);
  expect(reads[0][1]).toEqual(reads[1][1]);
  expect(request.mock.calls.some(([path]) => path === '/v1/workflows')).toBe(false);
});

it('keeps new work optional, checks every project selection with the daemon and submits only the original intent', async () => {
  const { request } = await connect((path, body) => {
    if (path === '/v1/project-preview') return resolved((body as ProjectPreviewRequest).definition);
    if (path === '/v1/workflows') throw new Error('Unconfirmed reply');
  });
  await click('New workflow');
  await input('What should this task do?', title);
  expect(screen.getByRole('button', { name: 'Start workflow' })).toBeTruthy();
  await change('Workflow project', project.id);
  await click('New task');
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
  expect(request.mock.calls.filter(([path]) => path === '/v1/project-preview')).toHaveLength(2);
  expect(screen.queryByRole('button', { name: 'Start workflow' })).toBeNull();
  await click('Back to draft');
  expect(screen.getByLabelText('What should this task do?')).toHaveProperty('value', title);
  await click('Keep my access choice');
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

it('keeps the original rename request when the current manager gains another folder', async () => {
  const late = delayedRead<unknown>(), current = delayedRead<unknown>();
  const saved = { ...project, generation: 2, name: 'Updated selection' };
  let widened = false;
  const { configured, request, refresh } = await connect(path => {
    if (path === '/v1/project-commands') return late.promise;
    if (path.startsWith('/v1/projects?') && widened) return current.promise;
    if (path.startsWith('/v1/project-receipts/')) return { request_id: path.split('/').at(-1), project: saved, workflow_id: null };
  }, { filesystem_roots: [{ path: '/work', label: 'Work', read: true, write: true }] });
  await click('Projects');
  await change('Project', project.id);
  await input('Project name', saved.name);
  await click('Rename project');
  const [, command, signal] = request.mock.calls.at(-1)!;
  const { request_id } = command as ProjectCommandRequest;
  widened = true;
  configured.filesystem_roots = [...configured.filesystem_roots, { path: '/extra', label: 'Extra', read: true, write: false }];
  await refresh();
  expect(signal?.aborted).toBe(true);
  expect(screen.queryByDisplayValue(saved.name)).toBeNull();
  late.resolve({ request_id, project: saved, workflow_id: null });
  current.resolve({ items: [saved], next_cursor: null });
  expect(await screen.findByLabelText('Project name')).toHaveProperty('value', saved.name);
  await screen.findByText(request_id);
  await click('Find project receipt');
  await screen.findByText('Saved Updated selection at generation 2.');
  expect(request.mock.calls.some(([path]) => path === `/v1/project-receipts/${request_id}`)).toBe(true);
  expect(request.mock.calls.filter(([, body]) => body)).toHaveLength(1);
});

it.each(['permitted', 'withdrawn', 'renamed', 'typed'])('checks a folder chosen in the browser after the first hint with no capability list (%s)', async mode => {
  const chosen = { path: '/earlier', name: 'Earlier directory' };
  const confirmation = delayedRead<unknown>();
  const { request, refresh } = await connect(path => {
    if (path.startsWith('/v1/project-directories?')) {
      if (path.includes('parent=')) return confirmation.promise;
      return { parent: null, items: [chosen], next_cursor: null };
    }
  }, { capabilities: [], authoring: [], filesystem_roots: [] });
  await click('Projects');
  if (mode === 'typed') await input('Existing daemon folder', '/my-draft');
  else {
    await click('Browse permitted folders');
    await click('Use Earlier directory');
    expect(screen.getByLabelText('Existing daemon folder')).toHaveProperty('value', chosen.path);
  }
  if (mode === 'renamed' || mode === 'typed') await input('Project name', 'My name');
  await refresh();
  expect(screen.queryByDisplayValue(chosen.path)).toBeNull();
  expect(screen.queryByDisplayValue(chosen.name)).toBeNull();
  if (mode === 'permitted') confirmation.resolve({ parent: chosen.path, items: [], next_cursor: null });
  else if (mode !== 'typed') confirmation.reject(new DaemonError('forbidden', 'Folder permission withdrawn.', 403));
  const folder = mode === 'permitted' ? chosen.path : mode === 'typed' ? '/my-draft' : '';
  const name = mode === 'permitted' ? chosen.name : mode === 'withdrawn' ? '' : 'My name';
  expect(await screen.findByLabelText('Existing daemon folder')).toHaveProperty('value', folder);
  expect(screen.getByLabelText('Project name')).toHaveProperty('value', name);
  expect(request.mock.calls.filter(([path]) => path.startsWith('/v1/project-directories?') && path.includes('parent='))).toHaveLength(mode === 'typed' ? 0 : 1);
  expect(request.mock.calls.every(([, body]) => !body)).toBe(true);
});

it('asks for a workflow refresh before an outdated project preview or approval', async () => {
  const original = acceptedTask();
  let existing = { ...workflow([original]), project_id: project.id };
  const { request, refresh } = await connect((path, body) => {
    if (path.startsWith('/v1/workflows?')) return { items: [existing], next_cursor: null, truncated: false };
    if (path === '/v1/workflows/workflow-a') return existing;
    if (path.endsWith('/tasks/accepted-task')) return original;
    if (path === '/v1/project-preview') return resolved((body as ProjectPreviewRequest).definition);
  });
  await fireEvent.click(screen.getByRole('heading', { name: existing.title }).closest('button')!);
  await click('New task');
  await input('What should this task do?', title);
  existing = { ...existing, generation: 6 };
  await refresh();
  await screen.findByRole('button', { name: 'Refresh workflow for review' });
  expect(screen.getByRole('button', { name: 'Review project access' })).toHaveProperty('disabled', true);
  expect(request.mock.calls.some(([, body]) => body)).toBe(false);
  await click('Refresh workflow for review');
  await click('Review project access');
  await screen.findByRole('button', { name: 'Run task' });
  existing = { ...existing, generation: 7 };
  await refresh();
  await screen.findByText(/workflow changed during review/);
  expect(screen.queryByRole('button', { name: 'Run task' })).toBeNull();
  await click('Refresh workflow for review');
  expect(await screen.findByLabelText('What should this task do?')).toHaveProperty('value', title);
  expect(request.mock.calls.filter(([, body]) => body).map(([path]) => path)).toEqual(['/v1/project-preview']);
});

it('keeps the task selected during the session check for a confirmed project addition', async () => {
  const original = acceptedTask(), added = acceptedTask('added');
  original.definition = resolved(original.definition);
  let existing = { ...workflow([original]), project_id: project.id };
  const { configured, request } = await connect((path, body) => {
    if (path.startsWith('/v1/workflows?')) return { items: [existing], next_cursor: null, truncated: false };
    if (path === '/v1/workflows/workflow-a') return existing;
    if (path.endsWith('/tasks/accepted-task')) return original;
    if (path.endsWith('/tasks/added')) return added;
    if (path === '/v1/project-preview') return resolved((body as ProjectPreviewRequest).definition);
    if (path.endsWith('/changes')) {
      const { request_id, changes: [{ alias, definition }] } = body as { request_id: string; changes: [{ alias: string; definition: TaskDefinitionDto }] };
      added.definition = resolved(definition);
      existing = { ...workflow([original, added]), project_id: project.id, generation: 6 };
      return { request_id, workflow_id: existing.id, generation: 6, aliases: { [alias]: added.id } };
    }
  });
  await fireEvent.click(screen.getByRole('heading', { name: existing.title }).closest('button')!);
  await click('New task');
  await input('What should this task do?', title);
  await click('Review project access');
  const confirm = await screen.findByRole('button', { name: 'Run task' });
  const check = delayedRead<TaskSessionDto>();
  request.mockReturnValueOnce(check.promise);
  await fireEvent.click(confirm);
  expect(request.mock.calls.at(-1)?.[0]).toBe('/v1/session');
  await click('Accepted task · queued');
  check.resolve(configured);
  await screen.findByRole('button', { name: title + ' · queued' });
  expect(screen.getByRole('button', { name: 'Accepted task · queued' }).getAttribute('aria-pressed')).toBe('true');
  expect(request.mock.calls.filter(([path]) => path.endsWith('/changes'))).toHaveLength(1);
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
  expect(screen.getByRole('button', { name: 'New workflow in this project' })).toHaveProperty('disabled', true);
  current = { ...current, generation: 3, name: 'Another client' };
  await refresh();
  await screen.findByText(/This project changed while you were editing/);
  expect(screen.getByRole('button', { name: 'Save project settings' })).toHaveProperty('disabled', true);
  await click('Keep my choices for the current generation');
  await click('Save project settings');
  await screen.findByText('Saved Another client at generation 4.');
  await waitFor(() => expect(screen.getByRole('button', { name: 'Discard project draft' })).toHaveProperty('disabled', false));
  expect(screen.getByLabelText('Project name')).toHaveProperty('value', 'Updated selection');
  expect(screen.getByRole('button', { name: 'New workflow in this project' })).toHaveProperty('disabled', true);
  expect(screen.getByText('Save or discard your project edits before using this folder.')).toBeTruthy();
  await click('Discard project draft');
  expect(screen.getByLabelText('Project name')).toHaveProperty('value', 'Another client');
  expect(screen.getByRole('button', { name: 'New workflow in this project' })).toHaveProperty('disabled', false);
  const commands = request.mock.calls.filter(([path]) => path === '/v1/project-commands').map(([, body]) => (body as ProjectCommandRequest).command);
  expect(commands).toEqual([
    { kind: 'rename', expected_generation: 1, project_id: project.id, name: 'Updated selection' },
    { kind: 'settings', expected_generation: 3, project_id: project.id, settings: { environment: { kind: 'host' }, allow_changes: false } },
  ]);
});

it('opens project work without the previous search and makes using writable defaults an explicit action', async () => {
  const { request } = await connect(() => undefined);
  const search = screen.getByRole('searchbox');
  await fireEvent.input(search, { target: { value: 'another subject' } });
  await fireEvent.submit(search.closest('form')!);
  await click('Projects');
  await change('Project', project.id);
  await click('View workflows in Research');
  expect(screen.getByRole('searchbox')).toHaveProperty('value', '');
  expect(screen.getByLabelText('Filter by project')).toHaveProperty('value', project.id);
  expect(request.mock.calls.some(([path]) => path === '/v1/workflows?limit=50&search=&project_id=project%3Aone')).toBe(true);
  expect(screen.getByText('Default access · Read & write')).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Create a workflow' })).toBeNull();
  await click('Start without a project');
  expect(await screen.findByLabelText('Workflow project')).toHaveProperty('value', '');
  expect(screen.queryByLabelText('Task access')).toBeNull();
  await click('Discard draft');
  await click('New workflow in Research');
  expect(await screen.findByLabelText('Workflow project')).toHaveProperty('value', project.id);
  expect(screen.getByLabelText('Task access')).toHaveProperty('value', 'project');
  expect(document.activeElement).toBe(screen.getByLabelText('What should this task do?'));
  expect(request.mock.calls.every(([, body]) => !body)).toBe(true);
});

it('keeps the original project and access on a draft when returning through a different project filter', async () => {
  const second = { ...project, id: 'two', name: 'Other work', folder: '/work/other' };
  await connect(path => {
    if (path.startsWith('/v1/projects?')) return { items: [project, second], next_cursor: null };
  });
  await newProjectTask();
  await change('Task access', 'none');
  await click('All workflows');
  await change('Filter by project', second.id);
  expect(screen.queryByRole('button', { name: 'New workflow in Other work' })).toBeNull();
  expect(screen.getByText(/Research · Unsent/)).toBeTruthy();
  await click('Resume draft · ' + title);
  expect(await screen.findByLabelText('Workflow project')).toHaveProperty('value', project.id);
  expect(screen.getByLabelText('Task access')).toHaveProperty('value', 'none');
  expect(screen.getByLabelText('What should this task do?')).toHaveProperty('value', title);
});

it('keeps the original project until explicit write access is compatible with a read-only destination', async () => {
  const second = { ...project, id: 'two', name: 'Archive', folder: '/work/archive',
    settings: { ...project.settings, allow_changes: false } };
  const { request } = await connect(path => {
    if (path.startsWith('/v1/projects?')) return { items: [project, second], next_cursor: null };
  });
  await newProjectTask();
  await change('Task access', 'write');
  await change('Workflow project', second.id);
  expect(await screen.findByText(/Archive is read-only/)).toBeTruthy();
  expect(screen.getByLabelText('Workflow project')).toHaveProperty('value', project.id);
  expect(screen.getByLabelText('Task access')).toHaveProperty('value', 'write');
  await change('Task access', 'read');
  await change('Workflow project', second.id);
  expect(screen.getByLabelText('Workflow project')).toHaveProperty('value', second.id);
  expect(screen.getByLabelText('Task access')).toHaveProperty('value', 'read');
  expect(screen.getByText('/work/archive').parentElement?.textContent).toContain('Can read files in');
  expect(request.mock.calls.every(([, body]) => !body)).toBe(true);
});

it('keeps the new draft’s project available when the list moves to a different project page', async () => {
  await connect(path => {
    if (path === '/v1/projects?limit=30') return { items: [project], next_cursor: 'more' };
    if (path === '/v1/projects?limit=30&cursor=more') return { items: [], next_cursor: null };
    if (path === '/v1/projects/project%3Aone') return project;
  });
  await newProjectTask();
  await click('All workflows');
  await click('Next projects');
  await screen.findByRole('button', { name: 'First projects' });
  await click('Resume draft · ' + title);
  expect(await screen.findByLabelText('Task access')).toHaveProperty('value', 'project');
  expect(screen.getByLabelText('Workflow project')).toHaveProperty('value', project.id);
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
