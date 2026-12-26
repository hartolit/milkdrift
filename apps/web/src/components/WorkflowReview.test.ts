import { afterEach, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import CanvasWorkspaceTestHarness from './CanvasWorkspaceTestHarness.svelte';
import { acceptedTask, delayedRead, session, workflow } from '../lib/canvas.test-fixtures';
import { addCanvasTask, createCanvas, hasDraft } from '../lib/canvas';
import type { ChangeWorkflowRequest, DirectionDto, DirectionPreviewDto, ProtectedCheckDto, WorkflowReviewDto } from '../lib/protocol.generated';
import { DaemonClient, DaemonError } from '../lib/transport';

afterEach(() => { cleanup(); vi.restoreAllMocks(); });
const operation = { capability: 'model-a', operation: 'model.generate', generation: 3, allow_tools: false, allow_writes: false };
const check: ProtectedCheckDto = { name: 'Compare traces', verifier: 'v', output: 'verdict', positive: 'pass', owner_approval: true };
const direction: DirectionDto = {
  version: 3, objective: 'Explain the delay', reason: 'People report waiting', operations: [operation],
  checks: [], approvals: {}, dissent: null, stopped: false, changes: [],
};
const review: WorkflowReviewDto = {
  can_steer: true, can_attest: true, can_amend: true, is_owner: true, direction,
  recent: [], held: [], protected: [], carried: [], outstanding: [], next_decision: 'Review the next step',
};
const preview: DirectionPreviewDto = {
  proof: 'exact-proof', generation: 5, evidence: [], checks: [],
  tasks: [{ task: 'k', title: 'Calibration', state: 'queued', version: 2, entered: false, frozen: false,
    currently_permitted: false, permitted: true, paths: [] }],
};
const base = '/v1/workflows/workflow-a';
const previewPath = base + '/direction-preview';
const changePath = base + '/changes';
function setup(options: Partial<WorkflowReviewDto> = {}, drawing = false) {
  const task = acceptedTask('r');
  task.definition.title = 'Challenge';
  task.state = 'completed';
  task.result = { text: 'Measure the browser too', text_truncated: false, text_unavailable: false, outputs: {}, artifacts: [], input_digests: {}, digest: 'review', follow_up_output: null };
  const calibration = acceptedTask('k');
  calibration.definition.title = 'Calibration';
  const verifier = acceptedTask('v');
  verifier.definition.title = 'Trace verifier';
  verifier.definition.outputs.verdict = { required: true, media_type: 'text/plain', max_bytes: 4096 };
  const tasks = [task, calibration, verifier];
  const snapshot = { ...workflow(tasks), review: { ...review, ...options } };
  const client = new DaemonClient('http://127.0.0.1:3000', 'private-token');
  const request = vi.spyOn(client, 'request').mockImplementation(async <T>(path: string, body?: unknown): Promise<T> => {
    if (path === previewPath) return preview as T;
    if (path === changePath || path.includes('/verify?')) return { workflow_id: snapshot.id, request_id: (body as ChangeWorkflowRequest).request_id, generation: 6, aliases: {} } as T;
    return tasks.find((task) => path.endsWith('/tasks/' + task.id)) as T;
  });
  let canvas = createCanvas(session(), { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: 5 });
  if (drawing) addCanvasTask(canvas, session());
  const { rerender } = render(CanvasWorkspaceTestHarness, { workflow: snapshot, session: session(), client, initial: canvas, onstate: (state) => canvas = state });
  const submissions = () => request.mock.calls.filter(([path]) => path === changePath).map(([, body]) => body as ChangeWorkflowRequest);
  return { snapshot, request, submissions, rerender, canvas };
}
const button = (name: string | RegExp) => screen.getByRole('button', { name });
const click = (name: string | RegExp) => fireEvent.click(button(name));
const enter = (label: string, value: string) => fireEvent.input(screen.getByLabelText(label), { target: { value } });
const choose = (label: RegExp, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
async function reasonAndPreview(reason = 'Review the evidence') {
  await enter('Reason for this decision', reason);
  await click('Preview decision');
  await waitFor(() => expect(button(/^Confirm /).hasAttribute('disabled')).toBe(false));
}

it('enrolls from the list with explicit generations, selected work and no effects by default, leaving a drawing separate', async () => {
  const { request, submissions, canvas } = setup({ direction: null, can_amend: false }, true);
  await click('List');
  await click('Workflow');
  await click('Start manual steering');
  expect(screen.queryByText('Add protected check')).toBeNull();
  await enter('Objective', 'Measure delay');
  await fireEvent.click(screen.getByRole('checkbox', { name: /Research model · generation 3/ }));
  await fireEvent.click(screen.getByRole('checkbox', { name: /Calibration · queued/ }));
  await reasonAndPreview('Compare timing');
  const decision = { kind: 'enroll', objective: 'Measure delay', reason: 'Compare timing', operations: [operation], checks: [], carry: ['k'] };
  expect(request).toHaveBeenCalledWith(previewPath, { expected_generation: 5, decision }, expect.any(AbortSignal));
  expect(submissions()).toEqual([]);
  expect(screen.getByText(/Held → Permitted/)).toBeTruthy();
  await click('Confirm enrollment');
  expect(submissions()).toEqual([{ request_id: expect.any(String), expected_generation: 5, changes: [{ kind: 'guide', decision, preview: preview.proof }] }]);
  expect(canvas.guide).toBeUndefined();
  expect(canvas.tasks).toHaveLength(1);
  expect(canvas.target).toMatchObject({ generation: 5 });
});

it('retains the redirect draft across navigation, links dissent, and requires another preview after a conflicting edit', async () => {
  const { canvas, request, submissions } = setup();
  await click('Workflow');
  expect(screen.queryByRole('button', { name: 'Finish when work settles' })).toBeNull();
  await click('Redirect work');
  await enter('Objective', 'Trace client delay');
  await choose(/Challenge that changed/, 'r');
  await fireEvent.click(screen.getByRole('checkbox', { name: /Calibration · queued/ }));
  await click('Close details');
  await click('List');
  expect(hasDraft(canvas)).toBe(true);
  await click('Workflow');
  await reasonAndPreview('Original scope too narrow');
  expect(screen.getByText('Challenge · Challenge · r')).toBeTruthy();
  request.mockRejectedValueOnce(new DaemonError('conflict', 'Workflow changed during review', 409));
  await click('Confirm redirect');
  expect((await screen.findByRole('alert')).textContent).toContain('Workflow changed during review');
  expect(submissions()[0].changes[0]).toMatchObject({ kind: 'guide', decision: {
    kind: 'redirect', objective: 'Trace client delay', dissent: 'r', carry: ['k'], reason: 'Original scope too narrow',
  } });
  expect(screen.queryByText('Confirm redirect')).toBeNull();
  expect((screen.getByLabelText('Reason for this decision') as HTMLTextAreaElement).value).toBe('Original scope too narrow');
  await click('Discard decision');
  expect(hasDraft(canvas)).toBe(false);
});

it('selects a real named verdict and requires a complete reviewed replacement even for an amendment-only actor', async () => {
  const { submissions, request } = setup({ can_steer: false, can_attest: false });
  await click('Workflow');
  expect(screen.queryByText('Redirect work')).toBeNull();
  await click('Change protected checks');
  await click('Add protected check');
  await enter('Check name', check.name);
  await choose(/Verifier task/, 'v');
  await choose(/Verdict output/, 'verdict');
  await enter('Exact positive verdict', 'pass');
  await fireEvent.click(screen.getByLabelText('Require original owner approval'));
  request.mockResolvedValueOnce({ ...preview, checks: [check] });
  await reasonAndPreview();
  expect(screen.getByText('All previous approvals reopen. Earlier evidence and decisions remain in the history.')).toBeTruthy();
  await click('Confirm amendment');
  expect(submissions()[0].changes).toEqual([{ kind: 'guide', preview: preview.proof, decision: { kind: 'amend', reason: 'Review the evidence', checks: [check] } }]);
});

it('links the retained challenge and the exact trace in a scoped approval, then drops the proof when access changes', async () => {
  const { snapshot, rerender, submissions, request } = setup({ can_steer: false, can_amend: false, is_owner: false,
    direction: { ...direction, dissent: 'r', checks: [check] } });
  await rerender({ workflow: { ...snapshot, can_edit: false } });
  await click('Workflow');
  await click('View challenge · Challenge · r');
  expect(await screen.findByText('Measure the browser too')).toBeTruthy();
  expect(screen.queryByText('Approve evidence for Compare traces')).toBeNull();
  await rerender({ workflow: { ...snapshot, can_edit: false, review: { ...snapshot.review, is_owner: true } } });
  expect(screen.queryByText('Measure the browser too')).toBeNull();
  await click('Approve evidence for Compare traces');
  request.mockResolvedValueOnce({ ...preview, checks: [check], evidence: [{ task: 'r', output: 'trace', digest: 'trace-one', artifact_id: 'exact-input' }] });
  await reasonAndPreview();
  expect(screen.getByText('Digest · trace-one')).toBeTruthy();
  await click('View trace · Challenge · r');
  expect(await screen.findByText('Measure the browser too')).toBeTruthy();
  await rerender({ workflow: snapshot });
  expect(screen.queryByText('Measure the browser too')).toBeNull();
  expect(screen.queryByText('Digest · trace-one')).toBeNull();
  expect(screen.queryByText('Confirm approval')).toBeNull();
  expect(submissions()).toEqual([]);
});

it('discards a late proof even when the generation is unchanged but task progress moved', async () => {
  const { snapshot, rerender, request, submissions } = setup();
  await click('Workflow');
  await click('Finish workflow');
  const late = delayedRead<DirectionPreviewDto>();
  request.mockReturnValueOnce(late.promise);
  await enter('Reason for this decision', 'Review the evidence');
  await click('Preview decision');
  const signal = request.mock.calls.find(([path]) => path === previewPath)?.[2];
  await rerender({ workflow: { ...snapshot, updated_at: snapshot.updated_at + 1 } });
  expect(signal?.aborted).toBe(true);
  late.resolve(preview);
  await late.promise;
  expect(screen.queryByText('Confirm finish')).toBeNull();
  expect(submissions()).toEqual([]);
  expect((screen.getByLabelText('Reason for this decision') as HTMLTextAreaElement).value).toBe('Review the evidence');
});

it('keeps protected tasks inspectable, requires a fresh approval for the check and separately confirms finish', async () => {
  const { snapshot, rerender, submissions, request } = setup({ protected: ['v'], direction: { ...direction, checks: [check] } });
  await click('Trace verifier · queued');
  expect(screen.getByText(/This task is protected or was carried forward/)).toBeTruthy();
  expect(screen.queryByText('Remove unstarted task')).toBeNull();
  expect(screen.queryByText('Edit task')).toBeNull();
  expect(button('Request stop')).toBeTruthy();
  await click(/Review direction ·/);
  await click('Approve evidence for Compare traces');
  request.mockResolvedValueOnce({ ...preview, checks: [check] });
  await reasonAndPreview('The paired observations agree');
  await click('Confirm approval');
  expect(submissions()[0].changes).toEqual([{ kind: 'guide', preview: preview.proof,
    decision: { kind: 'attest', check: check.name, reason: 'The paired observations agree' } }]);
  const approvals = { [check.name]: { actor: 'actor-a', generation: 6, reason: 'The paired observations agree', evidence: 'pair-digest' } };
  await rerender({ workflow: { ...snapshot, generation: 6, review: { ...snapshot.review, direction: { ...direction, checks: [check], approvals } } } });
  expect(screen.queryByText('Approve evidence for Compare traces')).toBeNull();
  expect(screen.getByText('Evidence digest · pair-digest')).toBeTruthy();
  await click('Finish workflow');
  request.mockResolvedValueOnce({ ...preview, generation: 6, proof: 'final-proof', checks: [check] });
  await reasonAndPreview('All work is reviewed');
  request.mockImplementationOnce(async <T>(_path: string, body?: unknown) => ({ workflow_id: snapshot.id, request_id: (body as ChangeWorkflowRequest).request_id, generation: 7, aliases: {} }) as T);
  await click('Confirm finish');
  expect(submissions()[1]).toMatchObject({ expected_generation: 6, changes: [{ kind: 'guide', preview: 'final-proof',
    decision: { kind: 'finish', reason: 'All work is reviewed' } }] });
  expect(submissions()[1].request_id).not.toBe(submissions()[0].request_id);
  await rerender({ workflow: { ...snapshot, generation: 7, state: 'completed', review: { ...snapshot.review, direction: { ...direction, checks: [check], approvals } } } });
  expect(screen.queryByText('Finish workflow')).toBeNull();
  expect(screen.queryByText('Change protected checks')).toBeNull();
  expect(screen.getByText('Evidence digest · pair-digest')).toBeTruthy();
  await click('Redirect work');
  expect(screen.getByLabelText('Objective')).toBeTruthy();
});

it('retains a pending amendment draft without offering it again after another actor finishes', async () => {
  const { snapshot, rerender, canvas, submissions } = setup();
  await click('Workflow');
  await click('Change protected checks');
  await enter('Reason for this decision', 'Additional evidence proposed');
  await rerender({ workflow: { ...snapshot, generation: 6, state: 'completed' } });
  expect(screen.queryByText('Preview decision')).toBeNull();
  expect(canvas.guide?.decision.reason).toBe('Additional evidence proposed');
  await click('Discard decision');
  expect(button('Redirect work')).toBeTruthy();
  expect(screen.queryByText('Change protected checks')).toBeNull();
  expect(submissions()).toEqual([]);
});

it('clears scoped evidence after a denied approval preview and retains the unsent decision', async () => {
  const { request, submissions, canvas } = setup({ direction: { ...direction, dissent: 'r', checks: [check] } });
  await click('Workflow');
  await click('View challenge · Challenge · r');
  await screen.findByText('Measure the browser too');
  await waitFor(() => expect(button('Approve evidence for Compare traces').hasAttribute('disabled')).toBe(false));
  await click('Approve evidence for Compare traces');
  await enter('Reason for this decision', 'I checked the traces');
  request.mockRejectedValueOnce(new DaemonError('forbidden', 'Trace access removed', 403));
  await click('Preview decision');
  await screen.findByText('Trace access removed');
  expect(screen.queryByText('Measure the browser too')).toBeNull();
  expect(canvas.details).toHaveLength(0);
  expect(canvas.guide?.decision.reason).toBe('I checked the traces');
  expect(submissions()).toEqual([]);
});

it('keeps lost, mismatched and replayed decisions bound to the exact request, then recovers by receipt without replay authority', async () => {
  const { request, canvas, submissions, rerender, snapshot } = setup();
  await click('Workflow');
  await click('Stop workflow');
  await reasonAndPreview('No further work');
  request.mockRejectedValueOnce(new Error('Lost reply'));
  await click('Confirm stop');
  await screen.findByText('Lost reply');
  const original = JSON.stringify(submissions()[0]);
  request.mockResolvedValueOnce({ workflow_id: 'wrong', request_id: submissions()[0].request_id, generation: 6, aliases: {} });
  await click('Replay exact submission');
  expect(JSON.stringify(submissions()[1])).toBe(original);
  expect(await screen.findByText(/did not confirm this decision/)).toBeTruthy();
  await rerender({ workflow: { ...snapshot, can_stop: false } });
  expect(screen.queryByText('Replay exact submission')).toBeNull();
  await click('Find submission receipt');
  await waitFor(() => expect(canvas.pending).toBeNull());
  const verification = request.mock.calls.find(([path]) => path.includes('/verify?'));
  expect(verification?.[0]).toContain('/v1/workflow-requests/' + submissions()[0].request_id + '/verify?');
  expect(JSON.stringify(verification?.[1])).toBe(original);
  expect(submissions()).toHaveLength(2);
  expect(hasDraft(canvas)).toBe(false);
});

it('reads recent personal acceptances without sending work and shows the previous superseded decision', async () => {
  const { request, submissions } = setup({ recent: [{ request_id: 'key', generation: 4 }], direction: { ...direction,
    changes: [{ actor: 'reviewer', action: 'amend', generation: 4, reason: 'Another trace required', superseded: {
      earlier: { actor: 'original', reason: 'Looked complete', generation: 3, evidence: 'old-digest' },
    } }],
  } });
  await click('Workflow');
  await fireEvent.click(screen.getByText('Recent decisions'));
  expect(screen.getByText('Evidence digest · old-digest')).toBeTruthy();
  await fireEvent.click(screen.getByText('Your recent acceptances'));
  request.mockResolvedValueOnce({ workflow_id: 'workflow-a', request_id: 'key', generation: 3, aliases: {} });
  await click('Find receipt · generation 4 · key');
  expect(await screen.findByText(/This receipt does not match/)).toBeTruthy();
  request.mockResolvedValueOnce({ workflow_id: 'workflow-a', request_id: 'key', generation: 4, aliases: {} });
  await click('Find receipt · generation 4 · key');
  expect(await screen.findByText('Receipt confirmed · key · workflow workflow-a · generation 4')).toBeTruthy();
  expect(request).toHaveBeenCalledWith('/v1/workflow-requests/key', undefined, expect.any(AbortSignal));
  expect(submissions()).toEqual([]);
});
