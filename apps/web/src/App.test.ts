import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import { afterEach, expect, it, vi } from 'vitest';
import App from './App.svelte';
import { acceptedTask, delayedRead, workflow as workflowFixture } from './lib/canvas.test-fixtures';
import { DaemonClient, DaemonError } from './lib/transport';
import type { StreamEvent } from './lib/transport';
import type { HostCapacityDto, IncreaseStorageRequest, RetentionPreviewDto, RetentionReceipt, SetRetentionRequest, StorageIncreaseReceipt, TaskSessionDto, WorkflowReadDto, WorkflowSummaryDto } from './lib/protocol.generated';
import sessionFixture from '../../../crates/control-protocol/tests/fixtures/task-session.json';

const fixture = { ...sessionFixture, value: { ...sessionFixture.value, authoring: [{
  capability: sessionFixture.value.capabilities[0], generation: 1, label: 'Fixture report', category: 'process',
  side_effect: 'none', requires_allow_writes: false, supports_assessment: false,
  inputs: [], outputs: [], default_output: null, supports_actions: false, supports_tools: false, supports_file_tools: false, allows_additional_inputs: false,
}] } };

afterEach(() => { cleanup(); vi.restoreAllMocks(); window.localStorage.clear(); window.history.replaceState(null, ''); });

it('keeps the selected discovery page during observations and resets its cursor for a submitted search', async () => {
  let release!: () => void;
  let holdNext = true;
  const emit = observedStream();
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string): Promise<T> => {
    if (path === '/v1/session') return fixture.value as T;
    const url = new URL(path, 'http://127.0.0.1');
    const second = url.searchParams.get('cursor') === 'page-two';
    if (holdNext && second) {
      holdNext = false;
      await new Promise<void>((resolve) => { release = resolve; });
    }
    if (url.searchParams.get('search') === 'new search' && !second) {
      return { items: [], next_cursor: 'page-two', truncated: true } as T;
    }
    return { items: [{ id: second ? 'second' : 'first', title: second ? 'Second page task' : 'First page task', description: 'Retained work', generation: 1, state: 'waiting', created_at: 1, updated_at: 1, task_count: 1, expired_tasks: second ? 3 : 0 }], next_cursor: second ? null : 'page-two', truncated: !second } as T;
  });
  render(App);
  await fireEvent.click(screen.getByRole('button', { name: 'Connect a daemon' }));
  await fireEvent.input(screen.getByLabelText('Daemon URL'), { target: { value: 'http://127.0.0.1:10001' } });
  await fireEvent.input(screen.getByLabelText('Bearer credential'), { target: { value: 'private-test-credential' } });
  await fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
  await waitFor(() => expect(screen.getByRole('heading', { name: 'First page task' })).toBeTruthy());
  await fireEvent.click(screen.getByRole('button', { name: 'Next page' }));
  for (let i = 0; i < 10; i++) await emit({ event: 'workflow_changed', id: 'during-navigation', data: '{}' });
  const secondPage = () => request.mock.calls.filter(([path]) => path === '/v1/workflows?limit=50&search=&cursor=page-two');
  expect(secondPage()).toHaveLength(1);
  release();
  await waitFor(() => expect(secondPage()).toHaveLength(2));
  await waitFor(() => expect(screen.getByRole('heading', { name: 'Second page task' })).toBeTruthy());
  await fireEvent.input(screen.getByRole('searchbox'), { target: { value: 'new search' } });
  await emit({ event: 'workflow_changed', id: 'stream-cursor', data: '{}' });
  expect(request.mock.calls.some(([path]) => path === '/v1/workflows?limit=50&search=&cursor=page-two')).toBe(true);
  expect(screen.getByRole('heading', { name: 'Second page task' })).toBeTruthy();
  await fireEvent.submit(screen.getByRole('searchbox').closest('form')!);
  await waitFor(() => expect(request.mock.calls.some(([path]) => path === '/v1/workflows?limit=50&search=new+search')).toBe(true));
  await screen.findByText('1 match on this page for “new search”.');
  expect(screen.getByText(/Expired task details are outside the search/)).toBeTruthy();
  expect(discoveryButton('Second page task').textContent).toContain('1 retained task · 3 expired');
  expect(request.mock.calls.some(([path]) => path === '/v1/workflows?limit=50&search=new+search&cursor=page-two')).toBe(true);
  expect(screen.getByRole('searchbox')).toHaveProperty('value', 'new search');
  await fireEvent.click(screen.getByRole('button', { name: 'First page' }));
  await screen.findByRole('heading', { name: 'No match yet' });
  expect(screen.getByText('Find next match checks up to 8 more pages. Next page checks just one.')).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'First page' })).toBeNull();
  await emit({ event: 'workflow_changed', id: 'later', data: '{}' });
  expect(request.mock.calls.filter(([path]) => path.endsWith('search=new+search&cursor=page-two'))).toHaveLength(1);
});

it('keeps keyboard focus on Next page over empty search pages and moves to the first match', async () => {
  idleStream();
  const found = workflow('found', 'The retained answer');
  const cursors: (string | null)[] = [];
  vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string): Promise<T> => {
    if (path === '/v1/session') return fixture.value as T;
    const query = new URL(path, 'http://127.0.0.1').searchParams;
    if (query.get('search') !== 'needle') return { items: [], next_cursor: null, truncated: false } as T;
    const cursor = query.get('cursor');
    cursors.push(cursor);
    if (cursor === 'third') return { items: [workflowSummary(found)], next_cursor: null, truncated: false } as T;
    return { items: [], next_cursor: cursor ? 'third' : 'second', truncated: true } as T;
  });
  await connectApp();
  const search = screen.getByRole('searchbox');
  search.focus();
  await fireEvent.input(search, { target: { value: 'needle' } });
  await fireEvent.submit(search.closest('form')!);
  await screen.findByRole('heading', { name: found.title });
  await waitFor(() => expect(document.activeElement).toBe(discoveryButton(found.title)));
  expect(cursors).toEqual([null, 'second', 'third']);
  cursors.length = 0;
  await fireEvent.click(screen.getByRole('button', { name: 'First page' }));
  const next = () => screen.getByRole('button', { name: 'Next page' });
  (await screen.findByRole('button', { name: 'Next page' })).focus();
  await fireEvent.click(next());
  await waitFor(() => expect(document.activeElement).toBe(next()));
  expect(cursors).toEqual([null, 'second']);
  await fireEvent.click(next());
  await waitFor(() => expect(document.activeElement).toBe(discoveryButton(found.title)));
  expect(cursors).toEqual([null, 'second', 'third']);
});

it.each([0, 3])('keeps the explicit search budget when access changes after %i checked pages', async checked => {
  const emit = observedStream(), old = delayedRead<unknown>(), grant = delayedRead<unknown>();
  const found = workflow('found', 'The retained answer');
  const cursors: number[] = [];
  let sessions = 0;
  vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string) => {
    if (path === '/v1/session') return (++sessions === 1 ? fixture.value : await grant.promise) as T;
    const query = new URL(path, 'http://127.0.0.1').searchParams;
    if (!query.get('search')) return { items: [], next_cursor: null, truncated: false } as T;
    const cursor = Number(query.get('cursor'));
    cursors.push(cursor);
    if (cursors.length === checked + 1) return await old.promise as T;
    if (cursor === (checked ? 8 : 7)) return { items: [workflowSummary(found)], next_cursor: null, truncated: false } as T;
    return { items: [], next_cursor: String(cursor + 1), truncated: true } as T;
  });
  await connectApp();
  const search = screen.getByRole('searchbox');
  await fireEvent.input(search, { target: { value: 'needle' } });
  screen.getByRole('button', { name: 'Search' }).focus();
  await fireEvent.submit(search.closest('form')!);
  await waitFor(() => expect(cursors).toHaveLength(checked + 1));
  await emit({ event: 'workflow_changed', data: '{}', id: 'check-grant' });
  old.resolve({ items: [workflowSummary(workflow('private', 'Former match'))], next_cursor: 'unexpected', truncated: true });
  await waitFor(() => expect(sessions).toBe(2));
  expect(cursors).toHaveLength(checked + 1);
  expect(screen.queryByText('Former match')).toBeNull();
  expect(screen.getByRole('button', { name: 'Cancel search' })).toBeTruthy();
  grant.resolve(fixture.value);
  if (checked) {
    await screen.findByRole('button', { name: 'Find next match' });
    expect(cursors).toEqual([0, 1, 2, 3, 3, 4, 5, 6, 7]);
    await fireEvent.click(screen.getByRole('button', { name: 'Find next match' }));
  } else {
    await screen.findByRole('heading', { name: found.title });
    expect(cursors).toEqual([0, 0, 1, 2, 3, 4, 5, 6, 7]);
  }
  await waitFor(() => expect(document.activeElement).toBe(discoveryButton(found.title)));
});

it.each(['typing', 'moving focus', 'clicking elsewhere'])('leaves focus alone after %s while a search is pending', async intent => {
  idleStream();
  const delayed = delayedRead<unknown>(), found = workflow('found', 'The retained answer');
  vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string) => {
    if (path === '/v1/session') return fixture.value as T;
    if (path.endsWith('search=needle')) return await delayed.promise as T;
    return { items: [], next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  const search = screen.getByRole('searchbox');
  search.focus();
  await fireEvent.input(search, { target: { value: 'needle' } });
  await fireEvent.submit(search.closest('form')!);
  if (intent === 'typing') await fireEvent.input(search, { target: { value: 'new phrase' } });
  if (intent === 'moving focus') screen.getByRole('button', { name: 'Refresh' }).focus();
  if (intent === 'clicking elsewhere') await fireEvent.pointerDown(screen.getByRole('main'));
  const focus = document.activeElement;
  delayed.resolve({ items: [workflowSummary(found)], next_cursor: null, truncated: false });
  await screen.findByRole('heading', { name: found.title });
  await settleReplies();
  expect(document.activeElement).toBe(focus);
});

it('allows cancellation before the first reply and never mistakes it for an empty search', async () => {
  idleStream();
  const delayed = delayedRead<unknown>();
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string) => {
    if (path === '/v1/session') return fixture.value as T;
    if (path.endsWith('search=needle')) return await delayed.promise as T;
    return { items: [], next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  const search = screen.getByRole('searchbox');
  await fireEvent.input(search, { target: { value: 'needle' } });
  await fireEvent.submit(search.closest('form')!);
  await fireEvent.click(await screen.findByRole('button', { name: 'Cancel search' }));
  expect(request.mock.calls.find(([path]) => path.endsWith('search=needle'))?.[2]?.aborted).toBe(true);
  delayed.resolve({ items: [], next_cursor: 'more', truncated: true });
  await settleReplies();
  expect(screen.getByText(/Search stopped before the first page/)).toBeTruthy();
  expect(screen.queryByRole('heading', { name: 'No matching workflows' })).toBeNull();
  expect(screen.queryByRole('button', { name: 'Find next match' })).toBeNull();
  expect(search).toHaveProperty('value', 'needle');
});

it('stops a search after eight empty pages and resumes from the last checked cursor', async () => {
  idleStream();
  const found = workflow('found', 'Matched after a change');
  const delayed = delayedRead<unknown>();
  const seen: string[] = [];
  let pending: AbortSignal | undefined;
  vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string, _body?: unknown, signal?: AbortSignal) => {
    if (path === '/v1/session') return fixture.value as T;
    const query = new URL(path, 'http://127.0.0.1').searchParams;
    if (!query.get('search')) return { items: [], next_cursor: null, truncated: false } as T;
    const cursor = query.get('cursor') ?? '0';
    seen.push(cursor);
    if (cursor === '10') {
      if (!pending) {
        pending = signal;
        return await delayed.promise as T;
      }
      return { items: [workflowSummary({ ...found, generation: 2 })], next_cursor: null, truncated: false } as T;
    }
    return { items: [], next_cursor: String(Number(cursor) + 1), truncated: true } as T;
  });
  await connectApp();
  const search = screen.getByRole('searchbox');
  await fireEvent.input(search, { target: { value: 'needle' } });
  await fireEvent.submit(search.closest('form')!);
  const seek = await screen.findByRole('button', { name: 'Find next match' });
  expect(seen).toEqual(['0', '1', '2', '3', '4', '5', '6', '7']);
  seek.focus();
  await fireEvent.click(seek);
  await waitFor(() => expect(pending).toBeDefined());
  await fireEvent.click(screen.getByRole('button', { name: 'Cancel search' }));
  expect(pending?.aborted).toBe(true);
  expect(search).toHaveProperty('value', 'needle');
  expect(document.activeElement).toBe(seek);
  await fireEvent.click(seek);
  await waitFor(() => expect(document.activeElement).toBe(discoveryButton(found.title)));
  delayed.resolve({ items: [workflowSummary({ ...found, title: 'Stale match' })], next_cursor: null, truncated: false });
  await settleReplies();
  expect(screen.queryByText('Stale match')).toBeNull();
  expect(seen.slice(8)).toEqual(['8', '9', '10', '10']);
});

it.each(['end', 'expired_cursor', 'invalid_input', 'forbidden'])('ends a continued search on %s and lets the user restart', async stop => {
  idleStream();
  const seen: (string | null)[] = [];
  vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string) => {
    if (path === '/v1/session') return fixture.value as T;
    const query = new URL(path, 'http://127.0.0.1').searchParams;
    if (!query.get('search')) return { items: [], next_cursor: null, truncated: false } as T;
    const cursor = query.get('cursor');
    seen.push(cursor);
    if (query.get('search') === 'new phrase') return { items: [], next_cursor: null, truncated: false } as T;
    if (cursor && stop !== 'end') throw new DaemonError(stop, 'The search grant changed', stop === 'expired_cursor' ? 410 : stop === 'invalid_input' ? 400 : 403);
    return { items: [], next_cursor: cursor ? null : 'more', truncated: !cursor } as T;
  });
  await connectApp();
  const search = screen.getByRole('searchbox');
  await fireEvent.input(search, { target: { value: 'old phrase' } });
  await fireEvent.submit(search.closest('form')!);
  await settleReplies();
  if (stop === 'end') expect(screen.getByText(/reached the last page/)).toBeTruthy();
  if (stop === 'forbidden') {
    expect(screen.getByRole('alert').textContent).toContain('The search grant changed');
    expect(search).toHaveProperty('value', '');
  }
  const restarted = stop === 'expired_cursor' || stop === 'invalid_input';
  expect(seen).toEqual(restarted ? [null, 'more', null] : [null, 'more']);
  if (restarted) expect(search).toHaveProperty('value', 'old phrase');
  expect(screen.queryByRole('button', { name: 'Cancel search' })).toBeNull();
  await fireEvent.input(search, { target: { value: 'new phrase' } });
  await fireEvent.submit(search.closest('form')!);
  await screen.findByRole('heading', { name: 'No matching workflows' });
  expect(seen.at(-1)).toBeNull();
});

