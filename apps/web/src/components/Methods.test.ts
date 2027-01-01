import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import { afterEach, expect, it, vi } from 'vitest';
import App from '../App.svelte';
import { acceptedTask, checkPort, delayedRead, session, worker, workerEnvironment, workerOffer, workflow } from '../lib/canvas.test-fixtures';
import type { MethodCommandRequest, MethodDto, MethodPreviewDto, MethodQueuedDto, MethodReceiptDto, ProjectDto, TaskReadDto } from '../lib/protocol.generated';
import { copy } from '../lib/canvas';
import { DaemonClient, DaemonError } from '../lib/transport';

afterEach(() => {
  cleanup(); vi.restoreAllMocks(); window.localStorage.clear(); window.history.replaceState(null, '');
});
const click = async (name: string | RegExp) => fireEvent.click(await screen.findByRole('button', { name }));
const change = async (label: string | RegExp, value: string) => fireEvent.change(await screen.findByLabelText(label), { target: { value } });
const input = async (label: string, value: string) => fireEvent.input(await screen.findByLabelText(label), { target: { value } });
const definition = { ...acceptedTask().definition, authoring_generation: 3, title: 'Measure clock', instructions: 'Calibrate now.',
  outputs: { model_response: { required: true, media_type: 'application/json', max_bytes: 1048576 } } };
const calibration: MethodDto = {
  id: 'm-calibrate', generation: 1, owner: 'actor-a', can_edit: true,
  template: { name: 'Calibration', parameters: { fixture: 'late_text' }, instructions: { clock: 'Report clock error.' },
    tasks: [{ alias: 'clock', definition }], apply_instructions: { clock: ['clock'] }, calls: [],
    exports: { time: { task: 'clock', output: 'model_response' } } },
};
const compare: MethodDto = { ...calibration, id: 'm-compare', template: {
  ...calibration.template, name: 'Compare delivery', parameters: { report: 'text', fixture: 'late_text' },
} };
const summary = { id: calibration.id, name: calibration.template.name, generation: 1, can_edit: false };
const queued: MethodQueuedDto = { id: 'use-1', version: 3, blocked: 'Missing report', interface: 'i1', envelope: 'e1',
  selection: { workflow_id: 'workflow-a', method_id: compare.id, purpose: 'Recheck delivery', automatic: false, prerequisites: {},
    bindings: { report: { kind: 'supplied', name: 'missing', optional: false }, fixture: { kind: 'supplied', name: 'clock', optional: false } } } };
const preview: MethodPreviewDto = { interface: 'i1', envelope: 'e1', blocked: null, sources: [summary],
  tasks: [{ alias: 'clock', definition: { ...definition, instructions: 'Latest instruction from the daemon.' } }],
  exports: calibration.template.exports };
function receipt(request: MethodCommandRequest, id: string, generation = 1): MethodReceiptDto {
  return { request_id: request.request_id, id, generation, workflow_id: request.command.kind === 'save' ? null : 'workflow-a', aliases: {}, exports: {} };
}

async function connect(handle: (path: string, request: MethodCommandRequest) => unknown, canEdit = true, tasks: TaskReadDto[] = [], project?: ProjectDto, withReview = false) {
  const grant = { ...session(), can_use_methods: true, can_edit_methods: canEdit, can_inspect_projects: !!project };
  grant.authoring[0].outputs.push(checkPort);
  const existing = workflow(tasks);
  if (withReview) existing.review = {
    can_assess: true, can_withdraw_assessment: false, can_steer: true, can_attest: true, can_amend: true, is_owner: true,
    recent: [], held: [], protected: [], carried: [], outstanding: [], next_decision: 'Review the next step',
    direction: { version: 3, objective: 'Measure', reason: 'Delay', checks: [], approvals: {}, dissent: null, stopped: false, changes: [],
      operations: [{ capability: 'model-a', operation: 'model.generate', generation: 3, allow_tools: false, allow_writes: false }] },
  };
  if (project) {
    existing.project_id = project.id;
    grant.authoring.push(worker);
    grant.capabilities.push(worker.capability);
  }
  const stream = vi.spyOn(DaemonClient.prototype, 'stream').mockImplementation(async (_path, _event, signal) =>
    new Promise<void>(resolve => signal.addEventListener('abort', () => resolve(), { once: true })));
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string, body?: unknown) => {
    if (path === '/v1/session') return grant as T;
    if (path.startsWith('/v1/projects?')) return { items: [project], next_cursor: null } as T;
    if (path === '/v1/project-environments') return { items: [workerOffer] } as T;
    const value = handle(path, body as MethodCommandRequest);
    if (value !== undefined) return value as T;
    if (path.startsWith('/v1/workflows?')) return { items: [existing], next_cursor: null, truncated: false } as T;
    if (path === '/v1/workflows/workflow-a') return existing as T;
    if (path.includes('/tasks/')) return tasks.find(task => path.endsWith(task.id)) as T;
    if (path === '/v1/methods') return { items: [compare, calibration].map(method => ({ ...summary, id: method.id, name: method.template.name, can_edit: canEdit })) } as T;
    if (path === '/v1/methods/m-calibrate') return { ...copy(calibration), can_edit: canEdit } as T;
    if (path === '/v1/methods/m-compare') return { ...copy(compare), can_edit: canEdit } as T;
    if (path === '/v1/method-preview') return copy(preview) as T;
    return { items: [] } as T;
  });
  render(App);
  await click('Connect a daemon');
  await input('Daemon URL', 'http://127.0.0.1:10001');
  await input('Bearer credential', 'local-test');
  await click('Connect');
  await screen.findByRole('heading', { name: 'Your workflows' });
  return { grant, request, stream, refresh: async () => {
    stream.mock.calls[0][1]({ event: 'workflow_changed', data: '{}' });
    await new Promise(resolve => setTimeout(resolve, 0));
  } };
}

