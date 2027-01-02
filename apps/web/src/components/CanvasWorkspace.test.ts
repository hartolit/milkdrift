import { afterEach, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import CanvasWorkspaceTestHarness from './CanvasWorkspaceTestHarness.svelte';
import { acceptedTask, checkPort, delayedRead, session, workflow } from '../lib/canvas.test-fixtures';
import { addCanvasTask, cacheTask, copy, createCanvas, freezeCanvas, updateInstructions, type CanvasState } from '../lib/canvas';
import { PROTOCOL, type ChangeWorkflowRequest, type TaskReadDto } from '../lib/protocol.generated';
import * as presentation from '../lib/presentation';
import { DaemonClient, DaemonError } from '../lib/transport';

const version = `major=${PROTOCOL.major}&minor=${PROTOCOL.minor}`;

afterEach(() => { cleanup(); vi.restoreAllMocks(); });
function client(configured = session(), tasks: TaskReadDto[] = []) {
  const connection = new DaemonClient('http://127.0.0.1:3000', 'private-token');
  const request = vi.spyOn(connection, 'request').mockImplementation(async <T>(path: string, body?: unknown): Promise<T> => {
    if (path === '/v1/session') return configured as T;
    if (body) return { request_id: (body as { request_id: string }).request_id, workflow_id: 'workflow-a', generation: 6, aliases: {} } as T;
    return tasks.find((task) => path.endsWith(`/tasks/${task.id}`)) as T;
  });
  return { connection, request };
}
async function addTask(text: string) {
  await fireEvent.click(screen.getByRole('button', { name: 'New task' }));
  await fireEvent.input(screen.getByLabelText('What should this task do?'), { target: { value: text } });
}
function inspector() { return screen.getByRole('complementary', { name: 'Selected item' }); }

it.each(['accepted', 'repaired'])('navigates an %s proposal by receipt without inferring dependencies or opening missing tasks', async status => {
  const source = acceptedTask('plan'), child = acceptedTask('expiry');
  source.definition.title = 'Plan checks';
  source.state = 'completed';
  child.definition.title = 'Check expiry';
  child.state = 'running';
  child.origin = { task_id: source.id, status, aliases: { check: child.id, absent: 'lost' },
    reason: null, review_required: false, response_digest: null, receipt_key: null };
  const tasks = [source, child], snapshot = workflow(tasks);
  snapshot.admissions = [child.origin];
  const { connection, request } = client(session(), tasks);
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: snapshot });
  await fireEvent.click(await screen.findByRole('button', { name: 'Plan checks · completed' }));
  const followUps = within(await screen.findByRole('region', { name: 'Model follow-ups' }));
  expect(followUps.getByRole('heading').textContent).toBe(status === 'accepted' ? 'Proposal accepted' : 'Proposal sent for automatic repair');
  expect(followUps.getByText('2 tasks added to this workflow.')).toBeTruthy();
  expect(followUps.getByText(/Outside this page or retained history · lost/)).toBeTruthy();
  expect(followUps.getAllByRole('button')).toHaveLength(1);
  await fireEvent.click(followUps.getByRole('button', { name: /View follow-up · Check expiry/ }));
  await fireEvent.click(await within(inspector()).findByRole('button', { name: /View proposing task · Plan checks/ }));
  expect(within(inspector()).getByRole('heading', { name: 'Plan checks' })).toBeTruthy();
  expect(request.mock.calls.some(([, body]) => body)).toBe(false);
  expect(child.definition.dependencies).toEqual([]);
});

it('lets the first model task use a smaller tool budget without changing the offered defaults', async () => {
  const configured = session(), { connection, request } = client(configured);
  const offered = copy(configured.limits);
  const initial = createCanvas(configured, { kind: 'new' });
  updateInstructions(initial, addCanvasTask(initial, configured), 'Compile and test');
  let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { session: configured, client: connection, initial, onstate: canvas => state = canvas });
  expect(freezeCanvas(state, configured).request).toMatchObject({ limits: null });
  await fireEvent.click(screen.getByRole('button', { name: /Task limits ·/ }));
  const customize = () => fireEvent.click(screen.getByRole('button', { name: 'Customize task limits' }));
  await customize();
  const set = (name: string, value: string) => fireEvent.input(screen.getByLabelText(name), { target: { value } });
  await set('Tool calls per task', '');
  expect(() => freezeCanvas(state, configured)).toThrow('Review Task limits');
  await set('Tool calls per task', '2');
  await set('Tasks at once', '1.5');
  expect(() => freezeCanvas(state, configured)).toThrow('Review Task limits');
  await fireEvent.click(screen.getByRole('button', { name: 'Use daemon defaults' }));
  expect(freezeCanvas(state, configured).request).toMatchObject({ limits: null });
  await customize();
  await set('Tasks at once', '1');
  await set('Tool calls per task', '2');
  for (const field of ['Tasks', 'Model batches', 'Execution time (ms)']) {
    await set(field, '');
    expect(() => freezeCanvas(state, configured)).toThrow('Review Task limits');
    await set(field, '12');
  }
  await set('Model batches', '6');
  await set('Execution time (ms)', '7200000');
  await fireEvent.click(screen.getByRole('button', { name: 'Back to task' }));
  expect(screen.getByRole('button', { name: 'Task limits · 1 at once · 2 tool calls per task' })).toBeTruthy();
  expect(request.mock.calls.some(([, body]) => body)).toBe(false);
  await fireEvent.click(screen.getByRole('button', { name: 'Start workflow' }));
  await waitFor(() => expect(request.mock.calls.find(([path]) => path === '/v1/workflows')?.[1])
    .toMatchObject({ limits: { ...offered, tasks: 12, model_batches: 6, active_execution_ms: 7200000, concurrent_tasks: 1, tool_calls_per_task: 2 } }));
  expect(configured.limits).toEqual(offered);
});

function uncertainPeer() {
  const task = acceptedTask();
  task.state = 'uncertain';
  task.peer_recovery = {
    peer: 'east', generation: '9007199254740993', invocation: 'm', request: 'request:m', request_digest: 'b3_measurement',
    deadline_unix_ms: 100, attempts: 3, status: 'waiting', execution: null, terminal: null,
    missing_content: false, dispute: null, can_reconcile: true,
  };
  return task;
}

it('lets the reconciler check a saved peer request without permission to edit or retry the operation', async () => {
  const task = uncertainPeer();
  const configured = { ...session(), can_create: false };
  const snapshot = { ...workflow([task]), can_edit: false, can_stop: false };
  const { connection, request } = client(configured, [task]);
  render(CanvasWorkspaceTestHarness, { session: configured, client: connection, workflow: snapshot });
  await fireEvent.click(await screen.findByRole('button', { name: /Accepted task ·/ }));
  expect(screen.getByRole('region', { name: 'Peer evidence' }).textContent).toContain('Automatic checks have stopped');
  await fireEvent.click(screen.getByText('Original operation'));
  expect(screen.getByText('9007199254740993')).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Request stop' })).toBeNull();
  const check = delayedRead<unknown>();
  request.mockReturnValueOnce(check.promise);
  await fireEvent.click(screen.getByRole('button', { name: 'Check original peer request' }));
  await waitFor(() => expect(request).toHaveBeenCalledWith('/v1/workflows/workflow-a/changes',
    { request_id: expect.any(String), expected_generation: 5, changes: [{ kind: 'reconcile', task: task.id }] }));
  expect(screen.getByText('Waiting for the daemon’s reply…')).toBeTruthy();
  expect(screen.queryByText(/unconfirmed/)).toBeNull();
  expect(screen.queryByRole('button', { name: 'Replay exact submission' })).toBeNull();
  const change = request.mock.calls.at(-1)![1] as ChangeWorkflowRequest;
  check.resolve({ request_id: change.request_id, workflow_id: snapshot.id, generation: 6, aliases: {} });
  await screen.findByText(/Observation recorded/);
});

it('drops peer detail on denied reconciliation and preserves the unrelated drawing for review', async () => {
  const task = uncertainPeer(), snapshot = workflow([task]);
  const { connection, request } = client(session(), [task]);
  const initial = createCanvas(session(), { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: 5 });
  const draft = addCanvasTask(initial, session());
  updateInstructions(initial, draft, 'Independent calibration');
  let state!: CanvasState;
  const onerror = vi.fn();
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: snapshot, initial, onerror, onstate: value => state = value });
  await fireEvent.click(await screen.findByRole('button', { name: /Accepted task ·/ }));
  request.mockRejectedValueOnce(new DaemonError('unauthorized', 'Observation access was removed.', 403));
  await fireEvent.click(await screen.findByRole('button', { name: 'Check original peer request' }));
  await screen.findByText('Observation access was removed.');
  expect(screen.queryByRole('region', { name: 'Peer evidence' })).toBeNull();
  expect(state.tasks[0].definition.instructions).toBe('Independent calibration');
  expect(state.pending).toBeNull();
  expect(onerror).not.toHaveBeenCalled();
});

it('refreshes checks and disputes even if the task summary is unchanged and a prior read arrives late', async () => {
  const task = uncertainPeer();
  const other = acceptedTask('other');
  other.definition.title = 'Independent calibration';
  const snapshot = workflow([task, other]);
  const { connection, request } = client(session(), [task, other]);
  const { rerender } = render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: snapshot });
  await fireEvent.click(await screen.findByRole('button', { name: /Accepted task ·/ }));
  await screen.findByRole('button', { name: 'Check original peer request' });
  const late = delayedRead<TaskReadDto>();
  request.mockReturnValueOnce(late.promise)
    .mockResolvedValueOnce({ ...task, peer_recovery: { ...task.peer_recovery!, status: 'disputed', dispute: 'conflict', can_reconcile: false } });
  await rerender({ workflow: { ...snapshot, generation: 6 } });
  await rerender({ workflow: { ...snapshot, generation: 7 } });
  late.resolve(task);
  await screen.findByText(/peer returned conflicting evidence/);
  expect(screen.queryByRole('button', { name: 'Check original peer request' })).toBeNull();
  await rerender({ workflow: { ...snapshot, generation: 7 } });
  expect(request.mock.calls.filter(([path]) => path.endsWith('/other'))).toHaveLength(1);
  expect(request.mock.calls.filter(([path]) => path.endsWith('/accepted-task'))).toHaveLength(3);
});

it('lets a renewer inspect a paused task, its input and its connections without editing or resuming', async () => {
  const task = acceptedTask();
  task.definition.inputs.context = { kind: 'supplied', name: 'brief', optional: false };
  const configured = { ...session(), can_create: false, capabilities: [], authoring: [] };
  const snapshot = { ...workflow([task]), can_edit: false, can_stop: false, can_renew: true,
    pause: { generation: 4, question: 'Approve the investigation?' }, wait_question: 'Review the failed proposal' };
  const { connection, request } = client(configured, [task]);
  const { rerender } = render(CanvasWorkspaceTestHarness, { session: configured, client: connection, workflow: snapshot });
  const node = await screen.findByRole('button', { name: 'Accepted task · queued' });
  await fireEvent.click(node);
  expect(within(inspector()).getByText('Timing & history')).toBeTruthy();
  expect(screen.getByRole('region', { name: 'Workflow pause' }).textContent).toContain(snapshot.wait_question);
  expect(screen.queryAllByRole('button', { name: /^(Resume workflow|Edit task|Remove unstarted task|Request stop|Create correction|Connect from |\+ )/ })).toHaveLength(0);
  expect(screen.queryByLabelText('Attach text file')).toBeNull();
  await fireEvent.drop(node.closest('article')!, { dataTransfer: { files: [new File(['test'], 'brief.txt')] } });
  await fireEvent.click(screen.getByRole('button', { name: 'Required input · waiting' }));
  expect(within(inspector()).getByText('Missing required input')).toBeTruthy();
  expect(screen.queryByLabelText('Replacement text')).toBeNull();
  await fireEvent.click(screen.getByRole('button', { name: 'List' }));
  expect(screen.queryAllByRole('button', { name: 'Connect to…' })).toHaveLength(0);
  await fireEvent.click(screen.getByRole('button', { name: 'Required input → Accepted task · Input' }));
  expect(within(inspector()).getByText('Input')).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Remove connection' })).toBeNull();
  await rerender({ workflow: { ...snapshot, pause: null } });
  expect(screen.getByRole('region', { name: 'Workflow hold' }).textContent).toContain(snapshot.wait_question);
  expect(screen.queryAllByRole('button', { name: /^(Pause workflow|Continue after review)$/ })).toHaveLength(0);
  await fireEvent.click(screen.getByRole('button', { name: 'Workflow' }));
  expect(screen.getByRole('button', { name: 'Renew allowance' })).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Review limits' })).toBeNull();
  expect(request.mock.calls.every(([, body]) => body === undefined)).toBe(true);
});

it('keeps task stop separate from editing and receipt lookup available after a grant changes', async () => {
  const task = acceptedTask();
  const configured = { ...session(), can_create: false };
  const snapshot = workflow([task]);
  const { connection, request } = client(configured, [task]);
  const { rerender } = render(CanvasWorkspaceTestHarness, {
    session: configured, client: connection, workflow: { ...snapshot, can_stop: false },
  });
  await fireEvent.click(await screen.findByRole('button', { name: 'Accepted task · queued' }));
  expect(screen.getByRole('button', { name: 'Edit task' })).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Request stop' })).toBeNull();
  await rerender({ workflow: { ...snapshot, can_edit: false } });
  expect(screen.queryByRole('button', { name: 'Edit task' })).toBeNull();
  request.mockRejectedValueOnce(new Error('Stop reply lost'));
  await fireEvent.click(screen.getByRole('button', { name: 'Request stop' }));
  await screen.findByRole('button', { name: 'Replay exact submission' });
  await rerender({ workflow: { ...snapshot, can_edit: false, can_stop: false } });
  expect(screen.queryByRole('button', { name: 'Replay exact submission' })).toBeNull();
  await fireEvent.click(screen.getByRole('button', { name: 'Find submission receipt' }));
  await screen.findByText('Stop request accepted. Check the task for its outcome.');
  const original = { request_id: task.stop_request_id, expected_generation: snapshot.generation, changes: [{ kind: 'stop', task: task.id }] };
  expect(request.mock.calls.filter(([, body]) => body)).toEqual([
    ['/v1/workflows/workflow-a/changes', original],
    [`/v1/workflow-requests/${task.stop_request_id}/verify?${version}&workflow=workflow-a`, original],
  ]);
});