it('refreshes an open task without rerunning its hidden result search until return', async () => {
  const emit = observedStream();
  const task = workflow('chosen', 'Matching result');
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string): Promise<T> => {
    if (path === '/v1/session') return fixture.value as T;
    if (path === '/v1/workflows/chosen') return task as T;
    const matches = path.endsWith('search=needle');
    return { items: matches ? [workflowSummary(task)] : [], next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  await fireEvent.input(screen.getByRole('searchbox'), { target: { value: 'needle' } });
  await fireEvent.submit(screen.getByRole('searchbox').closest('form')!);
  await fireEvent.click(await within(screen.getByRole('main')).findByRole('button', { name: /Matching result/ }));
  await screen.findByRole('heading', { name: task.title, level: 1 });
  const queries = () => request.mock.calls.filter(([path]) => path.endsWith('search=needle'));
  await emit({ event: 'workflow_changed', data: '{}' });
  expect(request.mock.calls.filter(([path]) => path === '/v1/workflows/chosen')).toHaveLength(2);
  expect(queries()).toHaveLength(1);
  await fireEvent.click(screen.getByRole('button', { name: 'All workflows' }));
  await screen.findByRole('searchbox');
  expect(queries()).toHaveLength(2);
  expect(screen.getByRole('searchbox')).toHaveProperty('value', 'needle');
  expect(document.activeElement).toBe(discoveryButton(task.title));
  await fireEvent.input(screen.getByRole('searchbox'), { target: { value: 'typing' } });
  expect(screen.getByText('1 match on this page for “needle”.')).toBeTruthy();
  expect(request.mock.calls.some(([path]) => path.endsWith('search=typing'))).toBe(false);
});

it.each(['return', 'typing'])('preserves %s focus when a fresh search replaces the page from before the first hint', async intent => {
  const emit = observedStream(), delayed = delayedRead<unknown>();
  const task = workflow('chosen', 'Matching result');
  const page = { items: [workflowSummary(task)], next_cursor: null, truncated: false };
  let visits = 0;
  vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string) => {
    if (path === '/v1/session') return fixture.value as T;
    if (path === '/v1/workflows/chosen') return task as T;
    if (path.endsWith('search=needle') && ++visits > 1) return await delayed.promise as T;
    return page as T;
  });
  await connectApp();
  await fireEvent.input(screen.getByRole('searchbox'), { target: { value: 'needle' } });
  await fireEvent.submit(screen.getByRole('searchbox').closest('form')!);
  await fireEvent.click(discoveryButton(task.title));
  await emit({ event: 'workflow_changed', data: '{}', id: 'checked-grant' });
  const back = screen.getByRole('button', { name: 'All workflows' });
  back.focus();
  await fireEvent.click(back);
  expect(screen.queryByRole('heading', { name: task.title })).toBeNull();
  const search = screen.getByRole('searchbox');
  expect(search).toHaveProperty('value', 'needle');
  if (intent === 'typing') search.focus();
  delayed.resolve(page);
  await settleReplies();
  expect(document.activeElement).toBe(intent === 'typing' ? search : discoveryButton(task.title));
});

it('publishes the slow workflow read before its single trailing refresh and ignores a regressed generation', async () => {
  const stream = idleStream();
  const invalidate = () => stream.mock.calls[0][1]({ event: 'workflow_changed', data: '{}' });
  const initial = workflow('chosen', 'Initial review');
  const slow = delayedRead<WorkflowReadDto>(), trailing = delayedRead<WorkflowReadDto>();
  let views = 0;
  const requests = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string) => {
    if (path === '/v1/session') return fixture.value as T;
    if (path !== '/v1/workflows/chosen') return { items: [workflowSummary(initial)], next_cursor: null, truncated: false } as T;
    views++;
    if (views === 2) return await slow.promise as T;
    if (views === 3) return await trailing.promise as T;
    return initial as T;
  });
  await connectApp();
  await fireEvent.click(discoveryButton(initial.title));
  await screen.findByRole('heading', { name: initial.title, level: 1 });
  invalidate();
  await waitFor(() => expect(views).toBe(2));
  for (let i = 0; i < 50; i++) invalidate();
  await settleReplies();
  expect(views).toBe(2);
  expect(requests.mock.calls.filter(([path]) => path === '/v1/session')).toHaveLength(2);
  slow.resolve({ ...initial, title: 'Review complete', generation: 2 });
  await screen.findByRole('heading', { name: 'Review complete', level: 1 });
  await waitFor(() => expect(views).toBe(3));
  trailing.resolve({ ...initial, title: 'New evidence', generation: 3 });
  await screen.findByRole('heading', { name: 'New evidence', level: 1 });
  expect(views).toBe(3);
  invalidate();
  await settleReplies();
  expect(views).toBe(4);
  expect(screen.getByRole('heading', { name: 'New evidence', level: 1 })).toBeTruthy();
  expect(requests.mock.calls.every(([, body]) => !body)).toBe(true);
});

function privateResult() {
  const task = acceptedTask();
  task.state = 'completed';
  task.result = { text: 'Previous private result', text_unavailable: false, text_truncated: false, digest: 'digest',
    follow_up_output: null, outputs: {}, artifacts: [], input_digests: {} };
  return task;
}

it.each(['task', 'result', 'off page', 'restricted', 'expired'])('opens a %s match directly and rechecks the task before showing output', async kind => {
  idleStream();
  const task = privateResult();
  task.definition.title = 'Write final notice';
  const other = acceptedTask('other');
  const page = kind === 'off page'
    ? { ...workflowFixture([other]), task_count: 2, next_task_cursor: 'more' }
    : workflowFixture([other, task]);
  const result = kind !== 'task';
  const hit = { ...workflowSummary(page), search_match: { task_id: task.id, title: task.definition.title, result } };
  let revisiting = false;
  const requests = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string) => {
    if (path === '/v1/session') return fixture.value as T;
    if (path === '/v1/workflows/workflow-a') return (kind === 'expired' && revisiting
      ? { ...workflowFixture([other]), generation: 6, expired_tasks: 1 } : page) as T;
    if (path.endsWith('/tasks/other')) return other as T;
    if (path.endsWith('/tasks/accepted-task')) return (kind === 'restricted' && revisiting
      ? { ...task, result: null, result_restricted: true } : task) as T;
    return { items: path.endsWith('search=') ? [workflowSummary(page)] : [hit], next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  if (kind === 'restricted' || kind === 'expired') {
    await fireEvent.click(discoveryButton(page.title));
    await fireEvent.click(await screen.findByRole('button', { name: 'Write final notice · completed' }));
    await screen.findByText('Previous private result', { selector: '.result-preview' });
    await fireEvent.click(screen.getByRole('button', { name: 'All workflows' }));
  }
  const search = screen.getByRole('searchbox');
  await fireEvent.input(search, { target: { value: result ? 'private' : 'final notice' } });
  await fireEvent.submit(search.closest('form')!);
  const label = (result ? 'Read result' : 'View task') + ' · Write final notice';
  revisiting = true;
  await fireEvent.click(await screen.findByRole('button', { name: label }));
  if (kind === 'expired') {
    await screen.findByText(/The matching task is no longer available/);
    expect(screen.queryByText(/Previous private result/)).toBeNull();
    return;
  }
  expect((await screen.findByTestId('task-id')).textContent).toBe(task.id);
  if (kind === 'restricted') {
    expect(screen.getByText('This connection cannot read the retained result.')).toBeTruthy();
    expect(screen.queryByText(/Previous private result/)).toBeNull();
  } else if (result) {
    expect((await screen.findByTestId('result-output')).textContent).toBe(task.result?.text);
  } else {
    expect(screen.queryByTestId('result-output')).toBeNull();
  }
  await fireEvent.click(screen.getByRole('button', { name: 'Close details' }));
  await fireEvent.click(screen.getByRole('button', { name: 'All workflows' }));
  await screen.findByRole('button', { name: label });
  await fireEvent.click(discoveryButton(page.title));
  await screen.findByRole('heading', { name: page.title, level: 1 });
  expect(screen.queryByTestId('result-output')).toBeNull();
  expect(requests.mock.calls.every(([path, body]) => !body && !path.includes('cursor=more'))).toBe(true);
});

it.each(['resync_required', 'expired_cursor', 'invalid_input'])('resumes from fresh task detail after %s without losing a permitted draft', async kind => {
  const emit = observedStream();
  const task = privateResult();
  const first = { ...workflowFixture([task]), task_count: 2, next_task_cursor: 'second' };
  const old = delayedRead<WorkflowReadDto>();
  let permitted = true;
  const requests = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string) => {
    if (path === '/v1/session') return fixture.value as T;
    if (path === '/v1/workflows/workflow-a') return first as T;
    if (path === '/v1/workflows/workflow-a?cursor=second') return await old.promise as T;
    if (path.endsWith('/tasks/accepted-task')) return (permitted ? task : { ...task, result: null, result_restricted: true }) as T;
    return { items: [workflowSummary(first)], next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  await fireEvent.click(discoveryButton(first.title));
  await fireEvent.click(await screen.findByRole('button', { name: 'Accepted task · completed' }));
  await screen.findByText('Previous private result', { selector: '.result-preview' });
  await fireEvent.click(screen.getByRole('button', { name: 'New task' }));
  await fireEvent.input(screen.getByLabelText('What should this task do?'), { target: { value: 'Keep this proposal' } });
  await fireEvent.click(screen.getByRole('button', { name: 'Next task page' }));
  permitted = false;
  if (kind === 'resync_required') {
    await emit({ event: kind, data: '{}' });
    old.reject(new DaemonError('forbidden', 'Stale denial', 403));
  } else old.reject(new DaemonError(kind, 'Start from the first page', kind === 'invalid_input' ? 400 : 410));
  await waitFor(() => expect(requests.mock.calls.filter(([path]) => path.endsWith('/tasks/accepted-task'))).toHaveLength(2));
  expect(screen.getByLabelText('What should this task do?')).toHaveProperty('value', 'Keep this proposal');
  await fireEvent.click(screen.getByRole('button', { name: 'Accepted task · completed' }));
  expect(screen.getByText('This connection cannot read the retained result.')).toBeTruthy();
  expect(screen.queryByText(/Previous private result|Stale denial/)).toBeNull();
  expect(requests.mock.calls.filter(([path]) => path.includes('cursor=second'))).toHaveLength(1);
  expect(requests.mock.calls.filter(([path]) => path === '/v1/workflows/workflow-a')).toHaveLength(2);
});

// The session and workflow still look identical after losing only artifact access.
function privateResultReads() {
  const fresh = delayedRead<unknown>();
  const task = privateResult(), page = workflowFixture([task]);
  let restricted = false;
  const requests = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string) => {
    if (path === '/v1/session') return (restricted ? await fresh.promise : fixture.value) as T;
    if (path === '/v1/workflows/workflow-a') return page as T;
    if (path.endsWith('/tasks/accepted-task')) return (restricted ? { ...task, result: null, result_restricted: true } : task) as T;
    return { items: [workflowSummary(page)], next_cursor: null, truncated: false } as T;
  });
  const details = () => requests.mock.calls.filter(([path]) => path.endsWith('/tasks/accepted-task')).length;
  return { page, requests, details, restrict: () => { restricted = true; }, fresh };
}

it.each(['delayed', 'dropped', 'resynced'])('rechecks private answers on the first hint from a %s stream without a cursor', async kind => {
  const close = delayedRead<void>();
  const stream = idleStream().mockImplementationOnce(() => close.promise);
  const { page, requests, details, restrict, fresh } = privateResultReads();
  await connectApp();
  if (kind === 'resynced') {
    stream.mock.calls[0][1]({ event: 'workflow_changed', data: '{}', id: 'old-grant' });
    await settleReplies();
  }
  await fireEvent.click(discoveryButton(page.title));
  await fireEvent.click(await screen.findByRole('button', { name: 'Read result' }));
  await screen.findByText('Previous private result');
  vi.useFakeTimers();
  try {
    if (kind !== 'delayed') {
      close.resolve();
      await vi.advanceTimersByTimeAsync(1500);
      expect(stream.mock.calls).toHaveLength(2);
    }
    if (kind === 'resynced') {
      expect(stream.mock.calls[1][3]).toBe('old-grant');
      stream.mock.calls[1][1]({ event: 'resync_required', data: '{}', id: 'after-restart' });
      await vi.advanceTimersByTimeAsync(1500);
      expect(stream.mock.calls).toHaveLength(3);
      expect(details()).toBe(2);
    }
    const [, hint, signal, cursor] = stream.mock.calls.at(-1)!;
    expect(cursor).toBeUndefined();
    expect(screen.getByText('Previous private result')).toBeTruthy();
    const before = details();
    restrict();
    hint({ event: 'workflow_changed', data: '{}', id: 'new-grant' });
    await vi.advanceTimersByTimeAsync(0);
    expect(screen.queryByText('Previous private result')).toBeNull();
    expect(requests.mock.calls.at(-1)?.[0]).toBe('/v1/session');
    fresh.resolve(fixture.value);
    await vi.advanceTimersByTimeAsync(0);
    expect(screen.getByText('This connection cannot read the retained result.')).toBeTruthy();
    expect(signal.aborted).toBe(false);
    hint({ event: 'workflow_changed', data: '{}', id: 'new-grant' });
    await vi.advanceTimersByTimeAsync(0);
    expect(screen.queryByText('Previous private result')).toBeNull();
    expect(details()).toBe(before + 1);
    expect(requests.mock.calls.every(([, body]) => !body)).toBe(true);
  } finally { vi.useRealTimers(); }
});

it('drops earlier discovery and recent titles when the first hint overtakes a list refresh', async () => {
  const emit = observedStream(), old = delayedRead<unknown>(), fresh = delayedRead<unknown>();
  const privateWork = workflow('private', 'Private investigation'), shared = workflow('shared', 'Shared investigation');
  const original = { items: [privateWork, shared].map(workflowSummary), next_cursor: null, truncated: false };
  let pages = 0;
  vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string) => {
    if (path === '/v1/session') return fixture.value as T;
    if (++pages === 1) return original as T;
    return await (pages === 2 ? old : fresh).promise as T;
  });
  await connectApp();
  expect(recentButton(privateWork.title)).toBeTruthy();
  await fireEvent.click(screen.getByRole('button', { name: 'Refresh' }));
  await emit({ event: 'workflow_changed', data: '{}', id: 'narrower-grant' });
  old.resolve(original);
  await waitFor(() => expect(pages).toBe(3));
  expect(screen.queryAllByText(privateWork.title)).toHaveLength(0);
  fresh.resolve({ items: [workflowSummary(shared)], next_cursor: null, truncated: false });
  await screen.findByRole('heading', { name: shared.title });
  expect(recentButton(shared.title)).toBeTruthy();
  expect(screen.queryAllByText(privateWork.title)).toHaveLength(0);
});

