import { readFileSync } from 'node:fs';
import { basename } from 'node:path';
import { expect, test } from '@playwright/test';
import type { Page } from '@playwright/test';
import type { MethodReceiptDto, StorageIncreaseReceipt, TaskSessionDto, WorkflowGrantDto, WorkflowPauseDto, WorkflowReadDto, WorkflowReceipt } from '../../src/lib/protocol.generated';
import { findWorkflow, matchingTitles } from './discovery';

interface DaemonFixture { url: string; identity: string; token: string }
interface BrowserFixture {
  a: DaemonFixture;
  b: DaemonFixture;
  a_renewer?: DaemonFixture;
  b_renewer?: DaemonFixture;
  a_storage?: DaemonFixture;
  a_project?: DaemonFixture & { folder: string };
  a_method: DaemonFixture;
  b_retention?: DaemonFixture;
  grant_review?: {
    workflow: string;
    title: string;
    pause: WorkflowPauseDto;
    previous: WorkflowGrantDto;
    issued: WorkflowGrantDto;
  };
  capability: string;
  input_a: string;
  input_b: string;
  expect_a?: string[];
  expect_b?: string[];
  model_capability?: string;
  model_expect?: string[];
  planning_capability?: string;
  planning_expect?: string[];
}

const path = process.env.MILKDRIFT_BROWSER_CONFIG;
if (!path) throw new Error('Set MILKDRIFT_BROWSER_CONFIG to the private browser.json produced by the Rust connected-task evidence harness.');
const config = JSON.parse(readFileSync(path, 'utf8')) as BrowserFixture;

async function openDaemonNavigation(page: Page) {
  const navigation = page.getByRole('button', { name: 'Workspace navigation', exact: true });
  if (await navigation.isVisible() && await navigation.getAttribute('aria-expanded') === 'false') await navigation.click();
}

async function openSavedConnections(page: Page) {
  await openDaemonNavigation(page);
  const saved = page.locator('.saved-connections');
  if (await saved.getAttribute('open') === null) await saved.getByText('Saved connections', { exact: true }).click();
}

async function connect(page: Page, daemon: DaemonFixture, heading = 'Your workflows') {
  await openDaemonNavigation(page);
  await page.getByRole('button', { name: 'Add daemon connection' }).click();
  await page.getByLabel('Daemon URL').fill(daemon.url);
  await page.getByLabel('Bearer credential').fill(daemon.token);
  await page.getByRole('button', { name: 'Connect', exact: true }).click();
  await expect(page.getByRole('heading', { name: heading, exact: true })).toBeVisible();
}

const esc = (value: string) => value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
const inspector = (page: Page) => page.getByRole('complementary', { name: 'Selected item', exact: true });
const taskNode = (page: Page, title: string) => page.locator('.graph-node.task').filter({ has: page.locator('strong').filter({ hasText: new RegExp(`^${esc(title)}(?: · Task \\d+)?$`) }) });
const instructions = (page: Page) => page.getByLabel('What should this task do?', { exact: true });
const apply = (page: Page) => page.locator('.drawing-actions').getByRole('button', { name: /^(Start workflow|Run task|Send follow-up|Run correction|Apply changes)$/ });

async function chooseAgent(page: Page, id = config.model_capability!, operation = 'model.generate') {
  await page.getByRole('combobox', { name: 'Model or agent', exact: true }).selectOption(JSON.stringify([id, operation]));
}
async function closeDetails(page: Page) {
  const close = inspector(page).getByRole('button', { name: 'Close details', exact: true });
  if (await close.count()) await close.click();
}
async function selectTask(page: Page, title: string) {
  await expect(page.getByRole('button', { name: 'New task', exact: true })).toBeEnabled();
  await closeDetails(page);
  await page.getByRole('button', { name: 'Canvas', exact: true }).click();
  await page.getByRole('button', { name: 'Fit', exact: true }).click();
  await taskNode(page, title).locator('.node-content').click();
}
async function addTask(page: Page, title: string, id = config.model_capability!, operation = 'model.generate') {
  await page.getByRole('button', { name: 'New task', exact: true }).click();
  await describeTask(page, title, id, operation);
}
async function describeTask(page: Page, title: string, id: string, operation: string) {
  await instructions(page).fill(title);
  await chooseAgent(page, id, operation);
}
async function newTask(page: Page, title: string, id = config.model_capability!, operation = 'model.generate') {
  await openDaemonNavigation(page);
  await page.getByRole('button', { name: 'New workflow', exact: true }).click();
  await expect(instructions(page)).toBeFocused();
  await describeTask(page, title, id, operation);
}
async function attach(page: Page, file: string | { name: string; mimeType: string; buffer: Buffer }) {
  const selected = page.waitForEvent('filechooser');
  await inspector(page).getByRole('button', { name: 'Attach file', exact: true }).click();
  await (await selected).setFiles(file);
  await expect(inspector(page)).toContainText(typeof file === 'string' ? basename(file) : file.name);
  await expect(instructions(page)).toBeVisible();
}
async function addText(page: Page, text: string) {
  await inspector(page).getByRole('button', { name: '+ Add input', exact: true }).click();
  await page.getByLabel('Input text', { exact: true }).fill(text);
}
async function fillTask(page: Page, title: string, inputPath: string, deferred = false) {
  await newTask(page, title, config.capability, 'process.execute');
  if (deferred) {
    await inspector(page).locator('summary').filter({ hasText: /^More actions$/ }).focus();
    await page.keyboard.press('Enter');
    await expect(inspector(page).locator('details').filter({ has: page.locator('summary', { hasText: /^More actions$/ }) })).toHaveAttribute('open', '');
    await page.getByRole('button', { name: 'Wait for a required input', exact: true }).click();
  } else await attach(page, inputPath);
  await selectTask(page, title);
}
async function submit(page: Page, title: string, inputPath: string, deferred = false) {
  await fillTask(page, title, inputPath, deferred);
  await apply(page).click();
  await expect(page.getByRole('heading', { name: title, level: 1, exact: true })).toBeVisible();
}
async function waitState(page: Page, title: string, state: string) {
  await expect(taskNode(page, title).and(page.locator('.graph-node.task:not(.is-draft)')).locator('.node-state')).toContainText(state, { timeout: 45000 });
}
async function result(page: Page, title: string) {
  await waitState(page, title, 'completed');
  await selectTask(page, title);
  await page.getByRole('button', { name: 'Read result', exact: true }).click();
  return page.getByTestId('result-output');
}
async function waitMissing(page: Page, title: string) {
  await selectTask(page, title);
  await expect(inspector(page)).toContainText('Waiting for a required input');
  // The detail read can precede the workflow generation that recorded this readiness reason.
  await expect(taskNode(page, title).locator('.node-description')).toHaveText('Waiting for a required input');
}
async function supply(page: Page, inputPath: string) {
  await closeDetails(page);
  await page.getByRole('button', { name: 'Fit', exact: true }).click();
  await page.locator('.graph-node.source .node-content').filter({ hasText: 'Missing required input' }).click();
  await page.getByLabel('Replacement text', { exact: true }).fill(readFileSync(inputPath, 'utf8'));
  await page.getByRole('button', { name: 'Supply input', exact: true }).click();
}
async function selectWorkflow(page: Page, title: string) {
  await openDaemonNavigation(page);
  await page.getByRole('navigation', { name: 'Recent workflows', exact: true }).getByRole('button', { name: new RegExp(esc(title)) }).click();
  await expect(page.getByRole('heading', { name: title, level: 1, exact: true })).toBeVisible();
}
async function discoverWorkflow(page: Page, title: string) {
  await openDaemonNavigation(page);
  await page.getByRole('button', { name: 'All workflows', exact: true }).click();
  const { match } = await findWorkflow(page, title);
  await match.click();
}
async function createSimpleWorkflow(page: Page, title: string) {
  await newTask(page, title);
  await apply(page).click();
  await waitState(page, title, 'completed');
}
async function workflowDecision(page: Page, decision: 'wait' | 'continue', question = '') {
  await expect(page.getByRole('button', { name: 'New task', exact: true })).toBeEnabled();
  await page.getByRole('button', { name: 'Workflow', exact: true }).click();
  const submitted = page.waitForResponse((response) => response.request().method() === 'POST' && response.url().endsWith('/changes'));
  if (decision === 'wait') {
    await page.getByRole('button', { name: 'Wait for a decision', exact: true }).click();
    await page.getByLabel('What needs a decision?', { exact: true }).fill(question);
    await page.getByRole('button', { name: 'Wait for this decision', exact: true }).click();
  } else await page.getByRole('button', { name: 'Resume workflow', exact: true }).click();
  expect((await submitted).ok()).toBe(true);
  await expect(page.getByRole('region', { name: 'Workflow pause', exact: true })).toHaveCount(decision === 'wait' ? 1 : 0);
  await expect(page.getByRole('button', { name: 'New task', exact: true })).toBeEnabled();
}
async function connectNodes(page: Page, source: string, destination: string, outcome = false) {
  await closeDetails(page);
  await page.getByRole('button', { name: 'Fit', exact: true }).click();
  await page.getByRole('button', { name: `Connect from ${source}`, exact: true }).click();
  await page.getByRole('combobox', { name: 'Destination task', exact: true }).selectOption({ label: destination });
  if (outcome) await page.getByLabel('Use the outcome even if it fails', { exact: true }).check();
  else if (await page.getByRole('combobox', { name: 'Result to use', exact: true }).count()) {
    const select = page.getByRole('combobox', { name: 'Result to use', exact: true });
    const choices = await select.locator('option:not([disabled])').all();
    expect(choices.length).toBeGreaterThan(1);
    await select.selectOption(await choices[1].getAttribute('value') ?? '');
  }
  await inspector(page).getByRole('button', { name: 'Connect', exact: true }).click();
}

test('a project owner recovers registration and reviews current access with a second client', async ({ page, browser }, testInfo) => {
  const owner = config.a_project;
  await page.goto('/');
  if (process.platform !== 'linux') {
    await connect(page, config.a);
    await newTask(page, 'Check file tool availability', config.planning_capability!);
    await inspector(page).getByText('Tools & autonomy', { exact: true }).click();
    await expect(inspector(page).getByText('Daemon files', { exact: true })).toHaveCount(0);
    await expect(inspector(page).getByRole('button', { name: 'Allow folder access' })).toHaveCount(0);
    await expect(inspector(page).getByLabel('Daemon folder')).toHaveCount(0);
    return;
  }
  if (!owner || !config.planning_capability) throw new Error('The Linux canvas fixture must supply a_project and planning_capability.');
  await connect(page, owner);
  const projects = (client: Page) => client.getByRole('button', { name: 'Projects', exact: true });
  const button = (client: Page, name: string) => client.getByRole('button', { name, exact: true });
  const selectFolder = async (name: string) => {
    await button(page, 'Browse permitted folders').click();
    await page.getByRole('button', { name: /^project-a →/ }).click();
    await button(page, `Use ${name}`).click();
    await expect(page.getByLabel('Existing daemon folder')).toHaveValue(`${owner.folder}/${name}`);
    await expect(page.getByLabel('Allow project changes')).not.toBeChecked();
  };
  await projects(page).click();
  await expect(page.getByLabel('Execution environment')).toHaveValue('host');
  await expect(page.getByText('No Podman worker is offered for project folders on this connection.')).toBeVisible();
  await expect(page.getByRole('option', { name: /Podman worker/ })).toHaveCount(0);
  await selectFolder('spare');
  const assistant = page.getByRole('combobox', { name: 'Tool assistant', exact: true });
  await expect(assistant).toHaveValue('');
  const reader = assistant.locator('option').filter({ hasText: config.planning_capability });
  await assistant.selectOption({ label: await reader.innerText() });
  await expect(page.getByText(/read the project folder directly/)).toBeVisible();
  let requests = 0;
  await page.route('**/v1/project-commands', async (route) => {
    if (route.request().method() !== 'POST') return route.continue();
    requests++;
    const response = await route.fetch();
    expect(response.ok()).toBe(true);
    await route.abort('failed');
  });
  await button(page, 'Attach project').click();
  await button(page, 'Find project receipt').click();
  await expect(page.getByText('Saved spare at generation 1.')).toBeVisible();
  expect(requests).toBe(1);
  await page.unroute('**/v1/project-commands');
  await expect(assistant.locator('option:checked')).toContainText(config.planning_capability);
  await assistant.selectOption('');
  await button(page, 'Save project settings').click();
  await expect(page.getByText('Saved spare at generation 2.')).toBeVisible();
  await expect(assistant.locator('option:checked')).toHaveText('Off');
  await page.getByText('Unregister project', { exact: true }).click();
  await button(page, 'Unregister unused project').click();
  await expect(page.getByText(/Registration removed/)).toBeVisible();
  await selectFolder('workshop');
  await expect(button(page, 'Use spare')).toBeVisible();
  await button(page, 'Attach project').click();
  await expect(page.getByText('Saved workshop at generation 1.')).toBeVisible();
  await page.getByLabel('Project name').fill('Browser measurements');
  await button(page, 'Rename project').click();
  await expect(page.getByText('Saved Browser measurements at generation 2.')).toBeVisible();
  const title = 'Read the project brief';
  await button(page, 'New workflow in this project').click();
  await expect(instructions(page)).toBeFocused();
  await expect(page.getByLabel('Workflow project').locator('option:checked')).toHaveText('Browser measurements');
  await page.setViewportSize({ width: 390, height: 730 });
  await button(page, 'Review project access').click();
  await expect(instructions(page)).toBeFocused();
  await expect(page.getByRole('alert')).toContainText('Describe what this task should do.');
  await instructions(page).click({ trial: true });
  await describeTask(page, title, config.planning_capability, 'model.generate');
  await expect(page.getByLabel('Task access').locator('option', { hasText: 'Podman worker' })).toHaveCount(0);
  await button(page, 'Review project access').click();
  await expect(inspector(page)).toContainText('Effective access · Read only');
  await expect(inspector(page)).toBeFocused();
  await expect(button(page, 'Start workflow')).toBeInViewport({ ratio: 1 });
  await expect(page.locator('.graph-surface')).toBeHidden();
  await page.setViewportSize({ width: 1280, height: 720 });
  const other = await browser.newPage();
  try {
    await other.goto('/');
    await connect(other, owner);
    await projects(other).click();
    await other.getByRole('combobox', { name: 'Project', exact: true }).selectOption({ label: 'Browser measurements' });
    await other.getByLabel('Allow project changes').check();
    await button(other, 'Save project settings').click();
    await expect(other.getByText('Saved Browser measurements at generation 3.')).toBeVisible();
    await expect(inspector(page)).toContainText('Project settings changed');
    await button(page, 'Back to draft').click();
    await expect(instructions(page)).toBeFocused();
    await expect(instructions(page)).toHaveValue(title);
    await page.getByRole('combobox', { name: 'Task access', exact: true }).selectOption('read');
    await button(page, 'Review project access').click();
    await expect(inspector(page)).toContainText('Effective access · Read only');
    await expect(inspector(page)).toContainText(`Read · ${owner.folder}/workshop`);
    await expect(inspector(page)).toContainText('generation 3');
    await expect(inspector(page)).not.toContainText('Write files');
    await page.screenshot({ path: testInfo.outputPath('project-review.png'), fullPage: true });
    await button(page, 'Start workflow').click();
    await expect(await result(page, title)).toContainText('Measured browser refresh');
    await button(other, 'All workflows').click();
    await other.getByLabel('Filter by project').selectOption({ label: 'Browser measurements' });
    await (await findWorkflow(other, title)).match.click();
    await button(other, 'Read result').click();
    await expect(inspector(other)).toContainText('Accepted project access · Read only');
    await button(other, 'Follow up on this answer').click();
    await expect(other.getByRole('combobox', { name: 'Task access', exact: true })).toHaveValue('none');
    await chooseAgent(other);
    const next = 'Summarize the measurement';
    await instructions(other).fill(next);
    await button(other, 'Review project access').click();
    await expect(inspector(other)).toContainText('No project folder access');
    const sent = other.waitForRequest(request => request.method() === 'POST' && request.url().endsWith('/changes'));
    await button(other, 'Send follow-up').click();
    expect((await sent).postDataJSON().changes[0].definition).toMatchObject({
      execution: { kind: 'explicit', expected_generation: 3, tools: [], access: 'none' }, tools: [], paths: [], actions: null,
    });
    await waitState(other, next, 'completed');
    await connect(page, config.a);
    await expect(projects(page)).toHaveCount(0);
    await expect(page.getByLabel('Filter by project')).toHaveCount(0);
    await expect(page.locator('body')).not.toContainText(owner.folder);
  } finally { await other.close(); }
});