it('pauses immediately without submitting an unfinished drawing or moving its selection', async () => {
  const existing = acceptedTask(), snapshot = workflow([existing]);
  const initial = createCanvas(session(), { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: snapshot.generation });
  addCanvasTask(initial, session());
  const selected = initial.selected;
  initial.camera = { x: 28, y: 37, zoom: .8 };
  const { connection, request } = client(session(), [existing]), accepted = vi.fn();
  let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: snapshot, initial, onstate: (canvas) => state = canvas, onaccepted: accepted });
  await fireEvent.click(screen.getByRole('button', { name: 'Pause workflow' }));
  await waitFor(() => expect(state.pending).toBeNull());
  expect(request.mock.calls.filter(([, body]) => body).map(([, body]) => body)).toEqual([
    expect.objectContaining({ expected_generation: 5, changes: [{ kind: 'wait', question: 'Paused by you.' }] }),
  ]);
  expect(accepted).not.toHaveBeenCalled();
  expect(state.tasks).toHaveLength(1);
  expect(state.tasks[0].definition.instructions).toBe('');
  expect(state.selected).toBe(selected);
  expect(state.camera).toEqual({ x: 28, y: 37, zoom: .8 });
  expect(state.target).toMatchObject({ generation: 6 });
});

it('keeps a deferred frozen task immutable and requests stop without inventing settlement', async () => {
  const deferred = acceptedTask();
  deferred.reason = 'Project is in use'; deferred.started_at = 10;
  deferred.frozen = { inputs: {}, capability_generation: 3, actor_id: 'actor-a', grant_id: 'grant-a', grant_revision: 1, entered: false };
  const snapshot = workflow([deferred]), initial = createCanvas(session(), { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: snapshot.generation });
  const draft = addCanvasTask(initial, session()); updateInstructions(initial, draft, 'Keep my unrelated idea');
  cacheTask(initial, deferred); initial.selected = deferred.id;
  const { connection, request } = client(session(), [deferred]), accepted = vi.fn();
  let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: snapshot, initial, onstate: (canvas) => state = canvas, onaccepted: accepted });
  expect(within(inspector()).getByText('Waiting before entry')).toBeTruthy();
  expect(within(inspector()).getByText('Project is in use', { selector: '.notice' })).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Edit task' })).toBeNull();
  expect(screen.queryByRole('button', { name: 'Remove unstarted task' })).toBeNull();
  expect(within(inspector()).getByText('No entry recorded')).toBeTruthy();
  await fireEvent.click(screen.getByRole('button', { name: 'Request stop' }));
  await waitFor(() => expect(state.pending).toBeNull());
  expect(request.mock.calls.find(([, body]) => body)?.[1]).toEqual({ request_id: deferred.stop_request_id, expected_generation: 5, changes: [{ kind: 'stop', task: deferred.id }] });
  expect(state.tasks[0].definition.instructions).toBe('Keep my unrelated idea');
  expect(state.selected).toBe(deferred.id); expect(accepted).not.toHaveBeenCalled();
  expect(screen.getByText('Stop request accepted. Check the task for its outcome.')).toBeTruthy();
  expect(within(inspector()).getByText('No settlement recorded')).toBeTruthy();
});

it('recovers the exact resume request while retaining the selected draft and visible pause', async () => {
  const snapshot = workflow(); snapshot.pause = { generation: 4, question: 'Choose the publication date.' };
  const initial = createCanvas(session(), { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: snapshot.generation });
  const draft = addCanvasTask(initial, session()); updateInstructions(initial, draft, 'Keep this unsubmitted task');
  const { connection, request } = client(), accepted = vi.fn(); let state!: CanvasState;
  request.mockImplementation(async <T>(path: string, body?: unknown): Promise<T> => {
    if (body && path.endsWith('/changes')) throw new Error('Resume reply lost');
    if (path.startsWith('/v1/workflow-requests/')) return { request_id: state.pending!.request.request_id, workflow_id: snapshot.id, generation: 6, aliases: {} } as T;
    throw new Error(`Unexpected read: ${path}`);
  });
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: snapshot, initial, onstate: (canvas) => state = canvas, onaccepted: accepted });
  expect(screen.getByRole('region', { name: 'Workflow pause' }).textContent).toContain(snapshot.pause.question);
  await fireEvent.click(screen.getByRole('button', { name: 'Resume workflow' }));
  await screen.findByRole('button', { name: 'Find submission receipt' });
  const pending = copy(state.pending);
  expect(pending).toMatchObject({ control: true, path: '/v1/workflows/workflow-a/changes', request: { expected_generation: 5, changes: [{ kind: 'resume', pause_generation: 4 }] } });
  expect((screen.getByRole('button', { name: 'Resume workflow' }) as HTMLButtonElement).disabled).toBe(true);
  await fireEvent.click(screen.getByRole('button', { name: 'Find submission receipt' }));
  await waitFor(() => expect(state.pending).toBeNull());
  expect(request.mock.calls.filter(([path]) => path.endsWith('/changes'))).toHaveLength(1);
  expect(request).toHaveBeenLastCalledWith(`/v1/workflow-requests/${pending!.request.request_id}/verify?${version}&workflow=workflow-a`, pending!.request);
  expect(state.tasks[0].definition.instructions).toBe('Keep this unsubmitted task');
  expect(state.selected).toBe(draft.id); expect(accepted).not.toHaveBeenCalled();
});

it('uses the current workflow for a control without rebasing an older drawing', async () => {
  const snapshot = workflow(); snapshot.generation = 8;
  const initial = createCanvas(session(), { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: 5 });
  const draft = addCanvasTask(initial, session()); updateInstructions(initial, draft, 'Retain my earlier work');
  initial.changes = [{ kind: 'bind_input', name: 'source', value: { kind: 'text', text: 'Keep this staged source' } }];
  const staged = copy(initial.changes);
  const { connection, request } = client(); let state!: CanvasState;
  request.mockImplementation(async <T>(_path: string, body?: unknown): Promise<T> => ({ request_id: (body as { request_id: string }).request_id, workflow_id: snapshot.id, generation: 9, aliases: {} }) as T);
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: snapshot, initial, onstate: (canvas) => state = canvas });
  await fireEvent.click(screen.getByRole('button', { name: 'Pause workflow' }));
  await waitFor(() => expect(state.pending).toBeNull());
  expect(request).toHaveBeenCalledExactlyOnceWith('/v1/workflows/workflow-a/changes', expect.objectContaining({ expected_generation: 8, changes: [{ kind: 'wait', question: 'Paused by you.' }] }));
  expect(state.target).toMatchObject({ generation: 5 });
  expect(state.tasks[0].definition.instructions).toBe('Retain my earlier work');
  expect(state.changes).toEqual(staged); expect(state.selected).toBe(draft.id);
});

it('leaves an uncertain authoring request intact when a workflow control is attempted', async () => {
  const snapshot = workflow(), initial = createCanvas(session(), { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: snapshot.generation });
  const draft = addCanvasTask(initial, session()); updateInstructions(initial, draft, 'An already submitted task');
  initial.pending = freezeCanvas(initial, session());
  const pending = copy(initial.pending), { connection, request } = client(); let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: snapshot, initial, onstate: (canvas) => state = canvas });
  const pause = screen.getByRole('button', { name: 'Pause workflow' }) as HTMLButtonElement;
  expect(pause.disabled).toBe(true); await fireEvent.click(pause);
  expect(request).not.toHaveBeenCalled(); expect(state.pending).toEqual(pending);
  expect(state.tasks[0].definition.instructions).toBe('An already submitted task');
});

it('refuses a stale control without automatic retry or discarding its unrelated drawing', async () => {
  const snapshot = workflow(); snapshot.pause = { generation: 4, question: 'A decision that may have changed.' };
  const initial = createCanvas(session(), { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: snapshot.generation });
  const draft = addCanvasTask(initial, session()); updateInstructions(initial, draft, 'Do not submit this idea');
  const { connection, request } = client(); let state!: CanvasState;
  request.mockRejectedValue(new DaemonError('conflict', 'A newer decision requires review.', 409));
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: snapshot, initial, onstate: (canvas) => state = canvas });
  await fireEvent.click(screen.getByRole('button', { name: 'Resume workflow' }));
  await waitFor(() => expect(state.pending).toBeNull());
  expect(request).toHaveBeenCalledOnce();
  expect(screen.getByText('The workflow changed. Review its current state before choosing this action again. Your drawing is retained.')).toBeTruthy();
  expect(state.target).toMatchObject({ generation: 5 }); expect(state.selected).toBe(draft.id);
  expect(state.tasks[0].definition.instructions).toBe('Do not submit this idea');
  expect(screen.queryByRole('button', { name: 'Replay exact submission' })).toBeNull();
});

it('waits for the last task detail before allowing shared input replacement', async () => {
  const first = acceptedTask(), next = acceptedTask('later');
  next.definition.title = 'Later task';
  for (const task of [first, next]) task.definition.inputs.document = { kind: 'supplied', name: 'source', optional: false };
  const snapshot = workflow([first, next]);
  const initial = createCanvas(session(), { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: snapshot.generation });
  cacheTask(initial, first); initial.selected = 'supplied:source'; initial.inspector = true;
  const { connection, request } = client();
  const detail = delayedRead<TaskReadDto>();
  request.mockReturnValueOnce(detail.promise);
  let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: snapshot, initial, onstate: (canvas) => state = canvas });
  const supply = screen.getByRole('button', { name: 'Supply input' }) as HTMLButtonElement;
  await fireEvent.input(screen.getByLabelText('Replacement text'), { target: { value: 'Revised' } });
  expect(supply.disabled).toBe(true);
  expect(screen.getByText('Checking which tasks will use this input…')).toBeTruthy();
  expect(screen.queryByText(/^Affected future tasks:/)).toBeNull();
  detail.resolve(next);
  await waitFor(() => expect(supply.disabled).toBe(false));
  expect(screen.getByText(/^Affected future tasks:/).textContent).toContain('Later task');
  await fireEvent.click(supply);
  expect(state.changes).toEqual([{ kind: 'bind_input', name: 'source', value: { kind: 'text', text: 'Revised' } }]);
});

it('keeps supplying input unavailable until an uncertain control receipt is recovered', async () => {
  const task = acceptedTask(); task.definition.inputs.document = { kind: 'supplied', name: 'source', optional: false };
  const snapshot = workflow([task]); snapshot.pause = { generation: 4, question: 'Choose when to continue.' };
  const initial = createCanvas(session(), { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: snapshot.generation });
  cacheTask(initial, task); initial.selected = 'supplied:source'; initial.inspector = true;
  initial.pending = { path: '/v1/workflows/workflow-a/changes', control: true, request: { request_id: 'pending-control', expected_generation: 5, changes: [{ kind: 'resume', pause_generation: 4 }] } };
  const lookup = `/v1/workflow-requests/pending-control/verify?${version}&workflow=workflow-a`;
  const original = copy(initial.pending.request);
  const { connection, request } = client(); let state!: CanvasState;
  request.mockImplementation(async <T>(path: string): Promise<T> => {
    if (path === lookup) return { request_id: 'pending-control', workflow_id: snapshot.id, generation: 6, aliases: {} } as T;
    throw new Error(`Unexpected request: ${path}`);
  });
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: snapshot, initial, onstate: (canvas) => state = canvas });
  const field = screen.getByLabelText('Replacement text') as HTMLTextAreaElement;
  const supply = screen.getByRole('button', { name: 'Supply input' }) as HTMLButtonElement;
  expect(field.disabled).toBe(true); expect(supply.disabled).toBe(true);
  await fireEvent.click(supply); expect(state.changes).toEqual([]);
  await fireEvent.click(screen.getByRole('button', { name: 'Find submission receipt' }));
  await waitFor(() => expect(supply.disabled).toBe(false)); expect(field.disabled).toBe(false);
  expect(state.changes).toEqual([]); expect(state.selected).toBe('supplied:source');
  await fireEvent.input(field, { target: { value: 'The source to use later' } }); await fireEvent.click(supply);
  expect(state.changes).toEqual([{ kind: 'bind_input', name: 'source', value: { kind: 'text', text: 'The source to use later' } }]);
  expect(request).toHaveBeenCalledExactlyOnceWith(lookup, original);
});

async function submit() { await fireEvent.submit(inspector().querySelector('form')!); }

it('does not present a single visible page entry as the workflow result', async () => {
  const task = acceptedTask(), snapshot = workflow([task]);
  snapshot.task_count = 2;
  snapshot.next_task_cursor = 'remaining';
  snapshot.tasks[0].has_result = true;
  const { connection } = client(session(), [task]);
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: snapshot });
  expect(screen.queryByRole('button', { name: 'Read result' })).toBeNull();
  expect(screen.getByRole('button', { name: 'Next task page' })).toBeTruthy();
});

function measurement() {
  const task = uncertainPeer();
  task.state = 'completed';
  task.peer_recovery = { ...task.peer_recovery!, status: 'resolved', terminal: 'success', execution: 'peer-execution' };
  task.result = {
    text: '', text_unavailable: false, text_truncated: false, digest: 'empty-text', follow_up_output: null,
    artifacts: ['retained-measurement'], input_digests: {},
    outputs: { host_result: { available: true, artifact_id: 'retained-measurement', bytes: 3, media_type: 'application/octet-stream' } },
  };
  return task;
}

