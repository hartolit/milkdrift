import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import { afterEach, expect, it, vi } from 'vitest';
import { addCanvasTask, copy, createCanvas, updateInstructions, type CanvasState } from '../lib/canvas';
import { session, workflow } from '../lib/canvas.test-fixtures';
import { PROTOCOL, type ChangeWorkflowRequest, type WorkflowReceipt, type WorkflowRenewalDto } from '../lib/protocol.generated';
import { DaemonClient, DaemonError } from '../lib/transport';
import CanvasWorkspaceTestHarness from './CanvasWorkspaceTestHarness.svelte';

afterEach(() => { cleanup(); vi.restoreAllMocks(); });

const button = (name: string) => screen.getByRole<HTMLButtonElement>('button', { name });
const enter = (label: string, value: string) => fireEvent.input(screen.getByLabelText(label), { target: { value } });
const reason = 'Complete the outstanding review';
const delta = { expected_account: 3, tasks: 4, model_batches: 0, active_execution_ms: 0, reason, currency: 'USD' };
const path = '/v1/workflows/workflow-a/changes';
const current = { grant_id: 'workflow-owner', grant_revision: '1', grant_digest: 'b3_' + '1'.repeat(64), revocation_generation: '0' };
const offered = { ...current, grant_revision: '9007199254740993', grant_digest: 'b3_' + '2'.repeat(64), revocation_generation: '9007199254740995' };
const optIn = () => screen.getByRole<HTMLInputElement>('checkbox', { name: 'Use the offered grant for new starts' });

async function openSpending(canRenew = true, withDrawing = false) {
  const snapshot = workflow();
  snapshot.can_renew = canRenew;
  snapshot.execution_grant = current;
  snapshot.spending_currency = 'USD';
  snapshot.account = { ...snapshot.account, revision: 3, tasks: 4200 };
  snapshot.limits.tasks = 4100;
  snapshot.admitted_tasks = 4100;
  snapshot.capacity.exhausted = ['admissions'];
  snapshot.admitted_model_batches = 6;
  snapshot.active_execution_ms = 750;
  snapshot.pause = { generation: 4, question: 'Ready to proceed?' };
  snapshot.wait_question = 'Review the failed responses';
  const configured = session();
  const initial = createCanvas(configured, { kind: 'existing', workflowId: snapshot.id, title: snapshot.title, generation: snapshot.generation });
  if (withDrawing) updateInstructions(initial, addCanvasTask(initial, configured), 'My unsent task');
  const client = new DaemonClient('http://127.0.0.1:3000', 'private-token');
  const request = vi.spyOn(client, 'request').mockRejectedValue(new Error('Unconfirmed'));
  let state!: CanvasState;
  const { rerender } = render(CanvasWorkspaceTestHarness, {
    session: configured, client, initial, workflow: snapshot, onstate: (canvas) => state = canvas,
  });
  await fireEvent.click(button('Workflow'));
  function receipt(requestId: string, renewal: WorkflowRenewalDto = delta): WorkflowReceipt {
    return {
      request_id: requestId, generation: 6, workflow_id: snapshot.id, aliases: {},
      renewal: {
        actor: configured.actor_id, request: renewal, before: snapshot.account,
        after: { ...snapshot.account, revision: 4, tasks: snapshot.account.tasks + renewal.tasks },
        ...(renewal.grant ? { previous_grant: current } : {}),
      },
    };
  }
  return { request, snapshot, state, rerender, receipt };
}

async function fillRenewal() {
  await fireEvent.click(button('Renew allowance'));
  await enter('Additional tasks', '4');
  await enter('Reason for renewal', reason);
}

