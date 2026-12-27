import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { expect, test } from '@playwright/test';
import type { Page, Request } from '@playwright/test';
import { button, read as readObservation, record } from './return-visits';
import { findWorkflow } from './discovery';
import { decodeResponse, type TaskReadDto, type WorkflowReadDto, type WorkflowReceipt } from '../../src/lib/protocol.generated';

interface Daemon { url: string; identity: string; token: string }
interface Fixture { a: Daemon; a_limited?: Daemon; canvas_cases?: boolean }
interface Seeds {
  return_page: { workflow: string; title: string; source: string };
  deep_return: { workflow: string; title: string; source: string };
  offpage: { workflow: string; title: string; producer: string; consumer: string };
  historical: { workflow: string; title: string; original: string; consumer: string; compatible: string; wrong_media: string; oversized: string };
  proposal: { workflow: string; title: string; task: string; wait_question: string };
  denied: { workflow: string; title: string; task: string; artifact_id: string; private_text: string };
}

const configPath = process.env.MILKDRIFT_BROWSER_CONFIG;
if (!configPath) throw new Error('Set MILKDRIFT_BROWSER_CONFIG to the private Rust fixture browser.json.');
const root = dirname(resolve(configPath));
const config = JSON.parse(readFileSync(configPath, 'utf8')) as Fixture;
let seeds: Seeds;