async function openUses() {
  await fireEvent.click(screen.getByRole('heading', { name: 'Research workflow' }).closest('button')!);
  await click('Use method');
  await screen.findByRole('combobox', { name: 'Choose method' });
}

const project: ProjectDto = {
  id: 'lab', generation: 4, name: 'Lab', folder: '/work/research', availability: 'available', can_manage: false,
  settings: { environment: { kind: 'host' }, allow_changes: false },
};

it('keeps an explicit worker selection visible while editing a method outside a project', async () => {
  const saved = copy(calibration);
  saved.template.tasks[0].definition.execution = {
    kind: 'explicit', expected_generation: 4, access: 'write', settings: { environment: workerEnvironment, allow_changes: true },
    tools: [{ kind: 'process', capability: worker.capability }],
  };
  await connect(path => path === '/v1/methods/m-calibrate' ? saved : undefined);
  await click('Methods');
  await change('Saved method', calibration.id);
  await screen.findByText(/Project generation 4 · Read & write · Podman worker/);
  await click('Edit method');
  expect(screen.queryByRole('option', { name: checkPort.label })).toBeNull();
  expect(screen.queryByLabelText('Run project checks')).toBeNull();
  expect(screen.getByText('/project')).toBeTruthy();
  expect(screen.getByText(/Tool · managed.lab.worker · workspace.execute/)).toBeTruthy();
  expect(screen.queryByLabelText('Task access')).toBeNull();
  await click('Remove project access and use without a project');
  expect(screen.queryByText('/project')).toBeNull();
});

it('saves a method with explicit read-only worker access without adopting another project’s defaults', async () => {
  const { request } = await connect(path => {
    if (path === '/v1/method-commands') throw new Error('Review request');
  }, true, [], project);
  await fireEvent.click(screen.getByRole('heading', { name: 'Research workflow' }).closest('button')!);
  await screen.findByText(/Lab/, { selector: '.eyebrow' });
  await click('Methods');
  await click('New method');
  await input('Method name', 'Check folder');
  await click('Add method task');
  await input('Task title', 'Worker cwd');
  await input('Instructions', 'Print current folder');
  const executors = within(screen.getByLabelText('Model or agent'));
  await change('Model or agent', (executors.getByRole('option', { name: /Podman worker lab/ }) as HTMLOptionElement).value);
  await input('Worker command', '/usr/bin/pwd');
  await change('Task access', (screen.getByRole('option', { name: /Read only · Podman worker/ }) as HTMLOptionElement).value);
  expect(screen.queryByRole('option', { name: /Read & write · Podman worker/ })).toBeNull();
  await click('Save method');
  await screen.findByText('Review request');
  expect(request.mock.calls.find(([path]) => path === '/v1/method-commands')?.[1]).toMatchObject({
    command: { kind: 'save', template: { tasks: [{ definition: { capability: worker.capability, authoring_generation: 7,
      outputs: { worker_result: { required: true } }, paths: [], tools: [],
      inputs: { command: { kind: 'inline', value: { kind: 'text', text: '{"argv":["/usr/bin/pwd"]}' } } },
      execution: { kind: 'explicit', expected_generation: 4, access: 'read', settings: { environment: workerEnvironment, allow_changes: false }, tools: [] },
    } }] } },
  });
});

it('shows the resolved worker in a method expansion and the accepted generation beside its retained result', async () => {
  const folder = { requested: project.folder, physical: '/physical/research', identity: 'fixture' };
  const task = acceptedTask('local');
  const paths = [{ path: project.folder, write: false }];
  const tools = [{ kind: 'process' as const, capability: worker.capability }];
  const settings = { environment: workerEnvironment, allow_changes: false };
  task.definition = { ...definition, paths, tools, execution: { kind: 'bound', binding: {
    paths, scopes: [folder], folder, project_id: project.id, tools, settings, access: 'read', generation: 4,
  } } };
  task.method_origin = { alias: 'clock', use_id: queued.id, purpose: queued.selection.purpose, sources: [summary],
    aliases: { clock: task.id }, exports: {}, local_changes: false };
  task.state = 'completed';
  task.result = { text: 'Measurements complete', text_truncated: false, text_unavailable: false, digest: 'digest',
    follow_up_output: null, outputs: {}, artifacts: [], input_digests: {},
    project_worker: { capability: worker.capability.id, generation: 7, directory: '/project', access: 'read' } };
  await connect(path => {
    if (path.startsWith('/v1/method-uses?workflow_id=')) return { items: [{ ...queued, blocked: null }] };
    if (path === '/v1/method-preview') return { ...preview, tasks: [{ alias: 'clock', definition: task.definition }] };
  }, false, [task], { ...project, generation: 5 });
  await openUses();
  await click('Preview queued use');
  await screen.findByText('Effective access · Read only · Podman worker');
  expect(screen.getByText(/16 tool calls per task.*reserve time/)).toBeTruthy();
  expect(screen.getByText('/work/research · project generation 4')).toBeTruthy();
  expect(screen.getByText(/generation 7 on Studio A/)).toBeTruthy();
  expect(screen.getByText('/project')).toBeTruthy();
  await click('Back to queue');
  await click('Open Measure clock · completed');
  const origin = await screen.findByRole('region', { name: 'Method origin' });
  expect(origin.textContent).toContain('Accepted project access · Read only · Podman worker');
  expect(origin.textContent).toContain('project generation 4');
  await fireEvent.click(within(screen.getByRole('complementary', { name: 'Selected item' })).getByRole('button', { name: 'Read result' }));
  expect(screen.getByTestId('result-output').textContent).toBe('Measurements complete');
  const workerSelection = screen.getByText(/Selected Podman worker/);
  expect(workerSelection.textContent).toContain('generation 7 · Read only at /project on Studio A');
  expect(workerSelection.textContent).toContain('does not confirm a call');
});

