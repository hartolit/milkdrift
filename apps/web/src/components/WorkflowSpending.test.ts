import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { afterEach, expect, it, vi } from 'vitest';
import { addCanvasTask, copy, createCanvas, updateInstructions, type CanvasState } from '../lib/canvas';
import { session, workflow } from '../lib/canvas.test-fixtures';
import { PROTOCOL, type ChangeWorkflowRequest, type WorkflowReceipt } from '../lib/protocol.generated';
import { DaemonClient, DaemonError } from '../lib/transport';
import CanvasWorkspaceTestHarness from './CanvasWorkspaceTestHarness.svelte';

afterEach(() => { cleanup(); vi.restoreAllMocks(); });

const button = (name: string) => screen.getByRole<HTMLButtonElement>('button', { name });
const enter = (label: string, value: string) => fireEvent.input(screen.getByLabelText(label), { target: { value } });
const reason = 'Complete the outstanding review';
const delta = { expected_account: 3, tasks: 4, model_batches: 0, active_execution_ms: 0, reason, currency: 'USD' };
const path = '/v1/workflows/workflow-a/changes';

async function openSpending(canRenew = true, withDrawing = false) {
  const snapshot = workflow();
  snapshot.can_renew = canRenew;
  snapshot.spending_currency = 'USD';
  snapshot.account = { ...snapshot.account, revision: 3, tasks: 4200 };
  snapshot.limits.tasks = 4100;
  snapshot.admitted_tasks = 4100;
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
  function receipt(requestId: string): WorkflowReceipt {
    return {
      request_id: requestId, generation: 6, workflow_id: snapshot.id, aliases: {},
      renewal: {
        actor: configured.actor_id, request: delta, before: snapshot.account,
        after: { ...snapshot.account, revision: 4, tasks: 4204 },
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
  expect(screen.getByText(/750 of .* elapsed/)).toBeTruthy();
  expect(screen.getByText('USD')).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Renew allowance' })).toBeNull();
  await fireEvent.click(button('Review limits'));
  await enter('Tasks', '4201');
  await fireEvent.click(button('Use these limits'));
  expect(state.changes).toEqual([]);
  await enter('Tasks', '4199');
  await fireEvent.click(button('Use these limits'));
  expect(state.changes).toEqual([{ kind: 'set_limits', limits: { ...snapshot.limits, tasks: 4199 } }]);
  expect(request).not.toHaveBeenCalled();
});

it('requires a bounded increase and a nonblank reason within the UTF-8 byte limit', async () => {
  const { request } = await openSpending();
  await fireEvent.click(button('Renew allowance'));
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
  const { request, state, receipt } = await openSpending(true, true);
  request.mockImplementation(async <T>(_path: string, body?: unknown) => receipt((body as ChangeWorkflowRequest).request_id) as T);
  await fillRenewal();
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

it('keeps entered amounts on a conflict and requires explicit review before any new request', async () => {
  const { request, state, rerender, snapshot } = await openSpending();
  request.mockRejectedValueOnce(new DaemonError('conflict', 'Another client renewed first.', 409));
  await fillRenewal();
  await fireEvent.click(button('Approve renewal'));
  await screen.findByRole('button', { name: 'Use current limits' });
  const first = request.mock.calls[0][1] as ChangeWorkflowRequest;
  expect(state.pending).toBeNull();
  await rerender({ workflow: { ...snapshot, generation: 7, account: { ...snapshot.account, revision: 4, tasks: 4300 } } });
  expect(button('Approve renewal').disabled).toBe(true);
  expect(state.renewal?.request).toEqual(delta);
  await fireEvent.click(button('Use current limits'));
  expect(request).toHaveBeenCalledOnce();
  await fireEvent.click(button('Approve renewal'));
  expect(request).toHaveBeenCalledTimes(2);
  expect(request).toHaveBeenLastCalledWith(path, {
    request_id: expect.not.stringMatching(first.request_id), expected_generation: 7,
    changes: [{ kind: 'renew', renewal: { ...delta, expected_account: 4 } }],
  });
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