it('distinguishes an uncertain terminal with no outputs from a readable answer', async () => {
  const task = measurement();
  task.state = 'uncertain';
  task.peer_recovery = null;
  task.reason = 'Could not confirm the provider response';
  task.result!.outputs = {};
  task.result!.artifacts = [];
  const { connection } = client(session(), [task]);
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: workflow([task]) });
  await fireEvent.click(await screen.findByRole('button', { name: 'View task' }));
  await screen.findByText('No output is available to read or download.');
  expect(inspector().textContent).toContain(task.reason);
  expect(screen.queryByRole('button', { name: /^(Read result|Download|Follow up)/ })).toBeNull();
});

it('keeps response details off the card and the full prompt accessible below the answer', async () => {
  const task = acceptedTask();
  task.state = 'completed';
  task.started_at = 10;
  task.definition.instructions = 'Use the submitted durations. '.repeat(40);
  task.result = {
    text: '1:35\nResponse evidence', text_unavailable: false, text_truncated: false, digest: 'digest',
    follow_up_output: 'final_text', artifacts: ['answer'], input_digests: {},
    outputs: { final_text: { available: true, artifact_id: 'answer', bytes: 4, media_type: 'text/plain' } },
  };
  const { connection } = client(session(), [task]);
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: workflow([task]) });
  const card = screen.getByRole('button', { name: 'Accepted task · completed' });
  await waitFor(() => expect(card.textContent).toContain('1:35'));
  expect(card.textContent).not.toContain('Response evidence');
  await fireEvent.click(card);
  const instructions = screen.getByText('Instructions').closest('details')!;
  expect(instructions.open).toBe(false);
  expect(instructions.textContent).toContain(task.definition.instructions);
  await fireEvent.click(screen.getByRole('button', { name: 'Read result' }));
  expect(screen.getByTestId('result-output').textContent).toBe('1:35');
  expect(screen.getByText('Response details').closest('details')!.textContent).toContain('Response evidence');
});

it('shows the confirmed outcome without offering expired bytes as a result', async () => {
  const task = measurement();
  task.result = null;
  task.peer_recovery!.missing_content = true;
  const { connection } = client(session(), [task]);
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: workflow([task]) });
  await fireEvent.click(screen.getByRole('button', { name: 'View task' }));
  const evidence = await screen.findByRole('region', { name: 'Peer evidence' });
  expect(evidence.textContent).toContain('The peer confirmed success');
  expect(evidence.textContent).toContain('The output could not be retrieved');
  expect(screen.queryByText(/No result has been retained yet/)).toBeNull();
  expect(screen.queryByRole('button', { name: /^(Read result|Download|Follow up)/ })).toBeNull();
});

it('offers the exact binary publication to a reader instead of an empty text export', async () => {
  const task = measurement();
  const { connection } = client(session(), [task]);
  const bytes = new Blob([new Uint8Array([0xff, 0, 0x80])]);
  const read = vi.spyOn(connection, 'downloadPublication').mockResolvedValue(bytes);
  const combined = vi.spyOn(connection, 'download');
  const save = vi.spyOn(presentation, 'saveBlob').mockImplementation(() => {});
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: { ...workflow([task]), can_edit: false } });
  await fireEvent.click(await screen.findByRole('button', { name: 'Read result' }));
  const button = await screen.findByRole('button', { name: 'Download host_result · 3 bytes' });
  expect(screen.getByText('application/octet-stream')).toBeTruthy();
  expect(screen.queryByTestId('result-output')).toBeNull();
  expect(screen.queryByRole('button', { name: 'Download result' })).toBeNull();
  expect(screen.queryByText(/Follow up/)).toBeNull();
  await fireEvent.click(button);
  expect(read).toHaveBeenCalledExactlyOnceWith('retained-measurement', 3, session().task_output_limit_bytes, expect.any(AbortSignal));
  expect(save).toHaveBeenCalledExactlyOnceWith('output-host_result.bin', bytes);
  expect(combined).not.toHaveBeenCalled();
});

it('withholds unavailable publications and offers raw bytes when declared text cannot be decoded', async () => {
  const task = measurement();
  task.result!.text_unavailable = true;
  task.result!.outputs.host_result.media_type = 'text/plain';
  task.result!.outputs.expired = { available: false, artifact_id: 'old', bytes: 1, media_type: null };
  task.result!.outputs.restricted = { available: true, artifact_id: null, bytes: 1, media_type: null };
  const { connection } = client(session(), [task]);
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: workflow([task]) });
  await fireEvent.click(await screen.findByRole('button', { name: 'Read result' }));
  await screen.findByText(/cannot be displayed as text/);
  expect(screen.getByText('expired is unavailable.')).toBeTruthy();
  expect(screen.getByText('restricted is unavailable.')).toBeTruthy();
  expect(screen.getAllByRole('button', { name: /^Download / }).map(button => button.textContent?.trim())).toEqual(['Download host_result · 3 bytes']);
});

it('keeps the text preview and combined download ahead of individual outputs', async () => {
  const task = measurement();
  task.result!.text = 'Report';
  task.result!.text_truncated = true;
  task.result!.outputs.report = { available: true, artifact_id: 'report-id', bytes: 24, media_type: 'text/plain' };
  const { connection } = client(session(), [task]);
  const text = new Blob(['Report with more content']);
  const combined = vi.spyOn(connection, 'download').mockResolvedValue(text);
  const save = vi.spyOn(presentation, 'saveBlob').mockImplementation(() => {});
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: workflow([task]) });
  await fireEvent.click(await screen.findByRole('button', { name: 'Read result' }));
  expect((await screen.findByTestId('result-output')).textContent).toBe('Report');
  await fireEvent.click(screen.getByRole('button', { name: 'Download result' }));
  expect(combined).toHaveBeenCalledExactlyOnceWith('/v1/workflows/workflow-a/tasks/accepted-task/result/content', expect.any(AbortSignal));
  expect(save).toHaveBeenCalledExactlyOnceWith('Accepted task-result.txt', text);
  const details = screen.getByText('Individual outputs');
  expect(details.closest('details')?.open).toBe(false);
  await fireEvent.click(details);
  expect(screen.getByRole('button', { name: 'Download report · 24 bytes' })).toBeTruthy();
  expect(screen.getByRole('button', { name: 'Download host_result · 3 bytes' })).toBeTruthy();
});

it('aborts a publication read and ignores its late bytes when workflow access changes', async () => {
  const task = measurement(), snapshot = workflow([task]);
  const { connection, request } = client(session(), [task]);
  const late = delayedRead<Blob>();
  const download = vi.spyOn(connection, 'downloadPublication').mockReturnValue(late.promise);
  const save = vi.spyOn(presentation, 'saveBlob').mockImplementation(() => {});
  const { rerender } = render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: snapshot });
  await fireEvent.click(await screen.findByRole('button', { name: 'Read result' }));
  await fireEvent.click(await screen.findByRole('button', { name: /^Download host_result/ }));
  request.mockResolvedValueOnce({ ...task, result: null, result_restricted: true });
  await rerender({ workflow: { ...snapshot, can_edit: false } });
  await screen.findByText('This connection cannot read the retained result.');
  expect(download.mock.calls[0][3].aborted).toBe(true);
  late.resolve(new Blob(['private']));
  await late.promise;
  expect(save).not.toHaveBeenCalled();
  expect(screen.queryByText(/host_result/)).toBeNull();
});

it.each([403, 404])('withdraws cached outputs on a %i during a named download', async status => {
  const task = measurement();
  const { connection } = client(session(), [task]);
  vi.spyOn(connection, 'downloadPublication').mockRejectedValue(new DaemonError('unavailable', 'Output unavailable.', status));
  const save = vi.spyOn(presentation, 'saveBlob').mockImplementation(() => {});
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: workflow([task]) });
  await fireEvent.click(await screen.findByRole('button', { name: 'Read result' }));
  await fireEvent.click(await screen.findByRole('button', { name: /^Download host_result/ }));
  await screen.findByText('Output unavailable.');
  expect(screen.queryByText(/host_result/)).toBeNull();
  expect(save).not.toHaveBeenCalled();
});

it.each(['failed', 'unavailable', 'ambiguous', 'readable'] as const)('offers no follow-up when the daemon withholds the shortcut for a %s result', async (kind) => {
  const task = acceptedTask();
  task.state = kind === 'failed' ? 'failed' : 'completed';
  const report = { available: kind !== 'unavailable', media_type: 'text/plain', bytes: 6, artifact_id: 'report' };
  task.result = { text: 'report', text_unavailable: false, text_truncated: false, digest: 'digest', follow_up_output: null,
    outputs: kind === 'ambiguous' ? { report, notes: { ...report, artifact_id: 'notes' } }
      : kind === 'readable' ? { final_text: report } : { report },
    artifacts: ['report'], input_digests: {} };
  const { connection, request } = client(session(), [task]);
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: workflow([task]) });
  await fireEvent.click(await screen.findByRole('button', { name: 'Read result' }));
  expect((await screen.findByTestId('result-output')).textContent).toBe('report');
  expect(screen.queryByText(/Follow up/)).toBeNull();
  expect(screen.queryByRole('button', { name: 'Use result' })).toBeNull();
  expect(request.mock.calls.every(([, body]) => !body)).toBe(true);
});

it('binds the exact output named by the daemon only when the workflow is editable and a model accepts context', async () => {
  const task = acceptedTask();
  task.state = 'completed';
  task.definition.actions = { automatic_repair: true };
  task.frozen = { inputs: {}, capability_generation: 3, actor_id: 'actor-a', grant_id: 'grant-a', grant_revision: 1, entered: true };
  task.result = {
    text: 'Report\nNotes', text_unavailable: false, text_truncated: false, digest: 'digest',
    follow_up_output: 'review_notes', artifacts: ['report', 'notes'], input_digests: {},
    outputs: {
      report: { available: true, media_type: 'text/plain', bytes: 6, artifact_id: 'report' },
      review_notes: { available: true, media_type: 'text/plain', bytes: 5, artifact_id: 'notes' },
    },
  };
  const snapshot = workflow([task]), { connection, request } = client(session(), [task]);
  const { rerender } = render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: { ...snapshot, can_edit: false } });
  await fireEvent.click(await screen.findByRole('button', { name: 'Read result' }));
  await screen.findByTestId('result-output');
  expect(screen.queryByText(/Follow up/)).toBeNull();
  const incompatible = session();
  incompatible.authoring[0].allows_additional_inputs = false;
  await rerender({ workflow: snapshot, session: incompatible });
  expect(screen.queryByText(/Follow up/)).toBeNull();
  await rerender({ session: session() });
  expect(screen.getByText('Use review notes as input to a new task.')).toBeTruthy();
  await fireEvent.click(screen.getByRole('button', { name: 'Follow up on this answer' }));
  expect(screen.queryByLabelText('Delegate this workflow')).toBeNull();
  expect(request.mock.calls.every(([, body]) => !body)).toBe(true);
  await fireEvent.input(screen.getByLabelText('What should this task do?'), { target: { value: 'Compare the observations' } });
  await submit();
  expect(request.mock.calls.find(([, body]) => body)?.[1]).toMatchObject({
    expected_generation: snapshot.generation, changes: [{ kind: 'add', definition: {
      dependencies: [task.id], inputs: { context: { kind: 'task_output', task: task.id, output: 'review_notes', optional: false } },
      actions: null, tools: [], paths: [],
    } }],
  });
});

it('keeps the empty workflow unsaved, then submits instructions with a visibly assigned model', async () => {
  const { connection, request } = client();
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection });
  expect(screen.getByRole('region', { name: 'Workflow canvas' })).toBeTruthy();
  expect(request).not.toHaveBeenCalled();
  await addTask('Research motion matching');
  expect((screen.getByLabelText('Model or agent') as HTMLSelectElement).selectedOptions[0].text).toBe('Research model');
  expect(inspector().querySelectorAll('textarea[required]')).toHaveLength(1);
  expect(screen.queryByLabelText('Input binding name')).toBeNull();
  await submit();
  await waitFor(() => expect(request.mock.calls.some(([path, body]) => path === '/v1/workflows' && !!body)).toBe(true));
  const sent = request.mock.calls.find(([, body]) => body)?.[1];
  expect(sent).toMatchObject({
    title: 'Research motion matching', finish_when_settled: true, tasks: [{ definition: {
      instructions: 'Research motion matching', capability: { id: 'model-a', operation: 'model.generate' },
      inputs: {}, tools: [], paths: [], actions: null,
    } }],
  });
});

it('delegates one goal without assembling tasks, enabling tools or setting up ongoing review', async () => {
  const configured = session(), { connection, request } = client(configured);
  Object.assign(configured.authoring[0], { supports_tools: false, supports_file_tools: false, supports_assessment: false });
  render(CanvasWorkspaceTestHarness, { session: configured, client: connection });
  const goal = 'Develop a Rust approach to learned animation.';
  await addTask(goal);
  const delegate = screen.getByRole('checkbox', { name: 'Delegate this workflow', checked: false, description: /one task/ });
  expect(delegate.closest('details')).toBeNull();
  expect(screen.queryByLabelText('Let this model propose follow-up tasks')).toBeNull();
  await fireEvent.click(delegate);
  expect(screen.getByRole('checkbox', { name: 'Delegate this workflow', checked: true,
    description: /permissions and limits.*without asking again.*Ongoing review is a separate choice/ })).toBeTruthy();
  expect(screen.getByRole('checkbox', { name: 'Retry proposals with an invalid format', checked: true })).toBeTruthy();
  expect(request).not.toHaveBeenCalled();
  await fireEvent.click(screen.getByRole('button', { name: 'Start workflow' }));
  await waitFor(() => expect(request.mock.calls.filter(([, body]) => body)).toMatchObject([
    ['/v1/workflows', { title: goal, finish_when_settled: true, limits: null, inputs: {},
      tasks: [{ definition: { instructions: goal, inputs: {}, dependencies: [], tools: [], paths: [], actions: { automatic_repair: true } } }],
    }],
  ]));
});

