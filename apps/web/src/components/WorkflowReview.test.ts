import { afterEach, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import CanvasWorkspaceTestHarness from './CanvasWorkspaceTestHarness.svelte';
import { acceptedTask, delayedRead, session, workflow } from '../lib/canvas.test-fixtures';
import { addCanvasTask, createCanvas, hasDraft } from '../lib/canvas';
import type { AssessmentDto, ChangeWorkflowRequest, DirectionDto, DirectionPreviewDto, ProtectedCheckDto, WorkflowReviewDto } from '../lib/protocol.generated';
import { DaemonClient, DaemonError } from '../lib/transport';

afterEach(() => { cleanup(); vi.restoreAllMocks(); });
const operation = { capability: 'model-a', operation: 'model.generate', generation: 3, allow_tools: false, allow_writes: false };
const check: ProtectedCheckDto = { name: 'Compare traces', verifier: 'v', output: 'verdict', positive: 'pass', owner_approval: true };
const direction: DirectionDto = {
  version: 3, objective: 'Explain the delay', reason: 'People report waiting', operations: [operation],
  checks: [], approvals: {}, dissent: null, stopped: false, changes: [],
};
const review: WorkflowReviewDto = {
  can_assess: false, can_withdraw_assessment: false, can_steer: true, can_attest: true, can_amend: true, is_owner: true, direction,
  recent: [], held: [], protected: [], carried: [], outstanding: [], next_decision: 'Review the next step',
};
const assessment: AssessmentDto = {
  check: 'objective', reviewer: 'model-a', version: 3, sources: ['r'], source: null,
  rounds: 3, round_limit: 6, streak: 2, stall_limit: 2, status: 'waiting',
  reason: 'Two rounds without new evidence', gap: 'No browser trace for the comparison',
  decisions: [
    { source: 'r', generation: 5, disposition: 'investigate', reason: 'Separate client delay from setup time', tasks: ['k'] },
    { source: 'old', generation: 4, disposition: 'superseded', reason: 'Direction changed before the reply', tasks: [] },
  ],
};
const preview: DirectionPreviewDto = {
  proof: 'exact-proof', generation: 5, evidence: [], checks: [],
  tasks: [{ task: 'k', title: 'Calibration', state: 'queued', version: 2, entered: false, frozen: false,
    requests_stop: false, currently_permitted: false, permitted: true, paths: [] }],
};
const base = '/v1/workflows/workflow-a';
const previewPath = base + '/direction-preview';
const changePath = base + '/changes';
function setup(options: Partial<WorkflowReviewDto> = {}, drawing = false, copies = false, cutoff = false, failedReview = false) {
  const task = acceptedTask('r');
  task.definition.title = 'Challenge';
  task.state = 'completed';
  task.result = { text: 'Measure the browser too', text_truncated: false, text_unavailable: false, outputs: {}, artifacts: [], input_digests: {}, digest: 'review', follow_up_output: null };
  if (cutoff) {
    const text = JSON.stringify({ schema_version: 1, response: { text: '', finish_reason: 'length' } });
    task.result = { ...task.result, text, artifacts: ['response'], outputs: { model_response: {
      available: true, artifact_id: 'response', bytes: text.length, media_type: 'application/vnd.milkdrift.model-response.v1+json',
    } } };
  }
  const calibration = acceptedTask('k');
  calibration.definition.title = 'Calibration';
  if (failedReview) {
    task.state = 'failed';
    task.result = null;
    task.reason = 'local preparation refused before entry: executor failed before adapter entry: prepared model request exceeds its input or output token contract';
    task.frozen = { inputs: {}, entered: false, actor_id: 'a', grant_id: 'g', grant_revision: 1, capability_generation: 1 };
    for (const output of ['model_response', 'final_text', 'private']) {
      task.definition.inputs[output] = { kind: 'task_output', task: 'k', output, optional: false };
      task.frozen.inputs[output] = { restricted: output === 'private', kind: 'artifact', name: null,
        artifact_id: output, text: null, text_truncated: false, digest: null };
    }
  }
  const verifier = acceptedTask('v');
  verifier.definition.title = 'Trace verifier';
  verifier.definition.outputs.verdict = { required: true, media_type: 'text/plain', max_bytes: 4096 };
  const tasks = [task, calibration, verifier];
  if (copies) {
    for (const [item, purpose] of [[calibration, 'Parse events'], [verifier, 'Allocate stock']] as const) {
      item.definition.title = 'Calibration';
      item.version = 2;
      item.method_origin = { alias: 'clock', use_id: purpose, purpose, sources: [],
        aliases: { clock: item.id }, exports: {}, local_changes: false };
    }
  }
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
  await waitFor(() => expect(button(/^(Confirm |Start ongoing review$|Update ongoing review$)/).hasAttribute('disabled')).toBe(false));
}
async function setReviewer(requirement: string, rounds: string, stall: string) {
  await choose(/Assess which requirement/, requirement);
  await choose(/Reviewer/, 'model-a');
  await enter('Maximum rounds', rounds);
  await enter('Consecutive rounds without progress', stall);
}

it('explains an oversized review before entry and links each visible source once', async () => {
  const failed = { ...assessment, decisions: [{ ...assessment.decisions[0], disposition: 'unavailable', tasks: [] }] };
  const { submissions } = setup({ assessments: [failed] }, false, false, false, true);
  await click('Workflow');
  await click('Inspect review · Challenge');
  await screen.findByText('Evidence · Challenge');
  expect(screen.getByText('This task ended without a retained result.')).toBeTruthy();
  expect(screen.getAllByText(/Nothing was sent/).length).toBeGreaterThan(0);
  expect(screen.getAllByRole('button', { name: /^View source/ })).toHaveLength(1);
  await waitFor(() => expect(button('View source · 2 outputs · Calibration')).toHaveProperty('disabled', false));
  await click('View source · 2 outputs · Calibration');
  await screen.findByText('Evidence · Calibration');
  expect(submissions()).toEqual([]);
});

it('offers assessment only to an enrolled owner with ongoing authority and a model in the direction', async () => {
  const { snapshot, rerender, submissions } = setup();
  await click('Workflow');
  const action = () => screen.queryByRole('button', { name: 'Set up ongoing review' });
  expect(action()).toBeNull();
  const authorized = { ...snapshot.review, can_assess: true };
  await rerender({ workflow: { ...snapshot, review: { ...authorized, is_owner: false } } });
  expect(action()).toBeNull();
  await rerender({ workflow: { ...snapshot, review: { ...authorized, direction: null } } });
  expect(action()).toBeNull();
  await rerender({ workflow: { ...snapshot, review: { ...authorized, direction: {
    ...direction, operations: [{ ...operation, operation: 'process.run' }],
  } } } });
  expect(action()).toBeNull();
  expect(screen.getByText(/needs a reviewer model/)).toBeTruthy();
  await rerender({ workflow: { ...snapshot, review: authorized } });
  expect(action()).toBeTruthy();
  expect(submissions()).toEqual([]);
});

it('reviews the exact check, model, queued and completed evidence and finite limits before a recoverable grant', async () => {
  const { canvas, request, submissions } = setup({ can_assess: true, held: ['v'], direction: {
    ...direction, checks: [check], operations: [operation, { ...operation, capability: 'tool', operation: 'process.run' }],
  } }, true);
  await click('List');
  await click('Workflow');
  await click('Set up ongoing review');
  expect((screen.getByLabelText(/Assess which requirement/) as HTMLSelectElement).value).toBe('');
  expect((screen.getByLabelText(/Reviewer/) as HTMLSelectElement).value).toBe('');
  expect((screen.getByLabelText('Maximum rounds') as HTMLInputElement).value).toBe('');
  expect((screen.getByLabelText('Consecutive rounds without progress') as HTMLInputElement).value).toBe('');
  expect(screen.queryByRole('option', { name: /tool|Workflow objective/ })).toBeNull();
  expect(screen.queryByRole('checkbox', { name: /Trace verifier/ })).toBeNull();
  expect(screen.queryByText(/every review counts toward both limits/)).toBeNull();
  await setReviewer(check.name, '4', '5');
  await fireEvent.click(screen.getByRole('checkbox', { name: /Challenge · completed/ }));
  await fireEvent.click(screen.getByRole('checkbox', { name: /Calibration · queued/ }));
  await enter('Reason for this decision', 'Follow the challenge');
  await click('Preview decision');
  expect(request.mock.calls.some(([path]) => path === previewPath)).toBe(false);
  await enter('Consecutive rounds without progress', '2');
  await click('Close details');
  await click('Workflow');
  request.mockResolvedValueOnce({ ...preview, checks: [check] });
  await click('Preview decision');
  await waitFor(() => expect(button('Start ongoing review').hasAttribute('disabled')).toBe(false));
  const decision = { kind: 'assess', check: check.name, reviewer: 'model-a', sources: ['r', 'k'],
    round_limit: 4, stall_limit: 2, reason: 'Follow the challenge' };
  expect(request).toHaveBeenCalledWith(previewPath, { expected_generation: 5, decision }, expect.any(AbortSignal));
  expect(screen.getByText('Reviewer · Research model')).toBeTruthy();
  expect(screen.getByText(/Maximum rounds · 4/)).toBeTruthy();
  expect(submissions()).toEqual([]);
  request.mockRejectedValueOnce(new Error('Assessment reply lost'));
  await click('Start ongoing review');
  await screen.findByText('Assessment reply lost');
  expect(submissions()).toEqual([{ request_id: expect.any(String), expected_generation: 5, changes: [{ kind: 'guide', decision, preview: preview.proof }] }]);
  expect(button('Discard decision').hasAttribute('disabled')).toBe(true);
  await click('Replay exact submission');
  expect(submissions()[1]).toEqual(submissions()[0]);
  expect(canvas.guide).toBeUndefined();
  expect(canvas.tasks).toHaveLength(1);
  expect(canvas.target).toMatchObject({ generation: 5 });
});

it('keeps eight selected sources across task pages and lets the owner replace an off-page choice', async () => {
  const { canvas, snapshot, rerender } = setup({ can_assess: true });
  const tasks = snapshot.tasks.map((task) => ({ ...task }));
  const otherPage = Array.from({ length: 8 }, (_, index) => ({ ...tasks[0], id: 'id' + index, title: 'Source ' + index }));
  await rerender({ workflow: { ...snapshot, tasks: otherPage, task_count: 11 } });
  await click('Workflow');
  await click('Set up ongoing review');
  for (const box of screen.getAllByRole('checkbox', { name: /Source / })) await fireEvent.click(box);
  await rerender({ workflow: { ...snapshot, task_count: 11 } });
  const source = screen.getByRole('checkbox', { name: /Challenge · completed/ });
  expect(source.hasAttribute('disabled')).toBe(true);
  await fireEvent.click(screen.getByRole('checkbox', { name: /Outside this page · id2/ }));
  expect(source.hasAttribute('disabled')).toBe(false);
  await fireEvent.click(source);
  expect(canvas.guide?.decision).toMatchObject({ sources: ['id0', 'id1', 'id3', 'id4', 'id5', 'id6', 'id7', 'r'] });
});

it('keeps the named challenge available across a redirect and paging and only offers open checks', async () => {
  const closed = { ...check, name: 'Owner accepted' };
  const { snapshot, rerender, canvas } = setup({ can_assess: true, held: ['r', 'v'], direction: {
    ...direction, dissent: 'r', checks: [closed, check], approvals: {
      [closed.name]: { actor: 'owner', reason: 'Reviewed', generation: 4, evidence: 'pair' },
    },
  } });
  await click('Workflow');
  expect(screen.getByText('Challenge · Completed · Settled history')).toBeTruthy();
  expect(screen.getByText('Trace verifier · Queued · Held before entry')).toBeTruthy();
  await click('Set up ongoing review');
  expect(screen.queryByRole('option', { name: closed.name })).toBeNull();
  expect(screen.getByRole('option', { name: check.name })).toBeTruthy();
  expect(screen.queryByRole('checkbox', { name: /Trace verifier/ })).toBeNull();
  await fireEvent.click(screen.getByRole('checkbox', { name: /Challenge · completed/ }));
  await rerender({ workflow: { ...snapshot, tasks: snapshot.tasks.slice(1) } });
  const outside = screen.getByRole('checkbox', { name: 'Challenge outside this page · r' }) as HTMLInputElement;
  expect(outside.checked).toBe(true);
  await fireEvent.click(outside);
  expect(canvas.guide?.decision).toMatchObject({ sources: [] });
  await fireEvent.click(outside);
  expect(canvas.guide?.decision).toMatchObject({ sources: ['r'] });
});

it('describes a finish proposal without repeating the whole objective as missing evidence', async () => {
  const proposal = { ...assessment, gap: direction.objective, reason: 'All checks passed',
    decisions: [{ ...assessment.decisions[0], reason: 'All checks passed', disposition: 'propose_finish', tasks: [] }] };
  const { snapshot, rerender, submissions } = setup({ assessments: [proposal] });
  await click('Workflow');
  expect(screen.getByText(/The reviewer proposed finishing.*Finish workflow/)).toBeTruthy();
  expect(screen.queryByText(/^Evidence gap/)).toBeNull();
  expect(screen.getByRole('button', { name: 'Finish workflow' })).toBeTruthy();
  expect(submissions()).toEqual([]);
  await rerender({ workflow: { ...snapshot, review: { ...snapshot.review, can_steer: false,
    assessments: [{ ...proposal, gap: 'No independent verification' }] } } });
  expect(screen.queryByText(/The reviewer proposed finishing.*Finish workflow/)).toBeNull();
  expect(screen.getByText('Evidence gap · No independent verification')).toBeTruthy();
});

it('links a finish recommendation to a visible cutoff without accepting it or assuming unrelated results are missing', async () => {
  const proposal = { ...assessment, reason: 'Done',
    decisions: [{ ...assessment.decisions[0], reason: 'Done', disposition: 'propose_finish', tasks: [] }] };
  const { snapshot, rerender, submissions } = setup({ assessments: [proposal] }, false, false, true);
  await click('Workflow');
  await fireEvent.click(await screen.findByRole('button', { name: 'Check incomplete result · Challenge' }));
  expect(await screen.findByText(/The model reached its output limit before returning/)).toBeTruthy();
  await rerender({ workflow: { ...snapshot, review: { ...snapshot.review, assessments: [{ ...proposal, sources: [] }] } } });
  expect(screen.queryByText(/Check what it finished/)).toBeNull();
  expect(submissions()).toEqual([]);
});

it('explains why an incomplete proposal stopped without suggesting a retry during an outstanding review', async () => {
  const prior = { ...assessment, reason: 'The model reached its output limit.', decisions: [
    { ...assessment.decisions[0], disposition: 'malformed', tasks: [], reason: 'The model reached its output limit.' },
  ] };
  const { snapshot, rerender, submissions } = setup({ assessments: [prior] });
  await click('Workflow');
  expect(screen.getByText('Decision · incomplete proposal', { selector: 'strong' })).toBeTruthy();
  expect(screen.getByText(/No work was added.*limit for rounds without progress/)).toBeTruthy();
  for (const [changes, hint] of [
    [{ round_limit: 3 }, /All authorized rounds have been used/],
    [{ stall_limit: 4 }, /Automatic retries have stopped/],
    [{ source: 'v', status: 'reviewing', reason: 'Correcting the response format on the same evidence.' }, /Correcting the response format/],
  ] as const) {
    await rerender({ workflow: { ...snapshot, review: { ...snapshot.review, assessments: [{ ...prior, ...changes }] } } });
    expect(screen.getByText(hint)).toBeTruthy();
  }
  expect(screen.queryByText(/No work was added/)).toBeNull();
  expect(submissions()).toEqual([]);
});

it('explains a missing project choice without showing a contract error', async () => {
  const reason = 'invalid control contract: new project work must explicitly use the reviewed project settings or complete task settings';
  const review = { ...assessment, reason, decisions: [
    { ...assessment.decisions[0], disposition: 'refused', tasks: [], reason },
  ] };
  const { submissions } = setup({ assessments: [review] });
  await click('Workflow');
  expect(screen.getByText(/^The reviewer left out how the task should access the project/)).toBeTruthy();
  expect(screen.getByText(/^Decision · refused · The reviewer left out/)).toBeTruthy();
  expect(screen.queryByText(/invalid control contract/)).toBeNull();
  expect(submissions()).toEqual([]);
});

it('keeps an earlier refusal in history while the next review has an uncertain outcome', async () => {
  const prior = { ...assessment, round_limit: 3, decisions: [
    { ...assessment.decisions[0], disposition: 'refused', tasks: [], reason: 'Missing task changes' },
  ] };
  const { snapshot, rerender, submissions } = setup({ assessments: [prior] });
  await click('Workflow');
  expect(screen.getByText(/The last proposal added no work.*All authorized rounds/)).toBeTruthy();
  const waiting = { ...prior, source: 'v', reason: 'The reviewer’s outcome is uncertain.' };
  await rerender({ workflow: { ...snapshot, review: { ...snapshot.review, assessments: [waiting] } } });
  expect(screen.getByText(waiting.reason)).toBeTruthy();
  expect(screen.queryByText(/The last proposal added no work/)).toBeNull();
  expect(button('View outstanding review · Trace verifier')).toBeTruthy();
  await fireEvent.click(screen.getByText('Earlier review decisions'));
  expect(screen.getByText('Missing task changes')).toBeTruthy();
  expect(submissions()).toEqual([]);
});

it('reconstructs the stalled review and decisions from a fresh read without launching another round', async () => {
  const { snapshot, request, rerender } = setup({ can_assess: false, assessments: [assessment],
    next_decision: 'Choose a different trace', direction: { ...direction, dissent: 'r' } });
  const returned = { ...snapshot, tasks: snapshot.tasks.filter((task) => task.id !== 'r'),
    execution_grant: { grant_id: 'owner-grant', grant_revision: '2', grant_digest: 'digest', revocation_generation: '1' } };
  await rerender({ workflow: returned });
  await click(/Review direction · Choose a different trace/);
  expect(screen.getByText(/Owner’s execution grant · owner-grant · revision 2/)).toBeTruthy();
  expect(screen.getByText('objective · waiting')).toBeTruthy();
  expect(screen.getByText(assessment.reason)).toBeTruthy();
  expect(screen.getByText('Evidence gap · ' + assessment.gap)).toBeTruthy();
  expect(screen.getByText(/3 of 6 rounds used · 2 of 2 consecutive rounds without progress/)).toBeTruthy();
  expect(screen.getByText(assessment.decisions[0].reason)).toBeTruthy();
  expect(screen.queryByRole('button', { name: /Disable review/ })).toBeNull();
  await fireEvent.click(screen.getByText('Earlier review decisions'));
  expect(screen.getByText(assessment.decisions[1].reason)).toBeTruthy();
  await click('View challenge · r');
  expect(await screen.findByText('Measure the browser too')).toBeTruthy();
  await waitFor(() => expect(button('View added task · Calibration').hasAttribute('disabled')).toBe(false));
  await click('View added task · Calibration');
  expect(await screen.findByText('Evidence · Calibration')).toBeTruthy();
  await fireEvent.click(screen.getByText('Selected evidence sources (1)'));
  await waitFor(() => expect(button('View evidence · r').hasAttribute('disabled')).toBe(false));
  await click('View evidence · r');
  expect(await screen.findByText('Measure the browser too')).toBeTruthy();
  for (const status of ['pending', 'reviewing', 'watching']) {
    const updated = { ...assessment, status, source: status === 'reviewing' ? 'v' : null, reason: 'Updated by daemon' };
    await rerender({ workflow: { ...returned, review: { ...snapshot.review, assessments: [updated] } } });
    expect(screen.getByText('objective · ' + status)).toBeTruthy();
    if (status === 'reviewing') expect(button('View outstanding review · Trace verifier')).toBeTruthy();
  }
  expect(request.mock.calls.every(([, body]) => body === undefined)).toBe(true);
});

it('invalidates an assessment preview after revocation and preserves a lost withdrawal for receipt lookup', async () => {
  const { snapshot, request, rerender, canvas, submissions } = setup({ can_withdraw_assessment: true, assessments: [assessment] });
  const revoked = { ...snapshot, review: { ...snapshot.review, can_withdraw_assessment: false } };
  await click('Workflow');
  expect(screen.queryByRole("button", { name: "Set up ongoing review" })).toBeNull();
  request.mockResolvedValueOnce({ ...preview, tasks: preview.tasks.map((task) => ({ ...task, currently_permitted: true, requests_stop: true })),
    additional: { withdrawn: 0, released: 0, retained: 2, held: 0, outstanding: 0, stop_requests: 1 } });
  await click('Disable review for objective');
  await reasonAndPreview('Pause future reviews');
  expect(await screen.findByText("Stops before entry")).toBeTruthy();
  expect(screen.getByText(/Stop requests for 1 more/)).toBeTruthy();
  await rerender({ workflow: revoked });
  expect(screen.queryByText('Confirm disable')).toBeNull();
  expect(canvas.guide?.decision.reason).toBe('Pause future reviews');
  await rerender({ workflow: snapshot });
  expect(screen.queryByText('Confirm disable')).toBeNull();
  await click('Preview decision');
  await waitFor(() => expect(button('Confirm disable').hasAttribute('disabled')).toBe(false));
  request.mockRejectedValueOnce(new Error('Withdrawal reply lost'));
  await click('Confirm disable');
  await screen.findByText('Withdrawal reply lost');
  expect(submissions()[0].changes).toEqual([{ kind: 'guide', preview: preview.proof,
    decision: { kind: 'disable_assessment', check: 'objective', reason: 'Pause future reviews' } }]);
  await rerender({ workflow: revoked });
  expect(screen.queryByText('Replay exact submission')).toBeNull();
  await click('Find submission receipt');
  await waitFor(() => expect(canvas.pending).toBeNull());
  expect(request.mock.calls.find(([path]) => path.includes('/verify?'))?.[1]).toEqual(submissions()[0]);
  expect(submissions()).toHaveLength(1);
  expect(hasDraft(canvas)).toBe(false);
});

it('copies a waiting assessment into an editable draft without submitting or modifying the grant', async () => {
  const { snapshot, submissions, canvas, rerender } = setup({ can_assess: true, assessments: [assessment] });
  await click('Workflow');
  await click('Edit review for objective');
  expect(canvas.guide?.decision).toMatchObject({ kind: 'assess', check: 'objective', reviewer: 'model-a',
    round_limit: 6, stall_limit: 2, sources: ['r'], reason: '' });
  await fireEvent.click(screen.getByRole('checkbox', { name: /Challenge · completed/ }));
  expect(canvas.guide?.decision).toMatchObject({ sources: [] });
  expect(assessment.sources).toEqual(['r']);
  await click('Discard decision');
  for (const change of [{ status: 'disabled' }, { version: 1 }]) {
    await rerender({ workflow: { ...snapshot, review: { ...snapshot.review, assessments: [{ ...assessment, ...change }] } } });
    expect(screen.queryByText('Edit review for objective')).toBeNull();
  }
  expect(submissions()).toEqual([]);
});

it('reviews a new grant for an objective without assuming previous sources or resetting rounds', async () => {
  const { submissions } = setup({ can_assess: true, assessments: [{ ...assessment, status: 'disabled' }] });
  await click('Workflow');
  expect(screen.queryByText(/Disable review for/)).toBeNull();
  await click('Set up ongoing review');
  expect(screen.getByText(/every review counts toward both limits/)).toBeTruthy();
  await setReviewer('objective', '6', '2');
  await reasonAndPreview('New evidence available');
  expect(screen.getByRole('article', { name: 'Assessment recorded under objective' }).textContent).toContain('3 of 6 rounds used');
  expect(screen.getByText(/Earlier rounds for this requirement still count/)).toBeTruthy();
  await click('Start ongoing review');
  expect(submissions()[0].changes[0]).toMatchObject({ decision: { kind: 'assess', check: 'objective', sources: [], round_limit: 6, stall_limit: 2 } });
});

it.each(['disabled', 'waiting'])('keeps a %s grant’s spending historical when two checks exchange names', async status => {
  const second = { ...check, name: 'Timing', positive: 'paired' };
  const grant = { ...assessment, check: check.name, rounds: 1, streak: 1 };
  const { snapshot, rerender, submissions, request } = setup({
    can_assess: true, can_withdraw_assessment: true, assessments: [grant], direction: { ...direction, checks: [check, second] },
  });
  await click('Workflow');
  await click('Set up ongoing review');
  await setReviewer(check.name, '2', '2');
  const history = (name: string) => screen.getByRole('article', { name: 'Assessment recorded under ' + name });
  expect(history(check.name).textContent).toContain('1 of 6 rounds used');
  const checks = [{ ...check, name: second.name }, { ...second, name: check.name }];
  const moved = { ...snapshot.review, assessments: [{ ...grant, status, sources: [] }],
    direction: { ...direction, checks, version: 6 } };
  await rerender({ workflow: { ...snapshot, generation: 6, review: moved } });
  expect(screen.queryByText(/Rounds already used still count \(1\)/)).toBeNull();
  expect(history(check.name).textContent).toContain('1 of 6 rounds used');
  expect(screen.queryByText(/Disable review for/)).toBeNull();
  expect(screen.getByText(/Earlier rounds for this requirement still count/)).toBeTruthy();
  request.mockResolvedValueOnce({ ...preview, generation: 6, checks });
  await reasonAndPreview('Review the newly named check');
  expect(screen.queryByText(/Rounds already used still count/)).toBeNull();
  expect(screen.getByText(/Earlier rounds for this requirement still count/)).toBeTruthy();
  await click('Edit decision');
  await click('Discard decision');
  const regranted = { ...grant, check: second.name, rounds: 2, version: 7 };
  await rerender({ workflow: { ...snapshot, generation: 7, review: { ...moved, assessments: [...moved.assessments, regranted] } } });
  expect(!!screen.queryByText('Disable review for Compare traces')).toBe(status === 'waiting');
  expect(button('Disable review for Timing')).toBeTruthy();
  await click('Set up ongoing review');
  await setReviewer(second.name, '3', '2');
  expect(history(second.name).textContent).toContain('2 of 6 rounds used');
  expect(screen.getByText(/Earlier rounds for this requirement still count/)).toBeTruthy();
  request.mockResolvedValueOnce({ ...preview, generation: 7, checks });
  await reasonAndPreview('Review the current grant');
  expect(screen.queryByText(/Rounds already used still count/)).toBeNull();
  expect(screen.getByText(/Earlier rounds for this requirement still count/)).toBeTruthy();
  expect(history(check.name).textContent).toContain('1 of 6 rounds used');
  expect(history(second.name).textContent).toContain('2 of 6 rounds used');
  expect(submissions()).toEqual([]);
});

it('distinguishes method copies in the steering choices and preview without changing the selected ID', async () => {
  const { request } = setup({ direction: null }, false, true);
  await click('Workflow');
  await click('Set objective and permissions');
  await enter('Objective', 'Check the parser');
  await fireEvent.click(screen.getByRole('checkbox', { name: /Research model/ }));
  await fireEvent.click(await screen.findByRole('checkbox', { name: /Parse events · Calibration · queued/ }));
  expect(screen.getByRole('checkbox', { name: /Allocate stock · Calibration · queued/ })).toHaveProperty('checked', false);
  await reasonAndPreview();
  expect(screen.getByText('Parse events · Calibration · queued', { selector: 'strong' })).toBeTruthy();
  expect(request).toHaveBeenCalledWith(previewPath, expect.objectContaining({
    decision: expect.objectContaining({ carry: ['k'] }),
  }), expect.any(AbortSignal));
});

it('enrolls from the list with explicit generations, selected work and no effects by default, leaving a drawing separate', async () => {
  const { request, submissions, canvas } = setup({ direction: null, can_amend: false }, true);
  await click('List');
  await click('Workflow');
  await click('Set objective and permissions');
  expect(screen.queryByText('Add protected check')).toBeNull();
  expect(screen.queryByText(/has unknown external effects/)).toBeNull();
  await enter('Objective', 'Measure delay');
  await fireEvent.click(screen.getByRole('checkbox', { name: /Research model/ }));
  await fireEvent.click(screen.getByRole('checkbox', { name: /Calibration · queued/ }));
  await reasonAndPreview('Compare timing');
  const decision = { kind: 'enroll', objective: 'Measure delay', reason: 'Compare timing', operations: [operation], checks: [], carry: ['k'] };
  expect(request).toHaveBeenCalledWith(previewPath, { expected_generation: 5, decision }, expect.any(AbortSignal));
  expect(submissions()).toEqual([]);
  expect(screen.getByText(/Held → Permitted/)).toBeTruthy();
  await click('Confirm objective and permissions');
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
  expect(screen.getByText('Challenge · Challenge')).toBeTruthy();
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

it('points to the named verdict when a different output leads the evidence preview', async () => {
  const { request, submissions } = setup({ direction: { ...direction, checks: [check] } });
  await click('Workflow');
  const verifier = acceptedTask('v');
  verifier.state = 'completed';
  verifier.result = {
    text: 'pass\nfail', text_truncated: false, text_unavailable: false, artifacts: [], input_digests: {}, digest: 'review', follow_up_output: null,
    outputs: {
      final_text: { available: true, artifact_id: 'summary', bytes: 4, media_type: 'text/plain' },
      verdict: { available: true, artifact_id: 'report', bytes: 4, media_type: 'text/plain' },
    },
  };
  request.mockResolvedValueOnce(verifier);
  await click('View verifier · Trace verifier');
  expect(await screen.findByText('pass', { selector: 'pre' })).toBeTruthy();
  expect(screen.getByText('fail', { selector: 'code' })).toBeTruthy();
  expect(screen.getByText(/Check the named output/)).toBeTruthy();
  expect(button('Download verdict · 4 bytes')).toBeTruthy();
  expect(submissions()).toEqual([]);
});

it('links the retained challenge and the exact trace in a scoped approval, then drops the proof when access changes', async () => {
  const { snapshot, rerender, submissions, request } = setup({ can_steer: false, can_amend: false, is_owner: false,
    direction: { ...direction, dissent: 'r', checks: [check] } });
  await rerender({ workflow: { ...snapshot, can_edit: false } });
  await click('Workflow');
  await click('View challenge · Challenge');
  expect(await screen.findByText('Measure the browser too')).toBeTruthy();
  expect(screen.queryByText('Draft approval for Compare traces')).toBeNull();
  await rerender({ workflow: { ...snapshot, can_edit: false, review: { ...snapshot.review, is_owner: true } } });
  expect(screen.queryByText('Measure the browser too')).toBeNull();
  await click('Draft approval for Compare traces');
  request.mockResolvedValueOnce({ ...preview, checks: [check], evidence: [{ task: 'r', output: 'trace', digest: 'trace-one', artifact_id: 'exact-input' }] });
  await reasonAndPreview();
  expect(screen.getByText('Digest · trace-one')).toBeTruthy();
  await click('View trace · Challenge');
  expect(await screen.findByText('Measure the browser too')).toBeTruthy();
  await waitFor(() => expect(button('Close evidence').hasAttribute('disabled')).toBe(false));
  await click('Close evidence');
  expect(document.activeElement).toBe(button('View trace · Challenge'));
  expect(screen.queryByText('Measure the browser too')).toBeNull();
  await click('View trace · Challenge');
  await screen.findByText('Measure the browser too');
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

it('shows the visible verifier state without inferring approval or guessing about another page', async () => {
  const { snapshot, rerender, submissions } = setup({ direction: { ...direction, checks: [check] } });
  await click('Workflow');
  expect(screen.getByText('Verifier · Queued')).toBeTruthy();
  const tasks = snapshot.tasks.map(task => task.id === check.verifier ? { ...task, state: 'completed' as const } : task);
  await rerender({ workflow: { ...snapshot, tasks } });
  expect(screen.getByText('Verifier · Completed')).toBeTruthy();
  expect(screen.getByText('Approval pending')).toBeTruthy();
  expect(screen.queryByText(/^Approved by /)).toBeNull();
  await rerender({ workflow: { ...snapshot, tasks: tasks.slice(0, 2), next_task_cursor: 'more' } });
  expect(screen.queryByText('Verifier · Completed')).toBeNull();
  expect(screen.getByText(/Choose View verifier to check its state/)).toBeTruthy();
  expect(button('View verifier · v')).toBeTruthy();
  expect(screen.getByText('Approval pending')).toBeTruthy();
  expect(submissions()).toEqual([]);
});

it('keeps approval guidance conditional on the grant for each check even when a verifier is off page', async () => {
  const delegated = { ...check, name: 'Delegate review', owner_approval: false, verifier: 'r' };
  const { snapshot, rerender, submissions } = setup({ is_owner: false, direction: { ...direction, checks: [check, delegated] } });
  const page = { ...snapshot, tasks: snapshot.tasks.slice(0, 2), next_task_cursor: 'more' };
  await rerender({ workflow: page });
  await click('Workflow');
  expect(screen.getByText('Only the original owner can approve this check.')).toBeTruthy();
  expect(screen.queryByText('Draft approval for Compare traces')).toBeNull();
  expect(button('Draft approval for Delegate review')).toBeTruthy();
  await click('View verifier · v');
  await screen.findByText('Evidence · Trace verifier');
  expect(screen.getByText('No retained result is available yet.')).toBeTruthy();
  await rerender({ workflow: { ...page, review: { ...page.review, can_attest: false } } });
  expect(screen.queryByText('Evidence · Trace verifier')).toBeNull();
  expect(screen.queryByText(/^Draft approval/)).toBeNull();
  expect(screen.getAllByText('Your current grant does not allow approval.')).toHaveLength(2);
  expect(submissions()).toEqual([]);
});

it('retains the draft but stops offering approval when someone else approves the check', async () => {
  const { snapshot, rerender, submissions } = setup({ direction: { ...direction, checks: [check] } });
  await click('Workflow');
  await click('Draft approval for Compare traces');
  const approvals = { [check.name]: { actor: 'actor-a', generation: 6, reason: 'Reviewed', evidence: 'pair-digest' } };
  await rerender({ workflow: { ...snapshot, generation: 6, review: { ...snapshot.review, direction: { ...direction, checks: [check], approvals } } } });
  expect(screen.getByText('This decision is unavailable. Your draft is retained.')).toBeTruthy();
  expect(screen.queryByText('Preview decision')).toBeNull();
  expect(submissions()).toEqual([]);
});

it('keeps protected tasks inspectable, requires a fresh approval for the check and separately confirms finish', async () => {
  const { snapshot, rerender, submissions, request } = setup({ protected: ['v'], direction: { ...direction, checks: [check] } });
  await click('Trace verifier · queued');
  expect(screen.getByText(/This task is protected or was carried forward/)).toBeTruthy();
  expect(screen.queryByText('Remove unstarted task')).toBeNull();
  expect(screen.queryByText('Edit task')).toBeNull();
  expect(button('Request stop')).toBeTruthy();
  await click(/Review direction ·/);
  expect(screen.getByText('Use View verifier to inspect the inputs and result. Preview checks the evidence before you can confirm.')).toBeTruthy();
  await click('Draft approval for Compare traces');
  expect(submissions()).toEqual([]);
  request.mockResolvedValueOnce({ ...preview, checks: [check] });
  await reasonAndPreview('The paired observations agree');
  await click('Confirm approval');
  expect(submissions()[0].changes).toEqual([{ kind: 'guide', preview: preview.proof,
    decision: { kind: 'attest', check: check.name, reason: 'The paired observations agree' } }]);
  const approvals = { [check.name]: { actor: 'actor-a', generation: 6, reason: 'The paired observations agree', evidence: 'pair-digest' } };
  await rerender({ workflow: { ...snapshot, generation: 6, review: { ...snapshot.review, direction: { ...direction, checks: [check], approvals } } } });
  expect(screen.queryByText('Draft approval for Compare traces')).toBeNull();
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
  await click('View challenge · Challenge');
  await screen.findByText('Measure the browser too');
  await waitFor(() => expect(button('Draft approval for Compare traces').hasAttribute('disabled')).toBe(false));
  await click('Draft approval for Compare traces');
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

it('opens setup from an answer, explains the selected model and requires explicit permission before preview', async () => {
  const { request, rerender, submissions } = setup({ can_assess: true, direction: null });
  const configured = session();
  Object.assign(configured.authoring[0], { requires_allow_writes: true, side_effect: 'unknown' });
  await rerender({ session: configured });
  await click(/^Challenge ·/);
  await fireEvent.click(await screen.findByRole('button', { name: 'Set up ongoing review' }));
  await screen.findByLabelText('Objective');
  await enter('Objective', 'Check the measurements');
  await fireEvent.click(screen.getByRole('checkbox', { name: /Research model.*Can review/ }));
  expect(screen.getByText(/Research model has unknown external effects/)).toBeTruthy();
  expect(button('Preview decision')).toHaveProperty('disabled', true);
  const writes = screen.getByRole('checkbox', { name: 'Allow writes for Research model' });
  expect(writes).toHaveProperty('checked', false);
  await fireEvent.click(writes);
  await reasonAndPreview();
  expect(request).toHaveBeenCalledWith(previewPath, expect.objectContaining({
    decision: expect.objectContaining({ operations: [{ ...operation, allow_writes: true }], carry: [] }),
  }), expect.any(AbortSignal));
  expect(screen.getByText(/Ongoing review stays off/)).toBeTruthy();
  expect(submissions()).toEqual([]);
});

it('offers only current reviewer versions that can submit a proposal under the existing permissions', async () => {
  const { rerender } = setup({ can_assess: true });
  await click('Workflow');
  for (const change of [{ supports_assessment: false }, { generation: 4 }, { requires_allow_writes: true }]) {
    const configured = session();
    Object.assign(configured.authoring[0], change);
    await rerender({ session: configured });
    expect(screen.queryByRole('button', { name: 'Set up ongoing review' })).toBeNull();
    expect(screen.getByText(/needs a reviewer model/)).toBeTruthy();
  }
});