it('ignores a late private result after the first hint and keeps the unsent task', async () => {
  const emit = observedStream(), task = privateResult(), page = workflowFixture([task]);
  const old = delayedRead<typeof task>();
  let reads = 0;
  const requests = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string) => {
    if (path === '/v1/session') return fixture.value as T;
    if (path === '/v1/workflows/workflow-a') return page as T;
    if (path.endsWith('/tasks/accepted-task')) return (++reads === 1 ? await old.promise : { ...task, result: null, result_restricted: true }) as T;
    return { items: [workflowSummary(page)], next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  await fireEvent.click(discoveryButton(page.title));
  await fireEvent.click(await screen.findByRole('button', { name: 'New task' }));
  await fireEvent.input(screen.getByLabelText('What should this task do?'), { target: { value: 'Keep my draft' } });
  const signal = requests.mock.calls.find(([path]) => path.endsWith('/tasks/accepted-task'))![2];
  await emit({ event: 'workflow_changed', data: '{}', id: 'new-grant' });
  old.resolve(task);
  await settleReplies();
  expect(signal?.aborted).toBe(true);
  expect(reads).toBe(2);
  expect(screen.getByLabelText('What should this task do?')).toHaveProperty('value', 'Keep my draft');
  await fireEvent.click(screen.getByRole('button', { name: 'Accepted task · completed' }));
  expect(screen.getByText('This connection cannot read the retained result.')).toBeTruthy();
  expect(screen.queryByText('Previous private result')).toBeNull();
});

it('keeps the active download on a matched cursor and drops private answers when the cursor is rejected', async () => {
  const firstStream = delayedRead<void>(), resumed = delayedRead<void>();
  const stream = idleStream().mockImplementationOnce(() => firstStream.promise)
    .mockImplementationOnce(() => resumed.promise)
    .mockRejectedValueOnce(new DaemonError('invalid_input', 'Invalid stream cursor', 400))
    .mockRejectedValueOnce(new DaemonError('invalid_input', 'Fresh stream refused', 400));
  const pending = delayedRead<Blob>();
  const download = vi.spyOn(DaemonClient.prototype, 'download').mockImplementation(() => pending.promise);
  const { page, requests, details, restrict, fresh } = privateResultReads();
  await connectApp();
  stream.mock.calls[0][1]({ event: 'workflow_changed', data: '{}', id: 'old-grant' });
  await settleReplies();
  await fireEvent.click(discoveryButton(page.title));
  await fireEvent.click(await screen.findByRole('button', { name: 'Read result' }));
  await screen.findByText('Previous private result');
  await fireEvent.click(screen.getByRole('button', { name: 'Download result' }));
  const signal = download.mock.calls[0][1];
  stream.mock.calls[0][1]({ event: 'workflow_changed', data: '{}', id: 'old-grant' });
  await settleReplies();
  vi.useFakeTimers();
  try {
    firstStream.resolve();
    await vi.advanceTimersByTimeAsync(1500);
    expect(stream.mock.calls.map(call => call[3])).toEqual([undefined, 'old-grant']);
    stream.mock.calls[1][1]({ event: 'workflow_changed', data: '{}', id: 'old-grant' });
    await vi.advanceTimersByTimeAsync(0);
    expect(signal.aborted).toBe(false);
    expect(screen.getByTestId('result-output').textContent).toBe('Previous private result');
    restrict();
    resumed.resolve();
    await vi.advanceTimersByTimeAsync(1500);
    expect(stream.mock.calls.map(call => call[3])).toEqual([undefined, 'old-grant', 'old-grant']);
    expect(signal.aborted).toBe(true);
    pending.resolve(new Blob());
    expect(screen.queryByText('Previous private result')).toBeNull();
    expect(requests.mock.calls.at(-1)?.[0]).toBe('/v1/session');
    fresh.resolve(fixture.value);
    await vi.advanceTimersByTimeAsync(1500);
    expect(stream.mock.calls.map(call => call[3])).toEqual([undefined, 'old-grant', 'old-grant', undefined]);
    expect(screen.getByText('This connection cannot read the retained result.')).toBeTruthy();
    expect(screen.getByRole('alert').textContent).toContain('Fresh stream refused');
    await vi.advanceTimersByTimeAsync(1500);
    expect(stream.mock.calls[4][3]).toBeUndefined();
    expect(details()).toBe(2);
    expect(requests.mock.calls.every(([, body]) => !body)).toBe(true);
  } finally { vi.useRealTimers(); }
});

it.each(['workflow_changed', 'resync_required'])('clears folder choices and ignores earlier project reads after %s without capability discovery', async event => {
  const stream = idleStream(), check = delayedRead<unknown>(), catalog = delayedRead<unknown>(), child = delayedRead<unknown>();
  const session = { ...fixture.value, can_inspect_projects: true, can_manage_projects: true, capabilities: [], authoring: [], filesystem_roots: [] };
  const prior = { name: 'Earlier directory', path: '/prior' }, fresh = { name: 'Shared directory', path: '/shared' };
  let restricted = false, hold = false;
  const requests = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string) => {
    if (path === '/v1/session') return (restricted ? await check.promise : session) as T;
    if (path.startsWith('/v1/project-directories?')) {
      if (path.includes('parent=')) return await child.promise as T;
      return { parent: null, items: [restricted ? fresh : prior], next_cursor: null } as T;
    }
    if (path.startsWith('/v1/projects?') && !restricted) {
      if (hold) return await catalog.promise as T;
      return { items: [{ id: 'hidden', name: 'Earlier project' }], next_cursor: null } as T;
    }
    return { items: [], next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  await fireEvent.click(screen.getByRole('button', { name: 'Projects' }));
  await fireEvent.input(await screen.findByLabelText('Project name'), { target: { value: 'Keep my draft' } });
  await fireEvent.click(screen.getByRole('button', { name: 'Browse permitted folders' }));
  await screen.findByText('/prior');
  await screen.findByText('Earlier project');
  hold = true;
  await fireEvent.click(screen.getByRole('button', { name: 'Refresh project choices' }));
  const oldCatalog = requests.mock.calls.at(-1)![2];
  await fireEvent.click(screen.getByRole('button', { name: /^Earlier directory/ }));
  const oldChild = requests.mock.calls.at(-1)![2];
  restricted = true;
  stream.mock.calls[0][1]({ event, data: '{}', id: 'new-grant' });
  await settleReplies();
  expect(screen.queryAllByText(/Earlier project|\/prior/)).toHaveLength(0);
  expect(oldCatalog?.aborted).toBe(true);
  expect(oldChild?.aborted).toBe(true);
  expect(requests.mock.calls.at(-1)![0]).toBe('/v1/session');
  check.resolve(session);
  await settleReplies();
  expect(screen.getByLabelText('Project name')).toHaveProperty('value', 'Keep my draft');
  await fireEvent.click(screen.getByRole('button', { name: 'Browse permitted folders' }));
  await screen.findByText('/shared');
  child.resolve({ parent: '/prior', items: [prior], next_cursor: null });
  catalog.resolve({ items: [{ id: 'hidden', name: 'Earlier project' }], next_cursor: null });
  await settleReplies();
  expect(screen.queryAllByText(/Earlier project|\/prior/)).toHaveLength(0);
  expect(screen.getByText('/shared')).toBeTruthy();
  expect(requests.mock.calls.filter(([path]) => path === '/v1/session')).toHaveLength(2);
  expect(requests.mock.calls.every(([, body]) => !body)).toBe(true);
});

it.each(['Next projects', 'Next folders'])('discards the previous stream and project observations when %s rejects its cursor', async next => {
  const stream = idleStream();
  let revised = false;
  const requests = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string) => {
    if (path === '/v1/session') return { ...fixture.value, can_inspect_projects: true, can_manage_projects: true } as T;
    if (path.includes('cursor=more')) {
      revised = true;
      throw new DaemonError('invalid_input', 'Previous project cursor', 400);
    }
    if (path.startsWith('/v1/project-directories?')) return { parent: null, items: [{ path: '/prior', name: 'Earlier directory' }], next_cursor: 'more' } as T;
    return { items: [], next_cursor: path.startsWith('/v1/projects?') && !revised ? 'more' : null, truncated: false } as T;
  });
  await connectApp();
  const [, event, signal] = stream.mock.calls[0];
  event({ event: 'workflow_changed', data: '{}', id: 'old-grant' });
  await settleReplies();
  await fireEvent.click(screen.getByRole('button', { name: 'Projects' }));
  await fireEvent.click(await screen.findByRole('button', { name: 'Browse permitted folders' }));
  await screen.findByText('/prior');
  event({ event: 'workflow_changed', data: '{}', id: 'old-grant' });
  await settleReplies();
  expect(screen.getByText('/prior')).toBeTruthy();
  vi.useFakeTimers();
  try {
    await fireEvent.click(screen.getByRole('button', { name: next }));
    await vi.advanceTimersByTimeAsync(0);
    expect(signal.aborted).toBe(true);
    event({ event: 'workflow_changed', data: '{}', id: 'obsolete' });
    await vi.advanceTimersByTimeAsync(1500);
    expect(stream.mock.calls.map(call => call[3])).toEqual([undefined, undefined]);
    expect(screen.queryByText('/prior')).toBeNull();
    expect(screen.queryByText('Previous project cursor')).toBeNull();
    expect(requests.mock.calls.filter(([path]) => path.includes('cursor=more'))).toHaveLength(1);
    expect(requests.mock.calls.filter(([path]) => path === '/v1/session')).toHaveLength(4);
    expect(requests.mock.calls.at(-1)?.[0]).toBe('/v1/project-environments');
  } finally { vi.useRealTimers(); }
});

it('surfaces a first-page error after a rejected cursor without retrying the bad query', async () => {
  idleStream();
  const requests = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string) => {
    if (path === '/v1/session') return fixture.value as T;
    if (requests.mock.calls.length === 2) return { items: [], next_cursor: 'more', truncated: true } as T;
    throw new DaemonError('invalid_input', path.includes('cursor=more') ? 'Previous cursor' : 'Invalid search', 400);
  });
  await connectApp();
  await fireEvent.click(await screen.findByRole('button', { name: 'Next page' }));
  await settleReplies();
  expect(screen.getByRole('alert').textContent).toContain('Invalid search');
  expect(requests.mock.calls.map(([path]) => path)).toEqual([
    '/v1/session', '/v1/workflows?limit=50&search=', '/v1/workflows?limit=50&search=&cursor=more',
    '/v1/session', '/v1/workflows?limit=50&search=',
  ]);
});

it('rechecks the actor before a manual retry if session recovery failed after a cursor rejection', async () => {
  idleStream();
  const task = acceptedTask();
  const page = { ...workflowFixture([task]), next_task_cursor: 'obsolete', task_count: 2 };
  let sessions = 0;
  const requests = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string) => {
    if (path === '/v1/session') {
      sessions++;
      if (sessions === 2) throw new DaemonError('unavailable', 'Session unavailable', 503);
      return { ...fixture.value, actor_id: sessions === 1 ? fixture.value.actor_id : 'different-actor' } as T;
    }
    if (path.endsWith('?cursor=obsolete')) throw new DaemonError('invalid_input', 'Obsolete cursor', 400);
    if (path === '/v1/workflows/workflow-a') return page as T;
    if (path.endsWith('/' + task.id)) return task as T;
    return { items: [workflowSummary(page)], next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  await fireEvent.click(discoveryButton(page.title));
  await fireEvent.click(await screen.findByRole('button', { name: 'Next task page' }));
  await screen.findByText('Session unavailable');
  expect(screen.queryByText(page.title)).toBeNull();
  await fireEvent.click(screen.getByRole('button', { name: 'Retry workflow' }));
  await settleReplies();
  expect(sessions).toBe(3);
  expect(screen.getByRole('alert').textContent).toContain('The signed-in actor changed');
  expect(screen.queryByRole('button', { name: 'Disconnect' })).toBeNull();
  expect(requests.mock.calls.filter(([path]) => path === '/v1/workflows/workflow-a')).toHaveLength(1);
});

it('immediately clears a revoked connection while a snapshot is outstanding and rejects its late reply', async () => {
  const emit = observedStream(), pending = delayedRead<unknown>();
  let delayed = false;
  const requests = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string) => {
    if (path === '/v1/session') return fixture.value as T;
    return (delayed ? await pending.promise : { items: [], next_cursor: null, truncated: false }) as T;
  });
  await connectApp();
  await openNewWorkflow('Restricted draft');
  delayed = true;
  const confirm = vi.spyOn(window, 'confirm').mockReturnValue(false);
  await emit({ event: 'workflow_changed', data: '{}' });
  const signal = requests.mock.calls.at(-1)?.[2];
  await emit({ event: 'forbidden', data: '{}' });
  expect(signal?.aborted).toBe(true);
  expect(screen.queryByLabelText('What should this task do?')).toBeNull();
  expect(confirm).not.toHaveBeenCalled();
  pending.resolve({ items: [workflow('hidden', 'Restricted workflow')], next_cursor: null, truncated: false });
  await settleReplies();
  expect(screen.getByRole('alert').textContent).toContain('Observation authority changed');
  expect(screen.queryByText(/Restricted/)).toBeNull();
  expect(screen.queryByRole('button', { name: 'Disconnect' })).toBeNull();
});

it.each(['selected', 'hidden', 'off page'])('rechecks a %s workflow draft without losing permitted work on the same connection', async state => {
  const emit = observedStream(), a = workflow('a', 'First workflow'), b = workflow('b', 'Other workflow');
  let allowed = true;
  vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string) => {
    if (path === '/v1/session') return fixture.value as T;
    if (path === '/v1/workflows/b') return b as T;
    if (path === '/v1/workflows/a') {
      if (!allowed) throw new DaemonError('forbidden', 'Access removed for this workflow.', 403);
      return a as T;
    }
    return { items: (allowed ? [a, b] : [b]).map(workflowSummary), next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  for (const entry of [b, a]) {
    await fireEvent.click(recentButton(entry.title));
    await fireEvent.click(await screen.findByRole('button', { name: 'New task' }));
    await fireEvent.input(screen.getByLabelText('What should this task do?'), { target: { value: 'Draft for ' + entry.title } });
  }
  if (state !== 'selected') await fireEvent.click(recentButton(b.title));
  allowed = false;
  await emit({ event: 'workflow_changed', data: '{}' });
  if (state !== 'selected') {
    await fireEvent.click(screen.getByText('Drafts (2/8)', { selector: 'summary' }));
    expect(screen.queryAllByText(/First workflow/)).toHaveLength(0);
    expect(screen.getByLabelText('What should this task do?')).toHaveProperty('value', 'Draft for Other workflow');
    allowed = state === 'off page';
    await fireEvent.click(screen.getByRole('button', { name: /Check workflow access/ }));
    if (allowed) {
      expect(await screen.findByLabelText('What should this task do?')).toHaveProperty('value', 'Draft for First workflow');
      expect(screen.getByText('Drafts (2/8)')).toBeTruthy();
      return;
    }
    await screen.findByRole('alert');
  }
  expect(screen.getByRole('alert').textContent).toContain('Access removed');
  expect(screen.queryByText(/First workflow/)).toBeNull();
  expect(screen.getByText('Drafts (1/8)')).toBeTruthy();
  await fireEvent.click(recentButton(b.title));
  expect(await screen.findByLabelText('What should this task do?')).toHaveProperty('value', 'Draft for Other workflow');
});

it('warns before losing a draft on disconnect, forget or unload and keeps it when canceled', async () => {
  idleStream();
  const confirm = vi.spyOn(window, 'confirm').mockReturnValue(false);
  vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string) =>
    (path === '/v1/session' ? fixture.value : { items: [], next_cursor: null, truncated: false }) as T);
  const mayUnload = () => window.dispatchEvent(new Event('beforeunload', { cancelable: true }));
  await connectApp();
  expect(mayUnload()).toBe(true);
  await openNewWorkflow('Keep my draft');
  await fireEvent.click(screen.getByRole('button', { name: 'All workflows' }));
  expect(mayUnload()).toBe(false);
  await fireEvent.click(screen.getByRole('button', { name: 'Disconnect' }));
  await savedConnections();
  await fireEvent.click(screen.getByRole('button', { name: /Forget .* connection/ }));
  expect(confirm).toHaveBeenCalledTimes(2);
  expect(confirm.mock.calls[0][0]).toContain('unsent drafts');
  expect(confirm.mock.calls[1][0]).toContain('Forget');
  expect(screen.queryByRole('button', { name: 'New workflow' })).toBeNull();
  expect(screen.getByRole('button', { name: 'Resume draft · Keep my draft' })).toBeTruthy();
  expect(screen.getByText(/Reloading or disconnecting clears this draft/)).toBeTruthy();
  await fireEvent.click(screen.getByRole('button', { name: 'Resume draft' }));
  expect(screen.getByLabelText('What should this task do?')).toHaveProperty('value', 'Keep my draft');
  await fireEvent.click(screen.getByRole('button', { name: 'Discard draft' }));
  expect(mayUnload()).toBe(true);
  await fireEvent.click(screen.getByRole('button', { name: 'Disconnect' }));
  expect(confirm).toHaveBeenCalledTimes(2);
});

