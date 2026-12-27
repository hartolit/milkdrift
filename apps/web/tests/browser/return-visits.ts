import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { expect, type Browser, type Page, type Request } from '@playwright/test';
import { decodeResponse, type TaskSessionDto, type WorkflowReceipt } from '../../src/lib/protocol.generated';

export function record(root: string, file: string, observation: unknown) {
  writeFileSync(join(root, file), JSON.stringify(observation), { flag: 'wx', mode: 0o600 });
}

export function read<T>(root: string, file: string): T {
  return JSON.parse(readFileSync(join(root, file), 'utf8')) as T;
}

export function visit(root: string, step: string) {
  const { MILKDRIFT_CONNECTED: driver, MILKDRIFT_CLI: cli } = process.env;
  if (!driver || !cli) throw new Error('Supply the absolute MILKDRIFT_CONNECTED and MILKDRIFT_CLI binary paths.');
  execFileSync(driver, ['visit', '--root', root, '--cli', cli, step], { timeout: 125_000 });
}

export function button(page: Page, name: string) {
  return page.getByRole('button', { name, exact: true });
}

export async function connect(page: Page, root: string, name: string, credential = 'operator') {
  const daemon = read<Record<string, { url: string; identity: string }>>(root, 'browser.json')[name];
  await page.goto('/');
  await button(page, 'Add daemon connection').click();
  await page.getByLabel('Daemon URL').fill(daemon.url);
  const chooser = page.waitForEvent('filechooser');
  await button(page, 'Use a local token file').click();
  await (await chooser).setFiles(join(root, 'credentials-' + name, credential + '.token'));
  await expect(page.getByText(/Token file selected/)).toBeVisible();
  const sessionRead = page.waitForResponse((response) =>
    response.url() === new URL(daemon.url).origin + '/v1/session' && response.request().method() === 'GET');
  await button(page, 'Connect').click();
  const session = decodeResponse<TaskSessionDto>(await (await sessionRead).json());
  expect(session.daemon_id).toBe(daemon.identity);
  await expect(page.getByRole('heading', { name: 'Your workflows' })).toBeVisible();
  return session;
}

async function revoke(browser: Browser, root: string) {
  const page = await browser.newPage();
  try {
    await connect(page, root, 'a', 'visitor');
    await button(page, 'New workflow').click();
    await page.getByLabel('What should this task do?').fill('Private draft for the departing visitor');
    const driver = process.env.MILKDRIFT_CONNECTED;
    if (!driver) throw new Error('Missing MILKDRIFT_CONNECTED');
    execFileSync(driver, ['control', '--root', root, 'revoke-visitor'], { timeout: 10_000 });
    await expect.poll(() => existsSync(join(root, 'visitor-revoked')), { timeout: 45_000 }).toBe(true);
    await expect(page.getByRole('alert')).toContainText('Authenticate again');
    await expect(page.getByLabel('What should this task do?')).toHaveCount(0);
    await expect(page.getByText('Private draft for the departing visitor')).toHaveCount(0);
  } finally { await page.close(); }
}