it('keeps task proposals and format retry separate when editing queued work', async () => {
  const task = acceptedTask(), { connection, request } = client(session(), [task]);
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: workflow([task]) });
  await fireEvent.click(await screen.findByRole('button', { name: 'Accepted task · queued' }));
  await fireEvent.click(await screen.findByRole('button', { name: 'Edit task' }));
  expect(screen.queryByLabelText('Delegate this workflow')).toBeNull();
  await fireEvent.click(screen.getByText('Tools & autonomy'));
  await fireEvent.click(screen.getByLabelText('Let this model propose follow-up tasks'));
  expect(screen.getByRole('checkbox', { name: 'Retry proposals with an invalid format', checked: false })).toBeTruthy();
  await submit();
  await waitFor(() => expect(request.mock.calls.find(([, body]) => body)?.[1]).toMatchObject({
    changes: [{ kind: 'revise', task: task.id, definition: { actions: { automatic_repair: false } } }],
  }));
});

it('keeps the goal when a model loses proposal support and lets the author return to one task', async () => {
  const configured = session(), refreshed = session();
  refreshed.authoring[0].supports_actions = false;
  const { connection, request } = client(refreshed);
  const { rerender } = render(CanvasWorkspaceTestHarness, { session: configured, client: connection });
  await addTask('Compare these observations');
  await fireEvent.click(screen.getByLabelText('Delegate this workflow'));
  await submit();
  await screen.findByText(/This model cannot propose tasks/);
  expect(request.mock.calls.some(([, body]) => body)).toBe(false);
  await rerender({ session: refreshed });
  expect(screen.queryByLabelText('Delegate this workflow')).toBeNull();
  expect(screen.queryByLabelText('Retry proposals with an invalid format')).toBeNull();
  await fireEvent.click(screen.getByText('Tools & autonomy'));
  await fireEvent.click(screen.getByLabelText('Let this model propose follow-up tasks'));
  await submit();
  await waitFor(() => expect(request.mock.calls.find(([, body]) => body)?.[1]).toMatchObject({
    tasks: [{ definition: { instructions: 'Compare these observations', actions: null } }],
  }));
});

it('makes adding models discoverable without discarding the selected draft', async () => {
  const onmodels = vi.fn(), { connection } = client();
  let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, onmodels, onstate: (canvas) => state = canvas });
  await addTask('Keep these instructions');
  await fireEvent.click(screen.getByRole('button', { name: 'View models & agents' }));
  expect(onmodels).toHaveBeenCalledOnce();
  expect(state.tasks[0].definition.instructions).toBe('Keep these instructions');
});

it('connects text by keyboard selection without introducing protocol fields', async () => {
  const { connection } = client(); let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, onstate: (canvas) => state = canvas });
  await addTask('Summarize this source');
  expect(screen.getByRole('region', { name: 'Workflow canvas' }).closest('[inert]')).toBeNull();
  await fireEvent.click(screen.getByRole('button', { name: 'Inputs' }));
  await fireEvent.click(screen.getByRole('button', { name: 'Add text to canvas' }));
  await fireEvent.input(screen.getByLabelText('Input text'), { target: { value: 'Captured research notes' } });
  await fireEvent.click(screen.getByRole('button', { name: 'Connect to…' }));
  await fireEvent.change(screen.getByLabelText('Destination task'), { target: { value: state.tasks[0].id } });
  await fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
  expect(Object.values(state.tasks[0].definition.inputs)).toEqual([{ kind: 'inline', value: { kind: 'text', text: 'Captured research notes' } }]);
  expect(screen.getByRole('region', { name: 'Workflow canvas' })).toBeTruthy();
  for (const name of ['Input binding name', 'Input policy', 'Supplied input name', 'New output name', 'Batch alias']) expect(screen.queryByLabelText(name)).toBeNull();
});

it('connects a genuine draft output and its dependency in the same atomic drawing', async () => {
  const { connection } = client(); let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, onstate: (canvas) => state = canvas });
  await addTask('Produce research'); const producer = state.tasks[0];
  await addTask('Compose research'); const consumer = state.tasks[1];
  await fireEvent.click(screen.getByRole('button', { name: 'Connect from Produce research' }));
  await fireEvent.change(screen.getByLabelText('Destination task'), { target: { value: consumer.id } });
  await fireEvent.change(screen.getByLabelText('Result to use'), { target: { value: 'final_text' } });
  await fireEvent.click(screen.getByRole('checkbox', { name: 'Continue if this optional result is absent' }));
  await fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
  expect(state.tasks[0].definition.outputs).toEqual({ final_text: { required: false, media_type: 'text/plain', max_bytes: 1048576 } });
  expect(Object.values(state.tasks[1].definition.inputs)).toEqual([{ kind: 'task_output', task: producer.id, output: 'final_text', optional: true }]);
  expect(state.tasks[1].definition.dependencies).toEqual([producer.id]);
});

it('reuses an accepted queued file source after a fresh read', async () => {
  const original = acceptedTask(); original.definition.inputs.file = { kind: 'inline', value: { kind: 'uploaded', input_id: 'captured-file' } };
  original.inline_inputs.file = { availability: 'available', value: { restricted: false, kind: 'text_file', name: 'Cargo.toml', text: '[package]', text_truncated: false, digest: 'file-digest', artifact_id: null } };
  const { connection } = client(session(), [original]); let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: workflow([original]), onstate: (canvas) => state = canvas });
  await screen.findByRole('button', { name: 'Connect from Cargo.toml' });
  await addTask('Inspect a captured manifest');
  await fireEvent.click(screen.getByRole('button', { name: 'Connect from Cargo.toml' }));
  await fireEvent.change(screen.getByLabelText('Destination task'), { target: { value: state.tasks[0].id } });
  await fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
  expect(Object.values(state.tasks[0].definition.inputs)).toEqual([{ kind: 'inline', value: { kind: 'uploaded', input_id: 'captured-file' } }]);
});

it('drops cached results when the last detail expires and keeps the spending and receipt explanation accessible', async () => {
  const task = acceptedTask();
  task.state = 'completed';
  task.result = { text: 'Earlier answer', text_unavailable: false, text_truncated: false, digest: 'digest', follow_up_output: null,
    outputs: {}, artifacts: [], input_digests: {} };
  const { connection } = client(session(), [task]);
  const { rerender } = render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: workflow([task]) });
  await fireEvent.click(await screen.findByRole('button', { name: 'Read result' }));
  expect((await screen.findByTestId('result-output')).textContent).toBe('Earlier answer');
  await rerender({ workflow: { ...workflow(), generation: 6, admitted_tasks: 1, expired_tasks: 1 } });
  expect(screen.queryByTestId('result-output')).toBeNull();
  expect(screen.getByRole('heading', { name: 'No retained tasks' })).toBeTruthy();
  expect(screen.getByText(/0 retained tasks · 1 expired/)).toBeTruthy();
  expect(within(inspector()).getByText(/outside this page or retained history/)).toBeTruthy();
  await fireEvent.click(screen.getByRole('button', { name: 'Workflow' }));
  expect(within(inspector()).getByText('Expired task details').nextElementSibling?.textContent).toBe('1');
  expect(within(inspector()).getByText(/prior spending and receipts/)).toBeTruthy();
});

it('reuses the in-flight task read on selection and ignores its late result after expiry without losing a draft', async () => {
  const task = acceptedTask();
  task.state = 'completed';
  const snapshot = workflow([task]);
  const initial = createCanvas(session(), { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: 5 });
  const draft = addCanvasTask(initial, session());
  updateInstructions(initial, draft, 'Unsubmitted instructions');
  const { connection, request } = client();
  let release!: () => void;
  const gate = new Promise<void>(resolve => { release = resolve; });
  request.mockImplementation(async <T>() => { await gate; return task as T; });
  let state!: CanvasState;
  const { rerender } = render(CanvasWorkspaceTestHarness, { session: session(), client: connection,
    workflow: snapshot, initial, onstate: canvas => state = canvas });
  await fireEvent.click(screen.getByRole('button', { name: 'Accepted task · completed' }));
  expect(request).toHaveBeenCalledOnce();
  await rerender({ workflow: { ...workflow(), generation: 6, admitted_tasks: 1, expired_tasks: 1 } });
  release();
  await Promise.all(request.mock.results.map(result => result.value));
  expect(state.details).toHaveLength(0);
  expect(state.tasks[0].definition.instructions).toBe('Unsubmitted instructions');
});

it('rechecks a selected task before the current page on expiry and changed access', async () => {
  const inPage = acceptedTask('later'), selected = acceptedTask('earlier');
  const snapshot = { ...workflow([inPage]), task_count: 2 };
  const initial = createCanvas(session(), { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: 5 });
  initial.camera = { x: 23, y: 37, zoom: .75 };
  const draft = addCanvasTask(initial, session());
  updateInstructions(initial, draft, 'Preserve this draft');
  initial.selected = selected.id;
  initial.inspector = true;
  const previous: TaskReadDto = { ...selected, state: 'completed', result: {
    text: 'Outdated report', text_unavailable: false, text_truncated: false, digest: 'digest',
    follow_up_output: 'final_text', outputs: {}, artifacts: [], input_digests: {},
  } };
  cacheTask(initial, previous);
  const { connection, request } = client();
  const late = delayedRead<TaskReadDto>();
  const signals: AbortSignal[] = [];
  request.mockImplementation(async <T>(path: string, _body?: unknown, signal?: AbortSignal) => {
    if (path.endsWith('/later')) return inPage as T;
    expect(path).toBe('/v1/workflows/workflow-a/tasks/earlier');
    signals.push(signal!);
    if (signals.length === 1) return await late.promise as T;
    if (signals.length === 2) return { ...previous, result: { ...previous.result, text: 'Current report' } } as T;
    if (signals.length === 3) return { ...selected, state: 'completed', result_restricted: true } as T;
    if (signals.length === 4) throw new DaemonError('not_found', 'No retained task', 404);
    return selected as T;
  });
  let state!: CanvasState;
  const { rerender } = render(CanvasWorkspaceTestHarness, { initial, workflow: snapshot, session: session(), client: connection, onstate: value => state = value });
  await screen.findByText('Loading the selected task…');
  expect(screen.queryByText('Outdated report')).toBeNull();
  await rerender({ workflow: { ...snapshot } });
  expect(signals).toHaveLength(1);
  const changed = { ...snapshot, generation: 6, can_stop: false };
  await rerender({ workflow: changed });
  await screen.findByText('Current report');
  expect(signals[0].aborted).toBe(true);
  late.resolve(previous);
  await late.promise;
  await fireEvent.click(await screen.findByRole('button', { name: 'Read result' }));
  expect(screen.getByTestId('result-output').textContent).toBe('Current report');
  const restricted = { ...changed, can_edit: false };
  await rerender({ workflow: restricted });
  await screen.findByText('This connection cannot read the retained result.');
  expect(screen.queryByText(/Current report|Outdated report/)).toBeNull();
  await rerender({ workflow: { ...restricted, expired_tasks: 1, generation: 7 } });
  expect((await screen.findByRole('alert')).textContent).toContain('details may have expired');
  expect(screen.queryByTestId('result-output')).toBeNull();
  await fireEvent.click(screen.getByRole('button', { name: 'Retry task' }));
  expect((await screen.findByTestId('task-id')).textContent).toBe(selected.id);
  expect(state.tasks[0].definition.instructions).toBe('Preserve this draft');
  expect(state.camera).toEqual(initial.camera);
  expect(signals).toHaveLength(5);
});

function offPageResult() {
  const here = acceptedTask('here'), source = measurement();
  here.definition.dependencies = [source.id];
  source.result!.text = 'Retained answer';
  source.result!.digest = 'answer-digest';
  const snapshot = { ...workflow([here]), task_count: 2 };
  const initial = createCanvas(session(), { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: 5 });
  initial.selected = source.id;
  initial.inspector = true;
  return { here, source, snapshot, initial };
}

it('keeps the selected answer and reads the new page when its old page request fails late', async () => {
  const { here, source, snapshot, initial } = offPageResult();
  const first = { ...workflow([source]), task_count: 2, next_task_cursor: 'more' };
  const { connection, request } = client(session(), [source, here]);
  const old = delayedRead<TaskReadDto>(), bytes = delayedRead<Blob>();
  request.mockReturnValueOnce(old.promise);
  const download = vi.spyOn(connection, 'download').mockReturnValue(bytes.promise);
  const save = vi.spyOn(presentation, 'saveBlob').mockImplementation(() => {});
  const onerror = vi.fn();
  let state!: CanvasState;
  const { rerender } = render(CanvasWorkspaceTestHarness, { initial, workflow: first, session: session(), client: connection,
    onerror, onstate: value => state = value });
  expect(request).toHaveBeenCalledOnce();
  await rerender({ workflow: snapshot });
  const read = await screen.findByRole('button', { name: 'Read result' });
  read.focus();
  await fireEvent.click(read);
  await fireEvent.click(screen.getByRole('button', { name: 'Download result' }));
  old.reject(new DaemonError('unavailable', 'Obsolete page failure', 503));
  await waitFor(() => expect(state.details.map(task => task.id)).toContain(here.id));
  expect(onerror).not.toHaveBeenCalled();
  expect(screen.getByTestId('task-id').textContent).toBe(source.id);
  expect(screen.getByTestId('result-output').textContent).toBe('Retained answer');
  expect(document.activeElement).toBe(read);
  expect(download.mock.calls[0][1].aborted).toBe(false);
  const answer = new Blob(['Retained answer']);
  bytes.resolve(answer);
  await waitFor(() => expect(save).toHaveBeenCalledExactlyOnceWith('Accepted task-result.txt', answer));
  expect(request.mock.calls.map(([path]) => path.split('/').at(-1))).toEqual([source.id, source.id, here.id]);
});