it('keeps another daemon draft open when an earlier connection confirms a submission', async () => {
  vi.spyOn(DaemonClient.prototype, 'stream').mockImplementation(async (_path, _onEvent, signal) => {
    await new Promise<void>((resolve) => signal.addEventListener('abort', () => resolve(), { once: true }));
  });
  let accept!: (receipt: unknown) => void;
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async function <T>(this: DaemonClient, path: string, body?: unknown): Promise<T> {
    if (path === '/v1/session') return { ...fixture.value, daemon_id: this.endpoint.endsWith('10001') ? 'daemon-a' : 'daemon-b' } as T;
    if (path === '/v1/workflows' && body) return new Promise<T>((resolve) => { accept = resolve as (receipt: unknown) => void; });
    if (path === '/v1/workflows/workflow-a') return workflow('workflow-a', 'First task') as T;
    return { items: [], next_cursor: null, truncated: false } as T;
  });
  render(App);
  for (const [name, port] of [['a', '10001'], ['b', '10002']]) {
    await fireEvent.click(screen.getByRole('button', { name: 'Add daemon connection' }));
    await fireEvent.input(screen.getByLabelText('Daemon URL'), { target: { value: `http://127.0.0.1:${port}` } });
    await fireEvent.input(screen.getByLabelText('Bearer credential'), { target: { value: `private-${name}` } });
    await fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
    await screen.findByRole('heading', { name: 'Your workflows' });
    await openNewWorkflow(name === 'a' ? 'First task' : 'Second daemon draft');
    if (name === 'a') await submitCanvas();
  }
  accept({ request_id: 'first-request', workflow_id: 'workflow-a', generation: 1, aliases: {} });
  await waitFor(() => expect(request.mock.calls.filter(([path, body]) => path === '/v1/workflows' && body)).toHaveLength(1));
  expect((screen.getByLabelText('What should this task do?') as HTMLTextAreaElement).value).toBe('Second daemon draft');
});

it('replaces the draft history entry and restores a scrollable list even from an older draft entry', async () => {
  idleStream();
  const created = workflow('created', 'Created workflow');
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string, body?: unknown) => {
    if (path === '/v1/session') return fixture.value as T;
    if (path === '/v1/workflows' && body) return { request_id: 'accepted', workflow_id: created.id, generation: 1, aliases: {} } as T;
    if (path === '/v1/workflows/created') return created as T;
    return { items: [workflowSummary(created)], next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  await openNewWorkflow('New work');
  const unsaved = structuredClone(window.history.state);
  expect(screen.getByRole('button', { name: 'All workflows' }).classList.contains('active')).toBe(false);
  await fireEvent.click(screen.getByRole('button', { name: 'All workflows' }));
  await fireEvent.click(screen.getByRole('button', { name: 'Resume draft' }));
  const push = vi.spyOn(window.history, 'pushState');
  await submitCanvas();
  await screen.findByRole('heading', { name: created.title, level: 1 });
  const accepted = structuredClone(window.history.state);
  expect(accepted.milkdrift.workflow).toBe(created.id);
  expect(push).not.toHaveBeenCalled();
  window.dispatchEvent(new PopStateEvent('popstate', { state: unsaved }));
  await screen.findByRole('heading', { name: 'Your workflows' });
  expect(screen.getByRole('main').classList.contains('canvas-main')).toBe(false);
  expect(screen.getByRole('button', { name: 'All workflows' }).classList.contains('active')).toBe(true);
  await waitFor(() => expect(document.activeElement).toBe(discoveryButton(created.title)));
  window.dispatchEvent(new PopStateEvent('popstate', { state: accepted }));
  await screen.findByRole('heading', { name: created.title, level: 1 });
  expect(screen.getByRole('main').classList.contains('canvas-main')).toBe(true);
  expect(request.mock.calls.filter(([, body]) => body)).toHaveLength(1);
});

it('opens the accepted workflow from its receipt while discovery refresh remains pending', async () => {
  vi.spyOn(DaemonClient.prototype, 'stream').mockImplementation(async (_path, _onEvent, signal) => {
    await new Promise<void>((resolve) => signal.addEventListener('abort', () => resolve(), { once: true }));
  });
  let listReads = 0;
  let releaseList!: (value: unknown) => void;
  const delayedList = new Promise((resolve) => { releaseList = resolve; });
  const emptyPage = { items: [], next_cursor: null, truncated: false };
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string, body?: unknown): Promise<T> => {
    if (path === '/v1/session') return fixture.value as T;
    if (path === '/v1/workflows' && body) return { request_id: 'accepted-request', workflow_id: 'accepted-workflow', generation: 1, aliases: {} } as T;
    if (path === '/v1/workflows/accepted-workflow') return workflow('accepted-workflow', 'Accepted model work') as T;
    if (path.startsWith('/v1/workflows?')) return (listReads++ === 0 ? emptyPage : await delayedList) as T;
    throw new Error(`Unexpected request ${path}`);
  });
  render(App);
  await fireEvent.click(screen.getByRole('button', { name: 'Add daemon connection' }));
  await fireEvent.input(screen.getByLabelText('Daemon URL'), { target: { value: 'http://127.0.0.1:10001' } });
  await fireEvent.input(screen.getByLabelText('Bearer credential'), { target: { value: 'private-test-credential' } });
  await fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
  await screen.findByRole('heading', { name: 'Your workflows' });
  await openNewWorkflow('Accepted model work');
  await submitCanvas();
  try {
    await screen.findByRole('heading', { name: 'Accepted model work', level: 1 });
    await waitFor(() => expect(listReads).toBeGreaterThanOrEqual(2));
    expect(screen.queryByRole('complementary', { name: 'Selected item' })).toBeNull();
    expect(request.mock.calls.filter(([path, body]) => path === '/v1/workflows' && body)).toHaveLength(1);
  } finally { releaseList(emptyPage); }
});

async function authenticate(endpoint = 'http://127.0.0.1:10001') {
  await fireEvent.input(screen.getByLabelText('Daemon URL'), { target: { value: endpoint } });
  await fireEvent.input(screen.getByLabelText('Bearer credential'), { target: { value: 'private-test-credential' } });
  await fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
}

function idleStream() {
  return vi.spyOn(DaemonClient.prototype, 'stream').mockImplementation(async (_path, _onEvent, signal) => {
    await new Promise<void>((resolve) => signal.addEventListener('abort', () => resolve(), { once: true }));
  });
}

function observedStream() {
  const stream = idleStream();
  return (event: StreamEvent) => {
    stream.mock.calls[0][1](event);
    return settleReplies();
  };
}

function workflow(id: string, title = id): WorkflowReadDto {
  const { tasks, model_batches, active_execution_ms } = fixture.value.limits;
  return {
    ...workflowFixture(), id, title, generation: 1, updated_at: 1,
    account: { revision: 1, tasks, model_batches, active_execution_ms }, limits: fixture.value.limits,
  };
}

function workflowSummary(snapshot: WorkflowReadDto): WorkflowSummaryDto {
  const { id, project_id, title, description, generation, state, created_at, updated_at, task_count, expired_tasks } = snapshot;
  return { id, project_id, title, description, generation, state, created_at, updated_at, task_count, expired_tasks };
}

async function connectApp() {
  render(App);
  await fireEvent.click(screen.getByRole('button', { name: 'Connect a daemon' }));
  await authenticate();
  await screen.findByRole('heading', { name: 'Your workflows' });
}

async function openNewWorkflow(instructions: string) {
  await fireEvent.click(screen.getByRole('button', { name: /^(\+ )?New workflow$/ }));
  await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText('What should this task do?')));
  await fireEvent.input(screen.getByLabelText('What should this task do?'), { target: { value: instructions } });
}

async function submitCanvas() {
  await fireEvent.submit(screen.getByLabelText('What should this task do?').closest('form')!);
}

function discoveryButton(title: string): HTMLButtonElement {
  return screen.getByRole('heading', { name: title, level: 3 }).closest('button')!;
}

function recentButton(title: string) {
  return within(screen.getByRole('navigation', { name: 'Recent workflows' })).getByRole('button', { name: title });
}

async function savedConnections() {
  const summary = screen.getByText('Saved connections', { selector: 'summary' });
  if (!summary.closest('details')!.open) await fireEvent.click(summary);
}

async function settleReplies() {
  // Flush the entire async request/callback chain before asserting that a late reply changed nothing.
  await new Promise<void>((resolve) => window.setTimeout(resolve, 0));
}

it('offers a saved address on the landing page and reuses the idle pin when retyped', async () => {
  const profile = { id: 'known', cachedName: 'Lab', endpoint: 'http://127.0.0.1:10001', daemonId: fixture.value.daemon_id };
  window.localStorage.setItem('milkdrift.connections.v1', JSON.stringify([profile]));
  idleStream();
  vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string) =>
    (path === '/v1/session' ? fixture.value : { items: [], next_cursor: null, truncated: false }) as T);
  render(App);
  await fireEvent.change(screen.getByLabelText('Return to a saved daemon'), { target: { value: 'known' } });
  expect(screen.getByLabelText('Daemon URL')).toHaveProperty('readOnly', true);
  await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
  await fireEvent.click(screen.getByRole('button', { name: 'Connect a daemon' }));
  await authenticate(profile.endpoint + '/');
  await screen.findByRole('heading', { name: 'Your workflows' });
  expect(JSON.parse(window.localStorage.getItem('milkdrift.connections.v1')!))
    .toEqual([{ ...profile, cachedName: fixture.value.daemon_name }]);
});

it('adopts a legacy pinned profile, learns the daemon name, and reports a separate cache-write failure', async () => {
  window.localStorage.setItem('milkdrift.connections.v1', JSON.stringify([{ id: 'old-selection', label: 'Old nickname', endpoint: 'http://127.0.0.1:10001', daemonId: fixture.value.daemon_id }]));
  idleStream();
  vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => { throw new Error('Storage unavailable'); });
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string): Promise<T> =>
    (path === '/v1/session' ? { ...fixture.value, daemon_name: 'Shared studio', daemon_name_generation: 5 } : { items: [], next_cursor: null, truncated: false }) as T);
  const bind = vi.spyOn(DaemonClient.prototype, 'bindIdentity');
  render(App);
  await savedConnections();
  expect(screen.getByRole('button', { name: /^Old nickname/ }).textContent).toContain('Cached name');
  await fireEvent.click(screen.getByRole('button', { name: /^Old nickname/ }));
  await authenticate();
  await screen.findByRole('heading', { name: 'Your workflows' });
  expect(screen.getByRole('button', { name: /^Shared studio/ })).toBeTruthy();
  expect(screen.queryByRole('button', { name: /^Old nickname/ })).toBeNull();
  expect(screen.getByRole('alert').textContent).toContain('could not save the connection cache');
  expect(bind).toHaveBeenCalledWith(fixture.value.daemon_id);
  expect(request.mock.calls.every(([, body]) => body === undefined)).toBe(true);
});

it('refuses a changed installation without discovery or overwriting the saved pin', async () => {
  const profile = { id: 'old-selection', label: 'Old nickname', endpoint: 'http://127.0.0.1:10001', daemonId: 'old-pin' };
  window.localStorage.setItem('milkdrift.connections.v1', JSON.stringify([profile]));
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockResolvedValue(fixture.value);
  render(App);
  await savedConnections();
  await fireEvent.click(screen.getByRole('button', { name: /^Old nickname/ }));
  await authenticate();
  expect(screen.getByRole('alert').textContent).toContain('different daemon');
  expect(screen.getByRole('alert').textContent).toContain('Forget this saved connection');
  expect(request).toHaveBeenCalledTimes(1);
  expect(screen.queryByRole('heading', { name: 'Your workflows' })).toBeNull();
  expect(JSON.parse(window.localStorage.getItem('milkdrift.connections.v1')!)).toEqual([profile]);
  await fireEvent.click(screen.getByRole('button', { name: 'Forget Old nickname connection' }));
  expect(window.localStorage.getItem('milkdrift.connections.v1')).toBe('[]');
});

it('discards an interrupted bootstrap even if its transport resolves after cancellation', async () => {
  let resolve!: (session: unknown) => void;
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(() => new Promise((done) => { resolve = done; }));
  render(App);
  await fireEvent.click(screen.getByRole('button', { name: 'Connect a daemon' }));
  await authenticate();
  await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
  resolve(fixture.value);
  await Promise.resolve();
  expect(request).toHaveBeenCalledTimes(1);
  expect(screen.queryByRole('heading', { name: 'Your workflows' })).toBeNull();
  expect(window.localStorage.length).toBe(0);
});

it('refreshes the shared name when workflow discovery is forbidden, then ignores a late name after disconnect', async () => {
  const emit = observedStream();
  let name = 'Studio A';
  let resolve!: (session: unknown) => void;
  let delay = false;
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string): Promise<T> => {
    if (path === '/v1/session') return (delay ? await new Promise<unknown>((done) => { resolve = done; }) : { ...fixture.value, daemon_name: name, daemon_name_generation: name === 'Studio A' ? 1 : 2 }) as T;
    throw new DaemonError('forbidden', 'Workflow discovery is not permitted.', 403);
  });
  render(App);
  await fireEvent.click(screen.getByRole('button', { name: 'Connect a daemon' }));
  await authenticate();
  await screen.findByRole('heading', { name: 'Your workflows' });
  await savedConnections();
  expect(screen.getByRole('button', { name: /^Studio A/ })).toBeTruthy();
  name = 'Shared new name';
  await emit({ event: 'workflow_changed', data: '{}' });
  await waitFor(() => expect(screen.getByRole('button', { name: /^Shared new name/ })).toBeTruthy());
  delay = true;
  const observed = emit({ event: 'workflow_changed', data: '{}' });
  await waitFor(() => expect(request.mock.calls.filter(([path]) => path === '/v1/session')).toHaveLength(3));
  await fireEvent.click(screen.getByRole('button', { name: 'Disconnect' }));
  resolve({ ...fixture.value, daemon_name: 'Stale late name', daemon_name_generation: 3 });
  await observed;
  expect(screen.queryByRole('button', { name: /^Stale late name/ })).toBeNull();
  expect(screen.getByRole('button', { name: /^Shared new name/ }).textContent).toContain('Cached name');
  expect(window.localStorage.getItem('milkdrift.connections.v1')).not.toContain('Stale late name');
});