it('uses real executor generations and connects a nested export without copying its tasks into the parent', async () => {
  const { request } = await connect(path => {
    if (path === '/v1/method-commands') throw new Error('Reply lost');
    if (path.startsWith('/v1/method-receipts/')) throw new DaemonError('not_found', 'Receipt unavailable', 404);
  });
  await click('Methods');
  await click('New method');
  await input('Method name', 'Compare delivery');
  await input('Parameter name', 'fixture');
  await click('Add parameter');
  await change('fixture', 'late_text');
  await change('Nested method', calibration.id);
  await click('Add nested method');
  await change('Forward to fixture', 'fixture');
  await click('Add method task');
  await input('Task title', 'Review');
  await input('Instructions', 'Review the measurements');
  await change('Connect input', JSON.stringify(['nested_1', 'time']));
  await input('Result name', 'review');
  await change('Result source', JSON.stringify(['task_1', 'model_response']));
  await click('Export result');
  await click('Save method');
  await screen.findByText('Reply lost');
  await click('Back to work');
  await click('Methods · Reply unconfirmed');
  await click('Find method receipt');
  await screen.findByText('Receipt unavailable');
  await click('Replay exact method request');
  await screen.findByText('Reply lost');
  const sent = request.mock.calls.filter(([, body]) => body).map(([, body]) => body as MethodCommandRequest);
  expect(sent).toHaveLength(2);
  expect(sent[1]).toEqual(sent[0]);
  expect(sent[0].command).toMatchObject({
    kind: 'save', method_id: null, expected_generation: 0, template: {
      name: 'Compare delivery', parameters: { fixture: 'late_text' },
      calls: [{ alias: 'nested_1', method_id: calibration.id, bindings: { fixture: 'fixture' } }],
      tasks: [{ alias: 'task_1', definition: {
        title: 'Review', instructions: 'Review the measurements', authoring_generation: 3,
        capability: definition.capability, outputs: definition.outputs,
        inputs: { input_1: { kind: 'task_output', task: 'nested_1', output: 'time', optional: false } },
        dependencies: ['nested_1'], dependency_predicates: { nested_1: 'success' },
      } }],
      exports: { review: { task: 'task_1', output: 'model_response' } },
    },
  });
});

it('guides missing nested inputs and rechecks timing when the parent parameter changes', async () => {
  const { request } = await connect(path => {
    if (path === '/v1/method-commands') throw new Error('Review request');
  });
  await click('Methods');
  await click('New method');
  await input('Method name', 'Commission lab');
  await change('Nested method', calibration.id);
  await click('Add nested method');
  const select = await screen.findByLabelText('Forward to fixture');
  const save = screen.getByRole('button', { name: 'Save method' });
  expect(save).toHaveProperty('disabled', true);
  await click('Review Calibration · nested_1');
  expect(document.activeElement).toBe(select);
  await click('Add and forward fixture');
  expect(select).toHaveProperty('value', 'fixture');
  expect(screen.getByLabelText('fixture')).toHaveProperty('value', 'late_text');
  await change('fixture', 'text');
  expect(select.getAttribute('aria-invalid')).toBe('true');
  expect(save).toHaveProperty('disabled', true);
  await change('fixture', 'late_text');
  expect(save).toHaveProperty('disabled', false);
  await click('Save method');
  await screen.findByText('Review request');
  expect(request.mock.calls.find(([path]) => path === '/v1/method-commands')?.[1]).toMatchObject({
    command: { kind: 'save', template: { parameters: { fixture: 'late_text' },
      calls: [{ method_id: calibration.id, alias: 'nested_1', bindings: { fixture: 'fixture' } }] } },
  });
});

it('guards a shared edit against concurrent changes and retains both versions for review', async () => {
  const saved = copy(calibration);
  const { request } = await connect((path, body) => {
    if (path === '/v1/methods/m-calibrate') return copy(saved);
    if (path === '/v1/method-commands' && body.command.kind === 'save') {
      if (saved.generation === 1) {
        saved.generation = 2;
        saved.template.instructions.clock = 'Change by another owner session.';
        throw new DaemonError('conflict', 'Changed elsewhere', 409);
      }
      saved.template = body.command.template;
      return receipt(body, saved.id, ++saved.generation);
    }
    if (path.startsWith('/v1/method-uses?method_id=')) return { items: [queued] };
  });
  await click('Methods');
  await change('Saved method', calibration.id);
  expect(await screen.findByText('Queued uses you can inspect (1)')).toBeTruthy();
  await click('Edit method');
  await input('clock', 'Include clock uncertainty.');
  await click('Save method');
  await screen.findByText(/Change by another owner session/);
  expect(screen.getByLabelText('clock')).toHaveProperty('value', 'Include clock uncertainty.');
  expect(screen.getByRole('button', { name: 'Save method' })).toHaveProperty('disabled', true);
  await click('Keep my draft against generation 2');
  await click('Save method');
  await screen.findByText('Method saved at generation 3.');
  const writes = request.mock.calls.filter(([, body]) => body);
  expect(writes[1][1]).toMatchObject({ command: { method_id: calibration.id, expected_generation: 2,
    template: { instructions: { clock: 'Include clock uncertainty.' } } } });
  expect((writes[0][1] as MethodCommandRequest).request_id).not.toEqual((writes[1][1] as MethodCommandRequest).request_id);
});