it.each([
  new DaemonError('unauthorized', 'Access removed', 403),
  new DaemonError('daemon_identity_mismatch', 'Different daemon', 409),
])('reports a connection failure from a previous page immediately: $code', async failure => {
  const { here, source, snapshot, initial } = offPageResult();
  const { connection, request } = client(session(), [here, source]);
  const old = delayedRead<TaskReadDto>(), onerror = vi.fn();
  request.mockReturnValueOnce(old.promise);
  const { rerender } = render(CanvasWorkspaceTestHarness, { initial, workflow: { ...workflow([source]), task_count: 2 },
    session: session(), client: connection, onerror });
  await rerender({ workflow: snapshot });
  await screen.findByText('Retained answer');
  old.reject(failure);
  await waitFor(() => expect(onerror).toHaveBeenCalledExactlyOnceWith(failure));
});

it.each(['late answer', 'late failure'])('keeps a newer restriction after paging back before a %s', async outcome => {
  const { here, source, snapshot, initial } = offPageResult();
  const first = { ...workflow([source]), task_count: 2, next_task_cursor: 'more' };
  const restricted = { ...source, result: null, result_restricted: true };
  const { connection, request } = client(session(), [here, restricted]);
  const old = delayedRead<TaskReadDto>(), onerror = vi.fn();
  request.mockReturnValueOnce(old.promise);
  const { rerender } = render(CanvasWorkspaceTestHarness, { initial, workflow: first, session: session(), client: connection, onerror });
  await rerender({ workflow: snapshot });
  await screen.findByText('This connection cannot read the retained result.');
  await rerender({ workflow: first });
  if (outcome === 'late answer') old.resolve(source);
  else old.reject(new DaemonError('unavailable', 'Obsolete page failure', 503));
  await Promise.allSettled(request.mock.results.map(result => result.value));
  await rerender({ workflow: { ...first } });
  expect(onerror).not.toHaveBeenCalled();
  expect(screen.queryByText('Retained answer')).toBeNull();
  expect(screen.getByText('This connection cannot read the retained result.')).toBeTruthy();
  expect(request).toHaveBeenCalledTimes(2);
});

it.each([503, 404])('requires a fresh page read after a point recheck returns %i and an older answer arrives', async status => {
  const { here, source, snapshot, initial } = offPageResult();
  const first = { ...workflow([source]), task_count: 2, next_task_cursor: 'more' };
  const restricted = { ...source, result: null, result_restricted: true };
  const { connection, request } = client();
  const old = delayedRead<TaskReadDto>(), fresh = delayedRead<TaskReadDto>();
  let reads = 0;
  request.mockImplementation(async <T>(path: string) => {
    if (path.endsWith('/here')) return here as T;
    expect(path).toBe('/v1/workflows/workflow-a/tasks/' + source.id);
    reads++;
    if (reads === 1) return await old.promise as T;
    if (reads === 2) return restricted as T;
    if (reads === 3) throw new DaemonError(status === 404 ? 'not_found' : 'unavailable', 'Recheck failed', status);
    return await fresh.promise as T;
  });
  const { rerender } = render(CanvasWorkspaceTestHarness, { initial, workflow: first, session: session(), client: connection });
  await rerender({ workflow: snapshot });
  await screen.findByText('This connection cannot read the retained result.');
  await rerender({ workflow: { ...snapshot, updated_at: 20 } });
  await screen.findByRole('button', { name: 'Retry task' });

  // Both the original page and the failed recheck now have an empty cache.
  // The earlier reply still cannot establish current read permission.
  await rerender({ workflow: { ...first, updated_at: 20 } });
  old.resolve(source);
  await waitFor(() => expect(reads).toBe(4));
  expect(screen.queryByText('Retained answer')).toBeNull();
  fresh.resolve(restricted);
  await screen.findByText('This connection cannot read the retained result.');
  expect(screen.getByTestId('task-id').textContent).toBe(source.id);
  expect(screen.queryByRole('button', { name: 'Read result' })).toBeNull();
});

it('finishes a slow off-page read under continuous changes and rechecks once without losing answer focus', async () => {
  const { here, source, snapshot, initial } = offPageResult();
  const { connection, request } = client();
  const reads = [delayedRead<TaskReadDto>(), delayedRead<TaskReadDto>(), delayedRead<TaskReadDto>()];
  const signals: AbortSignal[] = [];
  request.mockImplementation(async <T>(path: string, _body?: unknown, signal?: AbortSignal) => {
    if (path.endsWith('/here')) return here as T;
    expect(path).toBe('/v1/workflows/workflow-a/tasks/accepted-task');
    signals.push(signal!);
    return await reads[signals.length - 1].promise as T;
  });
  const { rerender } = render(CanvasWorkspaceTestHarness, { initial, workflow: snapshot, session: session(), client: connection });
  await screen.findByText('Loading the selected task…');
  for (let generation = 6; generation <= 11; generation++) {
    await rerender({ workflow: { ...snapshot, generation, updated_at: generation } });
  }
  expect(signals).toHaveLength(1);
  expect(signals[0].aborted).toBe(false);
  reads[0].resolve(source);
  const read = await screen.findByRole('button', { name: 'Read result' });
  read.focus();
  await fireEvent.click(read);
  expect(screen.getByTestId('task-id').textContent).toBe(source.id);
  expect(signals).toHaveLength(2);
  for (let updated_at = 12; updated_at <= 17; updated_at++) {
    await rerender({ workflow: { ...snapshot, generation: 11, updated_at } });
    expect(screen.getByTestId('result-output').textContent).toBe('Retained answer');
    expect(document.activeElement).toBe(read);
  }
  expect(signals).toHaveLength(2);
  reads[1].resolve(copy(source));
  await waitFor(() => expect(signals).toHaveLength(3));
  expect(document.activeElement).toBe(read);
  reads[2].resolve({ ...source, result: null, result_restricted: true });
  await screen.findByText('This connection cannot read the retained result.');
  expect(screen.queryByText('Retained answer')).toBeNull();
  expect(signals).toHaveLength(3);
});

it.each(['text', 'publication', 'denied', 'failure'])('honors an off-page %s download across an unrelated update', async outcome => {
  const { here, source, snapshot, initial } = offPageResult();
  const { connection, request } = client(session(), [here, source]);
  const late = delayedRead<Blob>();
  const download = vi.spyOn(connection, 'download').mockReturnValue(late.promise);
  const publication = vi.spyOn(connection, 'downloadPublication').mockReturnValue(late.promise);
  const save = vi.spyOn(presentation, 'saveBlob').mockImplementation(() => {});
  const { rerender } = render(CanvasWorkspaceTestHarness, { initial, workflow: snapshot, session: session(), client: connection });
  await fireEvent.click(await screen.findByRole('button', { name: 'Read result' }));
  const binary = outcome === 'publication' || outcome === 'denied';
  if (binary) await fireEvent.click(screen.getByText('Individual outputs'));
  await fireEvent.click(screen.getByRole('button', { name: binary ? /^Download host_result/ : 'Download result' }));
  const signal = binary ? publication.mock.calls[0][3] : download.mock.calls[0][1];
  request.mockResolvedValueOnce(copy(source));
  await rerender({ workflow: { ...snapshot, generation: 6 } });
  await waitFor(() => expect(request.mock.calls.filter(([path]) => path.endsWith('/' + source.id))).toHaveLength(2));
  expect(signal.aborted).toBe(false);
  expect(screen.getByTestId('result-output').textContent).toBe('Retained answer');
  if (outcome === 'denied' || outcome === 'failure') {
    late.reject(new DaemonError('unavailable', 'Could not download answer', outcome === 'denied' ? 403 : 503));
    await screen.findByText('Could not download answer');
    expect(save).not.toHaveBeenCalled();
    if (outcome === 'denied') {
      expect(screen.queryByText('Retained answer')).toBeNull();
      expect(screen.getByRole('button', { name: 'Retry task' })).toBeTruthy();
    } else {
      expect(screen.getByRole('button', { name: 'Download result' })).toHaveProperty('disabled', false);
    }
  } else {
    const bytes = new Blob([binary ? 'raw' : 'Retained answer']);
    late.resolve(bytes);
    await waitFor(() => expect(save).toHaveBeenCalledExactlyOnceWith(binary ? 'output-host_result.bin' : 'Accepted task-result.txt', bytes));
  }
});

it.each(['on the page', 'outside the page'])('keeps downloading a confirmed result %s when a different task cannot refresh', async where => {
  const { here, source, snapshot, initial } = offPageResult();
  const { connection, request } = client(session(), [here, source]);
  const page = where === 'on the page' ? workflow([source, here]) : snapshot;
  const late = delayedRead<Blob>();
  const download = vi.spyOn(connection, 'download').mockReturnValue(late.promise);
  const save = vi.spyOn(presentation, 'saveBlob').mockImplementation(() => {});
  const { rerender } = render(CanvasWorkspaceTestHarness, { initial, workflow: page, session: session(), client: connection });
  await fireEvent.click(await screen.findByRole('button', { name: 'Read result' }));
  await fireEvent.click(screen.getByRole('button', { name: 'Download result' }));
  request.mockImplementation(async <T>(path: string) => {
    if (path.endsWith('/here')) throw new DaemonError('unavailable', 'New task unavailable', 503);
    return copy(source) as T;
  });
  await rerender({ workflow: { ...page, generation: 6, tasks: page.tasks.map(item => item.id === here.id ? { ...item, version: 2 } : item) } });
  await screen.findByText('New task unavailable');
  expect(download.mock.calls[0][1].aborted).toBe(false);
  const bytes = new Blob(['Retained answer']);
  late.resolve(bytes);
  await waitFor(() => expect(save).toHaveBeenCalledExactlyOnceWith('Accepted task-result.txt', bytes));
});

it.each(['access', 'restriction', 'expiry', 'different output', 'new selection', 'closed reader'])('cancels the off-page download on %s and ignores late bytes', async change => {
  const { here, source, snapshot, initial } = offPageResult();
  const { connection, request } = client(session(), [here, source]);
  const late = delayedRead<Blob>();
  const publication = vi.spyOn(connection, 'downloadPublication').mockReturnValue(late.promise);
  const save = vi.spyOn(presentation, 'saveBlob').mockImplementation(() => {});
  const { rerender } = render(CanvasWorkspaceTestHarness, { initial, workflow: snapshot, session: session(), client: connection });
  await fireEvent.click(await screen.findByRole('button', { name: 'Read result' }));
  await fireEvent.click(screen.getByText('Individual outputs'));
  await fireEvent.click(screen.getByRole('button', { name: /^Download host_result/ }));
  if (change === 'new selection') await fireEvent.click(screen.getByRole('button', { name: 'Accepted task · queued' }));
  else if (change === 'closed reader') {
    await fireEvent.click(screen.getByRole('button', { name: 'Hide result' }));
    await fireEvent.click(await screen.findByRole('button', { name: 'Read result' }));
  } else {
    const replacement = copy(source);
    replacement.result!.outputs.host_result.artifact_id = 'different';
    request.mockImplementation(async <T>(path: string) => {
      if (path.endsWith('/here')) return here as T;
      if (change === 'expiry') throw new DaemonError('not_found', 'Task expired', 404);
      return (change === 'different output' ? replacement : { ...source, result: null, result_restricted: true }) as T;
    });
    await rerender({ workflow: { ...snapshot, generation: 6, can_edit: change !== 'access', expired_tasks: change === 'expiry' ? 1 : 0 } });
  }
  await waitFor(() => expect(publication.mock.calls[0][3].aborted).toBe(true));
  late.resolve(new Blob(['raw']));
  await late.promise;
  expect(save).not.toHaveBeenCalled();
  if (['access', 'restriction', 'expiry'].includes(change)) expect(screen.queryByText('Retained answer')).toBeNull();
});

it('drops an off-page dependency after a refused download, even before a new workflow snapshot', async () => {
  const { here, source, snapshot, initial } = offPageResult();
  source.result!.text = 'Private report';
  const { connection, request } = client(session(), [here, source]);
  vi.spyOn(connection, 'download').mockRejectedValue(new DaemonError('forbidden', 'No download', 403));
  const { rerender } = render(CanvasWorkspaceTestHarness, { initial, workflow: snapshot, session: session(), client: connection });
  await fireEvent.click(await screen.findByRole('button', { name: 'Read result' }));
  expect(screen.getByTestId('result-output').textContent).toBe('Private report');
  const old = delayedRead<TaskReadDto>();
  request.mockReturnValueOnce(old.promise);
  await rerender({ workflow: { ...snapshot, updated_at: 20 } });
  const refresh = request.mock.calls.at(-1)!;
  expect(refresh[0]).toBe('/v1/workflows/workflow-a/tasks/accepted-task');
  await fireEvent.click(screen.getByRole('button', { name: 'Download result' }));
  await screen.findByRole('button', { name: 'Retry task' });
  expect(screen.queryByText('Private report')).toBeNull();
  expect(refresh[2]?.aborted).toBe(true);
  request.mockResolvedValueOnce({ ...source, result: null, result_restricted: true });
  await fireEvent.click(screen.getByRole('button', { name: 'Retry task' }));
  await screen.findByText('This connection cannot read the retained result.');
  old.resolve(source);
  await old.promise;
  expect(screen.queryByText('Private report')).toBeNull();
});

it('cancels the point read on another selection and ignores a late refusal', async () => {
  const here = acceptedTask('here'), other = acceptedTask('other');
  const snapshot = { ...workflow([here]), task_count: 2 };
  const initial = createCanvas(session(), { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: 5 });
  initial.inspector = true;
  initial.selected = other.id;
  const { connection, request } = client();
  const late = delayedRead<TaskReadDto>(), onerror = vi.fn();
  request.mockImplementation(async <T>(path: string) => (path.endsWith('/other') ? await late.promise : here) as T);
  let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { initial, workflow: snapshot, session: session(), client: connection, onerror, onstate: value => state = value });
  await screen.findByText('Loading the selected task…');
  const card = screen.getByRole('button', { name: 'Accepted task · queued' });
  card.focus();
  await fireEvent.click(card);
  expect(request.mock.calls.find(([path]) => path.endsWith('/other'))?.[2]?.aborted).toBe(true);
  late.reject(new DaemonError('forbidden', 'Obsolete denial', 403));
  await Promise.allSettled(request.mock.results.map(result => result.value));
  expect(onerror).not.toHaveBeenCalled();
  expect(screen.getByTestId('task-id').textContent).toBe(here.id);
  expect(document.activeElement).toBe(inspector());
  expect(state.details.map(task => task.id)).toEqual([here.id]);
});