test.describe('public API canvas review cases', () => {
  test.beforeAll(() => {
    test.setTimeout(120000);
    if (!config.canvas_cases) throw new Error('The complete browser suite requires a fresh Rust fixture started with serve --canvas-cases.');
    const path = resolve(root, 'canvas-seeds.json');
    if (!existsSync(path)) execFileSync(resolve(root, 'tools/cargo-report'), ['seed', '--root', root], { timeout: 110000, stdio: 'pipe' });
    seeds = JSON.parse(readFileSync(path, 'utf8')) as Seeds;
  });

  const panel = (page: Page) => page.getByRole('complementary', { name: 'Selected item', exact: true });
  const apply = (page: Page) => page.locator('.drawing-actions').getByRole('button', { name: /^(Add task|Apply changes)$/ });

  async function read<T>(page: Page, path: string): Promise<T> {
    const response = await page.request.get(`${config.a.url}${path}`, { headers: { authorization: `Bearer ${config.a.token}`, 'x-milkdrift-daemon': config.a.identity } });
    expect(response.ok()).toBe(true);
    return ((await response.json()) as { value: T }).value;
  }
  const task = (page: Page, workflow: string, id: string) => read<TaskReadDto>(page, `/v1/workflows/${encodeURIComponent(workflow)}/tasks/${encodeURIComponent(id)}`);
  const workflow = (page: Page, id: string) => read<WorkflowReadDto>(page, `/v1/workflows/${encodeURIComponent(id)}`);

  async function connect(page: Page, daemon = config.a) {
    await page.goto('/');
    await page.getByRole('button', { name: 'Add daemon connection', exact: true }).click();
    await page.getByLabel('Daemon URL').fill(daemon.url);
    await page.getByLabel('Bearer credential').fill(daemon.token);
    await page.getByRole('button', { name: 'Connect', exact: true }).click();
    await expect(page.getByRole('heading', { name: 'Your workflows', exact: true })).toBeVisible();
  }

  test('continues a task search across empty pages and resets the cursor on a corrected search', async ({ page }, testInfo) => {
    await connect(page);
    const search = page.getByRole('searchbox');
    await search.fill('Paged cousumer');
    await page.getByRole('button', { name: 'Search', exact: true }).click();
    const empty = page.getByRole('heading', { name: 'No matches on this page' });
    await expect(empty).toBeVisible();
    await expect(page.getByText('Find next match checks up to 8 more pages. Next page checks just one.')).toBeVisible();
    const next = page.getByRole('button', { name: 'Next page', exact: true });
    await next.press('Enter');
    const first = page.getByRole('button', { name: 'First page', exact: true });
    await expect(first).toBeVisible();
    await expect(empty).toBeVisible();
    await expect(await next.isVisible() ? next : first).toBeFocused();
    await page.screenshot({ path: testInfo.outputPath('continued-search.png'), fullPage: true });
    const { match, index } = await findWorkflow(page, seeds.offpage.title, 'Paged consumer');
    expect(index).toBeGreaterThan(0);
    await expect(match).toBeFocused();
    await match.click();
    await expect(page.getByRole('heading', { name: seeds.offpage.title, level: 1, exact: true })).toBeVisible();
  });

  async function open(page: Page, title: string, daemon = config.a) {
    await connect(page, daemon);
    const { match } = await findWorkflow(page, title);
    await match.click();
    await expect(page.getByRole('heading', { name: title, level: 1, exact: true })).toBeVisible();
    await page.getByRole('button', { name: 'List', exact: true }).click();
  }

  async function select(page: Page, title: string) {
    await page.getByRole('button', { name: 'List', exact: true }).click();
    await page.locator('.list-node').filter({ has: page.getByText(title, { exact: true }) }).click();
    await expect(panel(page)).toBeVisible();
  }

  async function connectInTerminal(page: Page, original: Request, accepted: WorkflowReceipt) {
    const cli = process.env.MILKDRIFT_CLI;
    if (!cli) throw new Error('Supply the absolute MILKDRIFT_CLI binary path.');
    record(root, 'follow-up.json', original.postDataJSON());
    execFileSync(resolve(root, 'tools/cargo-report'), ['connect-answer', '--root', root, '--cli', cli], { timeout: 30_000, stdio: 'pipe' });
    const result = readObservation<{ receipt: WorkflowReceipt; reader: string; version: number; generation: number }>(root, 'connected-answer.json');
    expect(result.receipt).toEqual(accepted);
    expect(result.generation).toBeGreaterThan(accepted.generation);
    const [answer] = Object.values(result.receipt.aliases);
    expect(await task(page, accepted.workflow_id, result.reader)).toMatchObject({
      version: result.version + 1, state: 'queued', definition: { dependencies: [answer], inputs: { result: { task: answer } } },
    });
    // Let the browser render the off-page prerequisite before it learns
    // that the receipt points to that very task.
    await expect(page.locator('.list-node').filter({ hasText: 'Task outside this page' })).toContainText('Select to inspect');
    return { reader: result.reader, generation: result.generation, answer };
  }

  async function submitFollowUp(page: Page, id: string, source: string, count: number,
    { cursor, onPage, lost = false }: { cursor: boolean; onPage: boolean; lost?: boolean | 'terminal' }) {
    const path = '/v1/workflows/' + id;
    const posts: Request[] = [];
    let accepted: WorkflowReceipt | undefined;
    if (lost) {
      await page.route('**' + path + '/changes', async route => {
        if (route.request().method() !== 'POST') return route.continue();
        const response = await route.fetch();
        expect(response.ok()).toBe(true);
        accepted = decodeResponse<WorkflowReceipt>(await response.json());
        await route.abort('failed');
      }, { times: 1 });
    }
    const submission = (r: Request) => r.url().endsWith(path + '/changes') && r.method() === 'POST';
    const collect = (r: Request) => { if (submission(r)) posts.push(r); };
    page.on('request', collect);
    const started = performance.now();
    if (lost) {
      const failed = page.waitForEvent('requestfailed', submission);
      await button(page, 'Add task').press('Enter');
      expect((await failed).failure()).toBeTruthy();
      expect(accepted).toBeDefined();
    }
    const terminal = lost === 'terminal' ? await connectInTerminal(page, posts[0], accepted!) : undefined;
    const point = terminal && page.waitForResponse(r => r.request().method() === 'GET'
      && r.url().endsWith(path + '/tasks/' + terminal.answer));
    const recorded = page.waitForResponse(r => r.request().method() === 'POST' &&
      (lost ? r.url().includes('/verify?') : submission(r.request())));
    const next = page.waitForResponse(async r => {
      const url = new URL(r.url());
      return r.request().method() === 'GET' && url.pathname === path && url.searchParams.has('cursor') === cursor
        && decodeResponse<WorkflowReadDto>(await r.json()).task_count === count;
    });
    await button(page, lost ? 'Find submission receipt' : 'Add task').press('Enter');
    const reply = await recorded;
    expect(reply.ok()).toBe(true);
    const receipt = decodeResponse<WorkflowReceipt>(await reply.json());
    const request = reply.request().postDataJSON();
    expect(receipt.workflow_id).toBe(id);
    expect(receipt.request_id).toBe(request.request_id);
    expect(request.changes).toHaveLength(1);
    expect(request.changes[0]).toMatchObject({ kind: 'add', definition: { inputs: { context: { task: source, output: 'final_text' } } } });
    if (lost) expect(receipt).toEqual(accepted);
    const taskId = receipt.aliases[request.changes[0].alias];
    const after = decodeResponse<WorkflowReadDto>(await (await next).json());
    expect(after.tasks.some(t => t.id === taskId)).toBe(onPage);
    expect(after.tasks).toHaveLength(onPage ? 2 : 50);
    if (terminal && point) {
      expect(after.generation).toBeGreaterThanOrEqual(terminal.generation);
      expect(after.tasks.find(t => t.id === terminal.reader)?.dependencies).toEqual([taskId]);
      expect(decodeResponse<TaskReadDto>(await (await point).json()).id).toBe(taskId);
      await expect(page.locator('.list-node[aria-pressed=true]')).toContainText('Task outside this page');
    }
    await expect(panel(page)).toBeFocused();
    await expect(panel(page)).toContainText('Completed');
    await expect(page.getByTestId('task-id')).toHaveText(taskId);
    await button(page, 'Read result').press('Enter');
    await expect(page.getByTestId('result-output')).toContainText('Controlled analysis');
    page.off('request', collect);
    expect(posts).toHaveLength(1);
    expect(posts[0].postDataJSON()).toEqual(request);
    record(root, 'return-' + count + '.json', {
      count, cursor, onPage, lost, receipt: taskId, selected: await page.getByTestId('task-id').textContent(),
      terminal, posts: posts.length, until_result_ms: performance.now() - started,
    });
    return taskId;
  }

  test('tracks each follow-up receipt through CLI recovery, an off-page dependency and the next page', async ({ page }) => {
    const seed = seeds.return_page;
    await connect(page);
    const initial = await workflow(page, seed.workflow);
    expect(initial.tasks).toHaveLength(50);
    expect(initial.task_count).toBe(50);
    const phrase = 'Canvas review';
    const { match: wrong } = await findWorkflow(page, seeds.offpage.title, phrase);
    await wrong.press('Enter');
    await expect(page.getByRole('heading', { name: seeds.offpage.title, level: 1 })).toBeVisible();
    await button(page, 'All workflows').press('Enter');
    await expect(page.getByRole('searchbox')).toHaveValue(phrase);
    await expect(wrong).toBeFocused();
    // The full fixture may place the two titles on separate search pages.
    const { match } = await findWorkflow(page, seed.title, phrase);
    await match.press('Enter');
    await button(page, 'List').press('Enter');
    await page.locator('.list-node').filter({ hasText: 'Original answer' }).press('Enter');
    await button(page, 'Read result').press('Enter');
    await button(page, 'Follow up').press('Enter');
    const prompt = page.getByLabel('What should this task do?');
    await expect(prompt).toBeFocused();
    await prompt.fill('Follow the first answer');
    await button(page, 'All workflows').press('Enter');
    await expect(match).toBeFocused();
    await match.press('Enter');
    await expect(prompt).toHaveValue('Follow the first answer');
    const next = await submitFollowUp(page, seed.workflow, seed.source, 51, { cursor: false, onPage: false, lost: 'terminal' });
    await page.keyboard.press('Escape');
    await expect(button(page, 'View selected task')).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(panel(page)).toBeFocused();
    await expect(page.getByTestId('task-id')).toHaveText(next);
    await button(page, 'Next task page').press('Enter');
    await expect(page.locator('.list-node[aria-pressed=true]')).toContainText('Follow the first answer');
    await button(page, 'Read result').press('Enter');
    await button(page, 'Follow up').press('Enter');
    await expect(prompt).toBeFocused();
    await prompt.fill('Follow the second answer');
    await submitFollowUp(page, seed.workflow, next, 52, { cursor: true, onPage: true });
  });

  test('continues past empty searches and recovers a lost follow-up outside a noninitial task page', async ({ page }) => {
    const seed = seeds.deep_return;
    await connect(page);
    const phrase = 'Deep return match';
    const search = page.getByRole('searchbox');
    const cards = page.locator('.workflow-list');
    const match = cards.getByRole('button').filter({ hasText: seed.title });
    const pages = new Set<string | null>();
    page.on('request', request => {
      const url = new URL(request.url());
      if (request.method() === 'GET' && url.pathname === '/v1/workflows' && url.searchParams.get('search') === phrase) {
        pages.add(url.searchParams.get('cursor'));
      }
    });
    const started = performance.now();
    await search.fill(phrase);
    await search.press('Enter');
    const seek = button(page, 'Find next match');
    await expect(seek).toBeVisible();
    let choices = 0;
    while (choices < 4 && !await match.isVisible()) {
      await seek.press('Enter');
      await expect(seek.or(match)).toBeVisible();
      choices++;
    }
    await expect(match).toBeFocused();
    expect(pages.size).toBeGreaterThanOrEqual(4);
    expect(choices).toBe(Math.ceil((pages.size - 1) / 8));
    record(root, 'return-search.json', { choices, pages: pages.size, until_match_ms: performance.now() - started });
    await match.press('Enter');
    await button(page, 'List').press('Enter');
    await button(page, 'Next task page').press('Enter');
    await page.locator('.list-node').filter({ hasText: 'Original answer' }).press('Enter');
    await expect(page.getByTestId('task-id')).toHaveText(seed.source);
    await button(page, 'Read result').press('Enter');
    await button(page, 'Follow up').press('Enter');
    const prompt = page.getByLabel('What should this task do?');
    await expect(prompt).toBeFocused();
    await prompt.fill('Compare the later answer');
    await submitFollowUp(page, seed.workflow, seed.source, 152, { cursor: true, onPage: false, lost: true });
    await button(page, 'All workflows').press('Enter');
    await expect(search).toHaveValue(phrase);
    await expect(match).toBeFocused();
  });

  async function stageCorrection(page: Page, correction: string) {
    await select(page, 'Historical failed report');
    await panel(page).getByRole('button', { name: 'Use correction for future work', exact: true }).click();
    await page.getByRole('combobox', { name: 'Successful correction', exact: true }).selectOption(correction);
    await page.getByRole('checkbox', { name: 'Future report consumer', exact: true }).check();
    await page.getByRole('button', { name: 'Use selected correction', exact: true }).click();
  }

  test('a historical published output rejects incompatible corrections atomically and redirects future work', async ({ page }, testInfo) => {
    test.setTimeout(120000);
    const seed = seeds.historical;
    await open(page, seed.title);
    const original = await task(page, seed.workflow, seed.original);
    const consumer = await task(page, seed.workflow, seed.consumer);
    expect(original.state).toBe('failed');
    expect(original.definition.outputs.report).toBeUndefined();
    expect(original.result?.outputs.report.available).toBe(true);
    for (const [label, correction] of [['wrong media', seed.wrong_media], ['oversized evidence', seed.oversized]]) {
      await test.step(`refuse ${label} without changing the workflow`, async () => {
        const before = await workflow(page, seed.workflow);
        await stageCorrection(page, correction);
        const rejected = page.waitForResponse((response) => response.url().endsWith(`/workflows/${seed.workflow}/changes`) && response.request().method() === 'POST');
        await apply(page).click();
        expect((await rejected).status()).toBe(400);
        await expect(page.getByRole('alert')).toBeVisible();
        expect((await workflow(page, seed.workflow)).generation).toBe(before.generation);
        expect((await task(page, seed.workflow, seed.consumer)).definition).toEqual(consumer.definition);
        await page.getByRole('button', { name: 'Discard drawing', exact: true }).click();
      });
    }
    await stageCorrection(page, seed.compatible);
    await apply(page).click();
    await expect.poll(async () => (await task(page, seed.workflow, seed.consumer)).state, { timeout: 45000 }).toBe('completed');
    const after = await task(page, seed.workflow, seed.consumer);
    const corrected = await task(page, seed.workflow, seed.compatible);
    expect(after.definition.inputs.report).toMatchObject({ kind: 'task_output', task: seed.compatible, output: 'report' });
    expect(after.frozen?.inputs.report.artifact_id).toBe(corrected.result?.outputs.report.artifact_id);
    const history = await task(page, seed.workflow, seed.original);
    expect(history.state).toBe('failed');
    expect(history.definition).toEqual(original.definition);
    expect(history.result).toEqual(original.result);
    expect(history.frozen).toEqual(original.frozen);
    await page.screenshot({ path: testInfo.outputPath('historical-correction.png'), fullPage: true });
  });

  test('repair and proposal dismissal share one submission without resuming a human wait', async ({ page }, testInfo) => {
    const seed = seeds.proposal;
    await open(page, seed.title);
    const before = await workflow(page, seed.workflow);
    expect(before.pause?.question).toBe(seed.wait_question);
    expect(before.wait_question).toContain('Model actions');
    await page.getByRole('button', { name: 'Workflow', exact: true }).click();
    await panel(page).getByText(/^Capacity & waits/).click();
    await expect(panel(page)).toContainText(seed.wait_question);
    await expect(panel(page)).toContainText(before.wait_question!);
    await expect(panel(page)).toContainText('Proposal from Rejected follow-up proposal');
    await expect(panel(page).locator('dt:text-is("Open proposals") + dd')).toHaveText('1');
    await page.getByRole('button', { name: '+ Add task', exact: true }).click();
    await page.getByLabel('What should this task do?', { exact: true }).fill('Reviewed repair awaiting the separate budget decision');
    await page.getByRole('combobox', { name: 'Model or agent', exact: true }).selectOption(JSON.stringify(['controlled-model', 'model.generate']));
    await select(page, 'Rejected follow-up proposal');
    await page.getByRole('button', { name: 'Dismiss reviewed proposal', exact: true }).click();
    const submitted = page.waitForRequest((request) => request.url().endsWith(`/workflows/${seed.workflow}/changes`) && request.method() === 'POST');
    await apply(page).click();
    const body = (await submitted).postDataJSON() as { changes: Array<{ kind: string }> };
    expect(body.changes.map((change) => change.kind)).toEqual(['add', 'dismiss_admission']);
    await expect.poll(async () => (await workflow(page, seed.workflow)).task_count).toBe(before.task_count + 1);
    const after = await workflow(page, seed.workflow);
    expect(after.pause).toEqual(before.pause);
    expect(after.wait_question).toBeNull();
    expect(after.admissions.find((admission) => admission.task_id === seed.task)?.status).toBe('dismissed');
    const repair = after.tasks.find((item) => item.id !== seed.task)!;
    const queued = await task(page, seed.workflow, repair.id);
    expect(queued.state).toBe('queued');
    expect(queued.frozen).toBeNull();
    await page.getByRole('button', { name: 'Workflow', exact: true }).click();
    await expect(panel(page)).toContainText(seed.wait_question);
    await panel(page).getByText(/^Capacity & waits/).click();
    await expect(panel(page).locator('dt:text-is("Open proposals") + dd')).toHaveText('0');
    await expect(panel(page)).not.toContainText(before.wait_question!);
    await page.screenshot({ path: testInfo.outputPath('proposal-dismissal-wait.png'), fullPage: true });
  });

  test('a partial graph edit preserves its unseen producer and survives clearing the detail cache', async ({ page }, testInfo) => {
    const seed = seeds.offpage;
    await open(page, seed.title);
    const before = await task(page, seed.workflow, seed.consumer);
    await page.getByRole('button', { name: 'Next task page', exact: true }).click();
    await expect(page.locator('.graph-boundary')).toContainText('Showing 10 of 60 tasks');
    await page.getByRole('button', { name: 'Workflow', exact: true }).click();
    const capacity = panel(page).locator('details').filter({ has: page.getByText(/^Capacity & waits/) });
    await capacity.locator('summary').press('Enter');
    for (const [label, expected] of [['Live tasks', '60'], ['Missing required input', '60'], ['Waiting on other tasks', '1'], ['Execution reservations', '60']]) {
      await expect(capacity.locator(`dt:text-is("${label}") + dd`)).toHaveText(expected);
    }
    await page.screenshot({ path: testInfo.outputPath('workflow-capacity-across-pages.png'), fullPage: true });
    await expect(page.locator('.list-node').filter({ hasText: 'Task outside this page' })).toBeVisible();
    await select(page, 'Paged consumer');
    await panel(page).getByRole('button', { name: 'Edit task', exact: true }).click();
    await panel(page).locator('.inspector-connections').getByRole('button').filter({ hasText: 'Required input' }).click();
    await panel(page).getByRole('button', { name: 'Remove connection', exact: true }).click();
    await page.getByRole('button', { name: 'Workflow', exact: true }).click();
    await page.getByRole('button', { name: 'Clear cached details', exact: true }).click();
    await expect(page.locator('.drawing-actions')).toContainText('1 unsaved change');
    await select(page, 'Paged consumer');
    await expect(page.getByLabel('What should this task do?', { exact: true })).toHaveValue(before.definition.instructions);
    await apply(page).click();
    await expect.poll(async () => (await task(page, seed.workflow, seed.consumer)).version).toBe(before.version + 1);
    const after = await task(page, seed.workflow, seed.consumer);
    expect(after.definition.inputs.hold).toBeUndefined();
    expect(after.definition.inputs.result).toEqual(before.definition.inputs.result);
    expect(after.definition.dependencies).toEqual(before.definition.dependencies);
    expect(after.frozen).toBeNull();
    expect((await task(page, seed.workflow, seed.producer)).definition.inputs.hold).toMatchObject({ kind: 'supplied', name: 'review-hold' });
    await page.screenshot({ path: testInfo.outputPath('off-page-preserved-binding.png'), fullPage: true });
  });

  test('a valid scoped actor cannot reuse a restricted source or select an ungranted folder', async ({ page }, testInfo) => {
    const limited = config.a_limited;
    if (!limited) throw new Error('Start a fresh --canvas-cases fixture with the scoped canvas actor.');
    const seed = seeds.denied;
    await open(page, seed.title, limited);
    const before = await workflow(page, seed.workflow);
    const headers = { authorization: `Bearer ${limited.token}`, 'x-milkdrift-daemon': limited.identity };
    const observed = await page.request.get(`${limited.url}/v1/workflows/${seed.workflow}`, { headers });
    expect(observed.ok()).toBe(true);
    const observedText = await observed.text();
    expect(observedText).not.toContain(seed.private_text);
    expect(observedText).not.toContain(seed.artifact_id);
    expect(JSON.parse(observedText).value.supplied_inputs['private-context']).toEqual({ availability: 'restricted', value: null });
    const denied = await page.request.get(`${limited.url}/v1/artifacts/${encodeURIComponent(seed.artifact_id)}`, { headers });
    expect(denied.status()).toBe(404);
    await expect(page.locator('.canvas-list')).toContainText('Access restricted');
    await expect(page.locator('body')).not.toContainText(seed.private_text);

    let submissions = 0;
    page.on('request', (request) => { if (request.method() === 'POST') submissions++; });
    await page.getByRole('button', { name: '+ Add task', exact: true }).click();
    await page.getByLabel('What should this task do?', { exact: true }).fill('Use only the context this connection may access');
    await panel(page).getByText('More actions', { exact: true }).click();
    await page.getByLabel('Task title', { exact: true }).fill('Scoped consumer');
    await page.getByRole('combobox', { name: 'Model or agent', exact: true }).selectOption(JSON.stringify(['controlled-model', 'model.generate']));
    const permissions = panel(page).locator('.task-permissions');
    await permissions.locator(':scope > summary').focus();
    await page.keyboard.press('Enter');
    await expect(permissions).toHaveAttribute('open', '');
    const projects = permissions.locator('details').filter({ has: page.getByText('Daemon files', { exact: true }) });
    await projects.locator('summary').focus();
    await page.keyboard.press('Enter');
    await expect(projects).toHaveAttribute('open', '');
    await expect(panel(page)).toContainText('No native folders are available with this connection’s permissions.');
    await expect(page.getByRole('combobox', { name: 'Daemon folder', exact: true })).toHaveCount(0);
    await expect(page.getByRole('button', { name: 'Allow folder access', exact: true })).toHaveCount(0);
    await page.locator('.canvas-list article').filter({ has: page.locator('.list-node').filter({ hasText: 'Access restricted' }) }).getByRole('button', { name: 'Connect to…', exact: true }).click();
    await page.getByRole('combobox', { name: 'Destination task', exact: true }).selectOption({ label: 'Scoped consumer' });
    await panel(page).getByRole('button', { name: 'Connect', exact: true }).click();
    await expect(page.getByRole('alert')).toContainText('restricted or expired');
    expect(submissions).toBe(0);
    const after = await workflow(page, seed.workflow);
    expect(after.generation).toBe(before.generation);
    expect(after.task_count).toBe(before.task_count);
    expect((await task(page, seed.workflow, seed.task)).frozen).toBeNull();
    await page.screenshot({ path: testInfo.outputPath('scoped-source-refusal.png'), fullPage: true });
  });
});