it('shows cumulative usage, active limits and higher approved totals without offering self-renewal', async () => {
  const { request, snapshot, state } = await openSpending(false);
  expect(screen.getByText('Limit reached')).toBeTruthy();
  expect(screen.getByText((4100).toLocaleString() + ' of ' + (4100).toLocaleString() + ' used')).toBeTruthy();
  expect(screen.getByText('Limit reached').parentElement!.textContent).toContain((4200).toLocaleString() + ' approved');
  expect(screen.getByText('6 of 16 used')).toBeTruthy();
  expect(screen.getByText('750 ms of 10 min elapsed')).toBeTruthy();
  expect(screen.getByText('USD')).toBeTruthy();
  expect(screen.getByText(current.grant_digest)).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Renew allowance' })).toBeNull();
  await fireEvent.click(button('Review limits'));
  await enter('Tasks', '4201');
  await fireEvent.click(button('Use these limits'));
  expect(state.changes).toEqual([]);
  await enter('Tasks', '4199');
  await fireEvent.click(button('Use these limits'));
  expect(state.changes).toEqual([{ kind: 'set_limits', limits: { ...snapshot.limits, tasks: 4199 } }]);
  expect(screen.getByText('Tasks · ' + (4100).toLocaleString() + ' → ' + (4199).toLocaleString())).toBeTruthy();
  await fireEvent.click(button('Review limits'));
  expect(screen.getByLabelText('Tasks')).toHaveProperty('value', '4199');
  await enter('Tasks', '4180');
  await fireEvent.click(button('Use these limits'));
  expect(state.changes).toEqual([{ kind: 'set_limits', limits: { ...snapshot.limits, tasks: 4180 } }]);
  expect(request).not.toHaveBeenCalled();
});

it('shows whole-workflow capacity, overlapping waits and only the daemon’s reported limits across refreshes', async () => {
  const { request, snapshot, rerender, state } = await openSpending(false, true);
  const capacity = {
    active: { rows: 83, edges: 274, checks: 938, reservations: 80, bytes: 5368709123 },
    live_tasks: 80, open_proposals: 2, pending_releases: 16, live_limit: 96, retained_limit: 5000,
    active_starts: 5, effective_concurrency: 5, runtime_reserved_bytes: 4321098765, reserved_receipts: 73,
    promised_output_bytes: 40567890, task_bytes: 123409, model_admission_wait: 'off-page-source',
    waits: { missing_input: 69, dependencies: 70, busy: 3, uncertain: 2, stopping: 1, unmet: 7, exhausted_lineages: 4 },
    exhausted: ['admissions', 'executor_releases', 'concurrency', 'corrective_failures'],
  };
  await rerender({ workflow: { ...snapshot, can_edit: false, task_count: 3990, capacity } });
  const details = screen.getByText(/Capacity & waits/, { selector: 'summary' }).closest('details')!;
  expect(details.open).toBe(false);
  expect(details.querySelector('summary')!.textContent?.trim()).toBe('Capacity & waits · 4 limits reached');
  await fireEvent.click(details.querySelector('summary')!);
  const view = within(details);
  const fact = (label: string) => view.getByText(label, { selector: 'dt' }).nextElementSibling!.textContent!.trim();
  for (const [label, count] of Object.entries({
    'Live tasks': 80, 'Open proposals': 2, 'Pending executor releases': 16, 'Active rows': 83,
    'Dependency and correction links': 274, Checks: 938, 'Execution reservations': 80, 'Active bytes': 5368709123,
    'Reserved control receipts': 73, 'Missing required input': 69, 'Waiting on other tasks': 70, 'Busy resource': 3,
    'Uncertain outcome': 2, 'Stop requested': 1, 'Unmet requirements': 7, 'Correction chains at their failure limit': 4,
  })) expect(fact(label)).toBe(count.toLocaleString());
  expect(fact('Task records')).toBe((123409).toLocaleString() + ' bytes');
  expect(fact('Protected for execution records')).toBe((4321098765).toLocaleString() + ' bytes');
  expect(fact('Promised output')).toBe((40567890).toLocaleString() + ' bytes');
  expect(fact('Simultaneous starts')).toBe('5 of 5');
  expect(fact('Retained tasks')).toBe((3990).toLocaleString() + ' of ' + (5000).toLocaleString());
  expect(details.textContent).toContain('share a limit of 96');
  expect(view.getAllByRole('listitem').map(item => item.textContent)).toEqual([
    'Task admissions', 'Live tasks and pending executor releases', 'Simultaneous starts', 'Failures in a correction chain',
  ]);
  expect(view.getByText('off-page-source')).toBeTruthy();
  expect(details.textContent).toContain('Review the failed responses');
  expect(screen.getByRole('region', { name: 'Workflow pause' }).textContent).toContain(snapshot.pause!.question);
  expect(screen.queryByRole('button', { name: /Review limits|Renew allowance|Resume workflow/ })).toBeNull();
  await rerender({ workflow: { ...snapshot, can_edit: false, wait_question: null, admitted_tasks: 4099,
    capacity: { ...snapshot.capacity, exhausted: [] } } });
  expect(details.open).toBe(true);
  expect(fact('Pending executor releases')).toBe('0');
  expect(view.queryByText('Missing required input')).toBeNull();
  expect(view.queryByText('off-page-source')).toBeNull();
  expect(view.queryByText('Limits reached')).toBeNull();
  expect(state.tasks[0].definition.instructions).toBe('My unsent task');
  expect(request).not.toHaveBeenCalled();
});