it('keeps unchanged reads in flight and fetches only the changed task when another detail arrives late', async () => {
  const first = acceptedTask('first'), next = acceptedTask('second');
  next.definition.title = 'Later review';
  const snapshot = workflow([first, next]);
  const { connection, request } = client(session());
  const slow = delayedRead<TaskReadDto>();
  const finished: TaskReadDto = { ...next, state: 'completed', started_at: 52, ended_at: 103 };
  request.mockImplementation(async <T>(path: string) => {
    if (path.endsWith('/first')) return first as T;
    return (request.mock.calls.length === 2 ? await slow.promise : finished) as T;
  });
  let state!: CanvasState;
  const { rerender } = render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: snapshot, onstate: canvas => state = canvas });
  await waitFor(() => expect(state.details).toHaveLength(1));
  for (let generation = 6; generation <= 12; generation++) {
    await rerender({ workflow: { ...workflow([first, finished]), generation } });
  }
  expect(request).toHaveBeenCalledTimes(2);
  slow.resolve(next);
  await waitFor(() => expect(state.details.find(detail => detail.id === next.id)?.state).toBe('completed'));
  expect(request.mock.calls.map(([path]) => path.split('/').at(-1))).toEqual(['first', 'second', 'second']);
  await rerender({ workflow: { ...workflow([first, finished]), generation: 13 } });
  expect(request).toHaveBeenCalledTimes(3);
});

it('invalidates cached and outstanding detail when workflow access changes at the same task version', async () => {
  const task = acceptedTask();
  task.state = 'completed';
  task.result = { text: 'Original answer', text_unavailable: false, text_truncated: false, digest: 'digest',
    follow_up_output: 'answer', outputs: {}, artifacts: [], input_digests: {} };
  const snapshot = workflow([task]), { connection, request } = client(session(), [task]);
  const { rerender } = render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: snapshot });
  await fireEvent.click(await screen.findByRole('button', { name: 'Read result' }));
  await screen.findByText('Original answer', { selector: 'pre' });
  const late = delayedRead<TaskReadDto>();
  request.mockImplementationOnce(async () => late.promise)
    .mockResolvedValueOnce({ ...task, result: null, result_restricted: true });
  await rerender({ workflow: { ...snapshot, can_edit: false } });
  expect(screen.queryByText('Original answer')).toBeNull();
  expect(request).toHaveBeenCalledTimes(2);
  await rerender({ workflow: { ...snapshot, can_edit: false, can_stop: false } });
  await screen.findByText('This connection cannot read the retained result.');
  expect(request.mock.calls[1][2]?.aborted).toBe(true);
  late.resolve(task);
  await Promise.all(request.mock.results.map(result => result.value));
  expect(screen.queryByText('Original answer')).toBeNull();
  expect(screen.queryByText(/Follow up/)).toBeNull();
});

it('keeps the canvas camera while selection changes only the left inspector', async () => {
  const first = acceptedTask('a'), second = acceptedTask('b'); second.definition.title = 'Another task';
  const snapshot = workflow([first, second]), initial = createCanvas(session(), { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: snapshot.generation });
  initial.camera = { x: 28, y: 37, zoom: .8 }; cacheTask(initial, first); cacheTask(initial, second);
  const { connection } = client(session(), [first, second]); let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: snapshot, initial, onstate: (canvas) => state = canvas });
  await fireEvent.click(screen.getByRole('button', { name: 'Accepted task · queued' }));
  expect(within(inspector()).getByRole('heading', { name: 'Accepted task' })).toBeTruthy();
  await fireEvent.click(screen.getByRole('button', { name: 'Another task · queued' }));
  expect(within(inspector()).getByRole('heading', { name: 'Another task' })).toBeTruthy();
  expect(screen.getByRole('region', { name: 'Workflow canvas' })).toBeTruthy();
  expect(state.camera).toEqual({ x: 28, y: 37, zoom: .8 });
});

it('distinguishes a required model answer from a passing check and names its method use only for visible inputs', async () => {
  const sources = ['Reports', 'Timetable'].map(purpose => {
    const task = acceptedTask(purpose);
    task.definition.title = 'Compile and test';
    task.state = 'completed';
    task.method_origin = { alias: 'compiler', use_id: purpose, purpose, sources: [], aliases: { compiler: task.id }, exports: {}, local_changes: false };
    return task;
  });
  const task = acceptedTask('verify');
  task.definition.dependencies = sources.map(source => source.id);
  task.frozen = { inputs: {}, capability_generation: 3, actor_id: 'actor-a', grant_id: 'grant-a', grant_revision: 1, entered: true };
  task.state = 'completed';
  for (const source of sources) {
    const restricted = source.id === 'Reports';
    task.definition.inputs[source.id] = { kind: 'task_output', task: source.id, output: 'final_text', optional: false };
    task.frozen.inputs[source.id] = { restricted, kind: 'artifact', name: null, text: null, text_truncated: false, digest: null, artifact_id: restricted ? null : 'answer' };
  }
  const tasks = [...sources, task], configured = session(), snapshot = workflow(tasks);
  const initial = createCanvas(configured, { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: snapshot.generation });
  for (const item of tasks) cacheTask(initial, item);
  const { connection } = client(configured, tasks);
  render(CanvasWorkspaceTestHarness, { initial, session: configured, client: connection, workflow: snapshot });
  await fireEvent.click(await screen.findByRole('button', { name: 'Accepted task · completed' }));
  expect(within(inspector()).getByRole('button', { name: /Timetable · Compile and test\s*Required result/ })).toBeTruthy();
  const frozen = within(inspector()).getByText('Inputs used at start').closest('details')!;
  expect(frozen.textContent).toContain('Timetable · Compile and test · Answer text');
  expect(frozen.textContent).toContain('Access restricted');
  expect(frozen.textContent).not.toContain('Reports');
});

it('labels frozen inputs from their captured value after a shared source is replaced', async () => {
  const original = acceptedTask(); original.state = 'completed'; original.started_at = 10; original.ended_at = 20;
  original.definition.inputs.context = { kind: 'supplied', name: 'shared', optional: false };
  const captured = { restricted: false, kind: 'text', name: null, text: 'Original shared context', text_truncated: false, digest: 'original', artifact_id: null };
  original.frozen = { inputs: { context: captured }, capability_generation: 3, actor_id: 'actor-a', grant_id: 'grant-a', grant_revision: 1, entered: true };
  const snapshot = workflow([original]); snapshot.supplied_inputs.shared = { availability: 'available', value: { ...captured, text: 'Replacement shared context', digest: 'replacement' } };
  const { connection } = client(session(), [original]);
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: snapshot });
  await fireEvent.click(await screen.findByRole('button', { name: 'Accepted task · completed' }));
  const frozen = within(inspector()).getByText('Inputs used at start').closest('details')!;
  expect(frozen.textContent).toContain('Original shared context');
  expect(frozen.textContent).not.toContain('Replacement shared context');
});

it('keeps the submitted alias until the receipt confirms this request and workflow', async () => {
  const snapshot = workflow();
  const initial = createCanvas(session(), { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: 5 });
  const draft = addCanvasTask(initial, session());
  updateInstructions(initial, draft, 'Return to this answer');
  initial.pending = freezeCanvas(initial, session());
  const receipt = { request_id: initial.pending.request.request_id, workflow_id: snapshot.id, generation: 6, aliases: { [draft.id]: 'answer' } };
  const { connection, request } = client(), accepted = vi.fn();
  request.mockResolvedValueOnce({ ...receipt, request_id: 'another' }).mockResolvedValueOnce({ ...receipt, workflow_id: 'other' }).mockResolvedValueOnce(receipt);
  let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { initial, workflow: snapshot, session: session(), client: connection, onstate: value => state = value, onaccepted: accepted });
  const lookup = () => fireEvent.click(screen.getByRole('button', { name: 'Find submission receipt' }));
  for (let reply = 0; reply < 2; reply++) {
    await lookup();
    await screen.findByText(/did not confirm these changes/);
    expect(accepted).not.toHaveBeenCalled();
    expect(state.selected).toBe(draft.id);
  }
  await lookup();
  await waitFor(() => expect(accepted).toHaveBeenCalledExactlyOnceWith(receipt));
});

it.each([false, true])('recovers the exact pending drawing without resubmission with delegation set to %s', async delegate => {
  const configured = session(), { connection, request } = client(configured); let state!: CanvasState;
  const accepted = vi.fn(async () => {});
  request.mockImplementation(async <T>(path: string): Promise<T> => {
    if (path === '/v1/session') return configured as T;
    if (path === '/v1/workflows') throw new Error('Reply lost');
    return { request_id: state.pending!.request.request_id, workflow_id: 'workflow-a', generation: 1, aliases: {} } as T;
  });
  render(CanvasWorkspaceTestHarness, { session: configured, client: connection, onstate: (canvas) => state = canvas, onaccepted: accepted });
  await addTask('Keep exact work');
  if (delegate) {
    await fireEvent.click(screen.getByLabelText('Delegate this workflow'));
    await fireEvent.click(screen.getByRole('button', { name: 'Workflow' }));
    await fireEvent.click(screen.getByLabelText('Finish when required work settles'));
    await fireEvent.click(screen.getByRole('button', { name: 'Back to task' }));
    await fireEvent.click(screen.getByLabelText('Retry proposals with an invalid format'));
  }
  await submit();
  await screen.findByRole('button', { name: 'Find submission receipt' });
  const frozen = copy(state.pending!.request);
  expect(frozen).toMatchObject({
    finish_when_settled: !delegate, tasks: [{ definition: { actions: delegate ? { automatic_repair: false } : null } }],
  });
  await fireEvent.click(screen.getByRole('button', { name: 'Workflow' }));
  expect((screen.getByLabelText('Workflow name') as HTMLInputElement).disabled).toBe(true);
  expect((screen.getByLabelText('Finish when required work settles') as HTMLInputElement).disabled).toBe(true);
  await fireEvent.click(screen.getByRole('button', { name: 'Find submission receipt' }));
  await waitFor(() => expect(accepted).toHaveBeenCalledOnce());
  expect(request.mock.calls.filter(([, body]) => body)).toEqual([
    ['/v1/workflows', frozen],
    [`/v1/workflow-requests/${frozen.request_id}/verify?${version}`, frozen],
  ]);
});

it('keeps a refused drawing editable, then protects the new request through a lost reply and an overloaded replay', async () => {
  const configured = session(), { connection, request } = client(configured);
  const accepted = vi.fn(async () => {});
  let state!: CanvasState;
  request.mockResolvedValueOnce(configured)
    .mockRejectedValueOnce(new DaemonError('overload', 'Submit fewer tasks or wait for work to settle.', 429))
    .mockResolvedValueOnce(configured)
    .mockRejectedValueOnce(new Error('Reply lost'))
    .mockRejectedValueOnce(new DaemonError('overload', 'Daemon queue full', 429));
  render(CanvasWorkspaceTestHarness, { session: configured, client: connection, onstate: (canvas) => state = canvas, onaccepted: accepted });
  await addTask('Keep my instructions');
  await submit();
  await screen.findByText('Submit fewer tasks or wait for work to settle.');
  expect(state.pending).toBeNull();
  expect(state.conflict).toBe(false);
  expect(state.tasks[0].definition.instructions).toBe('Keep my instructions');
  expect(screen.queryByRole('button', { name: 'Replay exact submission' })).toBeNull();
  await fireEvent.input(screen.getByLabelText('What should this task do?'), { target: { value: 'A smaller change' } });
  await submit();
  await fireEvent.click(await screen.findByRole('button', { name: 'Replay exact submission' }));
  await screen.findByText('Daemon queue full');
  const original = copy(state.pending!.request);
  const posted = request.mock.calls.filter(([, body]) => body).map(([, body]) => body);
  expect(posted).toEqual([expect.objectContaining({ request_id: expect.not.stringMatching(original.request_id) }), original, original]);
  expect(state.tasks[0].definition.instructions).toBe('A smaller change');
  expect(accepted).not.toHaveBeenCalled();
  await fireEvent.click(screen.getByRole('button', { name: 'Find submission receipt' }));
  await waitFor(() => expect(accepted).toHaveBeenCalledOnce());
  expect(request).toHaveBeenLastCalledWith(`/v1/workflow-requests/${original.request_id}/verify?${version}`, original);
});

it('retains rejected drawings and requires explicit review after a stale generation', async () => {
  const snapshot = workflow(), configured = session(), { connection, request } = client(configured); let state!: CanvasState;
  request.mockImplementation(async <T>(path: string, body?: unknown): Promise<T> => {
    if (path === '/v1/session') return configured as T;
    if (body) throw new DaemonError('conflict', 'Another client changed the workflow.', 409);
    return { ...snapshot, generation: 6 } as T;
  });
  render(CanvasWorkspaceTestHarness, { session: configured, client: connection, workflow: snapshot, onstate: (canvas) => state = canvas });
  await addTask('Retained after conflict'); await submit();
  await screen.findByRole('button', { name: 'Refresh workflow for review' });
  expect(state.tasks[0].definition.instructions).toBe('Retained after conflict');
  expect(state.pending).toBeNull();
  await fireEvent.click(screen.getByRole('button', { name: 'Refresh workflow for review' }));
  await waitFor(() => expect(state.conflict).toBe(false));
  expect(request.mock.calls.filter(([, body]) => body)).toHaveLength(1);
});