export async function exchange(browser: Browser, root: string) {
  const goals = read<{ browser: string; cli: string; question: string }>(root, 'goals.json');
  await revoke(browser, root);
  visit(root, 'start');
  const sender = await browser.newPage();
  const started = performance.now();
  let accepted!: WorkflowReceipt;
  try {
    await connect(sender, root, 'a');
    await button(sender, 'New workflow').click();
    await sender.getByLabel('What should this task do?').fill(goals.browser);
    await sender.getByRole('combobox', { name: 'Model or agent', exact: true }).selectOption(JSON.stringify(['controlled-model', 'model.generate']));
    const chooser = sender.waitForEvent('filechooser');
    await button(sender, 'Attach file').click();
    await (await chooser).setFiles(join(root, 'delay-report.txt'));
    await expect(sender.getByRole('complementary', { name: 'Selected item' })).toContainText('A captured file');
    await sender.route('**/v1/workflows', async route => {
      if (route.request().method() !== 'POST') return route.continue();
      record(root, 'browser-request.json', route.request().postDataJSON());
      const response = await route.fetch();
      expect(response.ok()).toBe(true);
      accepted = decodeResponse<WorkflowReceipt>(await response.json());
      await route.abort('failed');
    });
    const submission = (request: Request) => request.method() === 'POST' && request.url().endsWith('/v1/workflows');
    let attempts = 0;
    sender.on('request', request => { if (submission(request)) attempts++; });
    const lost = sender.waitForEvent('requestfailed', submission);
    await button(sender, 'Start workflow').click();
    expect((await lost).failure()).toBeTruthy();
    await expect(button(sender, 'Find submission receipt')).toBeVisible();
    expect(attempts).toBe(1);
  } finally { await sender.close(); }
  const disconnected = performance.now();
  visit(root, 'follow');
  const cli = read<{ browser: WorkflowReceipt; cli: WorkflowReceipt }>(root, 'cli-return.json');
  expect(cli.browser).toEqual(accepted);
  const returned = performance.now();
  const fresh = await browser.newPage();
  try {
    await connect(fresh, root, 'a');
    const connected = performance.now();
    const actions: { choice: string; elapsed_ms: number }[] = [];
    async function choose(choice: string, control = button(fresh, choice)) {
      await control.press('Enter');
      actions.push({ choice, elapsed_ms: performance.now() - connected });
    }
    let changes = 0;
    fresh.on('request', request => {
      if (request.method() === 'POST' && request.url().endsWith('/changes')) changes++;
    });
    // Both clients asked about the same report. Recover by the retained
    // answer, then distinguish the two matches without retyping the query.
    const phrase = 'A slow display and a slow commit';
    const search = fresh.getByRole('searchbox');
    const match = (title: string) => fresh.locator('.workflow-list').getByRole('button')
      .filter({ has: fresh.getByRole('heading', { name: title, exact: true }) });
    const result = match(goals.cli);
    await search.fill(phrase);
    const matches = fresh.waitForResponse(response => {
      const url = new URL(response.url());
      return response.request().method() === 'GET' && url.pathname === '/v1/workflows' && url.searchParams.get('search') === phrase;
    });
    await choose('Search by answer', search);
    expect((await matches).ok()).toBe(true);
    await expect(result).toBeVisible();
    await expect(fresh.locator('.workflow-list')).toHaveAccessibleDescription(
      '2 matches on this page for “' + phrase + '”. A match can appear in the summary, a task or a retained result. Expired task details are outside the search.');
    const answerOnCard = (await result.innerText()).includes(phrase);
    const wrong = match(goals.browser);
    await choose('Open wrong match', wrong);
    await expect(fresh.getByRole('heading', { level: 1, name: goals.browser, exact: true })).toBeVisible();
    await choose('All workflows');
    await expect(search).toHaveValue(phrase);
    await expect(wrong).toBeVisible();
    await expect(wrong).toBeFocused();
    const choiceRestored = await wrong.evaluate(element => element === document.activeElement);
    await choose('Open original request', result);
    await expect(fresh.getByRole('heading', { level: 1, name: goals.cli, exact: true })).toBeVisible();
    await choose('List');
    await choose('Workflow');
    const review = fresh.getByRole('region', { name: 'Workflow decisions' });
    await choose('Recent acceptances', review.getByText('Your recent acceptances', { exact: true }));
    await choose('Find receipt', button(fresh, `Find receipt · generation ${cli.cli.generation} · ${cli.cli.request_id}`));
    await expect(review.getByText(/Receipt confirmed/)).toContainText(cli.cli.workflow_id);
    const select = (name: string) => fresh.getByRole('region', { name: 'Tasks and inputs' })
      .getByRole('button').filter({ has: fresh.getByText(name, { exact: true }) });
    await choose('Select original task', select(goals.cli));
    await choose('Read result');
    await expect(fresh.getByTestId('result-output')).toContainText(phrase);
    const firstAnswer = performance.now();
    await choose('Follow up');
    const prompt = fresh.getByLabel('What should this task do?');
    await expect(prompt).toBeFocused();
    await prompt.fill(goals.question);
    await choose('All workflows');
    await expect(search).toHaveValue(phrase);
    await choose('Return to draft', result);
    await expect(prompt).toHaveValue(goals.question);
    await expect(select(goals.question)).toHaveAttribute('aria-pressed', 'true');
    expect(changes).toBe(0);
    const added = fresh.waitForResponse(response => response.request().method() === 'POST' && response.url().endsWith('/changes'));
    await choose('Add task');
    const response = await added;
    expect(response.ok()).toBe(true);
    const receipt = decodeResponse<WorkflowReceipt>(await response.json());
    expect(receipt.workflow_id).toBe(cli.cli.workflow_id);
    record(root, 'browser-follow.json', receipt);
    await expect(button(fresh, 'List')).toHaveAttribute('aria-pressed', 'true');
    await expect(select(goals.question)).toContainText('completed');
    await expect(select(goals.question)).toHaveAttribute('aria-pressed', 'true');
    await expect(fresh.getByRole('complementary', { name: 'Selected item' })).toBeFocused();
    const selected = await select(goals.question).getAttribute('aria-pressed') === 'true';
    await choose('Read result');
    await expect(fresh.getByTestId('result-output')).toContainText('first paint of that revision');
    expect(changes).toBe(1);
    record(root, 'browser-return.json', {
      send_until_disconnect_ms: disconnected - started, discovery_until_answer_ms: firstAnswer - returned,
      follow_up_until_result_ms: performance.now() - firstAnswer,
    });
    record(root, 'return-choices.json', {
      connect_ms: connected - returned, actions, answer_on_card: answerOnCard, focus_on_return: choiceRestored,
      selected_after_submission: selected, submitted_changes: changes,
    });
  } finally { await fresh.close(); }
  visit(root, 'investigate');
}