it('keeps queue permissions separate and submits only the reviewed intent and daemon digests', async () => {
  let saved: MethodCommandRequest | undefined;
  const { request } = await connect((path, body) => {
    if (path === '/v1/method-commands') {
      saved = body;
      throw new Error('Lost queue response');
    }
    if (path.startsWith('/v1/method-receipts/')) return receipt(saved!, 'q');
  }, false, [acceptedTask()]);
  await click('Methods');
  await change('Saved method', compare.id);
  await screen.findByRole('heading', { name: 'Compare delivery' });
  expect(screen.queryByRole('button', { name: /New method|Edit method|Delete unused/ })).toBeNull();
  await click('Back to work');
  await openUses();
  await change('Choose method', compare.id);
  await input('Purpose', 'Review both clocks');
  expect(screen.getByText(/Choose how to supply report, fixture before previewing/)).toBeTruthy();
  expect(screen.getByRole('button', { name: 'Preview method' })).toHaveProperty('disabled', true);
  await change(/report · Needed/, 'text');
  await input('Text for report', 'a measured gap');
  await change(/fixture · Can arrive/, 'later');
  await change('Prerequisite · Accepted task · queued', 'success');
  await fireEvent.click(screen.getByLabelText(/Activate automatically/));
  await click('Preview method');
  await screen.findByText('Latest instruction from the daemon.');
  expect(saved).toBeUndefined();
  await click('Queue method');
  await screen.findByText('Lost queue response');
  await click('Close details');
  await click('Use method · Reply unconfirmed');
  await click('Find method receipt');
  await screen.findByText('Method queued.');
  await click('Use again · Compare delivery');
  expect(await screen.findByLabelText('Purpose')).toHaveProperty('value', '');
  expect(screen.getByLabelText(/Activate automatically/)).toHaveProperty('checked', false);
  expect(screen.queryByLabelText('Text for report')).toBeNull();
  const expected = { method_id: compare.id, workflow_id: 'workflow-a', automatic: true, purpose: 'Review both clocks',
    bindings: { report: { kind: 'inline', value: { kind: 'text', text: 'a measured gap' } },
      fixture: { kind: 'supplied', name: expect.stringMatching(/^input_/), optional: false } },
    prerequisites: { 'accepted-task': 'success' } };
  const writes = request.mock.calls.filter(([, body]) => body);
  expect(writes).toHaveLength(2);
  expect(writes[0][1]).toEqual(expected);
  expect(writes[1][1]).toEqual({ request_id: expect.any(String), command: {
    kind: 'queue', expected_version: 0, use_id: null, selection: expected,
    interface: preview.interface, envelope: preview.envelope,
  } });
});

it('offers a manual use only to the selected reviewer with all inputs entered', async () => {
  let saved: MethodCommandRequest | undefined;
  const updatedQueue = delayedRead<unknown>();
  await connect((path, body) => {
    if (saved && path.startsWith('/v1/method-uses?workflow_id=')) return updatedQueue.promise;
    if (path === '/v1/method-commands') { saved = body; return receipt(body, 'q'); }
  }, false, [], undefined, true);
  await openUses();
  await change('Choose method', calibration.id);
  await input('Purpose', 'Recheck the clock');
  await change(/fixture · Can arrive/, 'later');
  const label = 'Offer to an objective reviewer';
  expect(screen.getByLabelText(label)).toHaveProperty('value', '');
  await change(label, 'model-a');
  expect(screen.queryByLabelText(/Activate automatically/)).toBeNull();
  expect(screen.getByText(/Choose Enter text for fixture/)).toBeTruthy();
  expect(screen.getByText(/Purpose guides the reviewer.*Activation prerequisites/)).toBeTruthy();
  expect(screen.getByRole('button', { name: 'Preview method' })).toHaveProperty('disabled', true);
  await change(/fixture · Can arrive/, 'text');
  await input('Text for fixture', 'trace A');
  await click('Preview method');
  await screen.findByText(/Offered to model-a/);
  await click('Queue method');
  await screen.findByText('Method queued.');
  expect(saved?.command).toMatchObject({ kind: 'queue', selection: { automatic: false, reviewer: 'model-a' } });
  expect(screen.queryByText('Queued uses (0)')).toBeNull();
  updatedQueue.resolve({ items: [queued] });
  await screen.findByText('Queued uses (1)');
  await waitFor(() => expect(screen.getByRole('button', { name: 'Use again · Calibration' })).toHaveProperty('disabled', false));
  await click('Use again · Calibration');
  expect(await screen.findByLabelText(label)).toHaveProperty('value', '');
});

it('distinguishes queued copies by purpose and only labels known prerequisites', async () => {
  const first = copy(queued);
  first.selection.prerequisites = { source: 'success' };
  first.blocked = 'Waiting for Success of source. Review the prerequisite or replace this use.';
  const second = { ...copy(first), id: 'use-2', blocked: 'capability capacity unavailable before entry: model' };
  second.selection.purpose = 'Review returns';
  const third = { ...copy(first), id: 'use-3' };
  third.selection.prerequisites = {};
  await connect(path => {
    if (path.startsWith('/v1/method-uses?workflow_id=')) return { items: [first, second, third] };
  }, true, [acceptedTask('source')]);
  await openUses();
  const card = await screen.findByRole('article', { name: 'Recheck delivery · Use 1' });
  expect(within(card).getByText('Waiting for Accepted task to succeed.')).toBeTruthy();
  expect(screen.getByText('The executor is busy. This use can stay queued.')).toBeTruthy();
  expect(screen.getByText(first.blocked)).toBeTruthy();
  expect(screen.getByRole('button', { name: 'Withdraw use · Recheck delivery · Use 3' })).toBeTruthy();
  await click('Repair or replace · Review returns');
  expect(await screen.findByLabelText('Purpose')).toHaveProperty('value', 'Review returns');
});