it('does not submit a drawing after fresh authentication changes actor', async () => {
  const configured = session(), { connection, request } = client({ ...configured, actor_id: 'other-actor' });
  const onerror = vi.fn();
  render(CanvasWorkspaceTestHarness, { session: configured, client: connection, onerror });
  await addTask('Do not transfer ownership'); await submit();
  await waitFor(() => expect(onerror).toHaveBeenCalled());
  expect(request.mock.calls.filter(([, body]) => body)).toHaveLength(0);
  expect(onerror.mock.calls[0][0]).toMatchObject({ status: 401 });
});

it.each([false, true])('submits selected work with dismissal while preserving a separate wait, legacy hold %s', async (held) => {
  const original = acceptedTask(); original.state = 'completed'; original.started_at = 1; original.ended_at = 2;
  const snapshot = workflow([original]); snapshot.wait_question = 'Await budget approval'; snapshot.admissions = [{ task_id: original.id, review_required: held, status: held ? 'pending' : 'rejected', response_digest: 'proposal', reason: held ? null : 'Invalid proposal', receipt_key: null, aliases: {} }];
  const { connection, request } = client(session(), [original]); let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: snapshot, onstate: (canvas) => state = canvas });
  await waitFor(() => expect(state.details).toHaveLength(1));
  await fireEvent.click(screen.getByRole('button', { name: 'Accepted task · completed' }));
  expect(!!screen.queryByText(/predates the upgrade/)).toBe(held);
  expect(request.mock.calls.filter(([, body]) => body)).toHaveLength(0);
  await fireEvent.click(screen.getByRole('button', { name: 'Dismiss reviewed proposal' }));
  await addTask('Reviewed replacement task'); await submit();
  await waitFor(() => expect(request.mock.calls.some(([, body]) => body)).toBe(true));
  const body = request.mock.calls.find(([, body]) => body)![1] as ChangeWorkflowRequest;
  expect(body.changes.map((change) => change.kind)).toEqual(['add', 'dismiss_admission']);
  expect(body.changes.some((change) => change.kind === 'continue')).toBe(false);
});

it.each([
  { delay: 'none', start: 'detail' },
  { delay: 'workflow', start: 'detail' },
  { delay: 'task', start: 'detail' },
  { delay: 'task', start: 'live' },
  { delay: 'task', start: 'none' },
])('keeps an edit through a conflict refresh with delay=$delay and start=$start', async ({ delay, start }) => {
  const original = acceptedTask(), snapshot = workflow([original]), configured = session(), initial = createCanvas(configured, { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: 5 }); cacheTask(initial, original);
  const { connection, request } = client(configured, [original]); let state!: CanvasState;
  const pending = delayedRead<void>();
  const reading = delayedRead<void>();
  request.mockImplementation(async <T>(path: string, body?: unknown): Promise<T> => {
    if (path === '/v1/session') return configured as T;
    if (body) throw new DaemonError('conflict', 'Task already started', 409);
    const read = path.endsWith(`/tasks/${original.id}`) ? 'task' : 'workflow';
    if (read === delay) {
      reading.resolve();
      await pending.promise;
    }
    if (read === 'task') return (start === 'detail' ? { ...original, state: 'running', started_at: 99 } : original) as T;
    return { ...snapshot, generation: 6 } as T;
  });
  const { rerender } = render(CanvasWorkspaceTestHarness, { session: configured, client: connection, workflow: snapshot, initial, onstate: (canvas) => state = canvas });
  await fireEvent.click(screen.getByRole('button', { name: 'Accepted task · queued' }));
  await fireEvent.click(screen.getByRole('button', { name: 'Edit task' }));
  await fireEvent.input(screen.getByLabelText('What should this task do?'), { target: { value: 'Prospective edit' } });
  await submit(); await screen.findByRole('button', { name: 'Refresh workflow for review' });
  await fireEvent.click(screen.getByRole('button', { name: 'Refresh workflow for review' }));
  if (delay !== 'none') {
    await reading.promise;
    const latest = start === 'live' ? workflow([{ ...original, state: 'running', started_at: 99 }]) : snapshot;
    await rerender({ workflow: { ...latest, generation: 7 } });
    pending.resolve();
  }
  await waitFor(() => expect(state.error).toContain(start === 'none' ? 'changed again' : 'has started'));
  expect(state.tasks[0].definition.instructions).toBe('Prospective edit');
  expect(state.conflict).toBe(true);
  expect(state.target).toMatchObject({ generation: 5 });
  expect(request.mock.calls.filter(([, body]) => body)).toHaveLength(1);
});

it('retains camera and draft when switching to the accessible list and back', async () => {
  const configured = session(), initial = createCanvas(configured, { kind: 'new' }), task = addCanvasTask(initial, configured); updateInstructions(initial, task, 'Keyboard task');
  const { connection } = client(configured); let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { session: configured, client: connection, initial, onstate: (canvas) => state = canvas });
  const camera = { ...state.camera };
  await fireEvent.click(screen.getByRole('button', { name: 'List' }));
  expect(screen.getByRole('region', { name: 'Tasks and inputs' })).toBeTruthy();
  await fireEvent.click(screen.getByRole('button', { name: 'Canvas' }));
  expect(state.camera).toEqual(camera);
  expect(state.tasks[0].definition.instructions).toBe('Keyboard task');
});

it('shares the finite output allowance visibly before connecting a second genuine result', async () => {
  const configured = session(); configured.authoring[0].outputs = configured.authoring[0].outputs.map((port) => ({ ...port, max_bytes: 2097152 }));
  const { connection } = client(configured); let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { session: configured, client: connection, onstate: (canvas) => state = canvas });
  await addTask('Producer'); const producer = state.tasks[0];
  await addTask('First consumer'); const first = state.tasks[1];
  await fireEvent.click(screen.getByRole('button', { name: 'Connect from Producer' }));
  await fireEvent.change(screen.getByLabelText('Destination task'), { target: { value: first.id } });
  await fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
  expect(state.tasks[0].definition.outputs.model_response.max_bytes).toBe(2097152);
  await addTask('Second consumer'); const second = state.tasks[2];
  await fireEvent.click(screen.getByRole('button', { name: 'Connect from Producer' }));
  await fireEvent.change(screen.getByLabelText('Destination task'), { target: { value: second.id } });
  await fireEvent.change(screen.getByLabelText('Result to use'), { target: { value: 'final_text' } });
  expect(screen.getByText(/shares its 2 MiB result allowance/)).toBeTruthy();
  await fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
  expect(Object.values(state.tasks.find((task) => task.id === producer.id)!.definition.outputs).map((port) => port.max_bytes)).toEqual([1048576, 1048576]);
});

it('does not silently drop a selected correction consumer after its details leave the cache', async () => {
  const failed = acceptedTask('failed'); failed.state = 'failed'; failed.started_at = 1; failed.ended_at = 2;
  const replacement = acceptedTask('replacement'); replacement.state = 'completed'; replacement.definition.corrective_of = failed.id;
  const consumers = ['First consumer', 'Second consumer'].map((title, i) => {
    const task = acceptedTask('consumer-' + i);
    task.definition.title = title;
    task.definition.inputs.source = { kind: 'task_output', task: failed.id, output: 'model_response', optional: false };
    task.definition.dependencies = [failed.id];
    return task;
  });
  const page = [failed, replacement, consumers[1]];
  const tasks = [...page, consumers[0]], snapshot = workflow(tasks);
  const { connection, request } = client(session(), tasks);
  let state!: CanvasState;
  const { rerender } = render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: snapshot, onstate: canvas => state = canvas });
  await fireEvent.click(await screen.findByRole('button', { name: 'Accepted task · failed' }));
  await fireEvent.click(await screen.findByRole('button', { name: 'Use correction for future work' }));
  await fireEvent.change(screen.getByLabelText('Successful correction'), { target: { value: replacement.id } });
  for (const consumer of consumers) await fireEvent.click(screen.getByLabelText(consumer.definition.title));
  await rerender({ workflow: { ...workflow(page), generation: 6, admitted_tasks: 4, expired_tasks: 1 } });
  await waitFor(() => expect(screen.queryByLabelText('First consumer')).toBeNull());
  const second = screen.getByLabelText('Second consumer') as HTMLInputElement;
  expect(second.checked).toBe(true);
  await fireEvent.click(second);
  await fireEvent.click(second);
  await fireEvent.click(screen.getByRole('button', { name: 'Use selected correction' }));
  expect(state.changes).toEqual([]);
  expect(screen.getByRole('alert').textContent).toContain('Review the correction');
  expect(request.mock.calls.some(([, body]) => body)).toBe(false);
});

it.each([false, true])('selects a correction and named future consumers for a checked plan set to %s', async checked => {
  const failed = acceptedTask('failed'); failed.state = 'failed'; failed.started_at = 1; failed.ended_at = 2; failed.definition.title = 'Failed research';
  const replacement = acceptedTask('replacement'); replacement.state = 'completed'; replacement.started_at = 3; replacement.ended_at = 4; replacement.definition.title = 'Repaired research'; replacement.definition.corrective_of = failed.id;
  const consumer = acceptedTask('consumer'); consumer.definition.title = 'Waiting composition'; consumer.definition.inputs.source = { kind: 'task_output', task: failed.id, output: 'model_response', optional: false }; consumer.definition.dependencies = [failed.id];
  const tasks = [failed, replacement, consumer], snapshot = { ...workflow(tasks), require_project_check: checked }, initial = createCanvas(session(), { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: snapshot.generation }); for (const task of tasks) cacheTask(initial, task);
  const { connection, request } = client(session(), tasks);
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: snapshot, initial });
  await fireEvent.click(screen.getByRole('button', { name: 'Failed research · failed' }));
  await fireEvent.click(screen.getByRole('button', { name: 'Use correction for future work' }));
  expect((screen.getByLabelText('Successful correction') as HTMLSelectElement).value).toBe(replacement.id);
  expect(request.mock.calls.some(([, body]) => body)).toBe(false);
  if (checked) {
    expect(screen.queryByRole('checkbox', { name: 'Waiting composition' })).toBeNull();
    expect(screen.getByText('Waiting composition · source')).toBeTruthy();
  } else await fireEvent.click(screen.getByRole('checkbox', { name: 'Waiting composition' }));
  await fireEvent.click(screen.getByRole('button', { name: 'Use selected correction' }));
  await fireEvent.click(screen.getByRole('button', { name: 'Apply changes' }));
  await waitFor(() => expect(request.mock.calls.some(([, body]) => body)).toBe(true));
  expect((request.mock.calls.find(([, body]) => body)![1] as ChangeWorkflowRequest).changes).toEqual([{ kind: 'adopt_correction', task: failed.id, correction: replacement.id, redirects: [{ consumer: consumer.id, expected_version: consumer.version, input: 'source' }] }]);
});

it('waits for other pages before adopting a correction for a checked plan', async () => {
  const failed = acceptedTask('failed'); failed.state = 'failed';
  const replacement = acceptedTask('replacement'); replacement.state = 'completed'; replacement.definition.corrective_of = failed.id;
  const tasks = [failed, replacement], snapshot = { ...workflow(tasks), task_count: 3, next_task_cursor: 'next', require_project_check: true };
  const { connection, request } = client(session(), tasks);
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: snapshot });
  await fireEvent.click(await screen.findByRole('button', { name: 'Accepted task · failed' }));
  await fireEvent.click(await screen.findByRole('button', { name: 'Use correction for future work' }));
  expect(await screen.findByText(/Load all task pages/)).toBeTruthy();
  expect(screen.getByRole('button', { name: 'Use selected correction' })).toHaveProperty('disabled', true);
  expect(request.mock.calls.some(([, body]) => body)).toBe(false);
});

it('clears cached observations without discarding draft content', async () => {
  const task = acceptedTask(), configured = session(), snapshot = workflow([task]), initial = createCanvas(configured, { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: snapshot.generation }); cacheTask(initial, task);
  const added = addCanvasTask(initial, configured); updateInstructions(initial, added, 'Keep my draft');
  const { connection } = client(configured, [task]); let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { session: configured, client: connection, workflow: snapshot, initial, onstate: (canvas) => state = canvas });
  await fireEvent.click(screen.getByRole('button', { name: 'Workflow' }));
  await fireEvent.click(screen.getByRole('button', { name: 'Clear cached details' }));
  expect(state.details).toHaveLength(0);
  expect(state.tasks[0].definition.instructions).toBe('Keep my draft');
  await fireEvent.click(screen.getByRole('button', { name: 'Accepted task · queued' }));
  await waitFor(() => expect(state.details).toHaveLength(1));
});


it('releases discarded draft layout and binding entries for repeated authoring', async () => {
  const { connection } = client(); let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, onstate: (canvas) => state = canvas });
  for (let round = 0; round < 4; round++) {
    await addTask('Disposable draft');
    await fireEvent.click(screen.getByRole('button', { name: '+ Add input' }));
    const source = state.sources[0], task = state.tasks[0];
    expect(state.bindings).toEqual({ [`${task.id}:${source.id}`]: source.id });
    await fireEvent.click(screen.getByRole('button', { name: 'Disposable draft · Unsaved changes' }));
    await fireEvent.click(screen.getByRole('button', { name: 'Discard task' }));
    expect(state.bindings).toEqual({});
    expect(state.positions[task.id]).toBeUndefined();
    await fireEvent.click(screen.getByRole('button', { name: 'Text input · Unsaved changes' }));
    await fireEvent.click(screen.getByRole('button', { name: 'Discard input' }));
    expect(state.positions).toEqual({});
  }
});

it('preserves the whole root when granting an explicitly available root folder', async () => {
  const configured = session(); configured.filesystem_roots = [{ path: '/', label: 'Root folder', read: true, write: false }];
  const { connection } = client(configured); let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { session: configured, client: connection, onstate: (canvas) => state = canvas });
  await addTask('Inspect selected folder');
  await fireEvent.change(screen.getByLabelText('Daemon folder'), { target: { value: '/' } });
  await fireEvent.click(screen.getByRole('button', { name: 'Allow folder access' }));
  expect(state.tasks[0].definition.paths).toEqual([{ path: '/', write: false }]);
  expect(state.tasks[0].definition.tools).toEqual([{ kind: 'read_file' }]);
});