it('requires a bounded increase and a nonblank reason within the UTF-8 byte limit', async () => {
  const { request } = await openSpending();
  await fireEvent.click(button('Renew allowance'));
  expect(screen.queryByRole('checkbox', { name: /offered grant/ })).toBeNull();
  await enter('Reason for renewal', reason);
  expect(button('Approve renewal').disabled).toBe(true);
  await enter('Additional tasks', '1');
  await enter('Reason for renewal', '  ');
  expect(button('Approve renewal').disabled).toBe(true);
  await enter('Reason for renewal', '🦀'.repeat(1025));
  expect(screen.getByRole('alert').textContent).toContain('UTF-8');
  expect(button('Approve renewal').disabled).toBe(true);
  await enter('Reason for renewal', reason);
  for (const [label, invalid] of [['tasks', '4097'], ['model batches', '4097'], ['execution time (ms)', '604800001'], ['tasks', '1.1']]) {
    await enter('Additional ' + label, invalid);
    await fireEvent.click(button('Approve renewal'));
    await enter('Additional ' + label, '0');
  }
  expect(request).not.toHaveBeenCalled();
});

it('sends one renewal with exact guards, preserving the drawing, its generation and both holds', async () => {
  const { request, state, receipt, rerender, snapshot } = await openSpending(true, true);
  await rerender({ workflow: { ...snapshot, offered_grant: offered } });
  request.mockImplementation(async <T>(_path: string, body?: unknown) => receipt((body as ChangeWorkflowRequest).request_id) as T);
  await fillRenewal();
  expect(optIn().checked).toBe(false);
  await fireEvent.click(button('Approve renewal'));
  await screen.findByText('Renewal accepted. Pauses and holds remain in place.');
  expect(request).toHaveBeenCalledExactlyOnceWith(path, {
    request_id: expect.any(String), expected_generation: 5, changes: [{ kind: 'renew', renewal: delta }],
  });
  expect(state.tasks[0].definition.instructions).toBe('My unsent task');
  expect(state.target).toMatchObject({ generation: 5 });
  expect(state.renewal).toBeNull();
  expect(screen.getByText('Renewal receipt · approval 4')).toBeTruthy();
  expect(screen.getByText(reason)).toBeTruthy();
  const pause = screen.getByRole('region', { name: 'Workflow pause' });
  expect(pause.textContent).toContain('Ready to proceed?');
  expect(pause.textContent).toContain('Review the failed responses');
});