it('explains a failed success requirement newly selected in an empty draft', async () => {
  const task = acceptedTask('source');
  task.state = 'failed';
  await connect(() => undefined, true, [task]);
  await openUses();
  await change('Choose method', calibration.id);
  await change('Prerequisite · Accepted task · failed', 'success');
  expect(screen.getByText(/Accepted task failed. Change the success requirement/)).toBeTruthy();
  await change('Prerequisite · Accepted task · failed', 'settled');
  expect(screen.queryByText(/Change the success requirement/)).toBeNull();
});

it.each(['failed', 'stopped'] as const)('offers a completed correction for a %s prerequisite only through a fresh preview', async (state) => {
  const original = acceptedTask('source'), correction = acceptedTask('repair'), other = acceptedTask('other');
  original.state = state;
  original.definition.title = 'Check timetable';
  correction.state = 'completed';
  correction.definition.title = 'Fix the test';
  correction.definition.corrective_of = original.id;
  other.state = 'queued';
  other.definition.corrective_of = original.id;
  const use = copy(queued);
  use.selection.prerequisites = { source: 'success', other: 'settled' };
  use.blocked = 'Waiting for Success of source. Review the prerequisite or replace this use.';
  const { request } = await connect(path => {
    if (path.startsWith('/v1/method-uses?workflow_id=')) return { items: [use] };
  }, true, [original, correction, other]);
  await openUses();
  await screen.findByText(`Check timetable ${state}. This use still requires that exact task to succeed. Choose Repair or replace to change the prerequisite.`);
  await click('Repair or replace');
  const replacement = { name: 'Require Fix the test instead of Check timetable' };
  await screen.findByRole('button', replacement);
  const requirement = `Prerequisite · Check timetable · ${state}`;
  await change(requirement, 'settled');
  expect(screen.queryByRole('button', replacement)).toBeNull();
  await change(requirement, 'success');
  const swap = await screen.findByRole('button', replacement);
  expect(screen.getAllByRole('button', { name: /^Require .* instead of/ })).toHaveLength(1);
  await fireEvent.click(swap);
  expect(screen.queryByRole('button', replacement)).toBeNull();
  await click('Preview method');
  await screen.findByText('After Fix the test · success');
  expect(request.mock.calls.find(([path]) => path === '/v1/method-preview')?.[1])
    .toMatchObject({ prerequisites: { repair: 'success', other: 'settled' } });
  expect(use.selection.prerequisites).toEqual({ source: 'success', other: 'settled' });
  expect(request.mock.calls.some(([path]) => path === '/v1/method-commands')).toBe(false);
});

it('repairs a blocked parameter and withdraws the correct queued version', async () => {
  const use = copy(queued);
  const { request } = await connect((path, body) => {
    if (path.startsWith('/v1/method-uses?workflow_id=')) return { items: [copy(use)] };
    if (path === '/v1/method-commands') {
      if (body.command.kind === 'queue') {
        use.selection = body.command.selection;
        use.version++;
        use.blocked = null;
      }
      return receipt(body, queued.id, use.version);
    }
  }, false);
  await openUses();
  await screen.findByText('Missing report');
  await click('Repair or replace');
  expect(await screen.findByLabelText('Purpose')).toHaveProperty('value', queued.selection.purpose);
  await change(/report · Needed/, 'text');
  await input('Text for report', 'repaired');
  await click('Preview method');
  await click('Update queued use');
  await screen.findByText('Updated the queued use.');
  await click('Withdraw use');
  await screen.findByText('Withdrew the queued use.');
  const writes = request.mock.calls.filter(([path]) => path === '/v1/method-commands').map(([, body]) => (body as MethodCommandRequest).command);
  expect(writes).toEqual([
    { kind: 'queue', use_id: queued.id, expected_version: 3, envelope: 'e1', interface: 'i1',
      selection: { ...queued.selection, bindings: { ...queued.selection.bindings, report: { kind: 'inline', value: { kind: 'text', text: 'repaired' } } } } },
    { kind: 'withdraw', use_id: queued.id, expected_version: 4 },
  ]);
});

it('keeps withdrawal available in a refused preview and recovers the exact version after a lost reply', async () => {
  let saved: MethodCommandRequest | undefined;
  const { request } = await connect((path, body) => {
    if (path.startsWith('/v1/method-uses?workflow_id=')) return { items: saved ? [] : [copy(queued)] };
    if (path === '/v1/method-commands' && body.command.kind === 'activate') {
      throw new DaemonError('overload', 'Method history is full. You can still withdraw this use.', 429, undefined, 'method.history_bytes');
    }
    if (path === '/v1/method-commands') {
      if (!saved) {
        saved = copy(body);
        throw new Error('Lost withdrawal reply');
      }
      return receipt(body, queued.id, queued.version);
    }
    if (path.startsWith('/v1/method-receipts/')) return receipt(saved!, queued.id, queued.version + 1);
  }, false);
  await openUses();
  await screen.findByText(/even when method history is full/);
  await click('Preview queued use');
  await click('Activate method');
  await screen.findByText(/Method history is full/);
  await click('Withdraw use');
  await screen.findByText('Lost withdrawal reply');
  await click('Find method receipt');
  await screen.findByText(/did not confirm this method request/);
  await click('Replay exact method request');
  await screen.findByText('Withdrew the queued use.');
  await screen.findByText('Queued uses (0)');
  const writes = request.mock.calls.filter(([path]) => path === '/v1/method-commands').map(([, body]) => body);
  expect(saved).toEqual({ request_id: expect.any(String), command: { kind: 'withdraw', expected_version: queued.version, use_id: queued.id } });
  expect(writes.slice(1)).toEqual([saved, saved]);
});