test('a real uploaded project produces discoverable input-dependent results after the browser closes', async ({ browser }, testInfo) => {
  const title = `Cargo analysis ${Date.now()}`;
  const first = await browser.newContext();
  const initial = await first.newPage();
  await initial.goto('/'); await connect(initial, config.a);
  await submit(initial, title, config.input_a);
  await waitState(initial, title, 'running');
  await first.close();
  const fresh = await browser.newContext();
  const page = await fresh.newPage();
  await page.goto('/');
  expect(await page.evaluate(() => localStorage.length)).toBe(0);
  await connect(page, config.a); await discoverWorkflow(page, title);
  await page.getByRole('button', { name: 'Read result', exact: true }).click({ timeout: 45000 });
  const output = page.getByTestId('result-output');
  await expect(inspector(page).locator('.result-preview')).toHaveCount(0);
  for (const text of config.expect_a ?? ['dependencies']) await expect(output).toContainText(text);
  const firstResult = await output.innerText();
  await page.getByRole('button', { name: 'Hide result', exact: true }).click();
  await expect(output).toHaveCount(0); await page.keyboard.press('Enter');
  await expect(output).toHaveText(firstResult);
  await page.screenshot({ path: testInfo.outputPath('desktop-result.png'), fullPage: true });
  const varied = `${title} varied`;
  await submit(page, varied, config.input_b);
  const other = await result(page, varied);
  for (const text of config.expect_b ?? ['dependencies']) await expect(other).toContainText(text);
  expect(await other.innerText()).not.toBe(firstResult);
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(other).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await page.screenshot({ path: testInfo.outputPath('phone-result.png'), fullPage: true });
  await closeDetails(page);
  await page.getByRole('button', { name: 'List', exact: true }).click();
  await expect(page.locator('.canvas-list')).toContainText('completed');
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await connect(page, config.b);
  await page.getByRole('searchbox').fill(title); await page.getByRole('button', { name: 'Search', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'No matching workflows', exact: true })).toBeVisible();
  await openSavedConnections(page); await page.getByRole('button', { name: /^Studio A/ }).click();
  await expect(page.getByRole('heading', { name: varied, level: 1, exact: true })).toBeVisible();
  const persisted = await page.evaluate(() => JSON.stringify({ local: { ...localStorage }, session: { ...sessionStorage } }));
  expect(persisted).not.toContain(config.a.token); expect(persisted).not.toContain(config.b.token);
  await openDaemonNavigation(page); await page.getByRole('button', { name: 'Disconnect', exact: true }).click();
  await expect(page.locator('.graph-surface')).toHaveCount(0);
  await fresh.close();
});

test('a queued missing-input task can be edited and repaired through the same inspector', async ({ page }) => {
  const title = `Queued Cargo ${Date.now()}`;
  await page.goto('/'); await connect(page, config.a); await submit(page, title, config.input_b, true);
  await waitMissing(page, title);
  await page.getByRole('button', { name: 'Edit task', exact: true }).click();
  await instructions(page).fill('Inspect only the captured runtime Cargo manifest and report its actual dependency names.');
  await apply(page).click();
  await waitMissing(page, title);
  await expect(inspector(page)).toContainText('Inspect only the captured runtime Cargo manifest');
  await supply(page, config.input_b); await apply(page).click();
  await expect(page.getByRole('button', { name: 'New task', exact: true })).toBeEnabled();
  if (await page.getByRole('button', { name: 'Refresh workflow for review', exact: true }).isVisible()) {
    await page.getByRole('button', { name: 'Refresh workflow for review', exact: true }).click(); await apply(page).click();
  }
  const output = await result(page, title);
  for (const text of config.expect_b ?? ['dependencies']) await expect(output).toContainText(text);
  await expect(page.getByRole('button', { name: 'Edit task', exact: true })).toHaveCount(0);
});

test('the left inspector preserves a long-title draft, keyboard focus and enlarged phone text', async ({ page }, testInfo) => {
  const title = `Animation research across rendering, learned motion, training data and validation ${Date.now()}`;
  const draft = 'Keep this unsaved instruction while inspecting the same queued work on a narrow screen.';
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.goto('/'); await connect(page, config.a); await submit(page, title, config.input_a, true);
  await waitMissing(page, title); await page.getByRole('button', { name: 'Edit task', exact: true }).click();
  await instructions(page).fill(draft);
  const [side, canvas] = await Promise.all([inspector(page).boundingBox(), page.locator('.graph-surface').boundingBox()]);
  expect(side!.x).toBeLessThan(canvas!.x + canvas!.width / 2);
  expect(side!.width).toBeLessThan(canvas!.width);
  expect(side!.x + side!.width).toBeLessThanOrEqual(canvas!.x + 1);
  await expect(page.getByRole('button', { name: 'Expand details' })).toHaveCount(0);
  await page.screenshot({ path: testInfo.outputPath('left-inspector-desktop.png'), fullPage: true });
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await expect.poll(async () => {
    const graph = await page.locator('.graph-surface').boundingBox(), editor = await inspector(page).boundingBox();
    return !!graph && !!editor && graph.height > 120 && graph.y + graph.height <= editor.y + 1;
  }).toBe(true);
  const beforeSheet = await page.locator('.graph-plane').getAttribute('style');
  await page.getByRole('button', { name: 'Expand details' }).click();
  await expect(page.locator('.graph-surface')).toBeHidden();
  await expect(page.locator('.canvas-view')).toHaveCSS('display', 'none');
  await expect(instructions(page)).toHaveValue(draft);
  await page.screenshot({ path: testInfo.outputPath('phone-task-sheet.png'), fullPage: true });
  await page.getByRole('button', { name: 'Back to canvas', exact: true }).click();
  await expect(page.locator('.graph-surface')).toBeVisible();
  expect(await page.locator('.graph-plane').getAttribute('style')).toBe(beforeSheet);
  await expect(instructions(page)).toHaveValue(draft);
  await instructions(page).focus(); await page.keyboard.press('Escape');
  await expect(taskNode(page, title).locator('.node-content')).toBeFocused();
  await expect(instructions(page)).toHaveCount(0);
  await page.keyboard.press('Enter'); await expect(instructions(page)).toHaveValue(draft);
  const textSize = await instructions(page).evaluate((element) => parseFloat(getComputedStyle(element).fontSize));
  await page.evaluate(() => { document.documentElement.style.fontSize = '200%'; });
  await expect.poll(() => instructions(page).evaluate((element) => parseFloat(getComputedStyle(element).fontSize))).toBeGreaterThan(textSize * 1.9);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await expect(instructions(page)).toHaveValue(draft);
  for (const control of await page.locator('.canvas-toolbar-actions button, .drawing-actions button, .canvas-view-tabs button, .camera-controls button, .canvas-connections > summary').all()) {
    const box = await control.boundingBox(); expect(box).toBeTruthy(); expect(box!.x).toBeGreaterThanOrEqual(0); expect(box!.x + box!.width).toBeLessThanOrEqual(390);
    expect(await control.evaluate((element) => { const bounds = element.getBoundingClientRect(); const hit = document.elementFromPoint(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2); return hit === element || element.contains(hit); })).toBe(true);
  }
  await page.screenshot({ path: testInfo.outputPath('left-inspector-enlarged-phone.png'), fullPage: true });
});

test('queued cancellation permits linked correction without inventing original execution times', async ({ page }) => {
  const title = `Queued stop ${Date.now()}`;
  await page.goto('/'); await connect(page, config.a); await submit(page, title, config.input_a, true);
  await waitMissing(page, title);
  await page.getByRole('button', { name: 'Request stop', exact: true }).click();
  await waitState(page, title, 'stopped'); await selectTask(page, title);
  await page.getByText('Timing & history', { exact: true }).click(); await expect(inspector(page)).toContainText('Not started');
  await page.getByRole('button', { name: 'Create correction', exact: true }).click();
  await inspector(page).getByText('More actions', { exact: true }).click();
  await page.getByLabel('Task title', { exact: true }).fill(`Correction ${title}`);
  await instructions(page).fill('Correct the stopped analysis using the newly supplied manifest.');
  await supply(page, config.input_a);
  const request = page.waitForRequest((r) => r.method() === 'POST' && r.url().endsWith('/changes'));
  await apply(page).click();
  const accepted = (await request).postDataJSON();
  expect(accepted.changes.find((change: { kind: string }) => change.kind === 'add').definition.corrective_of).toBeTruthy();
  await result(page, `Correction ${title}`);
  await selectTask(page, title); await page.getByText('Timing & history', { exact: true }).click();
  await expect(inspector(page)).toContainText('Not started');
  await expect(taskNode(page, title)).toContainText('stopped');
});

test('an invalid supplied manifest leaves a readable failed task and blocked workflow', async ({ page }, testInfo) => {
  const title = `Invalid manifest ${Date.now()}`;
  await page.goto('/'); await connect(page, config.a); await newTask(page, title, config.capability, 'process.execute');
  await attach(page, { name: 'Broken.toml', mimeType: 'text/plain', buffer: Buffer.from('[package\nname = "unfinished manifest"\n') });
  await apply(page).click(); await waitState(page, title, 'failed'); await selectTask(page, title);
  await expect(inspector(page).getByText('Failed', { exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Create correction', exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Edit task', exact: true })).toHaveCount(0);
  await page.screenshot({ path: testInfo.outputPath('failed-task-desktop.png'), fullPage: true });
  await page.getByRole('button', { name: 'Workflow', exact: true }).click();
  await expect(inspector(page).getByText('blocked', { exact: true })).toBeVisible();
});

test('one drawing atomically revises a queued task and supplies its missing input', async ({ page }, testInfo) => {
  const title = `Atomic repair ${Date.now()}`;
  await page.goto('/'); await connect(page, config.a); await submit(page, title, config.input_b, true); await waitMissing(page, title);
  const requests: string[] = [];
  page.on('request', (r) => { if (r.method() === 'POST' && r.url().endsWith('/changes')) requests.push(r.postData()!); });
  await page.getByRole('button', { name: 'Edit task', exact: true }).click();
  await instructions(page).fill('Read this captured manifest and report the actual runtime dependencies.');
  await supply(page, config.input_b);
  expect(requests).toHaveLength(0);
  await page.screenshot({ path: testInfo.outputPath('atomic-repair-drawing.png'), fullPage: true });
  await apply(page).click(); await result(page, title);
  expect(requests).toHaveLength(1);
  expect(JSON.parse(requests[0]).changes.map((c: { kind: string }) => c.kind).sort()).toEqual(['bind_input', 'revise']);
  await page.getByText('Inputs used at start', { exact: true }).click();
  await expect(inspector(page)).toContainText(readFileSync(config.input_b, 'utf8').slice(0, 150));
});