it('allows a grant alone with a reason and shows both exact grants on the receipt', async () => {
  const { request, state, receipt, rerender, snapshot } = await openSpending();
  await rerender({ workflow: { ...snapshot, can_edit: false, offered_grant: offered } });
  const replacement = { ...delta, tasks: 0, grant: offered };
  request.mockImplementation(async <T>(_path: string, body?: unknown) => receipt((body as ChangeWorkflowRequest).request_id, replacement) as T);
  await fireEvent.click(button('Renew allowance'));
  expect(screen.getByText(offered.grant_digest)).toBeTruthy();
  expect(screen.getByText('Revocation generation ' + offered.revocation_generation)).toBeTruthy();
  await fireEvent.click(optIn());
  expect(button('Approve renewal').disabled).toBe(true);
  await enter('Reason for renewal', reason);
  expect(button('Approve renewal').disabled).toBe(false);
  await fireEvent.click(optIn());
  expect(button('Approve renewal').disabled).toBe(true);
  await fireEvent.click(optIn());
  await fireEvent.click(button('Approve renewal'));
  const summary = await screen.findByText('Renewal receipt · approval 4');
  const proof = within(summary.closest('details')!);
  expect(proof.getByText(current.grant_digest)).toBeTruthy();
  expect(proof.getByText(offered.grant_digest)).toBeTruthy();
  expect(state.renewal).toBeNull();
  expect(request).toHaveBeenCalledExactlyOnceWith(path, {
    request_id: expect.any(String), expected_generation: 5, changes: [{ kind: 'renew', renewal: replacement }],
  });
});

it('requires a new grant choice on review even when the workflow generation stays the same', async () => {
  const { request, state, rerender, snapshot } = await openSpending();
  await rerender({ workflow: { ...snapshot, offered_grant: offered } });
  await fillRenewal();
  await fireEvent.click(optIn());
  const changed = { ...offered, grant_digest: 'b3_' + '3'.repeat(64) };
  for (const offer of [changed, { ...changed, revocation_generation: '9007199254740996' }, undefined]) {
    await rerender({ workflow: { ...snapshot, offered_grant: offer } });
    expect(button('Approve renewal').disabled).toBe(true);
    await fireEvent.click(button('Use current limits'));
    expect(state.renewal?.request).toEqual(delta);
    if (offer) {
      expect(optIn().checked).toBe(false);
      await fireEvent.click(optIn());
      expect(state.renewal?.request.grant).toEqual(offer);
    }
  }
  expect(screen.queryByRole('checkbox', { name: /offered grant/ })).toBeNull();
  expect(request).not.toHaveBeenCalled();
});

it('keeps the original approval pending on a mismatched grant and replays it after the offer changes', async () => {
  const { request, state, receipt, rerender, snapshot } = await openSpending();
  await rerender({ workflow: { ...snapshot, offered_grant: offered } });
  const another = { ...offered, grant_revision: '9007199254740994' };
  request.mockImplementationOnce(async <T>(_path: string, body?: unknown) =>
    receipt((body as ChangeWorkflowRequest).request_id, { ...delta, grant: another }) as T);
  await fillRenewal();
  await fireEvent.click(optIn());
  await fireEvent.click(button('Approve renewal'));
  await screen.findByText(/did not confirm this renewal/);
  const original = copy(state.pending!.request);
  expect(original).toMatchObject({ expected_generation: 5, changes: [{ kind: 'renew', renewal: { ...delta, grant: offered } }] });
  await rerender({ workflow: { ...snapshot, generation: 7, execution_grant: offered, offered_grant: another } });
  const recovered = receipt(original.request_id, { ...delta, grant: offered });
  request.mockResolvedValueOnce(recovered);
  await fireEvent.click(button('Replay exact submission'));
  await waitFor(() => expect(state.pending).toBeNull());
  expect(request.mock.calls).toEqual([[path, original], [path, original]]);
  expect(state.renewalReceipt).toEqual(recovered.renewal);
});