it('prevents use of changed permissions until repair and retries activation with the same use identity', async () => {
  let envelope = 'new-effects';
  let tries = 0;
  const { request } = await connect((path, body) => {
    if (path.startsWith('/v1/method-uses?workflow_id=')) return { items: [{ ...queued, blocked: null }] };
    if (path === '/v1/method-preview') return { ...preview, envelope };
    if (path === '/v1/method-commands') {
      if (++tries === 1) throw new Error('Activation reply missing');
      return { ...receipt(body, queued.id, 9), aliases: { clock: 'local' } };
    }
  }, false);
  await openUses();
  await click('Preview queued use');
  await screen.findByText(/permissions changed/);
  expect(screen.queryByRole('button', { name: 'Activate method' })).toBeNull();
  expect(screen.getByRole('button', { name: 'Withdraw use' })).toHaveProperty('disabled', false);
  await click('Back to queue');
  envelope = queued.envelope;
  await click('Preview queued use');
  await click('Activate method');
  await screen.findByText('Activation reply missing');
  await click('Replay exact method request');
  await screen.findByText(/Activation accepted/);
  await waitFor(() => expect(screen.getByRole('button', { name: 'Use again · Compare delivery' })).toHaveProperty('disabled', false));
  await click('Use again · Compare delivery');
  const purpose = await screen.findByLabelText('Purpose');
  await waitFor(() => expect(document.activeElement).toBe(purpose));
  expect(purpose).toHaveProperty('value', '');
  expect(screen.getByLabelText(/report · Needed/)).toHaveProperty('value', '');
  expect(screen.getByLabelText(/Activate automatically/)).toHaveProperty('checked', false);
  expect(screen.getByText('Activation prerequisites (0)')).toBeTruthy();
  const writes = request.mock.calls.filter(([path]) => path === '/v1/method-commands').map(([, body]) => body);
  const expected = { request_id: queued.id, command: { kind: 'activate', use_id: queued.id, expected_version: 3 } };
  expect(writes).toEqual([expected, expected]);
});

it('brings a refused preview into view without losing the purpose or inputs', async () => {
  await connect(path => {
    if (path === '/v1/method-preview') throw new DaemonError('invalid_input', 'Review the current executor generation.', 400);
  });
  await openUses();
  await change('Choose method', calibration.id);
  await input('Purpose', 'Review this clock');
  await change(/fixture · Can arrive/, 'text');
  await input('Text for fixture', 'fixture 7');
  await click('Preview method');
  const alert = await screen.findByText('Review the current executor generation.');
  await waitFor(() => expect(document.activeElement).toBe(alert));
  expect(screen.getByLabelText('Purpose')).toHaveProperty('value', 'Review this clock');
  expect(screen.getByLabelText('Text for fixture')).toHaveProperty('value', 'fixture 7');
});

it('distinguishes copies by purpose in task cards, prerequisites and preview while keeping the selected ID', async () => {
  const tasks = ['Parsing', 'Totals'].map((purpose, index) => {
    const task = acceptedTask(`clock-${index}`);
    task.method_origin = { alias: 'clock', use_id: `use-${index}`, purpose, sources: [summary],
      aliases: { clock: task.id }, exports: {}, local_changes: false };
    return task;
  });
  let busy = true;
  const { request } = await connect(path => {
    if (path === '/v1/method-preview') return { ...preview, blocked: busy ? 'The executor is busy.' : null };
    if (path.startsWith('/v1/method-uses?workflow_id=')) return { items: [queued] };
  }, false, tasks);
  await openUses();
  for (const purpose of ['Parsing', 'Totals']) {
    const label = `${purpose} · Accepted task · queued`;
    await screen.findByRole('button', { name: label });
    expect(screen.getByRole('button', { name: `Open ${label}` })).toBeTruthy();
  }
  await click('Preview queued use');
  expect(await screen.findByRole('button', { name: 'Activate method' })).toHaveProperty('disabled', true);
  busy = false;
  await click('Check again');
  await waitFor(() => expect(screen.getByRole('button', { name: 'Activate method' })).toHaveProperty('disabled', false));
  await click('Back to queue');
  await change('Choose method', calibration.id);
  await input('Purpose', 'Verify totals');
  await change(/fixture · Can arrive/, 'later');
  await change('Prerequisite · Totals · Accepted task · queued', 'success');
  await click('Preview method');
  await screen.findByText('After Totals · Accepted task · success');
  expect(request.mock.calls.filter(([path]) => path === '/v1/method-preview').at(-1)?.[1])
    .toMatchObject({ prerequisites: { 'clock-1': 'success' } });
  expect(request.mock.calls.some(([path]) => path === '/v1/method-commands')).toBe(false);
});