it('keeps a loaded empty discovery result and refreshes the name while live reads are pending', async () => {
  const emit = observedStream();
  let name = 'Original';
  let finish!: (value: unknown) => void;
  let holdDiscovery = false;
  const emptyPage = { items: [], next_cursor: null, truncated: false };
  vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string): Promise<T> => {
    if (path === '/v1/session') return { ...fixture.value, daemon_name: name, daemon_name_generation: name === 'Original' ? 1 : 2 } as T;
    return (holdDiscovery && path.startsWith('/v1/workflows?limit=50') ? await new Promise<unknown>((resolve) => { finish = resolve; }) : emptyPage) as T;
  });
  render(App);
  await fireEvent.click(screen.getByRole('button', { name: 'Connect a daemon' }));
  await authenticate();
  await screen.findByRole('heading', { name: 'Your first workflow starts with a task' });
  await fireEvent.input(screen.getByRole('searchbox'), { target: { value: 'absent work' } });
  await fireEvent.submit(screen.getByRole('searchbox').closest('form')!);
  await screen.findByRole('heading', { name: 'No matching workflows' });
  await savedConnections();
  name = 'Shared while discovery waits';
  holdDiscovery = true;
  const observation = emit({ event: 'workflow_changed', data: '{}' });
  await screen.findByRole('button', { name: /^Shared while discovery waits/ });
  expect(screen.getByRole('heading', { name: 'No matching workflows' })).toBeTruthy();
  expect(screen.queryByText('Loading workflows…')).toBeNull();
  finish(emptyPage);
  await observation;
  await fireEvent.input(screen.getByRole('searchbox'), { target: { value: 'different search' } });
  await fireEvent.submit(screen.getByRole('searchbox').closest('form')!);
  expect(within(screen.getByRole('main')).getByText('Checking up to 8 pages for a match…')).toBeTruthy();
  expect(screen.queryByRole('heading', { name: 'No matching workflows' })).toBeNull();
  holdDiscovery = false;
  finish(emptyPage);
  await screen.findByRole('heading', { name: 'No matching workflows' });
  emptyPage.truncated = true;
  await emit({ event: 'workflow_changed', data: '{}' });
  await screen.findByText(/The search stopped early/);
  expect(screen.queryByRole('heading', { name: 'No matching workflows' })).toBeNull();
  expect(screen.queryByRole('button', { name: 'Next page' })).toBeNull();
});

const capacity: HostCapacityDto = {
  generation: 7, can_increase: false, can_manage_retention: false, retention_seconds: null,
  maximums: { history_bytes: 17179869184, receipt_bytes: 2147483648, receipt_entries: 1000000 },
  active: { rows: 35, edges: 65, checks: 102, reservations: 33, bytes: 5368709123 },
  active_limits: { rows: 200, edges: 400, checks: 500, reservations: 32, bytes: 1099511627776 },
  history_bytes: { charged: 9304567, protected: 8736543, limit: 9340102 },
  receipt_bytes: { charged: 123000, protected: 62000, limit: 123000 },
  receipt_entries: { charged: 71, protected: 25, limit: 500 },
  exhausted: ['reservations', 'receipt_bytes'],
};

it.each(['new totals', 'access removed', 'read failed'])('reports the current session when a stream hint overtakes a manual capacity read with %s', async outcome => {
  const emit = observedStream();
  const manual = delayedRead<unknown>();
  const next = delayedRead<unknown>();
  const observed = { ...fixture.value, host_capacity: capacity };
  let reads = 0;
  vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string): Promise<T> => {
    if (path !== '/v1/session') return { items: [], next_cursor: null, truncated: false } as T;
    if (++reads === 1) return observed as T;
    return await (reads === 2 ? manual : next).promise as T;
  });
  await connectApp();
  await fireEvent.click(screen.getByRole('button', { name: 'Daemon settings' }));
  const summary = screen.getByText('Daemon capacity', { exact: false, selector: 'summary' });
  await fireEvent.click(summary);
  const details = summary.closest('details')!;
  await fireEvent.click(within(details).getByRole('button', { name: 'Refresh capacity' }));
  await emit({ event: 'workflow_changed', data: '{}' });
  expect(reads).toBe(3);
  manual.resolve(observed);
  await settleReplies();
  expect(screen.queryByText('Capacity refreshed.')).toBeNull();
  if (outcome === 'read failed') next.reject(new Error('Cannot read this session.'));
  else if (outcome === 'access removed') next.resolve(fixture.value);
  else next.resolve({ ...observed, host_capacity: { ...capacity, active: { ...capacity.active, rows: 7 } } });
  await settleReplies();
  if (outcome === 'new totals') {
    expect(details.textContent).toContain('7 of 200');
    expect(within(details).getByText('Capacity refreshed.')).toBeTruthy();
  } else {
    expect(screen.queryByText('Capacity refreshed.')).toBeNull();
    if (outcome === 'access removed') expect(details.isConnected).toBe(false);
  }
});

it('refreshes independent daemon totals and removes them when the next authorized session omits them', async () => {
  idleStream();
  const observed = { ...fixture.value, host_capacity: capacity, can_rename_daemon: false };
  let reads = 0;
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string): Promise<T> => {
    if (path !== '/v1/session') return { items: [], next_cursor: null, truncated: false } as T;
    if (++reads === 1) return observed as T;
    if (reads === 2) return { ...observed, host_capacity: { ...capacity, active: { ...capacity.active, reservations: 30 }, exhausted: ['receipt_bytes'] } } as T;
    return { ...fixture.value, can_rename_daemon: false } as T;
  });
  await connectApp();
  await fireEvent.click(screen.getByRole('button', { name: 'Daemon settings' }));
  const summary = screen.getByText('Daemon capacity', { exact: false, selector: 'summary' });
  expect(summary.textContent).toBe('Daemon capacity · Limits reached');
  const details = summary.closest('details')!;
  expect(details.open).toBe(false);
  await fireEvent.click(summary);
  const view = within(details);
  const fact = (label: string) => view.getByText(label, { selector: 'dt' }).nextElementSibling!;
  expect(details.textContent).toContain('last session refresh');
  for (const [label, used, limit] of [
    ['Active rows', 35, 200], ['Dependency and correction links', 65, 400], ['Checks', 102, 500],
    ['Execution reservations', 33, 32], ['Active bytes', 5368709123, 1099511627776],
    ['History bytes', 9304567, 9340102], ['Receipt bytes', 123000, 123000], ['Receipt entries', 71, 500],
  ] as const) expect(fact(label).textContent).toContain(used.toLocaleString() + ' of ' + limit.toLocaleString());
  expect(fact('History bytes').textContent).toContain((8736543).toLocaleString() + ' protected');
  expect(fact('Receipt bytes').textContent).toContain((62000).toLocaleString() + ' protected');
  expect(fact('Receipt entries').textContent).toContain('25 protected');
  expect(fact('Execution reservations').textContent).toContain('Limit reached');
  expect(fact('Receipt bytes').textContent).toContain('Limit reached');
  expect(screen.queryByRole('button', { name: 'Save daemon name' })).toBeNull();
  expect(screen.queryByRole('button', { name: 'Increase storage' })).toBeNull();
  expect(screen.queryByRole('heading', { name: 'Workflow retention' })).toBeNull();
  await fireEvent.click(view.getByRole('button', { name: 'Refresh capacity' }));
  await view.findByText('Capacity refreshed.');
  expect(details.open).toBe(true);
  expect(fact('Execution reservations').textContent?.trim()).toBe('30 of 32');
  expect(fact('Receipt bytes').textContent).toContain('Limit reached');
  await fireEvent.click(view.getByRole('button', { name: 'Refresh capacity' }));
  await waitFor(() => expect(details.isConnected).toBe(false));
  expect(screen.queryByText('Daemon capacity', { exact: false })).toBeNull();
  expect(screen.getByLabelText('Daemon name')).toBeTruthy();
  expect(request.mock.calls.filter(([path]) => path === '/v1/session')).toHaveLength(3);
  expect(request.mock.calls.every(([, body]) => body === undefined)).toBe(true);
  expect(window.localStorage.getItem('milkdrift.connections.v1')).not.toContain('host_capacity');
});

const storagePath = '/v1/daemon/workflow-capacity';
const manager: TaskSessionDto = {
  ...sessionFixture.value, actor_id: 'storage-manager', authoring: [], capabilities: [],
  can_inspect_workflows: false, can_create: false, can_rename_daemon: false,
  host_capacity: { ...capacity, can_increase: true },
};

async function connectManager(initial = manager) {
  const emit = observedStream();
  const observed = { session: initial };
  const operation = vi.fn<(path: string, body?: unknown) => Promise<StorageIncreaseReceipt | RetentionPreviewDto | RetentionReceipt>>();
  const requests = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string, body?: unknown) => {
    if (path === '/v1/session') return observed.session as T;
    return await operation(path, body) as T;
  });
  render(App);
  await fireEvent.click(screen.getByRole('button', { name: 'Connect a daemon' }));
  await authenticate();
  await screen.findByRole('heading', { name: 'Daemon settings' });
  const update = () => emit({ event: 'workflow_changed', data: '{}' });
  return { observed, operation, requests, update };
}

function storageReceipt(request: IncreaseStorageRequest): StorageIncreaseReceipt {
  return {
    actor: manager.actor_id, request_id: request.request_id, daemon_id: manager.daemon_id, reason: request.reason,
    previous: { history_bytes: 9340102, receipt_bytes: 123000, receipt_entries: 500 },
    delta: { history_bytes: 16, receipt_bytes: 65536, receipt_entries: 3 },
    limits: { history_bytes: 9340118, receipt_bytes: 188536, receipt_entries: 503 },
    generation: 8,
  };
}

const storageReason = '  Allow more reports.  ';
const storageButton = (name: string) => screen.getByRole('button', { name });
async function setAmount(label: string, value: string) {
  await fireEvent.input(screen.getByLabelText(label), { target: { value } });
}

async function reviewStorage() {
  await fireEvent.click(storageButton('Increase storage'));
  await setAmount('Additional history bytes', '16');
  await setAmount('Additional receipt bytes', '65536');
  await setAmount('Additional receipt slots', '3');
  await setAmount('Reason for increase', storageReason);
  await fireEvent.click(storageButton('Review increase'));
  expect(document.activeElement).toBe(screen.getByRole('heading', { name: 'Review increase' }));
}

it('ignores remembered workflow locations and discovery on invalidation or reconnect without inspection access', async () => {
  const { requests, observed, update } = await connectManager();
  const location = { ...window.history.state.milkdrift, workflow: 'earlier-selection', view: 'work' };
  window.dispatchEvent(new PopStateEvent('popstate', { state: { milkdrift: location } }));
  observed.session = { ...manager, daemon_name: 'Current shared name', daemon_name_generation: 2 };
  await update();
  expect(screen.getByRole('main').textContent).toContain('Current shared name');
  await fireEvent.click(storageButton('Disconnect'));
  window.history.replaceState({ milkdrift: location }, '');
  await fireEvent.change(screen.getByLabelText('Daemon'), { target: { value: location.connection } });
  await authenticate();
  await screen.findByRole('heading', { name: 'Daemon settings' });
  expect(storageButton('Increase storage')).toBeTruthy();
  expect(screen.queryByRole('heading', { name: 'Workflow retention' })).toBeNull();
  for (const name of ['New workflow', 'All workflows', 'Back to work', 'Models & agents', 'Save daemon name']) {
    expect(screen.queryByRole('button', { name })).toBeNull();
  }
  expect(screen.queryByRole('navigation', { name: 'Recent workflows' })).toBeNull();
  expect(requests.mock.calls.map(([path]) => path)).toEqual(['/v1/session', '/v1/session', '/v1/session']);
});

