import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { expect, type Browser, type Page } from '@playwright/test';
import { decodeResponse, type TaskSessionDto, type WorkflowReceipt } from '../../src/lib/protocol.generated';
import { findWorkflow } from './discovery';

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
    await button(sender, 'Start workflow').click();
    await expect(button(sender, 'Find submission receipt')).toBeVisible();
  } finally { await sender.close(); }
  const disconnected = performance.now();
  visit(root, 'follow');
  const cli = read<{ browser: WorkflowReceipt; cli: WorkflowReceipt }>(root, 'cli-return.json');
  expect(cli.browser).toEqual(accepted);
  const returned = performance.now();
  const fresh = await browser.newPage();
  try {
    await connect(fresh, root, 'a');
    const { match } = await findWorkflow(fresh, goals.cli);
    await match.press('Enter');
    await button(fresh, 'List').press('Enter');
    await button(fresh, 'Workflow').press('Enter');
    const review = fresh.getByRole('region', { name: 'Workflow decisions' });
    await review.getByText('Your recent acceptances', { exact: true }).press('Enter');
    await button(fresh, `Find receipt · generation ${cli.cli.generation} · ${cli.cli.request_id}`).press('Enter');
    await expect(review.getByText(/Receipt confirmed/)).toContainText(cli.cli.workflow_id);
    const select = (name: string) => fresh.getByRole('region', { name: 'Tasks and inputs' })
      .getByRole('button').filter({ has: fresh.getByText(name, { exact: true }) });
    await select(goals.cli).press('Enter');
    await button(fresh, 'Read result').press('Enter');
    await expect(fresh.getByTestId('result-output')).toContainText('A slow display and a slow commit');
    const firstAnswer = performance.now();
    await button(fresh, 'Follow up').press('Enter');
    const prompt = fresh.getByLabel('What should this task do?');
    await expect(prompt).toBeFocused();
    await prompt.fill(goals.question);
    const added = fresh.waitForResponse(response => response.request().method() === 'POST' && response.url().endsWith('/changes'));
    await button(fresh, 'Add task').press('Enter');
    const response = await added;
    expect(response.ok()).toBe(true);
    const receipt = decodeResponse<WorkflowReceipt>(await response.json());
    expect(receipt.workflow_id).toBe(cli.cli.workflow_id);
    record(root, 'browser-follow.json', receipt);
    await button(fresh, 'List').press('Enter');
    await expect(select(goals.question)).toContainText('completed');
    await select(goals.question).press('Enter');
    await button(fresh, 'Read result').press('Enter');
    await expect(fresh.getByTestId('result-output')).toContainText('first paint of that revision');
    record(root, 'browser-return.json', {
      send_until_disconnect_ms: disconnected - started, discovery_until_answer_ms: firstAnswer - returned,
      follow_up_until_result_ms: performance.now() - firstAnswer,
    });
  } finally { await fresh.close(); }
  visit(root, 'investigate');
}