it('opens an accepted producer by export and submits local work only through the ordinary version guard', async () => {
  const original = acceptedTask('local');
  original.method_origin = { alias: 'clock', use_id: queued.id, purpose: queued.selection.purpose, sources: [summary],
    aliases: { clock: 'local', review: 'review' }, exports: { comparison: { task: 'review', output: 'model_response' } }, local_changes: false };
  const edited = acceptedTask('review');
  edited.definition.title = 'Local review';
  edited.method_origin = { ...original.method_origin, local_changes: true, alias: 'review' };
  const { request } = await connect(path => {
    if (path.endsWith('/changes')) throw new Error('Lost task edit');
  }, false, [original, edited]);
  await openUses();
  await click('Open Accepted task · queued');
  const origin = await screen.findByRole('region', { name: 'Method origin' });
  expect(origin.textContent).toContain('Calibration · generation 1');
  await fireEvent.click(within(origin).getByRole('button', { name: 'comparison · Local review · queued' }));
  await screen.findByText(/Edited locally\. The saved/);
  await click('Edit task');
  await input('What should this task do?', 'Only this workflow');
  await click('Apply changes');
  await screen.findByText('Lost task edit');
  const writes = request.mock.calls.filter(([, body]) => body);
  expect(writes).toHaveLength(1);
  expect(writes[0][0]).toBe('/v1/workflows/workflow-a/changes');
  expect(writes[0][1]).toMatchObject({ expected_generation: 5, changes: [{ kind: 'revise', task: 'review', expected_version: 1,
    definition: { instructions: 'Only this workflow' } }] });
});

it.each(['workflow_changed', 'resync_required'])('rechecks the selected method and its workflow links after %s', async event => {
  const check = delayedRead<unknown>(), late = delayedRead<unknown>();
  const shared: MethodQueuedDto = { ...queued, id: 'use-2', blocked: null, selection: {
    ...queued.selection, purpose: 'Shared comparison', workflow_id: 'shared', reviewer: 'delivery-reviewer',
    bindings: {
      report: { kind: 'inline', value: { kind: 'text', text: 'Ready' } },
      fixture: { kind: 'inline', value: { kind: 'text', text: 'clock' } },
    },
  } };
  const visible = { ...workflow(), id: shared.selection.workflow_id, title: 'Shared workflow' };
  let restricted = false, reads = 0;
  const { grant, request, stream } = await connect(path => {
    if (path.startsWith('/v1/workflows?')) return { items: restricted ? [visible] : [workflow(), visible], next_cursor: null, truncated: false };
    if (path.startsWith('/v1/method-uses?method_id=')) {
      if (++reads === 2) return late.promise;
      return { items: restricted ? [shared] : [queued, shared] };
    }
  });
  await click('Methods');
  await change('Saved method', compare.id);
  await fireEvent.click(await screen.findByText('Queued uses you can inspect (2)'));
  expect(screen.getByText('Recheck delivery · Manual')).toBeTruthy();
  expect(screen.getByText('Shared comparison · Offered to delivery-reviewer')).toBeTruthy();
  await click('Edit method');
  await input('clock', 'Keep my wording');
  await click('Refresh library');
  await waitFor(() => expect(reads).toBe(2));
  const prior = request.mock.calls.at(-1)![2];
  restricted = true;
  request.mockReturnValueOnce(check.promise);
  stream.mock.calls[0][1]({ event, data: '{}', id: 'new-grant' });
  await waitFor(() => expect(screen.queryByText(/Recheck delivery/)).toBeNull());
  expect(prior?.aborted).toBe(true);
  expect(request.mock.calls.at(-1)![0]).toBe('/v1/session');
  check.resolve(grant);
  await fireEvent.click(await screen.findByText('Queued uses you can inspect (1)'));
  expect(screen.getByLabelText('clock')).toHaveProperty('value', 'Keep my wording');
  late.resolve({ items: [queued] });
  await new Promise(resolve => setTimeout(resolve, 0));
  expect(screen.queryAllByText(/Recheck delivery|Open workflow · workflow-a|Research workflow/)).toHaveLength(0);
  expect(screen.getByRole('button', { name: visible.title })).toBeTruthy();
  expect(screen.getByRole('button', { name: 'Open workflow · shared' })).toBeTruthy();
  expect(reads).toBe(3);
  expect(request.mock.calls.every(([, body]) => !body)).toBe(true);
});

it('keeps an unconfirmed save through a cursorless check and leaves the editor mounted during ordinary updates', async () => {
  const late = delayedRead<unknown>();
  let saved!: MethodCommandRequest;
  const { request, refresh, stream } = await connect((path, body) => {
    if (path === '/v1/method-commands') { saved = body; return late.promise; }
    if (path.startsWith('/v1/method-receipts/')) return receipt(saved, compare.id, 2);
  });
  await click('Methods');
  await change('Saved method', compare.id);
  await click('Edit method');
  await input('clock', 'Confirm this change');
  await click('Save method');
  await refresh();
  const recovery = await screen.findByRole('button', { name: 'Find method receipt' });
  late.resolve(receipt(saved, compare.id, 2));
  await refresh();
  expect(stream.mock.calls[0][2].aborted).toBe(false);
  expect(recovery.isConnected).toBe(true);
  expect(screen.getByLabelText('clock')).toHaveProperty('value', 'Confirm this change');
  await fireEvent.click(recovery);
  await screen.findByText('Method saved at generation 2.');
  expect(request.mock.calls.filter(([path]) => path === '/v1/method-commands')).toHaveLength(1);
  expect(request.mock.calls.some(([path]) => path === '/v1/method-receipts/' + saved.request_id)).toBe(true);
});