it('drops drafts and search when inspection is revoked before the next invalidation read', async () => {
  const stream = idleStream();
  let allowed = true;
  const requests = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string) => {
    if (path === '/v1/session') return { ...fixture.value, can_inspect_workflows: allowed } as T;
    return { items: [], next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  await fireEvent.input(screen.getByRole('searchbox'), { target: { value: 'Former search' } });
  await openNewWorkflow('Private draft');
  allowed = false;
  requests.mockClear();
  stream.mock.calls[0][1]({ event: 'workflow_changed', data: '{}' });
  await screen.findByRole('heading', { name: 'Daemon settings' });
  expect(requests.mock.calls.map(([path]) => path)).toEqual(['/v1/session']);
  expect(screen.queryByText(/Drafts \(/)).toBeNull();
  expect(screen.queryByLabelText('What should this task do?')).toBeNull();
  expect(screen.queryByRole('button', { name: 'New workflow' })).toBeNull();
  allowed = true;
  stream.mock.calls[0][1]({ event: 'workflow_changed', data: '{}' });
  await fireEvent.click(await screen.findByRole('button', { name: 'Back to work' }));
  expect(screen.getByRole('searchbox')).toHaveProperty('value', '');
  await fireEvent.click(screen.getByRole('button', { name: 'New workflow' }));
  expect(await screen.findByLabelText('What should this task do?')).toHaveProperty('value', '');
});

it('requires a whole finite addition within the advertised maximum and an unmodified nonblank reason', async () => {
  const { operation } = await connectManager();
  await fireEvent.click(storageButton('Increase storage'));
  const review = storageButton('Review increase');
  await setAmount('Reason for increase', storageReason);
  expect(review).toHaveProperty('disabled', true);
  const available = capacity.maximums.history_bytes - capacity.history_bytes.limit;
  for (const input of ['', '-1', '1.00000000000000001', '1e3', '00000000000000001', String(available + 1)]) {
    await setAmount('Additional history bytes', input);
    expect(review).toHaveProperty('disabled', true);
  }
  await setAmount('Additional history bytes', String(available));
  await setAmount('Reason for increase', '   ');
  expect(review).toHaveProperty('disabled', true);
  await setAmount('Reason for increase', 'é'.repeat(257));
  expect(review).toHaveProperty('disabled', true);
  expect(screen.getByRole('alert').textContent).toContain('512 UTF-8 bytes');
  await setAmount('Reason for increase', 'é'.repeat(256));
  await fireEvent.click(review);
  expect(screen.getByText(new RegExp('= ' + capacity.maximums.history_bytes.toLocaleString()))).toBeTruthy();
  expect(operation).not.toHaveBeenCalled();
});

it('keeps the original approval through navigation, an absent lookup, queue overload and a later generation', async () => {
  const { operation, observed, update } = await connectManager();
  operation.mockRejectedValueOnce(new Error('Lost approval'))
    .mockRejectedValueOnce(new DaemonError('not_found', 'No receipt yet', 404))
    .mockRejectedValueOnce(new DaemonError('overload', 'Queue full', 429));
  await reviewStorage();
  expect(operation).not.toHaveBeenCalled();
  await fireEvent.click(storageButton('Approve increase'));
  await screen.findByText('Lost approval');
  const original = operation.mock.calls[0][1] as IncreaseStorageRequest;
  expect(original).toEqual({
    daemon_id: manager.daemon_id, request_id: expect.any(String), expected_generation: 7, reason: storageReason,
    delta: { history_bytes: 16, receipt_bytes: 65536, receipt_entries: 3 },
  });
  await fireEvent.click(storageButton('Add daemon connection'));
  await fireEvent.click(storageButton('Cancel'));
  observed.session = { ...manager, host_capacity: { ...capacity, can_increase: true, generation: 9, receipt_entries: { ...capacity.receipt_entries, limit: 600 } } };
  await update();
  await fireEvent.click(storageButton('Find storage receipt'));
  await screen.findByText('No receipt yet');
  expect(operation.mock.calls[1]).toEqual([storagePath + '/requests/' + original.request_id, undefined]);
  await fireEvent.click(storageButton('Replay exact increase'));
  await screen.findByText('Queue full');
  operation.mockResolvedValueOnce(storageReceipt(original));
  await fireEvent.click(storageButton('Replay exact increase'));
  await screen.findByText(/Storage increased by storage-manager · generation 8/);
  expect(operation.mock.calls.slice(2)).toEqual([[storagePath, original], [storagePath, original]]);
  expect(screen.getByText('500 + 3 = 503')).toBeTruthy();
  expect(screen.getByText(/71 of 600/)).toBeTruthy();
  expect(window.localStorage.getItem('milkdrift.connections.v1')).not.toContain('Allow more reports');
});

it('requires a new review after a stale generation or successor refusal without losing entered amounts', async () => {
  const { operation, observed } = await connectManager();
  await reviewStorage();
  observed.session = { ...manager, host_capacity: { ...capacity, can_increase: true, generation: 8 } };
  await fireEvent.click(storageButton('Approve increase'));
  await screen.findByText(/Storage limits changed/);
  expect(operation).not.toHaveBeenCalled();
  expect(storageButton('Approve increase')).toHaveProperty('disabled', true);
  await fireEvent.click(storageButton('Edit increase'));
  expect(screen.getByLabelText('Reason for increase')).toHaveProperty('value', storageReason);
  operation.mockRejectedValueOnce(new DaemonError('overload', 'Leave room for another approval.', 429, undefined, 'workflow.storage.successor'))
    .mockRejectedValueOnce(new DaemonError('conflict', 'Another manager increased storage.', 409));
  for (const error of ['Leave room for another approval.', 'Another manager increased storage.']) {
    await fireEvent.click(storageButton('Review increase'));
    await fireEvent.click(storageButton('Approve increase'));
    await screen.findByText(error);
    expect(screen.getByLabelText('Additional receipt slots')).toHaveProperty('value', '3');
  }
  const first = operation.mock.calls[0][1] as IncreaseStorageRequest;
  expect(first.expected_generation).toBe(8);
  expect((operation.mock.calls[1][1] as IncreaseStorageRequest).request_id).not.toBe(first.request_id);
});

it('keeps a mismatched receipt unconfirmed and drops the private request when storage authority disappears', async () => {
  const { operation, observed, update } = await connectManager();
  operation.mockImplementationOnce(async (_path, request) => ({ ...storageReceipt(request as IncreaseStorageRequest), actor: 'someone-else' }));
  await reviewStorage();
  await fireEvent.click(storageButton('Approve increase'));
  await screen.findByText(/The receipt does not match/);
  expect(storageButton('Find storage receipt')).toBeTruthy();
  observed.session = { ...manager, host_capacity: capacity };
  await update();
  expect(screen.queryByRole('button', { name: 'Increase storage' })).toBeNull();
  observed.session = manager;
  await update();
  expect(screen.queryByText(/Allow more reports/)).toBeNull();
  expect(screen.queryByRole('button', { name: 'Find storage receipt' })).toBeNull();
  expect(storageButton('Increase storage')).toBeTruthy();
  expect(operation).toHaveBeenCalledTimes(1);
});

it('never replays a pending approval as a different actor on the same daemon', async () => {
  const { operation, observed } = await connectManager();
  operation.mockRejectedValueOnce(new Error('Lost approval'));
  await reviewStorage();
  await fireEvent.click(storageButton('Approve increase'));
  await screen.findByText('Lost approval');
  observed.session = { ...manager, actor_id: 'other-manager' };
  await fireEvent.click(storageButton('Replay exact increase'));
  await screen.findByText(/The signed-in actor changed/);
  expect(screen.queryByText(/Allow more reports/)).toBeNull();
  expect(operation).toHaveBeenCalledTimes(1);
});

const retentionPath = '/v1/daemon/workflow-retention';
const retentionManager = (seconds: number | null): TaskSessionDto => ({
  ...manager, actor_id: 'retention-manager',
  host_capacity: { ...capacity, can_manage_retention: true, retention_seconds: seconds },
});
const preview: RetentionPreviewDto = {
  daemon_id: manager.daemon_id, generation: 3, current_seconds: null, period_seconds: 86400,
  observed_at: 1700000000000, cutoff: 1699913600000, eligible_tasks: 8, eligible_bytes: 420,
  protected_tasks: 7, protected_bytes: 325, more: true, preview: 'private-preview',
};
const retentionReason = '  Keep one day.  ';

function retentionReceipt(request: SetRetentionRequest): RetentionReceipt {
  return {
    actor: 'retention-manager', request_id: request.request_id, daemon_id: manager.daemon_id, reason: retentionReason,
    previous_seconds: null, period_seconds: 86400, generation: 4,
  };
}

async function reviewRetention() {
  const context = await connectManager(retentionManager(null));
  context.operation.mockResolvedValueOnce(preview);
  await fireEvent.click(screen.getByLabelText('Expire settled task details'));
  await setAmount('Keep for', '1');
  await fireEvent.click(storageButton('Preview retention'));
  await screen.findByRole('heading', { name: 'Retention preview' });
  await setAmount('Reason for change', retentionReason);
  return context;
}

it('previews expiry on a previously disabled daemon and requires a separate approval with a bounded reason', async () => {
  const { operation } = await reviewRetention();
  expect(screen.queryByRole('button', { name: 'Increase storage' })).toBeNull();
  expect(screen.queryByRole('button', { name: 'All workflows' })).toBeNull();
  expect(operation.mock.calls).toEqual([[retentionPath + '/preview', { daemon_id: manager.daemon_id, period_seconds: 86400 }]]);
  expect(document.activeElement).toBe(screen.getByRole('heading', { name: 'Retention preview' }));
  expect(screen.getByText('Eligible tasks').nextElementSibling?.textContent).toBe('8 · 420 bytes');
  expect(screen.getByText('Protected tasks').nextElementSibling?.textContent).toBe('7 · 325 bytes');
  expect(screen.getByText(/Partial preview/)).toBeTruthy();
  expect(screen.getByText(/Receipts can keep submitted text/)).toBeTruthy();
  expect(screen.queryByText(preview.preview)).toBeNull();
  const approve = storageButton('Approve retention change');
  for (const reason of ['', '   ', 'é'.repeat(257)]) {
    await setAmount('Reason for change', reason);
    expect(approve).toHaveProperty('disabled', true);
  }
  await setAmount('Reason for change', 'é'.repeat(256));
  expect(approve).toHaveProperty('disabled', false);
  await fireEvent.click(storageButton('Edit retention'));
  expect(screen.getByLabelText('Keep for')).toHaveProperty('value', '1');
  expect(screen.queryByRole('button', { name: 'Approve retention change' })).toBeNull();
  expect(operation).toHaveBeenCalledTimes(1);
});

it('distinguishes an invalid period from explicitly disabling collection, and refuses an unrelated preview', async () => {
  const { operation, observed } = await connectManager(retentionManager(2592000));
  const keep = screen.getByLabelText('Keep for');
  expect(keep).toHaveProperty('value', '30');
  const button = storageButton('Preview retention');
  for (const input of ['', '-1', '0', '1.00000000000000001', '1e3', '3651']) {
    await setAmount('Keep for', input);
    expect(button).toHaveProperty('disabled', true);
  }
  await fireEvent.change(screen.getByLabelText('Time unit'), { target: { value: 'seconds' } });
  await setAmount('Keep for', '315360001');
  expect(button).toHaveProperty('disabled', true);
  await setAmount('Keep for', '315360000');
  operation.mockResolvedValueOnce(preview)
    .mockResolvedValueOnce({ ...preview, current_seconds: 2592000, period_seconds: null, cutoff: null, eligible_tasks: 0, eligible_bytes: 0 })
    .mockRejectedValueOnce(new Error('Lost approval'));
  await fireEvent.click(button);
  await screen.findByText(/preview does not match/);
  expect(operation.mock.calls[0][1]).toEqual({ daemon_id: manager.daemon_id, period_seconds: 315360000 });
  expect(screen.queryByLabelText('Reason for change')).toBeNull();
  await fireEvent.click(screen.getByLabelText('Expire settled task details'));
  await fireEvent.click(button);
  await screen.findByText(/cannot restore expired details/);
  expect(operation.mock.calls[1][1]).toEqual({ daemon_id: manager.daemon_id, period_seconds: null });
  expect(screen.queryByText('Settlement cutoff')).toBeNull();
  await setAmount('Reason for change', 'Hold future detail');
  await fireEvent.click(storageButton('Approve retention change'));
  await screen.findByText('Lost approval');
  const request = operation.mock.calls[2][1] as SetRetentionRequest;
  expect(request).toMatchObject({ period_seconds: null, reason: 'Hold future detail' });
  observed.session = retentionManager(null);
  operation.mockResolvedValueOnce({ ...retentionReceipt(request), reason: 'Hold future detail', previous_seconds: 2592000, period_seconds: null });
  await fireEvent.click(storageButton('Find retention receipt'));
  await screen.findByRole('heading', { name: 'Retention receipt' });
  expect(screen.getByText('Approved setting').nextElementSibling?.textContent).toBe('Expiry off');
  expect(operation.mock.calls.filter(([path]) => path === retentionPath)).toHaveLength(1);
});

it('retains the exact retention change through navigation, an absent lookup, overload and a later setting', async () => {
  const { operation, observed, update } = await reviewRetention();
  operation.mockRejectedValueOnce(new DaemonError('uncertain', 'Reply lost', 409))
    .mockRejectedValueOnce(new DaemonError('not_found', 'No receipt yet', 404))
    .mockRejectedValueOnce(new DaemonError('overload', 'Queue full', 429));
  await fireEvent.click(storageButton('Approve retention change'));
  await screen.findByText('Reply lost');
  const original = operation.mock.calls[1][1] as SetRetentionRequest;
  expect(original).toEqual({
    daemon_id: manager.daemon_id, request_id: expect.any(String), expected_generation: 3,
    period_seconds: 86400, reason: retentionReason, preview: 'private-preview',
  });
  await fireEvent.click(storageButton('Add daemon connection'));
  await fireEvent.click(storageButton('Cancel'));
  observed.session = retentionManager(8);
  await update();
  await fireEvent.click(storageButton('Find retention receipt'));
  await screen.findByText('No receipt yet');
  expect(operation.mock.calls[2]).toEqual([retentionPath + '/requests/' + original.request_id, undefined]);
  await fireEvent.click(storageButton('Replay exact change'));
  await screen.findByText('Queue full');
  operation.mockResolvedValueOnce(retentionReceipt(original));
  await fireEvent.click(storageButton('Replay exact change'));
  await screen.findByText(/Retention change accepted for retention-manager · generation 4/);
  expect(operation.mock.calls.slice(3)).toEqual([[retentionPath, original], [retentionPath, original]]);
  expect(screen.getByText('Approved setting').nextElementSibling?.textContent).toBe('1 day');
  expect(screen.getByText(/8 seconds/)).toBeTruthy();
  for (const value of [original.request_id, original.preview, original.reason]) {
    expect(window.localStorage.getItem('milkdrift.connections.v1')).not.toContain(value);
    expect(JSON.stringify(window.history.state)).not.toContain(value);
  }
});

it('keeps the proposed period and reason through stale refusal but requires another preview and key', async () => {
  const { operation, observed } = await reviewRetention();
  operation.mockRejectedValueOnce(new DaemonError('conflict', 'Another operator changed retention.', 409))
    .mockResolvedValueOnce({ ...preview, generation: 5, preview: 'fresh-preview' });
  await fireEvent.click(storageButton('Approve retention change'));
  await screen.findByText('Another operator changed retention.');
  expect(screen.getByLabelText('Keep for')).toHaveProperty('value', '1');
  await fireEvent.click(storageButton('Preview retention'));
  await screen.findByRole('heading', { name: 'Retention preview' });
  expect(screen.getByLabelText('Reason for change')).toHaveProperty('value', retentionReason);
  observed.session = retentionManager(10);
  await fireEvent.click(storageButton('Approve retention change'));
  await screen.findByText(/Retention changed. Edit retention/);
  expect(operation).toHaveBeenCalledTimes(3);
  await fireEvent.click(storageButton('Edit retention'));
  operation.mockResolvedValueOnce({ ...preview, current_seconds: 10, generation: 6, preview: 'last-preview' })
    .mockRejectedValueOnce(new Error('Unconfirmed'));
  await fireEvent.click(storageButton('Preview retention'));
  await fireEvent.click(await screen.findByRole('button', { name: 'Approve retention change' }));
  await screen.findByText('Unconfirmed');
  const next = operation.mock.calls[4][1] as SetRetentionRequest;
  expect(next.request_id).not.toBe((operation.mock.calls[1][1] as SetRetentionRequest).request_id);
  expect(next).toMatchObject({ preview: 'last-preview', expected_generation: 6, reason: retentionReason });
});

it('refuses mismatched receipt details and disposes the pending change on loss of retention access', async () => {
  const { operation, observed, update } = await reviewRetention();
  operation.mockImplementationOnce(async (_path, body) => ({ ...retentionReceipt(body as SetRetentionRequest), previous_seconds: 30 }));
  await fireEvent.click(storageButton('Approve retention change'));
  await screen.findByText(/receipt does not match/);
  expect(storageButton('Find retention receipt')).toBeTruthy();
  observed.session = { ...retentionManager(null), host_capacity: capacity };
  await update();
  expect(screen.queryByRole('heading', { name: 'Workflow retention' })).toBeNull();
  observed.session = retentionManager(null);
  await update();
  expect(screen.queryByRole('button', { name: 'Find retention receipt' })).toBeNull();
  expect(screen.queryByText(/Keep one day/)).toBeNull();
  expect(operation).toHaveBeenCalledTimes(2);
});

it('does not let an earlier session snapshot roll back an accepted rename', async () => {
  const emit = observedStream();
  let sessionReads = 0;
  let stale!: (value: unknown) => void;
  vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string, body?: unknown): Promise<T> => {
    if (path === '/v1/session') {
      if (++sessionReads === 2) return await new Promise<T>((resolve) => { stale = resolve as (value: unknown) => void; });
      return { ...fixture.value, daemon_name: sessionReads === 1 ? 'Original' : 'Accepted name', daemon_name_generation: sessionReads === 1 ? 1 : 2, can_rename_daemon: true } as T;
    }
    if (path === '/v1/daemon/rename') return { request_id: (body as { request_id: string }).request_id, daemon_id: fixture.value.daemon_id, name: 'Accepted name', generation: 2 } as T;
    return { items: [], next_cursor: null, truncated: false } as T;
  });
  render(App);
  await fireEvent.click(screen.getByRole('button', { name: 'Connect a daemon' }));
  await authenticate();
  await savedConnections();
  const observation = emit({ event: 'workflow_changed', data: '{}' });
  await fireEvent.click(screen.getByRole('button', { name: 'Daemon settings' }));
  await fireEvent.input(screen.getByLabelText('Daemon name'), { target: { value: 'Accepted name' } });
  await fireEvent.submit(screen.getByRole('button', { name: 'Save daemon name' }).closest('form')!);
  await screen.findByRole('button', { name: /^Accepted name/ });
  stale({ ...fixture.value, daemon_name: 'Original', daemon_name_generation: 1 });
  await observation;
  expect(screen.queryByRole('button', { name: /^Original/ })).toBeNull();
  expect((screen.getByLabelText('Daemon name') as HTMLInputElement).value).toBe('Accepted name');
});

