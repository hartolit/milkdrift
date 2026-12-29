import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, expect, it, vi } from 'vitest';
import { acceptedTask, session, worker, workflow } from '../lib/canvas.test-fixtures';
import ModelFollowUps from './ModelFollowUps.svelte';
import TaskPermissions from './TaskPermissions.svelte';

afterEach(cleanup);

it('shows retained access on a correction before opening the controls and explains format retries', async () => {
  const configured = session();
  configured.filesystem_roots = [{ path: '/work', label: 'Work', read: true, write: true }];
  configured.authoring[0].requires_allow_writes = true;
  configured.authoring[0].side_effect = 'unknown';
  configured.authoring.push(worker);
  const { definition } = acceptedTask();
  definition.corrective_of = 'previous';
  definition.paths = [{ path: '/work/reports', write: true }];
  definition.tools = [{ kind: 'write_file' }, { kind: 'process', capability: worker.capability }];
  definition.actions = { automatic_repair: true };
  const onchange = vi.fn();
  render(TaskPermissions, { definition, session: configured, onchange, onerror: vi.fn() });
  const summary = screen.getByText(/Can change files in/);
  expect(summary.closest('details')).toBeNull();
  expect(summary.textContent).toContain('/work/reports');
  expect(summary.textContent).toContain('Can run Podman worker lab');
  expect(summary.textContent).toContain('Accepted proposals can run automatically');
  expect(screen.getByText(/Research model · Unknown external effects/).closest('details')).toBeNull();
  await fireEvent.click(screen.getByText('Tools & autonomy'));
  expect(screen.getByText(/Failed work still needs a separate correction/)).toBeTruthy();
  await fireEvent.click(screen.getByLabelText('Retry proposals with an invalid format'));
  expect(onchange).toHaveBeenCalledWith({ ...definition, actions: { automatic_repair: false } });
  expect(definition.actions.automatic_repair).toBe(true);
});

it('explains why manual steering prevents proposals and permits removal of copied settings', async () => {
  const { definition } = acceptedTask();
  const onchange = vi.fn();
  const { rerender } = render(TaskPermissions, { definition, session: session(), steered: true, onchange, onerror: vi.fn() });
  expect(screen.getByText('No tools · No task proposals')).toBeTruthy();
  expect(screen.getByText(/Manage ongoing review/)).toBeTruthy();
  expect(screen.queryByText('Tools & autonomy')).toBeNull();
  const copied = { ...definition, actions: { automatic_repair: true } };
  await rerender({ definition: copied });
  expect(screen.getByRole('alert').textContent).toContain('Turn off proposals');
  expect(screen.queryByText(/Accepted proposals can run/)).toBeNull();
  await fireEvent.click(screen.getByText('Tools & autonomy'));
  expect(screen.queryByLabelText('Retry proposals with an invalid format')).toBeNull();
  await fireEvent.click(screen.getByLabelText('Let this model propose follow-up tasks'));
  expect(onchange).toHaveBeenCalledWith(definition);
  expect(copied.actions.automatic_repair).toBe(true);
});

it('distinguishes pending and dismissed proposals from missing or review-required receipts', async () => {
  const task = acceptedTask(), snapshot = workflow([task]);
  const admission = { task_id: task.id, status: 'pending', aliases: {}, reason: null,
    review_required: false, response_digest: null, receipt_key: null };
  const { rerender } = render(ModelFollowUps, { task, workflow: snapshot, label: id => id, onselect: vi.fn() });
  expect(screen.queryByText(/Proposal/)).toBeNull();
  const show = (status: string, review_required = false) => rerender({
    workflow: { ...snapshot, admissions: [{ ...admission, status, review_required }] },
  });
  await show('pending');
  expect(screen.getByRole('status').textContent).toContain('Proposal pending');
  await show('pending', true);
  expect(screen.queryByRole('status')).toBeNull();
  await show('dismissed');
  expect(screen.getByText(/Proposal dismissed/)).toBeTruthy();
  expect(screen.queryByRole('button')).toBeNull();
});