test('a cyclic connector is refused while the unsubmitted drawing and accepted work remain', async ({ page }) => {
  const title = `Cycle base ${Date.now()}`;
  await page.goto('/'); await connect(page, config.a); await createSimpleWorkflow(page, title);
  await addTask(page, 'First proposed task'); await addTask(page, 'Second proposed task');
  await connectNodes(page, 'First proposed task', 'Second proposed task');
  await connectNodes(page, 'Second proposed task', 'First proposed task');
  await apply(page).click();
  await expect(page.getByRole('alert')).toContainText(/cycle|cyclic|self/i);
  await expect(page.locator('.graph-node.task')).toHaveCount(3);
  await expect(taskNode(page, title)).toContainText('completed');
  await expect(page.locator('.graph-node.is-draft.task')).toHaveCount(2);
});

test('a lost accepted reply is recovered by the public receipt without resubmission', async ({ page }) => {
  const title = `Lost reply ${Date.now()}`;
  await page.goto('/'); await connect(page, config.a); await fillTask(page, title, config.input_a);
  let submitted = 0;
  await page.route('**/v1/workflows', async (route) => {
    if (route.request().method() !== 'POST') { await route.continue(); return; }
    submitted++; const response = await route.fetch(); expect(response.ok()).toBe(true); await route.abort('failed');
  });
  await apply(page).click();
  await expect(page.getByRole('button', { name: 'Find submission receipt', exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Workflow', exact: true }).click();
  await expect(page.getByLabel('Workflow name', { exact: true })).toBeDisabled();
  await expect(page.getByLabel('Finish when required work settles', { exact: true })).toBeDisabled();
  await page.getByRole('button', { name: 'Find submission receipt', exact: true }).click();
  await result(page, title); expect(submitted).toBe(1);
});

test('canceling a disconnect preserves an unsent task without submitting it', async ({ page }) => {
  await page.goto('/');
  await connect(page, config.a);
  const title = 'Keep these instructions in this tab';
  const submissions: string[] = [];
  page.on('request', request => {
    if (request.method() === 'POST') submissions.push(new URL(request.url()).pathname);
  });
  await newTask(page, title);
  let warning = '';
  page.once('dialog', async dialog => {
    warning = dialog.message();
    await dialog.dismiss();
  });
  await page.getByRole('button', { name: 'Disconnect', exact: true }).click();
  expect(warning).toContain('unsent drafts');
  await expect(instructions(page)).toHaveValue(title);
  await page.getByRole('button', { name: 'Discard draft', exact: true }).click();
  await page.getByRole('button', { name: 'Disconnect', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Work continues here.' })).toBeVisible();
  expect(submissions).toEqual([]);
});

test('one task leads directly to its answer and a deliberate follow-up without tools', async ({ page }, testInfo) => {
  const title = `First answer ${Date.now()}`, next = 'Compare the alternatives in this answer';
  await page.goto('/'); await connect(page, config.a); await newTask(page, title);
  await expect(page.getByRole('button', { name: 'Start workflow', exact: true })).toHaveCount(1);
  await page.screenshot({ path: testInfo.outputPath('first-instruction.png'), fullPage: true });
  await apply(page).click();
  await page.getByRole('button', { name: 'Read result', exact: true }).click({ timeout: 45000 });
  await expect(page.getByTestId('result-output')).toContainText('Controlled analysis');
  await expect(inspector(page).getByText('Response details', { exact: true })).toBeVisible();
  await expect(inspector(page).getByRole('button', { name: 'Use result' })).toHaveCount(0);
  await page.screenshot({ path: testInfo.outputPath('first-answer.png'), fullPage: true });
  let submissions = 0;
  page.on('request', (r) => { if (r.method() === 'POST' && r.url().endsWith('/changes')) submissions++; });
  await page.getByRole('button', { name: 'Follow up on this answer', exact: true }).click();
  await expect(instructions(page)).toBeFocused();
  await expect(inspector(page)).toContainText(title);
  await instructions(page).fill(next);
  expect(submissions).toBe(0);
  const request = page.waitForRequest((r) => r.method() === 'POST' && r.url().endsWith('/changes'));
  await apply(page).click();
  const definition = (await request).postDataJSON().changes[0].definition;
  expect(definition).toMatchObject({
    instructions: next, tools: [], paths: [], actions: null,
    dependency_predicates: { [definition.dependencies[0]]: 'success' },
    inputs: { context: { kind: 'task_output', task: definition.dependencies[0], output: 'final_text', optional: false } },
  });
  await result(page, next);
  expect(submissions).toBe(1);
});

test('a fresh browser follows up on the retained delay answer without inheriting tool access', async ({ browser, page }, testInfo) => {
  const title = `Review update delay ${Date.now()}`, next = 'Which timestamps would distinguish the explanations?';
  await page.goto('/'); await connect(page, config.a); await newTask(page, title);
  const graph = page.getByRole('region', { name: 'Workflow canvas' });
  await expect(graph).toBeVisible();
  await expect(taskNode(page, title)).toBeInViewport();
  await expect(page.getByRole('button', { name: 'New task' })).toBeEnabled();
  await expect(inspector(page)).toContainText('cannot run commands');
  await expect(inspector(page).getByText('Tools & autonomy', { exact: true })).toHaveCount(0);
  await expect(inspector(page).getByLabel('Delegate this workflow')).toHaveCount(0);
  await expect(inspector(page).getByLabel('Let this model propose follow-up tasks')).toHaveCount(0);
  await expect(inspector(page).getByText('Daemon files', { exact: true })).toHaveCount(0);
  await expect(inspector(page).getByLabel('Daemon folder', { exact: true })).toHaveCount(0);
  await attach(page, { name: 'delay-report.txt', mimeType: 'text/plain', buffer: Buffer.from('[redacted-delay-example] Two browsers on one daemon. A later update took 40.7 seconds including setup.') });
  await apply(page).click();
  await page.getByRole('button', { name: 'Read result', exact: true }).click({ timeout: 45000 });
  const firstAnswer = await page.getByTestId('result-output').innerText();
  expect(firstAnswer).toContain('A slow display and a slow commit');
  await page.close();
  const fresh = await browser.newPage();
  try {
    await fresh.goto('/'); await connect(fresh, config.a); await discoverWorkflow(fresh, title);
    await fresh.getByRole('button', { name: 'Read result', exact: true }).click();
    await expect(fresh.getByTestId('result-output')).toHaveText(firstAnswer);
    await fresh.getByRole('button', { name: 'Follow up on this answer', exact: true }).click();
    await expect(inspector(fresh)).toContainText(title);
    await instructions(fresh).fill(next);
    const submission = fresh.waitForRequest((request) => request.method() === 'POST' && request.url().endsWith('/changes'));
    await apply(fresh).click();
    const definition = (await submission).postDataJSON().changes[0].definition;
    expect(definition).toMatchObject({ actions: null, tools: [], paths: [], inputs: { context: { kind: 'task_output', task: definition.dependencies[0], output: 'final_text', optional: false } } });
    expect(Object.keys(definition.inputs)).toEqual(['context']);
    await waitState(fresh, next, 'completed');
    await taskNode(fresh, next).locator('.node-content').click();
    await fresh.getByRole('button', { name: 'Read result', exact: true }).click();
    await expect(fresh.getByTestId('result-output')).toContainText('first paint of that revision');
    await expect(fresh.getByRole('region', { name: 'Workflow canvas' })).toBeVisible();
    for (const card of [taskNode(fresh, next), taskNode(fresh, title), fresh.locator('.graph-node.source')]) {
      await expect(card).toBeInViewport({ ratio: .99 });
    }
    await expect(inspector(fresh)).toContainText('Run by controlled-brief-review');
    await expect(inspector(fresh)).toContainText(`Used the answer from “${title}”.`);
    await fresh.screenshot({ path: testInfo.outputPath('delay-return.png'), fullPage: true });
  } finally { await fresh.close(); }
});

test('the configured controlled model receives separate context and a captured file', async ({ page }) => {
  const title = `Controlled model ${Date.now()}`;
  await page.goto('/'); await connect(page, config.a); await newTask(page, title);
  await page.getByRole('button', { name: 'Workflow', exact: true }).click();
  await inspector(page).getByRole('button', { name: 'Customize task limits' }).click();
  await inspector(page).getByLabel('Tasks at once', { exact: true }).fill('1');
  await inspector(page).getByLabel('Tool calls per task', { exact: true }).fill('2');
  await inspector(page).getByRole('button', { name: 'Back to task' }).click();
  await expect(instructions(page)).toBeFocused();
  await expect(instructions(page)).toHaveValue(title);
  await addText(page, 'Develop a Rust-based approach to learned animation.');
  await selectTask(page, title); await attach(page, config.input_b);
  await apply(page).click(); const output = await result(page, title);
  for (const text of config.model_expect ?? ['Controlled analysis']) await expect(output).toContainText(text);
  await page.getByText('Inputs used at start', { exact: true }).click();
  await expect(inspector(page)).toContainText('Develop a Rust-based approach to learned animation.');
  await expect(inspector(page)).toContainText('Cargo.toml');
  await page.getByRole('button', { name: 'Workflow', exact: true }).click();
  await inspector(page).getByRole('button', { name: 'Review limits', exact: true }).click();
  await expect(inspector(page).getByLabel('Tasks at once', { exact: true })).toHaveValue('1');
  await expect(inspector(page).getByLabel('Tool calls per task', { exact: true })).toHaveValue('2');
});

test('the daemon admits model-authored parallel research and correction without browser continuation', async ({ page }, testInfo) => {
  test.setTimeout(120000);
  const goal = 'Develop a Rust approach to learned animation.';
  await page.goto('/'); await connect(page, config.a);
  let continuations = 0, starts = 0;
  page.on('request', (r) => {
    if (r.method() !== 'POST') return;
    if (r.url().endsWith('/changes')) continuations++;
    if (r.url().endsWith('/v1/workflows')) starts++;
  });
  await newTask(page, goal, config.planning_capability!);
  const delegate = inspector(page).getByRole('checkbox', { name: 'Delegate this workflow' });
  await expect(delegate).not.toBeChecked();
  await delegate.focus();
  await page.keyboard.press('Space');
  await expect(delegate).toBeChecked();
  await expect(inspector(page)).toContainText('without asking again');
  await expect(inspector(page).getByLabel('Retry proposals with an invalid format')).toBeChecked();
  // The controlled planner passes the attached brief on to the researchers.
  await addText(page, 'Focus on motion representation, training data and render validation.');
  expect(starts).toBe(0);
  const submission = page.waitForRequest(r => r.method() === 'POST' && r.url().endsWith('/v1/workflows'));
  await apply(page).click();
  expect((await submission).postDataJSON()).toMatchObject({
    title: goal, finish_when_settled: true, limits: null,
    tasks: [{ definition: { instructions: goal, capability: { id: config.planning_capability },
      dependencies: [], tools: [], paths: [], actions: { automatic_repair: true } } }],
  });
  await expect.poll(() => page.locator('.graph-node.task .node-state.running').count(), { timeout: 30000 }).toBeGreaterThanOrEqual(2);
  await page.getByRole('button', { name: 'Timeline', exact: true }).click();
  await expect.poll(() => page.getByLabel('Recorded task lifetimes').getByRole('button', { name: /, external entry recorded, no end recorded$/ }).count()).toBeGreaterThanOrEqual(2);
  await page.screenshot({ path: testInfo.outputPath('parallel-runtime-evidence.png'), fullPage: true });
  await page.getByRole('button', { name: 'Canvas', exact: true }).click();
  await result(page, 'Final animation report'); expect(continuations).toBe(0);
  await expect(page.getByTestId('result-output')).toHaveText(/^Final animation report/);
  await expect(page.locator('.canvas-status')).toContainText('completed · 8 tasks');
  await closeDetails(page);
  await expect(taskNode(page, 'Research render validation')).toContainText('failed');
  await selectTask(page, goal);
  const followUps = inspector(page).getByRole('region', { name: 'Model follow-ups' });
  await expect(followUps.getByText('Proposal accepted')).toBeVisible();
  await followUps.getByRole('button', { name: /View follow-up · Research render validation/ }).click();
  await expect(inspector(page).getByRole('heading', { name: 'Research render validation' })).toBeVisible();
  await inspector(page).getByRole('button', { name: `View proposing task · ${goal}` }).click();
  await expect(followUps).toBeVisible();
  expect(continuations).toBe(0);
  await page.getByRole('button', { name: 'Timeline', exact: true }).click();
  const bars = page.getByLabel('Recorded task lifetimes');
  const interval = async (title: string) => bars.getByRole('button', { name: new RegExp(`^${title}: start recorded`) }).evaluate((e) => ({ left: parseFloat((e as HTMLElement).style.left), width: parseFloat((e as HTMLElement).style.width) }));
  const [motion, training] = await Promise.all([interval('Research motion representation'), interval('Research training data')]);
  expect(motion.left).toBeLessThan(training.left + training.width); expect(training.left).toBeLessThan(motion.left + motion.width);
  await selectTask(page, 'Animation composition'); await page.getByText('Inputs used at start', { exact: true }).click();
  await expect(inspector(page)).toContainText(/fail/i);
  expect(starts).toBe(1);
  expect(continuations).toBe(0);
});

test('two workflows retain their own canvas drafts across navigation and ordinary additions', async ({ page, browser }, testInfo) => {
  const prefix = `Workspace ${Date.now()}`, a = `${prefix} A`, b = `${prefix} B`, draft = 'Summarize the next animation experiment.';
  const changes: string[] = []; let creates = 0;
  page.on('request', (r) => { if (r.method() !== 'POST') return; if (r.url().endsWith('/v1/workflows')) creates++; if (r.url().endsWith('/changes')) changes.push(r.postData()!); });
  await page.goto('/'); await connect(page, config.a); await createSimpleWorkflow(page, a); await createSimpleWorkflow(page, b);
  await selectWorkflow(page, a); await addTask(page, draft);
  await expect(inspector(page).locator('textarea[required], input[required]')).toHaveCount(1);
  await expect(page.getByLabel('Batch alias', { exact: true })).toHaveCount(0);
  await selectWorkflow(page, b); await expect(instructions(page)).toHaveCount(0);
  await page.goBack(); await expect(instructions(page)).toHaveValue(draft);
  await page.goForward(); await expect(taskNode(page, b)).toBeVisible();
  await selectWorkflow(page, a); await expect(instructions(page)).toHaveValue(draft);
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await instructions(page).focus(); await page.keyboard.press('Escape');
  await expect(taskNode(page, draft).locator('.node-content')).toBeFocused();
  await page.keyboard.press('Enter'); await expect(instructions(page)).toHaveValue(draft);
  await page.screenshot({ path: testInfo.outputPath('workspace-draft-phone.png'), fullPage: true });
  await apply(page).click(); await waitState(page, draft, 'completed');
  expect(creates).toBe(2); expect(changes).toHaveLength(1);
  expect(JSON.parse(changes[0]).changes[0]).toMatchObject({ kind: 'add', definition: { instructions: draft, inputs: {}, dependencies: [], tools: [], actions: null } });
  await selectWorkflow(page, b); await expect(page.locator('.graph-node.task')).toHaveCount(1);
  expect(await page.evaluate(() => JSON.stringify({ ...localStorage, ...sessionStorage }))).not.toContain(draft);
  const fresh = await browser.newContext();
  try {
    const observer = await fresh.newPage();
    await observer.goto('/');
    await connect(observer, config.a);
    expect((await matchingTitles(observer, prefix)).sort()).toEqual([a, b]);
  } finally { await fresh.close(); }
});

test('ordinary additions isolate context and files while a human wait and missing input remain', async ({ page }) => {
  const title = `Isolation ${Date.now()}`, second = 'Second context task', third = 'Third context task', question = 'Keep future entries waiting for my explicit decision.';
  await page.goto('/'); await connect(page, config.a); await submit(page, title, config.input_a, true); await waitMissing(page, title);
  await workflowDecision(page, 'wait', question);
  for (const [task, text, file] of [[second, 'Only second context B.', config.input_b], [third, 'Only third context C.', config.input_a]]) {
    await addTask(page, task); await addText(page, text); await selectTask(page, task); await attach(page, file); await apply(page).click();
    await page.getByRole('button', { name: 'Workflow', exact: true }).click(); await expect(inspector(page)).toContainText(question);
  }
  await expect(page.locator('.graph-node.task .node-state.queued')).toHaveCount(3);
  await workflowDecision(page, 'continue');
  for (const [task, own, other] of [[second, 'Only second context B.', 'Only third context C.'], [third, 'Only third context C.', 'Only second context B.']]) {
    await result(page, task); await page.getByText('Inputs used at start', { exact: true }).click();
    await expect(inspector(page)).toContainText(own); await expect(inspector(page)).not.toContainText(other);
  }
  await waitMissing(page, title);
});

test('supplying an input preserves the human pause and resume leaves unrelated authoring intact', async ({ page }, testInfo) => {
  const title = `Paused input ${Date.now()}`, draft = 'Keep this unfinished idea', question = 'Wait for my decision even when the manifest arrives.';
  await page.goto('/'); await connect(page, config.a); await submit(page, title, config.input_a, true); await waitMissing(page, title);
  await workflowDecision(page, 'wait', question);
  await supply(page, config.input_a); await apply(page).click();
  const pause = page.getByRole('region', { name: 'Workflow pause', exact: true });
  await expect(pause).toContainText(question);
  await expect(taskNode(page, title).locator('.node-state')).toHaveText(/queued/);
  await expect(taskNode(page, title).locator('.node-description')).toHaveText('Workflow paused');
  await selectTask(page, title); await page.getByText('Timing & history', { exact: true }).click();
  await expect(inspector(page)).toContainText('Not started');
  await addTask(page, draft);
  const position = await page.locator('.graph-plane').getAttribute('style');
  await page.screenshot({ path: testInfo.outputPath('explicit-pause-with-draft.png'), fullPage: true });
  const resumed = page.waitForRequest((request) => request.method() === 'POST' && request.url().endsWith('/changes'));
  await pause.getByRole('button', { name: 'Resume workflow', exact: true }).click();
  expect((await resumed).postDataJSON().changes).toEqual([{ kind: 'resume', pause_generation: expect.any(Number) }]);
  await expect(pause).toHaveCount(0);
  await expect(instructions(page)).toHaveValue(draft);
  await expect(page.locator('.graph-node.is-draft.task')).toHaveCount(1);
  await expect(page.locator('.graph-plane')).toHaveAttribute('style', position!);
  await waitState(page, title, 'completed');
});

test('daemon capacity refreshes from an authorized session and stays hidden from a renewal-only actor', async ({ page, browser }, testInfo) => {
  const reviewer = config.a_renewer;
  if (!reviewer) throw new Error('Start a fresh --canvas-cases fixture with separate renewal actors.');
  await page.goto('/'); await connect(page, config.a);
  await page.getByRole('button', { name: 'Daemon settings', exact: true }).click();
  const capacity = page.locator('details').filter({ has: page.getByText(/^Daemon capacity/) });
  await expect(capacity).not.toHaveAttribute('open', '');
  await capacity.locator('summary').press('Enter');
  await expect(capacity).toContainText('last session refresh');
  const snapshot = page.waitForResponse(response => response.request().method() === 'GET' && response.url() === config.a.url + '/v1/session');
  await capacity.getByRole('button', { name: 'Refresh capacity', exact: true }).click();
  const refreshed = await snapshot;
  expect(refreshed.ok()).toBe(true);
  const session: TaskSessionDto = (await refreshed.json()).value;
  expect(session.host_capacity).toBeDefined();
  expect(session.host_capacity?.can_increase).toBe(false);
  await expect(page.getByRole('button', { name: 'Increase storage' })).toHaveCount(0);
  const { active_limits, receipt_entries } = session.host_capacity!;
  await expect(capacity.getByText('Capacity refreshed.')).toBeVisible();
  // The runner and the browser can use different digit grouping.
  const [bytes, entries] = await page.evaluate(
    values => values.map(value => value.toLocaleString()), [active_limits.bytes, receipt_entries.limit],
  );
  await expect(capacity.locator('dt:text-is("Active bytes") + dd')).toContainText('of ' + bytes);
  await expect(capacity.locator('dt:text-is("Receipt entries") + dd')).toContainText('of ' + entries);
  await expect(capacity).toContainText('original request text');
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  await page.screenshot({ path: testInfo.outputPath('daemon-capacity-phone.png'), fullPage: true });

  const other = await browser.newContext();
  try {
    const limited = await other.newPage();
    await limited.goto('/'); await connect(limited, reviewer);
    await limited.getByRole('button', { name: 'Daemon settings', exact: true }).click();
    await expect(limited.getByRole('heading', { name: 'Daemon settings', exact: true })).toBeVisible();
    await expect(limited.getByText(/^Daemon capacity/)).toHaveCount(0);
    await expect(limited.getByText('History bytes', { exact: true })).toHaveCount(0);
  } finally { await other.close(); }
});

test('a retention operator previews and recovers a change without opening workflows', async ({ page }) => {
  const operator = config.b_retention;
  if (!operator) throw new Error('Use a fresh --canvas-cases fixture with separate retention operators.');
  const path = '/v1/daemon/workflow-retention';
  let submissions = 0;
  const workflows: string[] = [];
  page.on('request', request => {
    const url = new URL(request.url());
    if (url.pathname.startsWith('/v1/workflows') && url.pathname !== '/v1/workflows/stream') workflows.push(url.pathname);
  });
  await page.route('**' + path, async route => {
    if (route.request().method() !== 'POST') return route.continue();
    submissions++;
    expect(await route.request().headerValue('x-milkdrift-daemon')).toBe(operator.identity);
    if (submissions !== 1) return route.continue();
    const response = await route.fetch();
    expect(response.ok()).toBe(true);
    expect((await response.json()).value.period_seconds).toBeNull();
    await route.abort('failed');
  });
  await page.goto('/');
  await connect(page, operator, 'Daemon settings');
  const button = (name: string) => page.getByRole('button', { name, exact: true });
  await expect(button('Increase storage')).toHaveCount(0);
  const enabled = page.getByRole('checkbox', { name: 'Expire settled task details' });
  await expect(enabled).toBeChecked();
  await expect(page.getByLabel('Keep for')).toHaveValue('30');
  await enabled.uncheck();
  await button('Preview retention').click();
  await expect(page.getByText('Protected tasks', { exact: true })).toBeVisible();
  await expect(button('Approve retention change')).toBeDisabled();
  expect(submissions).toBe(0);
  await page.getByLabel('Reason for change').fill('Review retained evidence.');
  await button('Approve retention change').click();
  await button('Find retention receipt').click();
  await expect(page.getByText(/Retention change accepted for .*generation 2/)).toBeVisible();
  expect(submissions).toBe(1);
  await button('Change retention').click();
  await expect(enabled).not.toBeChecked();
  await enabled.check();
  await page.getByLabel('Time unit').selectOption('days');
  await page.getByLabel('Keep for').fill('30');
  await button('Preview retention').click();
  await expect(page.getByText(/Receipts can keep submitted text/)).toBeVisible();
  await page.getByLabel('Reason for change').fill('Resume the original thirty days.');
  await button('Approve retention change').click();
  await expect(page.getByText(/Retention change accepted for .*generation 3/)).toBeVisible();
  expect(submissions).toBe(2);
  expect(workflows).toEqual([]);
});

test('a storage manager recovers a lost approval without discovering workflows or resending the increase', async ({ page }) => {
  const manager = config.a_storage;
  if (!manager) throw new Error('Start a fresh --canvas-cases fixture with separate storage managers.');
  const workflows: string[] = [];
  const path = '/v1/daemon/workflow-capacity';
  let submissions = 0;
  let approved!: StorageIncreaseReceipt;
  page.on('request', request => {
    const url = new URL(request.url());
    if (url.pathname.startsWith('/v1/workflows') && url.pathname !== '/v1/workflows/stream') workflows.push(url.pathname);
  });
  await page.route('**' + path, async route => {
    if (route.request().method() !== 'POST') return route.continue();
    submissions++;
    expect(await route.request().headerValue('x-milkdrift-daemon')).toBe(manager.identity);
    const response = await route.fetch();
    expect(response.ok()).toBe(true);
    approved = (await response.json()).value;
    await route.abort('failed');
  });
  await page.goto('/');
  const sessionRead = page.waitForResponse(response => response.url() === manager.url + '/v1/session' && response.request().method() === 'GET');
  await connect(page, manager, 'Daemon settings');
  const session: TaskSessionDto = (await (await sessionRead).json()).value;
  expect(session.can_inspect_workflows).toBe(false);
  expect(session.host_capacity?.can_increase).toBe(true);
  for (const name of ['New workflow', 'All workflows', 'Back to work', 'Save daemon name']) {
    await expect(page.getByRole('button', { name, exact: true })).toHaveCount(0);
  }
  await page.getByRole('button', { name: 'Increase storage' }).click();
  const history = page.getByLabel('Additional history bytes', { exact: true });
  const review = page.getByRole('button', { name: 'Review increase', exact: true });
  const reason = 'Keep additional history for the investigation.';
  await page.getByLabel('Reason for increase', { exact: true }).fill(reason);
  await history.fill('-1');
  await expect(review).toBeDisabled();
  await history.fill('1024');
  await review.click();
  await expect(page.getByText(/Workflow allowances, active limits and pauses stay unchanged/)).toBeVisible();
  expect(submissions).toBe(0);
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  await page.getByRole('button', { name: 'Approve increase' }).click();
  const lookup = page.getByRole('button', { name: 'Find storage receipt' });
  await expect(lookup).toBeVisible();
  const initial = session.host_capacity!;
  expect(approved).toMatchObject({
    actor: session.actor_id, daemon_id: manager.identity, reason, generation: initial.generation + 1,
    previous: { history_bytes: initial.history_bytes.limit },
    delta: { history_bytes: 1024, receipt_bytes: 0, receipt_entries: 0 },
    limits: { history_bytes: initial.history_bytes.limit + 1024 },
  });
  const recovered = page.waitForResponse(response => response.request().method() === 'GET'
    && new URL(response.url()).pathname === path + '/requests/' + approved.request_id);
  await lookup.click();
  const receipt = await recovered;
  expect(await receipt.request().headerValue('x-milkdrift-daemon')).toBe(manager.identity);
  expect((await receipt.json()).value).toEqual(approved);
  await expect(page.getByRole('heading', { name: 'Storage receipt' })).toBeVisible();
  await expect(page.getByText(approved.request_id, { exact: true })).toBeVisible();
  const latest = await page.evaluate(limit => limit.toLocaleString(), approved.limits.history_bytes);
  await expect(page.locator('dt:text-is("History bytes") + dd').first()).toContainText('of ' + latest);
  expect(submissions).toBe(1);
  expect(workflows).toEqual([]);
});

test('an independent renewal preserves a tighter task limit, past spending and the workflow pause', async ({ page, browser }) => {
  const renewer = config.a_renewer;
  if (!renewer || !config.b_renewer) throw new Error('Start a fresh --canvas-cases fixture with separate renewal actors.');
  const title = `Renew paused report ${Date.now()}`;
  const question = 'Wait for my review before running the report.';
  const reason = 'Allow four more comparisons after review.';
  const tasks = (client: Page) => inspector(client).locator('.spending dd').first();
  const pause = (client: Page) => client.getByRole('region', { name: 'Workflow pause', exact: true });
  const renew = (client: Page) => client.getByRole('button', { name: 'Renew allowance', exact: true });

  await page.goto('/'); await connect(page, config.a);
  await submit(page, title, config.input_a, true); await waitMissing(page, title);
  await workflowDecision(page, 'wait', question);
  await expect(tasks(page)).toContainText('1 of 256 used');
  await expect(inspector(page)).toContainText('needs a different actor with renewal permission');
  await expect(renew(page)).toHaveCount(0);

  const other = await browser.newContext();
  try {
    const reviewer = await other.newPage();
    await reviewer.goto('/'); await connect(reviewer, renewer); await discoverWorkflow(reviewer, title);
    await expect(pause(reviewer)).toContainText(question);
    await reviewer.getByRole('button', { name: 'Workflow', exact: true }).click();
    await expect(renew(reviewer)).toBeEnabled();
    await inspector(reviewer).getByText(/^Capacity & waits/).click();
    await expect(inspector(reviewer).getByText('Missing required input', { exact: true })).toBeVisible();
    await expect(inspector(reviewer).getByText('Protected for execution records', { exact: true })).toBeVisible();
    await inspector(reviewer).getByText(/^Capacity & waits/).click();
    for (const name of ['New workflow', 'Resume workflow', 'New task', 'Review limits']) {
      await expect(reviewer.getByRole('button', { name, exact: true })).toHaveCount(0);
      await expect(page.getByRole('button', { name, exact: true })).toBeEnabled();
    }
    await renew(reviewer).click();
    const approve = reviewer.getByRole('button', { name: 'Approve renewal', exact: true });
    const amount = reviewer.getByLabel('Additional tasks', { exact: true });
    const explanation = reviewer.getByLabel('Reason for renewal', { exact: true });
    await amount.fill('4');
    await expect(approve).toBeDisabled();
    await explanation.fill(reason);
    await expect(approve).toBeEnabled();

    // The editor narrows the current limit while a second actor is reviewing the old one.
    await page.getByRole('button', { name: 'Review limits', exact: true }).click();
    await inspector(page).getByLabel('Tasks', { exact: true }).fill('8');
    await page.getByRole('button', { name: 'Use these limits', exact: true }).click();
    await apply(page).click();
    await expect(tasks(reviewer)).toContainText('1 of 8 used');
    await expect(tasks(reviewer)).toContainText('7 left · 256 approved');
    await expect(approve).toBeDisabled();
    await reviewer.getByRole('button', { name: 'Use current limits', exact: true }).click();
    await expect(amount).toHaveValue('4');
    await expect(explanation).toHaveValue(reason);
    await approve.click();
    await reviewer.getByText('Renewal receipt · approval 2', { exact: true }).click();
    await expect(inspector(reviewer).getByText(reason, { exact: true })).toBeVisible();
    await expect(inspector(reviewer)).toContainText('Approved by human:browser-a-renewer');
    await expect(inspector(reviewer)).toContainText('256 + 4 = 260 approved');
    await page.getByRole('button', { name: 'Workflow', exact: true }).click();
    for (const client of [reviewer, page]) {
      await expect(tasks(client)).toContainText('1 of 12 used');
      await expect(tasks(client)).toContainText('11 left · 260 approved');
      await expect(pause(client)).toContainText(question);
      await expect(taskNode(client, title).locator('.node-state')).toHaveText(/queued/);
    }
    await expect(renew(page)).toHaveCount(0);
    await expect(inspector(page)).not.toContainText(reason);
  } finally { await other.close(); }
  await expect(pause(page).getByRole('button', { name: 'Resume workflow', exact: true })).toBeEnabled();
  await workflowDecision(page, 'continue');
  await waitMissing(page, title);
});

test('a reviewer explicitly binds the newly issued owner grant without spending changes or resume', async ({ page, browser }) => {
  const reviewer = config.a_renewer;
  const seed = config.grant_review;
  if (!reviewer || !seed) throw new Error('Start a fresh --canvas-cases fixture with a paused grant review.');
  const path = `/v1/workflows/${encodeURIComponent(seed.workflow)}`;
  const openReview = async (client: Page) => {
    await client.goto('/');
    await connect(client, reviewer);
    const observed = client.waitForResponse(response => response.request().method() === 'GET' && new URL(response.url()).pathname === path);
    await discoverWorkflow(client, seed.title);
    const response = await observed;
    expect(response.ok()).toBe(true);
    await expect(client.getByRole('region', { name: 'Workflow pause' })).toContainText(seed.pause.question);
    await expect(client.getByRole('button', { name: 'Resume workflow' })).toHaveCount(0);
    await client.getByRole('button', { name: 'Workflow', exact: true }).click();
    return (await response.json() as { value: WorkflowReadDto }).value;
  };
  const checkGrant = async (client: Page, label: string, grant: WorkflowGrantDto) => {
    const row = inspector(client).locator(`dt:text-is("${label}") + dd`);
    await expect(row).toBeVisible();
    await expect(row).toContainText(`${grant.grant_id} · revision ${grant.grant_revision}`);
    await expect(row.locator('small')).toHaveText(`Revocation generation ${grant.revocation_generation}`);
    await expect(row.locator('code')).toHaveText(grant.grant_digest);
  };

  const before = await openReview(page);
  expect(before).toMatchObject({
    pause: seed.pause, execution_grant: seed.previous, offered_grant: seed.issued,
    can_renew: true, can_edit: false, admitted_tasks: 2, account: { revision: 1 },
  });
  expect(before.tasks).toEqual(expect.arrayContaining([
    expect.objectContaining({ title: 'First report', state: 'completed', entered: true }),
    expect.objectContaining({ title: 'Second report', state: 'queued', started_at: null }),
  ]));
  expect(before.active_execution_ms).toBeGreaterThan(0);
  expect(seed.issued.grant_revision).toBe('9007199254740993');
  expect(seed.issued.revocation_generation).toBe('9007199254740995');
  const spending = inspector(page).locator('dl.spending').first();
  await expect(spending).toContainText('2 of 256 used');
  const displayed = await spending.innerText();
  await page.getByRole('button', { name: 'Renew allowance', exact: true }).click();
  await checkGrant(page, 'Current grant', seed.previous);
  await checkGrant(page, 'Offered grant', seed.issued);
  const choice = page.getByRole('checkbox', { name: 'Use the offered grant for new starts', exact: true });
  const approve = page.getByRole('button', { name: 'Approve renewal', exact: true });
  const reason = 'Use the separately issued permission for the second report.';
  await expect(choice).not.toBeChecked();
  await page.getByLabel('Reason for renewal', { exact: true }).fill(reason);
  await expect(approve).toBeDisabled();
  await choice.check();
  const submitted = page.waitForResponse(response => response.request().method() === 'POST' && new URL(response.url()).pathname === `${path}/changes`);
  await approve.click();
  const response = await submitted;
  expect(response.ok()).toBe(true);
  const renewal = {
    expected_account: before.account.revision, tasks: 0, model_batches: 0, active_execution_ms: 0,
    currency: before.spending_currency, reason, grant: seed.issued,
  };
  const account = { ...before.account, revision: 2 };
  const receipt = (await response.json() as { value: WorkflowReceipt }).value;
  expect(receipt.workflow_id).toBe(seed.workflow);
  expect(receipt.generation).toBe(before.generation + 1);
  expect(response.request().postDataJSON()).toEqual({
    request_id: receipt.request_id, expected_generation: before.generation, changes: [{ kind: 'renew', renewal }],
  });
  expect(receipt.renewal).toEqual({
    actor: 'human:browser-a-renewer', request: renewal, previous_grant: seed.previous, before: before.account, after: account,
  });
  await inspector(page).getByText('Renewal receipt · approval 2', { exact: true }).click();
  await checkGrant(page, 'Previous grant', seed.previous);
  await checkGrant(page, 'Approved grant', seed.issued);

  const fresh = await browser.newPage();
  try {
    const after = await openReview(fresh);
    expect(after).toMatchObject({
      generation: receipt.generation, execution_grant: seed.issued, pause: seed.pause, tasks: before.tasks,
      account, limits: before.limits, admitted_tasks: before.admitted_tasks,
      admitted_model_batches: before.admitted_model_batches, active_execution_ms: before.active_execution_ms,
      spending_currency: before.spending_currency,
    });
    expect(after.offered_grant).toBeUndefined();
    await expect(inspector(fresh).locator('dl.spending')).toHaveText(displayed, { useInnerText: true });
    await inspector(fresh).getByText('Other workflow limits & execution grant', { exact: true }).click();
    await checkGrant(fresh, 'New starts', seed.issued);
  } finally { await fresh.close(); }
});

test('a lost pause reply recovers its exact control without submitting the selected draft', async ({ page }) => {
  const title = `Pause recovery ${Date.now()}`, draft = 'Keep this idea out of the pause request';
  await page.goto('/'); await connect(page, config.a); await createSimpleWorkflow(page, title); await addTask(page, draft);
  const position = await page.locator('.graph-plane').getAttribute('style');
  const requests: { body: string; url: string }[] = [];
  await page.route('**/v1/workflows/*/changes', async (route) => {
    requests.push({ body: route.request().postData()!, url: route.request().url() });
    if (requests.length === 1) { const response = await route.fetch(); expect(response.ok()).toBe(true); await route.abort('failed'); }
    else await route.continue();
  });
  await page.getByRole('button', { name: 'Pause workflow', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Find submission receipt', exact: true })).toBeEnabled();
  const request = JSON.parse(requests[0].body);
  expect(request.changes).toEqual([{ kind: 'wait', question: 'Paused by you.' }]);
  await expect(instructions(page)).toBeDisabled();
  const receipt = page.waitForRequest((read) => read.method() === 'POST' && new URL(read.url()).pathname.endsWith(`/v1/workflow-requests/${encodeURIComponent(request.request_id)}/verify`));
  await page.getByRole('button', { name: 'Find submission receipt', exact: true }).click();
  expect((await receipt).postData()).toBe(requests[0].body);
  await expect(page.getByRole('button', { name: 'Find submission receipt', exact: true })).toHaveCount(0);
  await expect(page.getByRole('region', { name: 'Workflow pause', exact: true })).toContainText('Paused by you.');
  await expect(instructions(page)).toBeEnabled(); await expect(instructions(page)).toHaveValue(draft);
  await expect(page.locator('.graph-node.is-draft.task')).toHaveCount(1);
  await expect(page.locator('.graph-plane')).toHaveAttribute('style', position!);
  expect(requests).toHaveLength(1);
});

for (const recovery of ['receipt', 'replay'] as const) {
  test(`an unconfirmed addition keeps its exact workflow through navigation and ${recovery} recovery`, async ({ page }) => {
    const a = `Recover A ${recovery} ${Date.now()}`, b = `Recover B ${recovery} ${Date.now()}`, draft = `Retain this ${recovery} submission on A.`;
    await page.goto('/'); await connect(page, config.a); await createSimpleWorkflow(page, a); await createSimpleWorkflow(page, b); await selectWorkflow(page, a); await addTask(page, draft);
    const requests: { url: string; body: string }[] = []; let release!: () => void;
    const released = new Promise<void>((resolve) => { release = resolve; });
    await page.route('**/v1/workflows/*/changes', async (route) => {
      requests.push({ url: route.request().url(), body: route.request().postData()! });
      if (requests.length === 1) { if (recovery === 'receipt') { const actual = await route.fetch(); expect(actual.ok()).toBe(true); } await released; await route.abort('failed'); } else await route.continue();
    });
    await apply(page).click(); await expect.poll(() => requests.length).toBe(1); await expect(instructions(page)).toBeDisabled();
    await selectWorkflow(page, b); release(); await connect(page, config.b);
    await expect(page.getByRole('button', { name: 'Find submission receipt', exact: true })).toHaveCount(0);
    await openDaemonNavigation(page); await page.getByRole('combobox', { name: 'Daemon', exact: true }).selectOption({ label: 'Studio A' });
    await selectWorkflow(page, a); await expect(instructions(page)).toHaveValue(draft); await expect(instructions(page)).toBeDisabled();
    await page.getByRole('button', { name: recovery === 'receipt' ? 'Find submission receipt' : 'Replay exact submission', exact: true }).click();
    await expect(page.getByRole('button', { name: 'Find submission receipt', exact: true })).toHaveCount(0);
    await expect(page.locator('.drawing-actions')).toHaveCount(0);
    await expect(page.locator('.graph-node.is-draft.task')).toHaveCount(0);
    await waitState(page, draft, 'completed'); expect(requests).toHaveLength(recovery === 'receipt' ? 1 : 2);
    if (recovery === 'replay') expect(requests[1]).toEqual(requests[0]);
    await selectWorkflow(page, b); await expect(page.locator('.graph-node.task')).toHaveCount(1);
  });
}

test('a stale addition retains its drawing and needs a fresh decision without clearing a human wait', async ({ page, browser }) => {
  // Two clients execute, conflict, review, and resubmit; each operation keeps its own bound.
  test.setTimeout(120000);
  const title = `Stale workspace ${Date.now()}`, draft = 'Review this addition against the newer workflow.';
  await page.goto('/'); await connect(page, config.a); await createSimpleWorkflow(page, title); await addTask(page, draft);
  const other = await browser.newContext();
  try {
    const editor = await other.newPage(); await editor.goto('/'); await connect(editor, config.a); await discoverWorkflow(editor, title); await workflowDecision(editor, 'wait', 'A separate client requested this decision.');
    const requests: string[] = []; page.on('request', (r) => { if (r.method() === 'POST' && r.url().endsWith('/changes')) requests.push(r.postData()!); });
    await apply(page).click(); await expect(page.getByRole('alert')).toContainText('The workflow changed before your edits could be applied.');
    await expect(page.getByRole('alert')).not.toContainText('stale workflow generation');
    await expect(instructions(page)).toHaveValue(draft); expect(requests).toHaveLength(1);
    await page.getByRole('button', { name: 'Refresh workflow for review', exact: true }).click(); expect(requests).toHaveLength(1);
    await apply(page).click(); await expect(page.locator('.graph-node.task:not(.is-draft)')).toHaveCount(2);
    const [old, fresh] = requests.map((r) => JSON.parse(r)); expect(fresh.request_id).not.toBe(old.request_id); expect(fresh.expected_generation).toBeGreaterThan(old.expected_generation); expect(fresh.changes).toEqual(old.changes);
    await page.getByRole('button', { name: 'Workflow', exact: true }).click(); await expect(inspector(page)).toContainText('A separate client requested this decision.');
    await expect(taskNode(page, draft)).toContainText('queued');
  } finally { await other.close(); }
});

test('an actual daemon authorization refusal disposes the inaccessible drawing', async ({ page }) => {
  const title = `Authority ${Date.now()}`, draft = 'This private draft must disappear with this session.';
  await page.goto('/'); await connect(page, config.a); await createSimpleWorkflow(page, title); await addTask(page, draft);
  await page.route('**/v1/workflows/*/changes', (route) => route.continue({ headers: { ...route.request().headers(), authorization: 'Bearer invalid-after-session-established' } }));
  await apply(page).click(); await expect(page.getByRole('alert')).toContainText('Authenticate again');
  await expect(instructions(page)).toHaveCount(0); await expect(page.locator('.graph-surface')).toHaveCount(0); await expect(page.getByText(draft, { exact: true })).toHaveCount(0);
  await page.unroute('**/v1/workflows/*/changes'); await openSavedConnections(page); await page.getByRole('button', { name: /^Studio A/ }).click();
  await page.getByLabel('Bearer credential').fill(config.a.token); await page.getByRole('button', { name: 'Connect', exact: true }).click();
  await discoverWorkflow(page, title); await expect(page.locator('.graph-node.task')).toHaveCount(1);
  await page.getByRole('button', { name: 'New task', exact: true }).click(); await expect(page.getByRole('combobox', { name: 'Model or agent', exact: true })).toHaveValue('');
});

test('a retained named process result feeds a model through a visible connector after reconnect', async ({ page, browser }, testInfo) => {
  const title = `File to process ${Date.now()}`, consumer = 'Compose the named process evidence';
  await page.goto('/'); await connect(page, config.a); await submit(page, title, config.input_b); await result(page, title);
  await addTask(page, consumer); await connectNodes(page, title, consumer);
  const request = page.waitForRequest((r) => r.method() === 'POST' && r.url().endsWith('/changes'));
  await apply(page).click(); const body = (await request).postDataJSON();
  expect(Object.values(body.changes[0].definition.inputs)).toEqual([expect.objectContaining({ kind: 'task_output', output: 'report' })]);
  await result(page, consumer); await page.getByText('Inputs used at start', { exact: true }).click();
  await expect(inspector(page)).toContainText('Captured immutable input');
  await page.screenshot({ path: testInfo.outputPath('file-process-model-canvas.png'), fullPage: true });
  const other = await browser.newContext();
  try { const fresh = await other.newPage(); await fresh.goto('/'); await connect(fresh, config.a); await discoverWorkflow(fresh, title); await expect(fresh.locator('.graph-node.task')).toHaveCount(2); await expect(fresh.locator('.graph-node.source')).toHaveCount(1); await fresh.getByText('Connections (2)', { exact: true }).click(); await expect(fresh.locator('.canvas-connections')).toContainText(consumer); } finally { await other.close(); }
});

test('several connected draft tasks are submitted atomically and independent research starts concurrently', async ({ page }, testInfo) => {
  const title = `Atomic drawing ${Date.now()}`;
  await page.goto('/'); await connect(page, config.a); await newTask(page, title, config.capability, 'process.execute'); await attach(page, config.input_a);
  await addTask(page, 'Research animation', config.capability, 'process.execute'); await attach(page, config.input_b);
  await addTask(page, 'Research validation', config.capability, 'process.execute'); await attach(page, config.input_a);
  await addTask(page, 'Compose animation');
  await connectNodes(page, title, 'Compose animation'); await connectNodes(page, 'Research animation', 'Compose animation'); await connectNodes(page, 'Research validation', 'Compose animation');
  let requests = 0; page.on('request', (r) => { if (r.method() === 'POST' && r.url().endsWith('/v1/workflows')) requests++; });
  const sent = page.waitForRequest((r) => r.method() === 'POST' && r.url().endsWith('/v1/workflows'));
  expect(requests).toBe(0);
  await page.getByRole('button', { name: 'Close details', exact: true }).click(); await page.getByRole('button', { name: 'Fit', exact: true }).click();
  await page.screenshot({ path: testInfo.outputPath('four-task-drawing-desktop.png'), fullPage: true });
  await page.setViewportSize({ width: 390, height: 844 }); await page.getByRole('button', { name: 'Fit', exact: true }).click();
  await page.screenshot({ path: testInfo.outputPath('four-task-drawing-phone.png'), fullPage: true });
  await page.setViewportSize({ width: 1280, height: 720 });
  await apply(page).click(); const body = (await sent).postDataJSON();
  await expect.poll(() => page.locator('.graph-node.task .node-state.running').count()).toBeGreaterThanOrEqual(2);
  expect(body.tasks).toHaveLength(4); expect(requests).toBe(1);
  await result(page, 'Compose animation'); await expect(page.locator('.graph-node.task')).toHaveCount(4);
  const captured = inspector(page).locator('details').filter({ has: page.getByText('Inputs used at start', { exact: true }) });
  await captured.locator('summary').click(); await expect(captured.locator('h3')).toHaveCount(3);
  await expect(captured).toContainText('Captured immutable input');
});

test('keyboard canvas movement and camera navigation remain local to each workflow', async ({ page }) => {
  const a = `Camera A ${Date.now()}`, b = `Camera B ${Date.now()}`;
  await page.goto('/'); await connect(page, config.a); await createSimpleWorkflow(page, a); await createSimpleWorkflow(page, b); await selectWorkflow(page, a);
  let mutations = 0; page.on('request', (r) => { if (r.method() === 'POST') mutations++; });
  const surface = page.getByRole('region', { name: 'Workflow canvas', exact: true }), plane = page.locator('.graph-plane');
  await surface.focus(); await page.keyboard.press('ArrowLeft'); await page.keyboard.press('+');
  const camera = await plane.getAttribute('style');
  const node = taskNode(page, a), before = await node.getAttribute('style');
  await node.getByRole('button', { name: `Move ${a}`, exact: true }).focus(); await page.keyboard.press('ArrowDown');
  expect(await node.getAttribute('style')).not.toBe(before);
  await selectWorkflow(page, b); expect(await plane.getAttribute('style')).not.toBe(camera);
  await selectWorkflow(page, a); expect(await plane.getAttribute('style')).toBe(camera); expect(mutations).toBe(0);
  await node.locator('.node-content').click();
  await page.getByRole('button', { name: 'Zoom out', exact: true }).click();
  const reset = page.getByTitle('Zoom to 100% and center the selected card (0)');
  await reset.click();
  await expect(reset).toHaveText('100%');
  await expect(node).toBeInViewport({ ratio: 1 });
  await surface.focus(); await page.keyboard.press('-'); await page.keyboard.press('0');
  await expect(reset).toHaveText('100%');
  expect(mutations).toBe(0);
});

test('the branded workspace keeps empty discovery, connection and settings usable at narrow widths', async ({ page }, testInfo) => {
  await page.goto('/');
  await expect(page.getByRole('heading', { name: 'Connect to your work', exact: true })).toBeVisible();
  await page.keyboard.press('Tab');
  const skip = page.getByRole('link', { name: 'Skip to workspace', exact: true });
  await expect(skip).toBeFocused();
  await expect(skip).toBeVisible();
  const logo = page.locator('img.brand-logo');
  await expect(logo).toHaveAttribute('src', '/milkdrift-logo.svg');
  await expect.poll(() => logo.evaluate((element) => (element as HTMLImageElement).complete && (element as HTMLImageElement).naturalWidth > 0)).toBe(true);
  await page.screenshot({ path: testInfo.outputPath('empty-workspace-desktop.png'), fullPage: true });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByRole('button', { name: 'Connect a daemon', exact: true }).click();
  await expect(page.getByLabel('Daemon URL')).toBeVisible();
  await expect(page.getByLabel('Bearer credential')).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  await page.screenshot({ path: testInfo.outputPath('connection-phone.png'), fullPage: true });
  await page.getByLabel('Daemon URL').fill(config.b.url);
  await page.getByLabel('Bearer credential').fill(config.b.token);
  await page.getByRole('button', { name: 'Connect', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Your first workflow starts with a task', exact: true })).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath('empty-discovery-phone.png'), fullPage: true });
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.screenshot({ path: testInfo.outputPath('empty-discovery-desktop.png'), fullPage: true });
  await page.getByRole('button', { name: 'Daemon settings', exact: true }).click();
  await expect(page.getByLabel('Daemon name')).toHaveValue('Studio B');
  await page.getByText('Connection details', { exact: true }).click();
  await expect(page.getByText(config.b.identity, { exact: true })).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath('daemon-settings-desktop.png'), fullPage: true });
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  await page.screenshot({ path: testInfo.outputPath('daemon-settings-phone.png'), fullPage: true });
});

test('an unreachable daemon leaves a retryable connection form with no retained credential', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Connect a daemon', exact: true }).click();
  await page.getByLabel('Daemon URL').fill('http://127.0.0.1:1');
  await page.getByLabel('Bearer credential').fill('non-secret-unreachable-test');
  await page.getByRole('button', { name: 'Connect', exact: true }).click();
  await expect(page.getByRole('alert')).toContainText('could not be reached');
  await expect(page.getByRole('button', { name: 'Connect', exact: true })).toBeEnabled();
  await expect(page.getByLabel('Bearer credential')).toHaveValue('');
});

test('keyboard access and identity refusal are visible on a phone layout', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.addInitScript(({ endpoint }) => {
    window.localStorage.setItem('milkdrift.connections.v1', JSON.stringify([{ id: 'old-profile', label: 'Old studio', endpoint, daemonId: 'not-the-configured-installation' }]));
  }, { endpoint: config.a.url });
  await page.goto('/');
  await page.keyboard.press('Tab');
  await expect(page.getByRole('link', { name: 'Skip to workspace' })).toBeFocused();
  await page.keyboard.press('Tab');
  const menu = page.getByRole('button', { name: 'Workspace navigation', exact: true });
  await expect(menu).toBeFocused();
  await expect(menu).toHaveText('');
  await expect(menu.locator('svg')).toBeVisible();
  await page.keyboard.press('Enter');
  await expect(menu).toHaveAttribute('aria-expanded', 'true');
  await page.keyboard.press('Escape');
  await expect(menu).toHaveAttribute('aria-expanded', 'false');
  await expect(menu).toBeFocused();
  await page.keyboard.press('Enter');
  await page.keyboard.press('Tab');
  await expect(menu).not.toBeFocused();
  await page.keyboard.press('Escape');
  await expect(menu).toHaveAttribute('aria-expanded', 'false');
  await expect(menu).toBeFocused();
  await page.keyboard.press('Enter');
  await page.getByRole('button', { name: /^Old studio/ }).click();
  await page.getByLabel('Bearer credential').fill(config.a.token);
  await page.getByRole('button', { name: 'Connect', exact: true }).click();
  await expect(page.getByRole('alert')).toContainText('different daemon');
  await expect(page.getByRole('heading', { name: 'Your workflows' })).toHaveCount(0);
  expect(await page.evaluate(() => JSON.parse(window.localStorage.getItem('milkdrift.connections.v1')!)[0].daemonId)).toBe('not-the-configured-installation');
  await expect(page.getByLabel('Bearer credential')).toHaveValue('');
  await openDaemonNavigation(page);
  await page.getByRole('button', { name: 'Forget Old studio connection' }).click();
  await connect(page, config.a);
  await openSavedConnections(page);
  await expect(page.getByRole('button', { name: /^Studio A/ })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
});

test('a browser at an unconfigured origin receives a useful connection refusal', async ({ page }) => {
  await page.goto(`http://127.0.0.1:${Number(process.env.MILKDRIFT_BROWSER_PORT ?? '4173') + 1}`);
  await page.getByRole('button', { name: 'Connect a daemon', exact: true }).click();
  await page.getByLabel('Daemon URL').fill(config.a.url);
  await page.getByLabel('Bearer credential').fill(config.a.token);
  await page.getByRole('button', { name: 'Connect', exact: true }).click();
  await expect(page.getByRole('alert')).toContainText('allowed browser origin');
  await expect(page.getByLabel('Bearer credential')).toHaveValue('');
  await expect(page.getByRole('heading', { name: 'Your workflows', exact: true })).toHaveCount(0);
});

test('independent clients share a recovered rename and distinguish duplicate names by daemon address', async ({ browser }, testInfo) => {
  test.setTimeout(120000);
  const controller = await browser.newContext();
  const observer = await browser.newContext();
  const first = await controller.newPage();
  const second = await observer.newPage();
  try {
  await first.goto('/');
  await second.goto('/');
  await connect(first, config.a);
  await connect(second, config.a);
  await second.getByRole('searchbox').fill(`No workflow matches this ${Date.now()}`);
  await second.getByRole('button', { name: 'Search', exact: true }).click();
  await expect(second.getByRole('heading', { name: /^No (match yet|matching workflows|matches on this page)$/ })).toBeVisible();
  await connect(first, config.b);
  await openSavedConnections(first);
  await first.getByRole('button', { name: /^Studio A/ }).click();
  await first.getByRole('button', { name: 'Daemon settings', exact: true }).click();
  await expect(first.getByLabel('Daemon name')).toHaveValue('Studio A');
  let submitted = 0;
  await first.route('**/v1/daemon/rename', async (route) => {
    submitted++;
    const response = await route.fetch();
    expect(response.ok()).toBe(true);
    await route.abort('failed');
  });
  try {
    await first.getByLabel('Daemon name').fill('Studio B');
    await first.getByRole('button', { name: 'Save daemon name', exact: true }).click();
    await expect(first.getByRole('button', { name: 'Find rename receipt' })).toBeVisible();
    await first.getByRole('button', { name: 'Back to work' }).click();
    await first.getByRole('button', { name: 'Daemon settings', exact: true }).click();
    await expect(first.getByRole('button', { name: 'Find rename receipt' })).toBeVisible();
    await openSavedConnections(second);
    await expect(second.getByRole('button', { name: /^Studio B/ })).toBeVisible();
    await first.getByRole('button', { name: 'Find rename receipt' }).click();
    await expect(first.getByRole('status')).toContainText('Name saved on this daemon');
    await expect(first.getByRole('button', { name: 'Save daemon name', exact: true })).toBeEnabled();
    expect(submitted).toBe(1);
    const duplicates = first.getByRole('button', { name: /^Studio B/ });
    await openSavedConnections(first);
    await expect(duplicates).toHaveCount(2);
    await expect(duplicates.filter({ hasText: config.a.url })).toBeVisible();
    await expect(duplicates.filter({ hasText: config.b.url })).toBeVisible();
    await first.screenshot({ path: testInfo.outputPath('shared-name-desktop.png'), fullPage: true });
    await first.setViewportSize({ width: 390, height: 844 });
    await openDaemonNavigation(first);
    await expect(duplicates.filter({ hasText: config.a.url })).toContainText(config.a.url);
    await expect(duplicates.filter({ hasText: config.b.url })).toContainText(config.b.url);
    expect(await first.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await first.screenshot({ path: testInfo.outputPath('shared-name-phone.png'), fullPage: true });
    await second.reload();
    await expect(second.getByRole('button', { name: /^Studio B/ })).toContainText('Cached name');
    await second.getByRole('button', { name: /^Studio B/ }).click();
    await second.getByLabel('Bearer credential').fill(config.a.token);
    await second.getByRole('button', { name: 'Connect', exact: true }).click();
    await expect(second.getByRole('heading', { name: 'Your workflows' })).toBeVisible();
    await openSavedConnections(second);
    await expect(second.getByRole('button', { name: /^Studio B/ })).toContainText('Connected');
    const fresh = await browser.newContext();
    try {
      const freshPage = await fresh.newPage();
      await freshPage.goto('/');
      await connect(freshPage, config.a);
      await openSavedConnections(freshPage);
      await expect(freshPage.getByRole('button', { name: /^Studio B/ })).toBeVisible();
    } finally { await fresh.close(); }
    const profiles = await first.evaluate(() => JSON.parse(window.localStorage.getItem('milkdrift.connections.v1')!));
    expect(profiles.map((profile: { daemonId: string }) => profile.daemonId)).toEqual([config.a.identity, config.b.identity]);
    expect(JSON.stringify(profiles).includes(config.a.token)).toBe(false);
    expect(JSON.stringify(profiles).includes(config.b.token)).toBe(false);
    await first.unroute('**/v1/daemon/rename');
    const longName = 'A'.repeat(80);
    await first.getByLabel('Daemon name').fill(longName);
    await first.getByRole('button', { name: 'Save daemon name', exact: true }).click();
    await expect(first.getByRole('button', { name: new RegExp(`^${longName}`) })).toBeVisible();
    expect(await first.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await first.getByRole('button', { name: 'Back to work', exact: true }).click();
    await openDaemonNavigation(first);
    await first.getByRole('button', { name: 'New workflow', exact: true }).click();
    await expect(first.getByRole('heading', { name: 'New workflow', exact: true })).toBeVisible();
    expect(await first.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await first.screenshot({ path: testInfo.outputPath('long-daemon-name-composer-phone.png'), fullPage: true });
    await first.getByRole('button', { name: 'Discard draft', exact: true }).click();
    await openDaemonNavigation(first);
    await first.getByRole('button', { name: 'Daemon settings', exact: true }).click();
    await expect(first.getByLabel('Daemon name')).toHaveValue(longName);
  } finally {
    await first.unroute('**/v1/daemon/rename');
    // Leave the shared review fixture with its seeded human-readable name.
    if (!await first.getByLabel('Daemon name').count()) {
      await openDaemonNavigation(first);
      await first.getByRole('button', { name: 'Daemon settings', exact: true }).click();
    }
    if (await first.getByRole('button', { name: 'Find rename receipt' }).count()) {
      await first.getByRole('button', { name: 'Find rename receipt' }).click();
    }
    await first.getByLabel('Daemon name').fill('Studio A');
    await first.getByRole('button', { name: 'Save daemon name', exact: true }).click();
    await openSavedConnections(first);
    await expect(first.getByRole('button', { name: /^Studio A/ })).toBeVisible();
  }
  } finally { await controller.close(); await observer.close(); }
});

test('a bad credential cannot install a saved profile or expose daemon work', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Connect a daemon', exact: true }).click();
  await page.getByLabel('Daemon URL').fill(config.a.url);
  await page.getByLabel('Bearer credential').fill('deliberately-invalid-browser-credential');
  await page.getByRole('button', { name: 'Connect', exact: true }).click();
  await expect(page.getByRole('alert')).toBeVisible();
  await expect(page.getByLabel('Bearer credential')).toHaveValue('');
  await expect(page.getByRole('heading', { name: 'Your workflows' })).toHaveCount(0);
  expect(await page.evaluate(() => window.localStorage.getItem('milkdrift.connections.v1'))).toBeNull();
  await page.getByLabel('Bearer credential').fill(config.a.token);
  await page.getByRole('button', { name: 'Connect', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Your workflows' })).toBeVisible();
});

test('touch alternatives distinguish duplicate task titles and preserve assignment while opening Models and agents', async ({ browser }) => {
  const context = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });
  try {
    const page = await context.newPage(); await page.goto('/'); await connect(page, config.a);
    await newTask(page, 'Repeated task'); await addTask(page, 'Repeated task');
    const selected = page.getByRole('combobox', { name: 'Model or agent', exact: true });
    await expect(selected).toHaveValue(JSON.stringify([config.model_capability, 'model.generate']));
    await page.getByRole('button', { name: 'View models & agents', exact: true }).tap();
    await expect(page.getByRole('heading', { name: 'Models & agents', exact: true })).toBeVisible();
    await page.getByRole('button', { name: 'Back to canvas', exact: true }).tap();
    await expect(instructions(page)).toHaveValue('Repeated task');
    await expect(selected).toHaveValue(JSON.stringify([config.model_capability, 'model.generate']));
    await page.getByRole('button', { name: 'Close details', exact: true }).tap();
    await page.getByRole('button', { name: 'Fit', exact: true }).tap();
    await page.getByRole('button', { name: 'Connect from Repeated task', exact: true }).first().tap();
    await expect(page.getByRole('combobox', { name: 'Destination task', exact: true }).locator('option')).toHaveText(['Choose a task', 'Repeated task · Task 2']);
    await page.getByRole('combobox', { name: 'Destination task', exact: true }).selectOption({ label: 'Repeated task · Task 2' });
    await page.getByLabel('Use the outcome even if it fails', { exact: true }).check();
    await inspector(page).getByRole('button', { name: 'Connect', exact: true }).tap();
    await expect(page.getByText('Connections (1)', { exact: true })).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  } finally { await context.close(); }
});


test('dragging a source connector uses the same visible connection action and keeps drawing local', async ({ page }) => {
  await page.goto('/'); await connect(page, config.a); await newTask(page, 'Use dragged context');
  await closeDetails(page);
  await page.getByRole('button', { name: 'Inputs', exact: true }).click();
  await page.getByRole('button', { name: 'Add text to canvas', exact: true }).click();
  await page.getByLabel('Input text', { exact: true }).fill('Research context to connect');
  await closeDetails(page); await page.getByRole('button', { name: 'Fit', exact: true }).click();
  const source = await page.getByRole('button', { name: 'Connect from Research context to connect', exact: true }).boundingBox();
  const destination = await taskNode(page, 'Use dragged context').locator('.node-content').boundingBox();
  expect(source).toBeTruthy(); expect(destination).toBeTruthy();
  let submitted = 0; page.on('request', (request) => { if (request.method() === 'POST') submitted++; });
  await page.mouse.move(source!.x + source!.width / 2, source!.y + source!.height / 2);
  await page.mouse.down(); await page.mouse.move(destination!.x + destination!.width / 2, destination!.y + destination!.height / 2, { steps: 12 }); await page.mouse.up();
  await expect(page.getByRole('combobox', { name: 'Destination task', exact: true })).toHaveValue(await taskNode(page, 'Use dragged context').getAttribute('data-node') ?? '');
  await inspector(page).getByRole('button', { name: 'Connect', exact: true }).click();
  await expect(page.getByText('Connections (1)', { exact: true })).toBeVisible();
  expect(submitted).toBe(0);
  await closeDetails(page);
  await page.getByRole('button', { name: 'Connect from Research context to connect', exact: true }).click();
  await expect(page.getByRole('combobox', { name: 'Destination task', exact: true })).toBeVisible();
});

test('the finite drawing limit retains all thirty-two tasks and provides a discard path', async ({ page }) => {
  await page.goto('/'); await connect(page, config.a); await newTask(page, 'First retained draft');
  for (let index = 1; index < 32; index++) await addTask(page, `Retained draft ${index + 1}`);
  await page.getByRole('button', { name: 'New task', exact: true }).click();
  await expect(page.getByRole('alert')).toContainText('at most 32 changes');
  await expect(page.locator('.graph-node.is-draft.task')).toHaveCount(32);
  await expect(instructions(page)).toHaveValue('Retained draft 32');
  await page.getByRole('button', { name: 'Discard task', exact: true }).click();
  await addTask(page, 'Replacement within the limit');
  await expect(page.locator('.graph-node.is-draft.task')).toHaveCount(32);
  await expect(instructions(page)).toHaveValue('Replacement within the limit');
});


test('changed executor metadata refuses submission and retains the complete drawing for review', async ({ page }) => {
  await page.goto('/'); await connect(page, config.a); await newTask(page, 'Keep my changed-executor drawing');
  await addText(page, 'Context must remain attached');
  let submitted = 0;
  page.on('request', (request) => { if (request.method() === 'POST') submitted++; });
  await page.route('**/v1/session', async (route) => {
    const response = await route.fetch();
    const session = await response.json();
    for (const choice of session.value.authoring) if (choice.capability.id === config.model_capability) choice.generation++;
    await route.fulfill({ response, json: session });
  });
  try {
  await apply(page).click();
  await expect(page.getByRole('alert')).toContainText('changed. Reselect it');
  await expect(page.locator('.graph-node.is-draft.task')).toHaveCount(1);
  await expect(page.locator('.graph-node.is-draft.source')).toHaveCount(1);
  await expect(page.getByText('Connections (1)', { exact: true })).toBeVisible();
  await expect(page.getByLabel('Input text', { exact: true })).toHaveValue('Context must remain attached');
  expect(submitted).toBe(0);
  } finally { await page.unrouteAll({ behavior: 'wait' }); }
});

test('a failed producer blocks its result consumer until the user deliberately chooses the retained outcome', async ({ page }) => {
  const title = `Failure policy ${Date.now()}`, consumer = 'Review the failed analysis';
  await page.goto('/'); await connect(page, config.a); await newTask(page, title, config.capability, 'process.execute');
  await attach(page, { name: 'Broken.toml', mimeType: 'text/plain', buffer: Buffer.from('[package\nname = "broken manifest"\n') });
  await addTask(page, consumer); await connectNodes(page, title, consumer);
  await apply(page).click(); await waitState(page, title, 'failed');
  await expect(taskNode(page, consumer).locator('.node-state')).toContainText('queued');
  // The blocked reason is a later durable transition than the producer failure.
  await expect(taskNode(page, consumer).locator('.node-description')).toHaveText(`Failed prerequisite · ${title}`);
  await selectTask(page, consumer); await page.getByRole('button', { name: 'Edit task', exact: true }).click();
  await inspector(page).locator('.inspector-connections').getByRole('button').filter({ hasText: title }).click();
  await page.getByRole('button', { name: 'Use the outcome even if it fails', exact: true }).click();
  const submission = page.waitForRequest((request) => request.method() === 'POST' && request.url().endsWith('/changes'));
  await apply(page).click();
  const body = (await submission).postDataJSON();
  expect(body.changes).toHaveLength(1);
  expect(Object.values(body.changes[0].definition.inputs)).toEqual([expect.objectContaining({ kind: 'settled_outcome' })]);
  expect(body.changes[0].definition.dependency_predicates).toEqual({ [body.changes[0].definition.dependencies[0]]: 'settled' });
  await result(page, consumer);
  await expect(taskNode(page, title).locator('.node-state')).toContainText('failed');
  await expect(inspector(page)).toContainText('Outcome, including failure');
});


test('replacing a shared input visibly affects future starts while an earlier task keeps its frozen context', async ({ page }) => {
  const title = `Shared context ${Date.now()}`, future = 'Future shared-context consumer';
  await page.goto('/'); await connect(page, config.a); await newTask(page, title);
  await addText(page, 'Shared context to supply');
  await page.getByLabel('Supply this input later', { exact: true }).check();
  await addTask(page, future);
  await connectNodes(page, 'Shared context to supply', future);
  await addText(page, 'Hold the future task');
  await page.getByLabel('Supply this input later', { exact: true }).check();
  await apply(page).click(); await waitState(page, title, 'queued');
  for (const task of [title, future]) {
    await expect(taskNode(page, task).locator('.node-description')).toHaveText('Waiting for a required input');
  }
  await expect(page.getByRole('button', { name: 'New task', exact: true })).toBeEnabled();
  await closeDetails(page); await page.getByRole('button', { name: 'Fit', exact: true }).click();
  await page.locator('.graph-node.source .node-content').first().click();
  await expect(inspector(page)).toContainText(title); await expect(inspector(page)).toContainText(future);
  await page.getByLabel('Replacement text', { exact: true }).fill('Original shared context');
  await page.getByRole('button', { name: 'Supply input', exact: true }).click(); await apply(page).click();
  await waitState(page, title, 'completed'); await expect(taskNode(page, future).locator('.node-state')).toContainText('queued');
  await expect(page.getByRole('button', { name: 'New task', exact: true })).toBeEnabled();
  await closeDetails(page); await page.getByRole('button', { name: 'Fit', exact: true }).click();
  await page.locator('.graph-node.source .node-content').filter({ hasText: 'Original shared context' }).click();
  await expect(inspector(page).getByText(/^Affected future tasks:/)).toHaveText(`Affected future tasks: ${future}.`);
  await page.getByLabel('Replacement text', { exact: true }).fill('Replacement shared context');
  await page.getByRole('button', { name: 'Supply input', exact: true }).click(); await apply(page).click();
  await selectTask(page, title); await page.getByText('Inputs used at start', { exact: true }).click();
  const frozen = inspector(page).locator('details').filter({ has: page.getByText('Inputs used at start', { exact: true }) });
  await expect(frozen).toContainText('Original shared context'); await expect(frozen).not.toContainText('Replacement shared context');
  await closeDetails(page); await page.getByRole('button', { name: 'Fit', exact: true }).click();
  await page.locator('.graph-node.source .node-content').filter({ hasText: 'Missing required input' }).click();
  await page.getByLabel('Replacement text', { exact: true }).fill('The later task can now start');
  await page.getByRole('button', { name: 'Supply input', exact: true }).click(); await apply(page).click();
  await result(page, future); await page.getByText('Inputs used at start', { exact: true }).click();
  const later = inspector(page).locator('details').filter({ has: page.getByText('Inputs used at start', { exact: true }) });
  await expect(later).toContainText('Replacement shared context'); await expect(later).not.toContainText('Original shared context');
});

test('a start racing an edit refuses the drawing while retaining instructions and actual execution history', async ({ page, browser }) => {
  test.setTimeout(120000);
  const title = `Start race ${Date.now()}`, changed = 'Keep this prospective edit after another client starts the task.';
  await page.goto('/'); await connect(page, config.a); await submit(page, title, config.input_b, true); await waitMissing(page, title);
  await page.getByRole('button', { name: 'Edit task', exact: true }).click(); await instructions(page).fill(changed);
  const other = await browser.newContext();
  try {
    const second = await other.newPage(); await second.goto('/'); await connect(second, config.a); await discoverWorkflow(second, title); await waitMissing(second, title);
    await supply(second, config.input_b); await apply(second).click(); await waitState(second, title, 'running');
    let mutations = 0; page.on('request', (request) => { if (request.method() === 'POST') mutations++; });
    const refusal = page.waitForResponse((response) => response.request().method() === 'POST' && response.url().endsWith('/changes'), { timeout: 30000 });
    await apply(page).click(); expect((await refusal).status()).toBe(409);
    await expect(page.getByRole('button', { name: 'Refresh workflow for review', exact: true })).toBeVisible();
    await expect(instructions(page)).toHaveValue(changed);
    await page.getByRole('button', { name: 'Refresh workflow for review', exact: true }).click();
    await expect(page.getByRole('alert')).toContainText('has started');
    await expect(instructions(page)).toHaveValue(changed); expect(mutations).toBe(1);
    await result(second, title); await expect(inspector(second).locator('.task-instructions')).toHaveText(title);
    await second.getByText('Timing & history', { exact: true }).click(); await expect(inspector(second)).not.toContainText('Not started');
    await expect(page.locator('.graph-node.task')).toHaveCount(1);
  } finally { await other.close(); }
});

test('a method owner queues Compare delivery, changes calibration and returns to a local copy with named results', async ({ page, browser }, testInfo) => {
  const owner = config.a_method;
  if (!owner || !config.model_capability) throw new Error('Use a fresh --canvas-cases fixture with a method owner and controlled model.');
  const button = (client: Page, name: string) => client.getByRole('button', { name, exact: true });
  const click = async (name: string) => button(page, name).click();
  const task = async (index: number, title: string, inputs: string[]) => {
    await click('Add method task');
    const card = page.getByRole('article', { name: `Method task ${index}` });
    await expect(card.getByLabel('Task title')).toBeFocused();
    await card.getByLabel('Task title').fill(title);
    await card.getByLabel('Instructions', { exact: true }).fill(title);
    await card.getByRole('combobox', { name: 'Model or agent' }).selectOption(JSON.stringify([config.model_capability, 'model.generate']));
    for (const label of inputs) await card.getByRole('combobox', { name: 'Connect input' }).selectOption({ label });
    return card;
  };
  const publish = async (name: string, title: string) => {
    await page.getByLabel('Result name').fill(name);
    await page.getByRole('combobox', { name: 'Result source' }).selectOption({ label: `${title} · model_response` });
    await click('Export result');
  };
  const addParameter = async (name: string, late = false) => {
    await page.getByLabel('Parameter name').fill(name);
    await click('Add parameter');
    if (late) await page.getByRole('combobox', { name, exact: true }).selectOption('late_text');
  };
  const calibration = 'Measure reference clock';
  const review = 'Review both delivery measurements';
  const title = 'Investigate the second client';
  const changed = 'Report clock error and sample count.';
  await page.goto('/');
  await connect(page, owner);
  await click('Methods');
  await click('New method');
  await page.getByLabel('Method name').fill('Calibration');
  await addParameter('fixture', true);
  await page.getByLabel('Instruction name').fill('clock-error');
  await click('Add instruction');
  await page.getByLabel('clock-error', { exact: true }).fill('Report clock error.');
  const clock = await task(1, calibration, ['Parameter · fixture']);
  await clock.getByLabel('Apply clock-error').check();
  await publish('clock', calibration);
  await page.route('**/v1/method-commands', async route => {
    if (route.request().method() !== 'POST') return route.continue();
    expect((await route.fetch()).ok()).toBe(true);
    await route.abort('failed');
  });
  await click('Save method');
  await click('Find method receipt');
  await expect(page.getByText('Method saved at generation 1.')).toBeVisible();
  await page.unroute('**/v1/method-commands');

  await click('New method');
  await page.getByLabel('Method name').fill('Compare delivery');
  await addParameter('report');
  await addParameter('fixture', true);
  await page.getByRole('combobox', { name: 'Nested method', exact: true }).selectOption({ label: 'Calibration · generation 1' });
  await click('Add nested method');
  await expect(page.getByRole('combobox', { name: 'Forward to fixture' })).toBeFocused();
  await expect(page.getByRole('button', { name: 'Save method', exact: true })).toBeDisabled();
  await page.getByRole('combobox', { name: 'Forward to fixture' }).selectOption('fixture');
  const sources = ['Parameter · report', 'Calibration · nested_1 · clock'];
  await task(1, 'Measure A', sources);
  await task(2, 'Measure B', sources);
  await task(3, review, ['Measure A · model_response', 'Measure B · model_response']);
  await publish('comparison', review);
  await click('Save method');
  await expect(page.getByText('Method saved at generation 1.')).toBeVisible();
  await createSimpleWorkflow(page, title);
  const changes: string[] = [];
  page.on('request', request => {
    if (request.method() === 'POST' && request.url().endsWith('/changes')) changes.push(request.url());
  });
  await click('Use method');
  await page.getByRole('combobox', { name: 'Choose method' }).selectOption({ label: 'Calibration' });
  await page.getByLabel('Purpose').fill('Withdraw this trial before running the comparison.');
  await page.getByLabel(/fixture · Can arrive/).selectOption('later');
  await click('Preview method');
  await click('Queue method');
  await click('Preview queued use');
  await page.route('**/v1/method-commands', async route => {
    if (route.request().method() !== 'POST') return route.continue();
    expect(route.request().postDataJSON().command).toMatchObject({ kind: 'withdraw', expected_version: 1 });
    expect((await route.fetch()).ok()).toBe(true);
    await route.abort('failed');
  });
  await click('Withdraw use');
  await click('Find method receipt');
  await expect(page.getByText('Withdrew the queued use.')).toBeVisible();
  await expect(page.getByText('Queued uses (0)')).toBeVisible();
  await page.unroute('**/v1/method-commands');
  await page.getByRole('combobox', { name: 'Choose method' }).selectOption({ label: 'Compare delivery' });
  await page.getByLabel('Purpose').fill('Measure both clients against the same report.');
  await page.getByLabel(/fixture · Can arrive/).selectOption('later');
  await page.getByLabel(/report · Needed/).selectOption('text');
  await page.getByLabel('Text for report').fill('The second client updated later.');
  await click('Preview method');
  await expect(inspector(page)).toContainText('Report clock error.');
  await click('Queue method');
  await expect(button(page, 'Preview queued use')).toBeVisible();

  const editCalibration = async (text: string, generation: number) => {
    await click('Methods');
    await page.getByRole('combobox', { name: 'Saved method', exact: true }).selectOption({ label: 'Calibration' });
    await click('Edit method');
    await page.getByLabel('clock-error', { exact: true }).fill(text);
    await click('Save method');
    await expect(page.getByText(`Method saved at generation ${generation}.`)).toBeVisible();
    await click('Back to work');
  };
  await editCalibration(changed, 2);
  await click('Preview queued use');
  await expect(inspector(page).getByRole('heading', { name: /Current preview/ })).toBeFocused();
  await expect(inspector(page)).toContainText(changed);
  const sent = page.waitForResponse(response => response.request().method() === 'POST' && response.url().endsWith('/method-commands'));
  await click('Activate method');
  const activation = await sent;
  expect(activation.ok()).toBe(true);
  const receipt = (await activation.json()).value as MethodReceiptDto;
  expect(activation.request().postDataJSON()).toEqual({ request_id: receipt.id, command: { kind: 'activate', expected_version: 1, use_id: receipt.id } });
  expect(Object.keys(receipt.aliases)).toHaveLength(4);
  expect(receipt.exports.comparison).toEqual({ task: receipt.aliases.task_3, output: 'model_response' });
  await waitState(page, calibration, 'queued');
  await editCalibration('An instruction for a later use only.', 3);
  expect(changes).toEqual([]);

  const fresh = await browser.newPage();
  try {
    await fresh.goto('/');
    await connect(fresh, owner);
    await discoverWorkflow(fresh, title);
    await selectTask(fresh, calibration);
    await expect(inspector(fresh)).toContainText('Calibration · generation 2');
    await expect(inspector(fresh)).toContainText(changed);
    await expect(inspector(fresh)).not.toContainText('An instruction for a later use only.');
    await button(fresh, 'Edit task').click();
    await instructions(fresh).fill('Local clock check. ' + changed);
    await apply(fresh).click();
    await selectTask(fresh, calibration);
    await expect(inspector(fresh)).toContainText('Edited locally.');
    await expect(fresh.locator('.graph-node.source')).not.toHaveCount(0);
    await expect(fresh.getByText('Required input · fixture', { exact: true }).first()).toBeVisible();
    await button(fresh, 'Fit').click();
    await fresh.screenshot({ path: testInfo.outputPath('method-local-edit.png'), fullPage: true });
    await supply(fresh, config.input_a);
    await apply(fresh).click();
    await expect(await result(fresh, review)).toContainText('Controlled analysis');
    const follow = 'Check the published comparison';
    await addTask(fresh, follow);
    await connectNodes(fresh, review, follow);
    const downstream = fresh.waitForRequest(request => request.method() === 'POST' && request.url().endsWith('/changes'));
    await apply(fresh).click();
    const definition = (await downstream).postDataJSON().changes[0].definition;
    expect(Object.values(definition.inputs)).toEqual([{ kind: 'task_output', ...receipt.exports.comparison, optional: false }]);
    await waitState(fresh, follow, 'completed');
  } finally { await fresh.close(); }
});