it('retains an uncertain rename across navigation and replays its original request', async () => {
  idleStream();
  let renameCount = 0;
  let accepted: unknown;
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string, body?: unknown): Promise<T> => {
    if (path === '/v1/session') return { ...fixture.value, daemon_name: renameCount ? 'Recovered name' : 'Original', daemon_name_generation: renameCount ? 2 : 1, can_rename_daemon: true } as T;
    if (path === '/v1/daemon/rename') {
      renameCount++;
      if (renameCount === 1) { accepted = body; throw new Error('Reply lost'); }
      return { request_id: (body as { request_id: string }).request_id, daemon_id: fixture.value.daemon_id, name: 'Recovered name', generation: 2 } as T;
    }
    return { items: [], next_cursor: null, truncated: false } as T;
  });
  render(App);
  await fireEvent.click(screen.getByRole('button', { name: 'Connect a daemon' }));
  await authenticate();
  await savedConnections();
  await fireEvent.click(screen.getByRole('button', { name: 'Daemon settings' }));
  await fireEvent.input(screen.getByLabelText('Daemon name'), { target: { value: 'Recovered name' } });
  await fireEvent.submit(screen.getByRole('button', { name: 'Save daemon name' }).closest('form')!);
  await fireEvent.click(screen.getByRole('button', { name: 'Back to work' }));
  await fireEvent.click(screen.getByRole('button', { name: 'Daemon settings' }));
  expect((screen.getByLabelText('Daemon name') as HTMLInputElement).value).toBe('Recovered name');
  expect((screen.getByRole('button', { name: 'Save daemon name' }) as HTMLButtonElement).disabled).toBe(true);
  await fireEvent.click(screen.getByRole('button', { name: 'Replay exact rename' }));
  await screen.findByRole('button', { name: /^Recovered name/ });
  expect(request.mock.calls.filter(([path]) => path === '/v1/daemon/rename').map(([, body]) => body)).toEqual([accepted, accepted]);
});

it('clears an active draft when the connected endpoint reports a different daemon', async () => {
  const emit = observedStream();
  let replaced = false;
  vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string): Promise<T> => {
    if (path === '/v1/session') return { ...fixture.value, daemon_name: replaced ? 'Replacement daemon' : 'Original daemon', daemon_id: replaced ? 'replacement-pin' : fixture.value.daemon_id } as T;
    return { items: [], next_cursor: null, truncated: false } as T;
  });
  render(App);
  await fireEvent.click(screen.getByRole('button', { name: 'Connect a daemon' }));
  await authenticate();
  await openNewWorkflow('Original daemon draft');
  replaced = true;
  await emit({ event: 'workflow_changed', data: '{}' });
  await waitFor(() => expect(screen.queryByLabelText('What should this task do?')).toBeNull());
  expect(screen.getByRole('alert').textContent).toContain('different daemon');
  expect(screen.queryByRole('button', { name: 'Daemon settings' })).toBeNull();
  expect(screen.queryByRole('button', { name: /^Replacement daemon/ })).toBeNull();
  expect(JSON.parse(window.localStorage.getItem('milkdrift.connections.v1')!)[0].daemonId).toBe(fixture.value.daemon_id);
});