it('keeps entered amounts on a conflict and requires explicit review before any new request', async () => {
  const { request, state, rerender, snapshot } = await openSpending();
  await rerender({ workflow: { ...snapshot, offered_grant: offered } });
  request.mockRejectedValueOnce(new DaemonError('conflict', 'Another client renewed first.', 409));
  await fillRenewal();
  await fireEvent.click(optIn());
  await fireEvent.click(button('Approve renewal'));
  await screen.findByRole('button', { name: 'Use current limits' });
  const first = request.mock.calls[0][1] as ChangeWorkflowRequest;
  expect(state.pending).toBeNull();
  await rerender({ workflow: { ...snapshot, offered_grant: offered, generation: 7, account: { ...snapshot.account, revision: 4, tasks: 4300 } } });
  expect(button('Approve renewal').disabled).toBe(true);
  expect(state.renewal?.request).toEqual({ ...delta, grant: offered });
  await fireEvent.click(button('Use current limits'));
  expect(optIn().checked).toBe(false);
  expect(request).toHaveBeenCalledOnce();
  await fireEvent.click(button('Approve renewal'));
  expect(request).toHaveBeenCalledTimes(2);
  expect(request).toHaveBeenLastCalledWith(path, {
    request_id: expect.not.stringMatching(first.request_id), expected_generation: 7,
    changes: [{ kind: 'renew', renewal: { ...delta, expected_account: 4 } }],
  });
});

it('retains the grant on an uncertain 409 until a receipt confirms the change', async () => {
  const { request, state, receipt, snapshot, rerender } = await openSpending();
  await rerender({ workflow: { ...snapshot, offered_grant: offered } });
  request.mockRejectedValueOnce(new DaemonError('uncertain', 'Acceptance unknown.', 409));
  await fillRenewal();
  await fireEvent.click(optIn());
  await fireEvent.click(button('Approve renewal'));
  await screen.findByText('Acceptance unknown.');
  const original = copy(state.pending!.request);
  expect(screen.queryByRole('button', { name: 'Use current limits' })).toBeNull();
  expect(button('Approve renewal').disabled).toBe(true);
  const accepted = receipt(original.request_id, { ...delta, grant: offered });
  const incomplete = copy(accepted);
  delete incomplete.renewal!.previous_grant;
  request.mockResolvedValueOnce(incomplete).mockResolvedValueOnce(accepted);
  await fireEvent.click(button('Find submission receipt'));
  await screen.findByText(/did not confirm this renewal/);
  expect(state.pending?.request).toEqual(original);
  await fireEvent.click(button('Find submission receipt'));
  await waitFor(() => expect(state.pending).toBeNull());
  expect(request.mock.calls.filter(([url]) => url === path)).toHaveLength(1);
  expect(state.renewalReceipt).toEqual(accepted.renewal);
});

it('retains the original request when a reply lacks renewal proof and recovers it without another change', async () => {
  const { request, state, receipt, snapshot, rerender } = await openSpending();
  request.mockResolvedValueOnce({ request_id: 'wrong', workflow_id: snapshot.id, generation: 6, aliases: {} });
  await fillRenewal();
  await fireEvent.click(button('Approve renewal'));
  await screen.findByText(/did not confirm this renewal/);
  const original = copy(state.pending!.request);
  await rerender({ workflow: { ...snapshot, generation: 7, account: { ...snapshot.account, revision: 5, tasks: 4500 } } });
  request.mockResolvedValueOnce(receipt(original.request_id));
  await fireEvent.click(button('Find submission receipt'));
  await waitFor(() => expect(state.pending).toBeNull());
  expect(request.mock.calls.filter(([url]) => url === path)).toHaveLength(1);
  expect(request).toHaveBeenLastCalledWith(
    `/v1/workflow-requests/${original.request_id}/verify?major=${PROTOCOL.major}&minor=${PROTOCOL.minor}&workflow=workflow-a`, original,
  );
  expect(screen.getByText('Renewal receipt · approval 4')).toBeTruthy();
  expect(screen.getByText(new RegExp((4500).toLocaleString() + ' approved'))).toBeTruthy();
});

it('withdraws approval and exact replay when the daemon removes renewal permission', async () => {
  const { request, snapshot, rerender } = await openSpending();
  await fillRenewal();
  await fireEvent.click(button('Approve renewal'));
  await screen.findByRole('button', { name: 'Replay exact submission' });
  await rerender({ workflow: { ...snapshot, can_renew: false } });
  expect(screen.queryByRole('button', { name: 'Approve renewal' })).toBeNull();
  expect(screen.queryByRole('button', { name: 'Replay exact submission' })).toBeNull();
  expect(button('Find submission receipt')).toBeTruthy();
  expect(request).toHaveBeenCalledOnce();
});