it('waits for a successful session retry before reopening the library', async () => {
  const { request, refresh } = await connect(path => {
    if (path.startsWith('/v1/method-uses?method_id=')) return { items: [queued] };
  });
  await click('Methods');
  await change('Saved method', compare.id);
  await screen.findByText(/Recheck delivery/);
  request.mockClear();
  request.mockRejectedValueOnce(new DaemonError('unavailable', 'Session unavailable', 503));
  await refresh();
  await screen.findByText('Session unavailable');
  expect(screen.queryByText(/Recheck delivery/)).toBeNull();
  expect(request.mock.calls.map(([path]) => path)).toEqual(['/v1/session']);
  await click('Retry access check');
  await screen.findByText(/Recheck delivery/);
  expect(request.mock.calls[1][0]).toBe('/v1/session');
  expect(screen.queryByText('Session unavailable')).toBeNull();
});

it('keeps an authorized library edit when access to workflow uses is withdrawn', async () => {
  const { grant, request, refresh } = await connect(path => {
    if (path.startsWith('/v1/method-uses?method_id=')) return { items: [queued] };
  });
  await click('Methods');
  await change('Saved method', compare.id);
  await screen.findByText(/Recheck delivery/);
  await click('Edit method');
  await input('clock', 'Owner revision');
  request.mockResolvedValueOnce({ ...grant, can_use_methods: false });
  await refresh();
  expect(screen.queryByText(/Recheck delivery/)).toBeNull();
  expect(screen.getByLabelText('clock')).toHaveProperty('value', 'Owner revision');
  expect(request.mock.calls.filter(([path]) => path.startsWith('/v1/method-uses?'))).toHaveLength(1);
});

it('drops method drafts on loss of authority and ignores a late reply', async () => {
  const late = delayedRead<unknown>();
  const { grant, refresh } = await connect(path => path === '/v1/method-commands' ? late.promise : undefined);
  await click('Methods');
  await click('New method');
  await input('Method name', 'Private calibration');
  await click('Save method');
  grant.can_use_methods = false;
  grant.can_edit_methods = false;
  await refresh();
  await waitFor(() => expect(screen.queryByRole('heading', { name: 'Methods' })).toBeNull());
  late.resolve({});
  expect(screen.queryByText(/Private calibration/)).toBeNull();
  expect(window.localStorage.getItem('milkdrift.connections.v1')).not.toContain('Private calibration');
});

it('replaces a queued method deliberately and never treats a different workflow receipt as confirmation', async () => {
  const { request } = await connect((path, body) => {
    if (path.startsWith('/v1/method-uses?workflow_id=')) return { items: [copy(queued)] };
    if (path === '/v1/method-commands') return { ...receipt(body, queued.id, 4), workflow_id: 'workflow-b' };
  }, false);
  await openUses();
  await click('Repair or replace');
  await change('Use or replace method', calibration.id);
  await click('Remove obsolete parameter · report');
  await click('Preview method');
  await click('Update queued use');
  await screen.findByText(/did not confirm this method request/);
  expect(screen.queryByText('Updated the queued use.')).toBeNull();
  expect(screen.getByRole('button', { name: 'Find method receipt' })).toBeTruthy();
  expect(request.mock.calls.find(([path]) => path === '/v1/method-commands')?.[1]).toMatchObject({
    command: { kind: 'queue', expected_version: queued.version, use_id: queued.id, selection: {
      workflow_id: 'workflow-a', method_id: calibration.id, purpose: queued.selection.purpose,
      bindings: { fixture: queued.selection.bindings.fixture },
    } },
  });
});

it('returns a queue conflict to the draft and clears it on a fresh preview without resubmitting', async () => {
  const { request } = await connect(path => {
    if (path === '/v1/method-commands') throw new DaemonError('conflict', 'Workflow advanced.', 409);
  }, false, [acceptedTask()]);
  await openUses();
  await change('Choose method', calibration.id);
  await input('Purpose', 'Test both modules');
  await change(/fixture · Can arrive/, 'text');
  await input('Text for fixture', 'expiry case');
  await change('Prerequisite · Accepted task · queued', 'success');
  await click('Preview method');
  await click('Queue method');
  const conflict = await screen.findByText(/Workflow advanced.*Choose Preview method/);
  await waitFor(() => expect(document.activeElement).toBe(conflict));
  expect(screen.getByLabelText('Purpose')).toHaveProperty('value', 'Test both modules');
  expect(screen.getByLabelText('Text for fixture')).toHaveProperty('value', 'expiry case');
  expect(screen.getByLabelText(/Prerequisite · Accepted task/)).toHaveProperty('value', 'success');
  await click('Preview method');
  await screen.findByRole('button', { name: 'Queue method' });
  expect(screen.queryByText(/Workflow advanced/)).toBeNull();
  expect(request.mock.calls.filter(([path]) => path === '/v1/method-commands')).toHaveLength(1);
});

it('preserves a draft across a refusal and refuses to overwrite a newer queued use', async () => {
  let version = queued.version;
  await connect((path) => {
    if (path.startsWith('/v1/method-uses?workflow_id=')) return { items: [{ ...copy(queued), version }] };
    if (path === '/v1/method-commands') {
      version++;
      throw new DaemonError('conflict', 'Another client changed the queue.', 409);
    }
  }, false);
  await openUses();
  await click('Repair or replace');
  await input('Purpose', 'Keep this decision');
  await click('Preview method');
  await click('Update queued use');
  await screen.findByText(/This use changed or left the queue/);
  expect(screen.getByRole('button', { name: 'Preview method' })).toHaveProperty('disabled', true);
  expect(screen.getByLabelText('Purpose')).toHaveProperty('value', 'Keep this decision');
  await click('Discard use draft');
  expect(await screen.findByText('Compare delivery · version 4')).toBeTruthy();
});