it('keeps the latest workflow selection when an earlier read arrives late', async () => {
  idleStream();
  const a = workflow('a', 'Workflow A');
  const b = workflow('b', 'Workflow B');
  let releaseA!: (snapshot: WorkflowReadDto) => void;
  vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string): Promise<T> => {
    if (path === '/v1/session') return fixture.value as T;
    if (path === '/v1/workflows/a') return await new Promise<WorkflowReadDto>((resolve) => { releaseA = resolve; }) as T;
    if (path === '/v1/workflows/b') return b as T;
    return { items: [a, b].map(workflowSummary), next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  await fireEvent.click(discoveryButton(a.title));
  await fireEvent.click(recentButton(b.title));
  await screen.findByRole('heading', { name: b.title, level: 1 });
  releaseA(a);
  await settleReplies();
  await waitFor(() => expect(screen.queryByRole('heading', { name: a.title, level: 1 })).toBeNull());
  expect(screen.getByRole('heading', { name: b.title, level: 1 })).toBeTruthy();
  expect(window.history.state.milkdrift.workflow).toBe(b.id);
});

it('ignores a late observation snapshot after the user selects another workflow', async () => {
  const emit = observedStream();
  const a = workflow('a', 'Workflow A');
  const b = workflow('b', 'Workflow B');
  let aReads = 0;
  let releaseA!: (snapshot: WorkflowReadDto) => void;
  vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string): Promise<T> => {
    if (path === '/v1/session') return fixture.value as T;
    if (path === '/v1/workflows/a') return (++aReads === 1 ? a : await new Promise<WorkflowReadDto>((resolve) => { releaseA = resolve; })) as T;
    if (path === '/v1/workflows/b') return b as T;
    return { items: [a, b].map(workflowSummary), next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  await fireEvent.click(discoveryButton(a.title));
  await screen.findByRole('heading', { name: a.title, level: 1 });
  const observation = emit({ event: 'workflow_changed', data: '{}' });
  await waitFor(() => expect(aReads).toBe(2));
  await fireEvent.click(recentButton(b.title));
  await screen.findByRole('heading', { name: b.title, level: 1 });
  releaseA({ ...a, title: 'Stale A observation' });
  await observation;
  expect(screen.getByRole('heading', { name: b.title, level: 1 })).toBeTruthy();
  expect(screen.queryByRole('heading', { name: 'Stale A observation' })).toBeNull();
});

it('retains each workflow draft through navigation and history without submitting work', async () => {
  idleStream();
  const a = workflow('a', 'Workflow A');
  const b = workflow('b', 'Workflow B');
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string): Promise<T> => {
    if (path === '/v1/session') return fixture.value as T;
    if (path === '/v1/workflows/a') return a as T;
    if (path === '/v1/workflows/b') return b as T;
    return { items: [a, b].map(workflowSummary), next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  await fireEvent.click(discoveryButton(a.title));
  await screen.findByRole('heading', { name: a.title, level: 1 });
  await fireEvent.click(screen.getByRole('button', { name: 'New task' }));
  await fireEvent.input(screen.getByLabelText('What should this task do?'), { target: { value: 'Unfinished work for A' } });
  const locationA = structuredClone(window.history.state);
  await fireEvent.click(recentButton(b.title));
  await screen.findByRole('heading', { name: b.title, level: 1 });
  expect(screen.queryByLabelText('What should this task do?')).toBeNull();
  const locationB = structuredClone(window.history.state);
  window.dispatchEvent(new PopStateEvent('popstate', { state: locationA }));
  await screen.findByRole('heading', { name: a.title, level: 1 });
  expect((screen.getByLabelText('What should this task do?') as HTMLTextAreaElement).value).toBe('Unfinished work for A');
  window.dispatchEvent(new PopStateEvent('popstate', { state: locationB }));
  await screen.findByRole('heading', { name: b.title, level: 1 });
  expect(screen.queryByLabelText('What should this task do?')).toBeNull();
  await fireEvent.click(recentButton(a.title));
  expect((await screen.findByLabelText('What should this task do?') as HTMLTextAreaElement).value).toBe('Unfinished work for A');
  expect(request.mock.calls.every(([, body]) => body === undefined)).toBe(true);
  expect(window.localStorage.getItem('milkdrift.connections.v1')).not.toContain('Unfinished work');
  expect(window.location.href).not.toContain('Unfinished');
});

it('does not reopen a resumed draft after a newer navigation supersedes its slow workflow read', async () => {
  idleStream();
  const a = workflow('a', 'Workflow A');
  const b = workflow('b', 'Workflow B');
  let aReads = 0;
  let releaseA!: (snapshot: WorkflowReadDto) => void;
  vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string): Promise<T> => {
    if (path === '/v1/session') return fixture.value as T;
    if (path === '/v1/workflows/a') return (++aReads === 1 ? a : await new Promise<WorkflowReadDto>((resolve) => { releaseA = resolve; })) as T;
    if (path === '/v1/workflows/b') return b as T;
    return { items: [a, b].map(workflowSummary), next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  await fireEvent.click(discoveryButton(a.title));
  await screen.findByRole('heading', { name: a.title, level: 1 });
  await fireEvent.click(screen.getByRole('button', { name: 'New task' }));
  await fireEvent.input(screen.getByLabelText('What should this task do?'), { target: { value: 'Retained A draft' } });
  await fireEvent.click(recentButton(b.title));
  await screen.findByRole('heading', { name: b.title, level: 1 });
  await fireEvent.click(screen.getByText('Drafts (1/8)', { selector: 'summary' }));
  await fireEvent.click(screen.getByRole('button', { name: /^Retained A draft/ }));
  await waitFor(() => expect(aReads).toBe(2));
  await fireEvent.click(recentButton(b.title));
  await screen.findByRole('heading', { name: b.title, level: 1 });
  const newerLocation = structuredClone(window.history.state);
  releaseA(a);
  await settleReplies();
  await waitFor(() => expect(screen.queryByLabelText('What should this task do?')).toBeNull());
  expect(screen.getByRole('heading', { name: b.title, level: 1 })).toBeTruthy();
  expect(window.history.state.milkdrift.workflow).toBe(b.id);
  expect(window.history.state).toEqual(newerLocation);
});

it('replays an uncertain addition only against its original workflow after navigating away', async () => {
  idleStream();
  const a = workflow('a', 'Workflow A');
  const b = workflow('b', 'Workflow B');
  let attempts = 0;
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string, body?: unknown): Promise<T> => {
    if (path === '/v1/session') return fixture.value as T;
    if (path === '/v1/workflows/a') return a as T;
    if (path === '/v1/workflows/b') return b as T;
    if (body) {
      if (++attempts === 1) throw new Error('Reply lost after acceptance');
      return { request_id: (body as { request_id: string }).request_id, workflow_id: a.id, generation: 2, aliases: { task: 'added-to-a' } } as T;
    }
    return { items: [a, b].map(workflowSummary), next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  await fireEvent.click(discoveryButton(a.title));
  await screen.findByRole('heading', { name: a.title, level: 1 });
  await fireEvent.click(screen.getByRole('button', { name: 'New task' }));
  await fireEvent.input(screen.getByLabelText('What should this task do?'), { target: { value: 'Add only to A' } });
  await submitCanvas();
  await screen.findByRole('button', { name: 'Replay exact submission' });
  const original = request.mock.calls.find(([path, body]) => path === '/v1/workflows/a/changes' && body)?.[1];
  expect(original).toBeTruthy();
  await fireEvent.click(recentButton(b.title));
  await screen.findByRole('heading', { name: b.title, level: 1 });
  expect(screen.queryByRole('button', { name: 'Replay exact submission' })).toBeNull();
  await fireEvent.click(recentButton(a.title));
  await fireEvent.click(await screen.findByRole('button', { name: 'Replay exact submission' }));
  await waitFor(() => expect(screen.queryByLabelText('What should this task do?')).toBeNull());
  expect(request.mock.calls.filter(([, body]) => body).map(([path, body]) => ({ path, body }))).toEqual([
    { path: '/v1/workflows/a/changes', body: original }, { path: '/v1/workflows/a/changes', body: original },
  ]);
});

it('keeps the task page and follows the selected alias through acceptance and page changes', async () => {
  idleStream();
  const first = acceptedTask('first'), other = acceptedTask('other'), added = acceptedTask('recorded');
  other.definition.title = added.definition.title = 'Compare the reports';
  let submitted = false;
  const page = (second: boolean) => {
    const lastPage = submitted ? [other, added] : [other];
    return {
      ...workflowFixture(second ? lastPage : [first]),
      generation: submitted ? 6 : 5, task_count: submitted ? 3 : 2, next_task_cursor: second ? null : 'more',
    };
  };
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string, body?: unknown): Promise<T> => {
    if (path === '/v1/session') return fixture.value as T;
    if (path === '/v1/workflows/workflow-a') return page(false) as T;
    if (path === '/v1/workflows/workflow-a?cursor=more') return page(true) as T;
    if (path.includes('/tasks/')) return [first, other, added].find(task => path.endsWith('/' + task.id)) as T;
    if (path === '/v1/workflows/workflow-a/changes') {
      submitted = true;
      const { request_id, changes: [{ alias }] } = body as { request_id: string; changes: [{ alias: string }] };
      return { request_id, workflow_id: 'workflow-a', generation: 6, aliases: { [alias]: added.id } } as T;
    }
    return { items: [workflowSummary(page(false))], next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  await fireEvent.click(discoveryButton(page(false).title));
  const press = async (name: string) => fireEvent.click(await screen.findByRole('button', { name }));
  await press('List');
  await press('Next task page');
  await screen.findByText(other.definition.title, { selector: 'strong' });
  await press('New task');
  await fireEvent.input(screen.getByLabelText('What should this task do?'), { target: { value: added.definition.title } });
  await submitCanvas();
  await waitFor(() => expect(screen.getByTestId('task-id').textContent).toBe(added.id));
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole('complementary', { name: 'Selected item' })));
  await press('First task page');
  await screen.findByText(first.definition.title, { selector: 'strong' });
  await press('Next task page');
  await waitFor(() => expect(screen.getByTestId('task-id').textContent).toBe(added.id));
  expect(request.mock.calls.filter(([, body]) => body)).toHaveLength(1);
});

it('keeps the workflow inspector and pause question open when a pending addition is accepted', async () => {
  idleStream();
  const question = 'Wait until I approve the next comparison.';
  let snapshot = { ...workflow('a', 'Paused report'), pause: { generation: 1, question }, admitted_tasks: 1 };
  let accept!: () => void;
  const pending = new Promise<void>((resolve) => { accept = resolve; });
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string, body?: unknown): Promise<T> => {
    if (path === '/v1/session') return fixture.value as T;
    if (path === '/v1/workflows/a') return snapshot as T;
    if (path === '/v1/workflows/a/changes') {
      await pending;
      snapshot = { ...snapshot, generation: 2, admitted_tasks: 2 };
      return { request_id: (body as { request_id: string }).request_id, workflow_id: snapshot.id, generation: 2, aliases: {} } as T;
    }
    return { items: [workflowSummary(snapshot)], next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  await fireEvent.click(discoveryButton(snapshot.title));
  await fireEvent.click(await screen.findByRole('button', { name: 'New task' }));
  await fireEvent.input(screen.getByLabelText('What should this task do?'), { target: { value: 'Compare the reports' } });
  await submitCanvas();
  await screen.findByText('Waiting for the daemon’s reply…');
  expect(screen.queryByRole('button', { name: 'Find submission receipt' })).toBeNull();
  expect(screen.queryByRole('button', { name: 'Replay exact submission' })).toBeNull();
  const open = screen.getByRole('button', { name: 'Workflow' });
  open.focus();
  await fireEvent.click(open);
  const inspector = screen.getByRole('complementary', { name: 'Selected item' });
  expect(within(inspector).getByText(question)).toBeTruthy();
  await waitFor(() => expect(document.activeElement).toBe(inspector));
  accept();
  await screen.findByText('2 of 256 used');
  expect(screen.getByRole('complementary', { name: 'Selected item' })).toBe(inspector);
  expect(within(inspector).getByText(question)).toBeTruthy();
  expect(document.activeElement).toBe(inspector);
  expect(screen.queryByRole('button', { name: 'Discard drawing' })).toBeNull();
  expect(request.mock.calls.filter(([, body]) => body)).toHaveLength(1);
});

it('does not navigate away from B when an in-flight addition to A is accepted', async () => {
  idleStream();
  const a = workflow('a', 'Workflow A');
  const b = workflow('b', 'Workflow B');
  let accept!: (receipt: unknown) => void;
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string, body?: unknown): Promise<T> => {
    if (path === '/v1/session') return fixture.value as T;
    if (path === '/v1/workflows/a') return a as T;
    if (path === '/v1/workflows/b') return b as T;
    if (body) return await new Promise<T>((resolve) => { accept = resolve as (receipt: unknown) => void; });
    return { items: [a, b].map(workflowSummary), next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  await fireEvent.click(discoveryButton(a.title));
  await screen.findByRole('heading', { name: a.title, level: 1 });
  await fireEvent.click(screen.getByRole('button', { name: 'New task' }));
  await fireEvent.input(screen.getByLabelText('What should this task do?'), { target: { value: 'Pending A addition' } });
  await submitCanvas();
  await fireEvent.click(recentButton(b.title));
  await screen.findByRole('heading', { name: b.title, level: 1 });
  const drawing = request.mock.calls.find(([path]) => path === '/v1/workflows/a/changes')![1] as { request_id: string };
  accept({ request_id: drawing.request_id, workflow_id: a.id, generation: 2, aliases: { task: 'task-a' } });
  await settleReplies();
  await waitFor(() => expect(screen.queryByText('Pending A addition', { selector: 'button' })).toBeNull());
  expect(screen.getByRole('heading', { name: b.title, level: 1 })).toBeTruthy();
  expect(window.history.state.milkdrift.workflow).toBe(b.id);
  expect(request.mock.calls.filter(([, body]) => body)).toHaveLength(1);
  await fireEvent.click(recentButton(a.title));
  await screen.findByRole('heading', { name: a.title, level: 1 });
  expect(screen.queryByLabelText('What should this task do?')).toBeNull();
});

it('disposes workflow drafts after discovery authority is lost while keeping permitted settings', async () => {
  const emit = observedStream();
  let allowed = true;
  vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string): Promise<T> => {
    if (path === '/v1/session') return fixture.value as T;
    if (!allowed) throw new DaemonError('forbidden', 'Workflow access was removed.', 403);
    return { items: [], next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  await openNewWorkflow('Sensitive inaccessible draft');
  const originalLocation = structuredClone(window.history.state);
  allowed = false;
  await emit({ event: 'workflow_changed', data: '{}' });
  await waitFor(() => expect(screen.queryByLabelText('What should this task do?')).toBeNull());
  await fireEvent.click(screen.getByRole('button', { name: 'Daemon settings' }));
  expect(screen.getByLabelText('Daemon name')).toBeTruthy();
  allowed = true;
  window.dispatchEvent(new PopStateEvent('popstate', { state: originalLocation }));
  await screen.findByRole('heading', { name: 'Your workflows' });
  await openNewWorkflow('');
  expect((screen.getByLabelText('What should this task do?') as HTMLTextAreaElement).value).toBe('');
  expect(window.localStorage.getItem('milkdrift.connections.v1')).not.toContain('Sensitive');
});

it('discards a disconnected session pending draft and ignores its late reply after reconnect', async () => {
  idleStream();
  let acceptOld!: (receipt: unknown) => void;
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string, body?: unknown): Promise<T> => {
    if (path === '/v1/session') return fixture.value as T;
    if (body) return await new Promise<T>((resolve) => { acceptOld = resolve as (receipt: unknown) => void; });
    return { items: [], next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  await openNewWorkflow('Old authentication session content');
  await submitCanvas();
  const profileId = JSON.parse(window.localStorage.getItem('milkdrift.connections.v1')!)[0].id;
  const confirm = vi.spyOn(window, 'confirm').mockReturnValue(true);
  await fireEvent.click(screen.getByRole('button', { name: 'Disconnect' }));
  expect(confirm).toHaveBeenCalledWith(expect.stringContaining('unconfirmed requests'));
  await fireEvent.change(screen.getByLabelText('Daemon'), { target: { value: profileId } });
  await authenticate();
  await screen.findByRole('heading', { name: 'Your workflows' });
  await openNewWorkflow('New authenticated draft');
  acceptOld({ request_id: 'old-request', workflow_id: 'old-workflow', generation: 1, aliases: {} });
  await settleReplies();
  expect((screen.getByLabelText('What should this task do?') as HTMLTextAreaElement).value).toBe('New authenticated draft');
  expect(screen.queryByText('Old authentication session content')).toBeNull();
  expect(request.mock.calls.some(([path]) => path === '/v1/workflows/old-workflow')).toBe(false);
  expect(request.mock.calls.filter(([, body]) => body)).toHaveLength(1);
});

it('refuses draft overflow without losing earlier work and frees space only after explicit discard', async () => {
  idleStream();
  const workflows = Array.from({ length: 9 }, (_, index) => workflow(`w${index}`, `Workflow ${index}`));
  vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string): Promise<T> => {
    if (path === '/v1/session') return fixture.value as T;
    const selected = workflows.find((item) => path === `/v1/workflows/${item.id}`);
    return (selected ?? { items: workflows.map(workflowSummary), next_cursor: null, truncated: false }) as T;
  });
  await connectApp();
  for (const [index, snapshot] of workflows.entries()) {
    if (index) await fireEvent.click(screen.getByText('All workflows', { selector: 'button' }));
    await fireEvent.click(screen.getByText(snapshot.title, { selector: 'h3' }).closest('button')!);
    await screen.findByText(snapshot.title, { selector: 'h1' });
    await fireEvent.click(screen.getByText('New task', { selector: 'button' }));
    if (index < 8) await fireEvent.input(screen.getByLabelText('What should this task do?'), { target: { value: `Draft ${index}` } });
  }
  expect(screen.queryByLabelText('What should this task do?')).toBeNull();
  expect(screen.getByRole('alert').textContent).toContain('8 drafts');
  await fireEvent.click(screen.getByRole('button', { name: 'All workflows' }));
  await fireEvent.click(discoveryButton(workflows[0].title));
  expect((await screen.findByLabelText('What should this task do?') as HTMLTextAreaElement).value).toBe('Draft 0');
  await fireEvent.click(screen.getByRole('button', { name: 'Discard drawing' }));
  await fireEvent.click(screen.getByRole('button', { name: 'All workflows' }));
  await fireEvent.click(discoveryButton(workflows[8].title));
  await screen.findByRole('heading', { name: workflows[8].title, level: 1 });
  await fireEvent.click(screen.getByRole('button', { name: 'New task' }));
  expect((screen.getByLabelText('What should this task do?') as HTMLTextAreaElement).value).toBe('');
});

it('retains a connected drawing while visiting models and another workflow', async () => {
  idleStream();
  const a = workflow('a', 'Workflow A');
  const b = workflow('b', 'Workflow B');
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string): Promise<T> => {
    if (path === '/v1/session') return fixture.value as T;
    if (path === '/v1/workflows/a') return a as T;
    if (path === '/v1/workflows/b') return b as T;
    return { items: [a, b].map(workflowSummary), next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  await fireEvent.click(discoveryButton(a.title));
  await screen.findByRole('heading', { name: a.title, level: 1 });
  await fireEvent.click(screen.getByRole('button', { name: 'New task' }));
  await fireEvent.input(screen.getByLabelText('What should this task do?'), { target: { value: 'First draft task' } });
  await fireEvent.click(screen.getByRole('button', { name: 'New task' }));
  await fireEvent.input(screen.getByLabelText('What should this task do?'), { target: { value: 'Second draft task' } });
  const runAfter = screen.getByLabelText('Run after');
  const firstTask = [...(runAfter as HTMLSelectElement).options].find((option) => option.textContent === 'First draft task')!;
  await fireEvent.change(runAfter, { target: { value: firstTask.value } });
  await fireEvent.click(screen.getByRole('button', { name: /Models & agents/ }));
  await screen.findByRole('heading', { name: 'Models & agents' });
  await fireEvent.click(screen.getByRole('button', { name: 'Back to canvas' }));
  expect((screen.getByLabelText('What should this task do?') as HTMLTextAreaElement).value).toBe('Second draft task');
  await fireEvent.click(recentButton(b.title));
  await screen.findByRole('heading', { name: b.title, level: 1 });
  await fireEvent.click(recentButton(a.title));
  expect((await screen.findByLabelText('What should this task do?') as HTMLTextAreaElement).value).toBe('Second draft task');
  expect(within(screen.getByRole('complementary', { name: 'Selected item' })).getByRole('button', { name: /First draft task.*Run after/s })).toBeTruthy();
  expect(screen.queryByLabelText('Batch alias')).toBeNull();
  expect(request.mock.calls.every(([, body]) => body === undefined)).toBe(true);
});

it('recovers an uncertain workflow action after navigation without changing its exact target', async () => {
  idleStream();
  const a = workflow('a', 'Workflow A');
  a.pause = { generation: 1, question: 'Continue the investigation?' };
  const b = workflow('b', 'Workflow B');
  let attempts = 0;
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string, body?: unknown): Promise<T> => {
    if (path === '/v1/session') return fixture.value as T;
    if (path === '/v1/workflows/a') return a as T;
    if (path === '/v1/workflows/b') return b as T;
    if (body) {
      if (++attempts === 1) throw new Error('Workflow action reply lost');
      return { request_id: (body as { request_id: string }).request_id, workflow_id: a.id, generation: 2, aliases: {} } as T;
    }
    return { items: [a, b].map(workflowSummary), next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  await fireEvent.click(discoveryButton(b.title));
  await screen.findByRole('heading', { name: b.title, level: 1 });
  const locationB = structuredClone(window.history.state);
  await fireEvent.click(recentButton(a.title));
  await screen.findByRole('heading', { name: a.title, level: 1 });
  await fireEvent.click(screen.getByRole('button', { name: 'Workflow' }));
  await fireEvent.click(screen.getByRole('button', { name: 'Resume workflow' }));
  await screen.findByRole('button', { name: 'Replay exact submission' });
  const original = request.mock.calls.find(([, body]) => body)?.[1];
  expect(original).toMatchObject({ expected_generation: 1, changes: [{ kind: 'resume', pause_generation: 1 }] });
  window.dispatchEvent(new PopStateEvent('popstate', { state: locationB }));
  await screen.findByRole('heading', { name: b.title, level: 1 });
  expect(screen.queryByRole('button', { name: 'Replay exact submission' })).toBeNull();
  await fireEvent.click(recentButton(a.title));
  await fireEvent.click(await screen.findByRole('button', { name: 'Replay exact submission' }));
  await waitFor(() => expect(screen.queryByRole('button', { name: 'Replay exact submission' })).toBeNull());
  expect(request.mock.calls.filter(([, body]) => body).map(([path, body]) => ({ path, body }))).toEqual([
    { path: '/v1/workflows/a/changes', body: original }, { path: '/v1/workflows/a/changes', body: original },
  ]);
});

it('retains a renewal through navigation, requires a fresh decision after change and replays only the chosen request', async () => {
  idleStream();
  const session = { ...fixture.value, capabilities: [], authoring: [], can_create: false };
  let a = { ...workflow('a', 'Workflow A'), can_renew: true, can_edit: false, can_stop: false };
  const b = { ...workflow('b', 'Workflow B'), can_edit: false, can_stop: false };
  const reason = 'Finish comparing the reports';
  const increase = { expected_account: 1, tasks: 0, model_batches: 2, active_execution_ms: 60000, reason, currency: null };
  const before = a.account;
  const after = { ...before, revision: 2, model_batches: before.model_batches + 2, active_execution_ms: before.active_execution_ms + 60000 };
  const request = vi.spyOn(DaemonClient.prototype, 'request').mockImplementation(async <T>(path: string, body?: unknown): Promise<T> => {
    if (path === '/v1/session') return session as T;
    if (path === '/v1/workflows/a') return a as T;
    if (path === '/v1/workflows/b') return b as T;
    if (path === '/v1/workflows/a/changes') {
      if (a.generation === 2) throw new Error('Reply lost');
      return {
        request_id: (body as { request_id: string }).request_id, workflow_id: a.id, generation: 3, aliases: {},
        renewal: { actor: session.actor_id, request: increase, before, after },
      } as T;
    }
    return { items: [a, b].map(workflowSummary), next_cursor: null, truncated: false } as T;
  });
  await connectApp();
  expect(screen.queryByRole('button', { name: 'New workflow' })).toBeNull();
  await fireEvent.click(discoveryButton(a.title));
  await fireEvent.click(await screen.findByRole('button', { name: 'Workflow' }));
  expect(screen.queryByRole('button', { name: /^(New task|Add a task|Pause workflow|Review limits|Wait for a decision|Finish when work settles)$/ })).toBeNull();
  await fireEvent.click(screen.getByRole('button', { name: 'Renew allowance' }));
  await fireEvent.input(screen.getByLabelText('Additional model batches'), { target: { value: '2' } });
  await fireEvent.input(screen.getByLabelText('Additional execution time (ms)'), { target: { value: '60000' } });
  await fireEvent.input(screen.getByLabelText('Reason for renewal'), { target: { value: reason } });
  await fireEvent.click(recentButton(b.title));
  await screen.findByRole('heading', { name: b.title, level: 1 });
  expect(screen.queryByLabelText('Reason for renewal')).toBeNull();
  expect(JSON.stringify(window.localStorage)).not.toContain(reason);
  a = { ...a, generation: 2 };
  await fireEvent.click(recentButton(a.title));
  expect((await screen.findByLabelText('Reason for renewal') as HTMLTextAreaElement).value).toBe(reason);
  expect(screen.getByRole<HTMLButtonElement>('button', { name: 'Approve renewal' }).disabled).toBe(true);
  await fireEvent.click(screen.getByRole('button', { name: 'Use current limits' }));
  expect(request.mock.calls.filter(([, body]) => body)).toHaveLength(0);
  await fireEvent.click(screen.getByRole('button', { name: 'Approve renewal' }));
  await screen.findByRole('button', { name: 'Replay exact submission' });
  const original = request.mock.calls.find(([, body]) => body)?.[1];
  expect(original).toMatchObject({ expected_generation: 2, changes: [{ kind: 'renew', renewal: increase }] });
  await fireEvent.click(recentButton(b.title));
  await screen.findByRole('heading', { name: b.title, level: 1 });
  a = { ...a, generation: 4, account: after, spending_currency: 'USD' };
  await fireEvent.click(recentButton(a.title));
  await fireEvent.click(await screen.findByRole('button', { name: 'Replay exact submission' }));
  await screen.findByText('Renewal receipt · approval 2');
  expect(request.mock.calls.filter(([, body]) => body)).toEqual([
    ['/v1/workflows/a/changes', original], ['/v1/workflows/a/changes', original],
  ]);
});