it.each([true, false])('only restores instructions automatically after failure before external entry (entered %s)', async (entered) => {
  const task = acceptedTask();
  task.state = 'failed';
  task.started_at = 1;
  task.ended_at = 2;
  task.frozen = { inputs: {}, capability_generation: 3, actor_id: 'actor-a', grant_id: 'grant-a', grant_revision: 1, entered };
  const configured = session(), { connection, request } = client(configured, [task]);
  render(CanvasWorkspaceTestHarness, { session: configured, client: connection, workflow: workflow([task]) });
  await fireEvent.click(await screen.findByRole('button', { name: 'Accepted task · failed' }));
  await fireEvent.click(await screen.findByRole('button', { name: 'Use correction for future work' }));
  expect(screen.getByText(/No successful correction is loaded/)).toBeTruthy();
  await fireEvent.click(screen.getByRole('button', { name: 'Create correction' }));
  const input = screen.getByLabelText('What should this task do?') as HTMLTextAreaElement;
  expect(input.value).toBe(entered ? '' : task.definition.instructions);
  await fireEvent.input(input, { target: { value: 'Adjust build flags' } });
  expect(task.definition.instructions).toBe('Accepted task');
  expect(request.mock.calls.some(([, body]) => body)).toBe(false);
});

it('keeps the original project check when retrying without adding a separate completion requirement', async () => {
  const task = acceptedTask();
  task.state = 'failed';
  task.definition.outputs.project_check = { required: true, media_type: checkPort.media_type, max_bytes: 1024 };
  const configured = session(), { connection } = client(configured, [task]);
  configured.authoring[0].outputs.push(checkPort);
  let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { session: configured, client: connection, workflow: workflow([task]), onstate: (canvas) => state = canvas });
  await fireEvent.click(await screen.findByRole('button', { name: 'Accepted task · failed' }));
  await fireEvent.click(screen.getByRole('button', { name: 'Create correction' }));
  expect(state.tasks[0].definition).toMatchObject({ outputs: task.definition.outputs, required: false, corrective_of: task.id });
  expect(screen.getByText(/use the correction on the original task/)).toBeTruthy();
  expect(task.definition.required).toBe(true);
});

it('points to the final worker for evidence and avoids offering a replacement for a checked planner', async () => {
  const task = acceptedTask();
  task.state = 'completed';
  task.definition.actions = { automatic_repair: true, require_project_check: true };
  const configured = session(), { connection } = client(configured, [task]);
  const snapshot = { ...workflow([task]), require_project_check: true };
  render(CanvasWorkspaceTestHarness, { session: configured, client: connection, workflow: snapshot });
  await fireEvent.click(await screen.findByRole('button', { name: 'Accepted task · completed' }));
  expect(screen.getByText(/Look for the check receipt on the final task/)).toBeTruthy();
  expect(screen.queryByText(/Verified · Project checks passed/)).toBeNull();
  expect(screen.queryByRole('button', { name: 'Create correction' })).toBeNull();
  expect(screen.queryByRole('button', { name: 'New task' })).toBeNull();
  expect(screen.queryByRole('button', { name: /Connect from/ })).toBeNull();
});

it.each(['accepted', 'rejected', 'dismissed'])('explains how to restart after a checked proposal was %s without losing manual pause control', async status => {
  const task = acceptedTask();
  task.state = 'completed';
  task.definition.actions = { automatic_repair: true, require_project_check: true };
  const configured = session(), { connection, request } = client(configured, [task]);
  const snapshot = { ...workflow([task]), require_project_check: true, checked_goal_needs_restart: true,
    pause: status === 'accepted' ? { generation: 4, question: 'Which target?' } : null,
    wait_question: status !== 'accepted' ? 'The project settings changed' : null,
    admissions: [{ task_id: task.id, status, aliases: {}, review_required: false, reason: null, response_digest: null, receipt_key: null }] };
  render(CanvasWorkspaceTestHarness, { session: configured, client: connection, workflow: snapshot });
  await fireEvent.click(await screen.findByRole('button', { name: 'Accepted task · completed' }));
  const notice = screen.getByRole('region', { name: 'Planning stopped' });
  expect(notice.textContent).toContain('Start a new workflow');
  expect(screen.queryByText(/Add the tasks and connections/)).toBeNull();
  expect(screen.queryByRole('button', { name: 'Continue after review' })).toBeNull();
  if (status === 'accepted') {
    expect(notice.textContent).toContain('Which target?');
    expect(notice.textContent).toContain('Resume only releases the pause');
    expect(screen.getByRole('button', { name: 'Resume workflow' })).toBeTruthy();
  } else expect(notice.textContent).toContain(snapshot.wait_question);
  expect(request.mock.calls.some(([, body]) => body)).toBe(false);
});

it('retains the checked plan rules on a page without the planner or check receipt', async () => {
  const task = acceptedTask();
  task.state = 'failed';
  task.definition.dependencies = ['previous'];
  task.definition.dependency_predicates = { previous: 'success' };
  task.definition.inputs.context = { kind: 'task_output', task: 'previous', output: 'final_text', optional: false };
  const configured = session(), { connection } = client(configured, [task]);
  const snapshot = { ...workflow([task]), require_project_check: true, task_count: 4 };
  let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { session: configured, client: connection, workflow: snapshot, onstate: (canvas) => state = canvas });
  await fireEvent.click(await screen.findByRole('button', { name: 'Accepted task · failed' }));
  expect(screen.queryByRole('button', { name: 'New task' })).toBeNull();
  await fireEvent.click(screen.getByRole('button', { name: 'Create correction' }));
  expect(state.tasks[0].definition).toMatchObject({ required: false, corrective_of: task.id,
    dependencies: task.definition.dependencies, dependency_predicates: task.definition.dependency_predicates, inputs: task.definition.inputs });
  expect(screen.getByText(/This correction keeps the same model/)).toBeTruthy();
  expect(screen.queryByLabelText('Model or agent')).toBeNull();
  expect(screen.queryByRole('button', { name: 'Attach file' })).toBeNull();
});

it('a correction retains the original source connections when the new draft becomes reactive', async () => {
  const original = acceptedTask(); original.state = 'stopped'; original.definition.inputs.context = { kind: 'supplied', name: 'original-context', optional: false };
  const snapshot = workflow([original]), configured = session(), initial = createCanvas(configured, { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: snapshot.generation }); cacheTask(initial, original);
  const { connection } = client(configured, [original]); let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { session: configured, client: connection, workflow: snapshot, initial, onstate: (canvas) => state = canvas });
  await fireEvent.click(screen.getByRole('button', { name: 'Accepted task · stopped' }));
  await fireEvent.click(screen.getByRole('button', { name: 'Create correction' }));
  expect((screen.getByLabelText('What should this task do?') as HTMLTextAreaElement).value).toBe('');
  await fireEvent.input(screen.getByLabelText('What should this task do?'), { target: { value: 'Repair this analysis' } });
  expect(state.tasks[0].definition.inputs).toEqual(original.definition.inputs);
  expect(state.tasks[0].definition.corrective_of).toBe(original.id);
});


it('refuses reusing a restricted source and exposes no ungranted folder picker', async () => {
  const original = acceptedTask(); original.definition.inputs.context = { kind: 'supplied', name: 'private-context', optional: false };
  original.supplied_inputs = { 'private-context': { availability: 'restricted', value: null } };
  const snapshot = workflow([original]); snapshot.supplied_inputs = original.supplied_inputs;
  const configured = session(), initial = createCanvas(configured, { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: snapshot.generation }); cacheTask(initial, original);
  const { connection, request } = client(configured, [original]); let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { session: configured, client: connection, workflow: snapshot, initial, onstate: (canvas) => state = canvas });
  await addTask('Consume available context');
  expect(screen.queryByLabelText('Daemon folder')).toBeNull();
  expect(screen.queryByRole('button', { name: 'Allow folder access' })).toBeNull();
  await fireEvent.click(screen.getByRole('button', { name: 'Connect from Required input' }));
  await fireEvent.change(screen.getByLabelText('Destination task'), { target: { value: state.tasks[0].id } });
  await fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
  expect(screen.getByRole('alert').textContent).toContain('restricted or expired');
  expect(state.tasks[0].definition.inputs).toEqual({});
  expect(request.mock.calls.some(([, body]) => !!body)).toBe(false);
});

it('keeps a length stop with no answer visible on the graph and hides raw details until opened', async () => {
  const task = acceptedTask('planner');
  const text = JSON.stringify({ schema_version: 1, response: { text: '', finish_reason: 'length' } });
  task.state = 'completed';
  task.started_at = 1;
  task.result = { text, text_unavailable: false, text_truncated: false, digest: 'reply', follow_up_output: null,
    artifacts: ['response'], input_digests: {}, outputs: { model_response: { available: true, artifact_id: 'response',
      bytes: text.length, media_type: 'application/vnd.milkdrift.model-response.v1+json' } } };
  const { connection, request } = client(session(), [task]);
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: workflow([task]) });
  await fireEvent.click(await screen.findByRole('button', { name: /^Accepted task · completed/ }));
  const warning = /output limit before returning an answer/;
  expect(await within(inspector()).findByText(warning)).toBeTruthy();
  expect(screen.getAllByText(warning).length).toBeGreaterThan(1);
  expect(screen.queryByText(/finish_reason/)).toBeNull();
  await fireEvent.click(within(inspector()).getByRole('button', { name: 'View response details' }));
  expect(screen.getByTestId('result-output').textContent).toBe(text);
  expect(request.mock.calls.every(([, body]) => !body)).toBe(true);
});

it('compares corrections, follows the chosen answer and reads a fixed connection without offering edits', async () => {
  function answer(id: string, text: string) {
    const task = acceptedTask(id);
    task.definition.title = id;
    task.state = 'completed';
    task.started_at = 1;
    task.frozen = { inputs: {}, capability_generation: 3, actor_id: 'actor-a', grant_id: 'grant-a', grant_revision: 1, entered: true };
    task.result = { text, text_unavailable: false, text_truncated: false, digest: id, follow_up_output: 'final_text',
      artifacts: [id], input_digests: {}, outputs: { final_text: { available: true, artifact_id: id, bytes: text.length, media_type: 'text/plain' } } };
    return task;
  }
  const original = answer('First', 'Eight'), corrected = answer('Recount', 'Two'), final = answer('Summary', 'Two places');
  corrected.definition.corrective_of = original.id;
  const response = JSON.stringify({ schema_version: 1, response: { text: 'Two', finish_reason: 'length' } });
  corrected.result!.text += '\n' + response;
  corrected.result!.artifacts.unshift('response');
  corrected.result!.outputs.model_response = { available: true, artifact_id: 'response', bytes: response.length,
    media_type: 'application/vnd.milkdrift.model-response.v1+json' };
  final.definition.dependencies = [corrected.id];
  final.definition.inputs.context = { kind: 'task_output', task: corrected.id, output: 'final_text', optional: false };
  final.frozen!.inputs.context = { kind: 'artifact', artifact_id: corrected.id, restricted: false, digest: 'd', text: 'Two', name: null, text_truncated: false };
  const hidden = answer('Private', 'Hidden answer');
  hidden.definition.corrective_of = original.id;
  hidden.result_restricted = true;
  const tasks = [original, corrected, final, hidden];
  const { connection, request } = client(session(), tasks);
  let state!: CanvasState;
  render(CanvasWorkspaceTestHarness, { session: session(), client: connection, workflow: workflow(tasks), onstate: value => state = value });
  const click = async (name: string | RegExp) => fireEvent.click(await screen.findByRole('button', { name }));
  await click(/^Summary ·/);
  await fireEvent.click(await within(inspector()).findByRole('button', { name: /Recount.*Required result/ }));
  expect(within(inspector()).getByText('Two')).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Remove connection' })).toBeNull();
  await click('Read source · Recount');
  expect(screen.getByTestId('result-output').textContent).toBe('Two');
  await click('Back to Summary');
  expect(screen.getByTestId('task-id').textContent).toBe(final.id);
  await click(/^First ·/);
  await fireEvent.click(await screen.findByText('Compare with correction · Recount'));
  expect(inspector().textContent).toContain('Eight');
  expect(within(inspector()).getByText(/The model reached its output limit/)).toBeTruthy();
  expect(inspector().textContent).not.toContain('Hidden answer');
  expect(screen.queryByText('Compare with correction · Private')).toBeNull();
  await click('Open correction · Recount');
  await click('Follow up on this answer');
  expect(state.tasks[0].definition.inputs.context).toEqual({ kind: 'task_output', task: corrected.id, output: 'final_text', optional: false });
  expect(screen.getByRole('button', { name: 'Send follow-up' })).toBeTruthy();
  expect(request.mock.calls.every(([, body]) => !body)).toBe(true);
});

it('clears local validation on selection and keeps live status when the last change is undone', async () => {
  const snapshot = workflow();
  const configured = session(), { connection } = client(configured);
  const initial = createCanvas(configured, { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: 5 });
  initial.error = 'Connect this input first';
  render(CanvasWorkspaceTestHarness, { initial, workflow: snapshot, session: configured, client: connection });
  await fireEvent.click(screen.getByRole('button', { name: 'Workflow' }));
  expect(screen.queryByText('Connect this input first')).toBeNull();
  await fireEvent.click(screen.getByRole('button', { name: 'Finish when work settles' }));
  expect(screen.getByRole('button', { name: 'Apply changes' })).toBeTruthy();
  expect(screen.getByText(/waiting · 0 tasks/)).toBeTruthy();
  await fireEvent.click(screen.getByRole('button', { name: 'Undo' }));
  expect(screen.queryByRole('button', { name: 'Apply changes' })).toBeNull();
  expect(screen.queryByText(/Change added|unsaved change/)).toBeNull();
  expect(screen.getByText(/waiting · 0 tasks/)).toBeTruthy();
});
