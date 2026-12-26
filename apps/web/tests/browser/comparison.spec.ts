import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { expect, test } from '@playwright/test';
import { decodeResponse, type DirectionPreviewDto, type TaskSessionDto, type WorkflowDecisionDto, type WorkflowOperationDto, type WorkflowReadDto, type WorkflowReceipt } from '../../src/lib/protocol.generated';
import { findWorkflow } from './discovery';

interface ComparisonFixture {
  a: { url: string; identity: string };
  comparison: {
    workflow: string; title: string; generation: number; measurement: string;
    challenge: string; calibration: string; operations: WorkflowOperationDto[];
  };
}

// This case consumes the initial, paused investigation. Ordinary canvas
// fixtures have no comparison owner and must remain independent.
const path = process.env.MILKDRIFT_COMPARISON_CONFIG;
if (path) test('a returning owner reviews a challenge and redirects a paused investigation while carrying calibration', async ({ page }) => {
  const { a, comparison: seed } = JSON.parse(readFileSync(path, 'utf8')) as ComparisonFixture;
  const origin = new URL(a.url).origin;
  const base = `${origin}/v1/workflows/${encodeURIComponent(seed.workflow)}`;
  const review = page.getByRole('region', { name: 'Workflow decisions' });
  const paused = page.getByRole('region', { name: 'Workflow pause' });
  const button = (name: string) => page.getByRole('button', { name, exact: true });
  const mutations: string[] = [];
  page.on('request', (request) => {
    if (request.method() === 'POST' && request.url().startsWith(origin + '/')) mutations.push(request.url());
  });
  await page.goto('/');
  await button('Add daemon connection').click();
  await page.getByLabel('Daemon URL').fill(a.url);
  const chooser = page.waitForEvent('filechooser');
  await button('Use a local token file').click();
  await (await chooser).setFiles(join(dirname(path), 'credentials-a', 'operator.token'));
  await expect(page.getByText(/Token file selected/)).toBeVisible();
  const sessionRead = page.waitForResponse((response) => response.url() === origin + '/v1/session' && response.request().method() === 'GET');
  await button('Connect').click();
  const session = decodeResponse<TaskSessionDto>(await (await sessionRead).json());
  expect(session.daemon_id).toBe(a.identity);
  await expect(page.getByRole('heading', { name: 'Your workflows' })).toBeVisible();
  const workflow = await findWorkflow(page, seed.title);
  const initialRead = page.waitForResponse((response) => response.url() === base && response.request().method() === 'GET');
  await workflow.match.click();
  const initial = decodeResponse<WorkflowReadDto>(await (await initialRead).json());
  expect(initial.generation).toBe(seed.generation);
  expect(initial.review?.direction).toBeNull();
  expect(initial.tasks.find((task) => task.id === seed.calibration)).toMatchObject({ state: 'queued', entered: false });
  for (const id of [seed.measurement, seed.challenge]) {
    expect(initial.tasks.find((task) => task.id === id)).toMatchObject({ state: 'completed', has_result: true });
  }
  await expect(paused).toContainText('Review the objection');
  await button('List').click();
  await button('Workflow').click();

  async function decide(decision: Extract<WorkflowDecisionDto, { kind: 'enroll' | 'redirect' }>, generation: number) {
    await review.getByLabel('Objective', { exact: true }).fill(decision.objective);
    await review.locator('label').filter({ hasText: seed.calibration }).getByRole('checkbox').check();
    await review.getByLabel('Reason for this decision').fill(decision.reason);
    const previewRead = page.waitForResponse((response) => response.url() === base + '/direction-preview' && response.request().method() === 'POST');
    await button('Preview decision').click();
    const previewResponse = await previewRead;
    expect(previewResponse.request().postDataJSON()).toEqual({ expected_generation: generation, decision });
    expect(previewResponse.ok()).toBe(true);
    const preview = decodeResponse<DirectionPreviewDto>(await previewResponse.json());
    expect(preview.generation).toBe(generation);
    expect(preview.tasks.find((task) => task.task === seed.calibration)).toMatchObject({ permitted: true, entered: false });
    await expect(review.getByText('Permission before and after')).toBeVisible();
    await expect(paused).toBeVisible();
    const submission = page.waitForResponse((response) => response.url() === base + '/changes' && response.request().method() === 'POST');
    await button(decision.kind === 'enroll' ? 'Confirm enrollment' : 'Confirm redirect').click();
    const response = await submission;
    expect(response.ok()).toBe(true);
    const receipt = decodeResponse<WorkflowReceipt>(await response.json());
    expect(receipt.workflow_id).toBe(seed.workflow);
    expect(receipt.generation).toBe(generation + 1);
    expect(response.request().postDataJSON()).toEqual({
      request_id: receipt.request_id, expected_generation: generation,
      changes: [{ kind: 'guide', decision, preview: preview.proof }],
    });
    await expect(review.getByRole('heading', { name: `Current direction · generation ${receipt.generation}`, exact: true })).toBeVisible();
    await expect(review.getByText(decision.objective, { exact: true })).toBeVisible();
    await expect(paused).toBeVisible();
    return receipt;
  }

  await button('Start manual steering').click();
  for (const selection of seed.operations) {
    const label = review.locator('label').filter({ hasText: `${selection.capability} · ${selection.operation}` });
    await expect(label).toContainText(`generation ${selection.generation}`);
    await label.getByRole('checkbox').check();
  }
  const enrollment = await decide({
    kind: 'enroll', objective: 'Investigate the delay in local daemon reads.',
    reason: 'Retain the measurements and independent clock calibration for review.',
    operations: seed.operations, checks: [], carry: [seed.calibration],
  }, seed.generation);
  await button('Canvas').click();
  await button('Redirect work').click();
  await review.getByRole('combobox', { name: 'Challenge that changed the direction' }).selectOption(seed.challenge);
  const redirect = await decide({
    kind: 'redirect', objective: 'Compare client refresh for the same accepted edit on fresh and populated stores.',
    reason: 'Empty reads cannot explain delivery to another client. Calibration has no shared inputs or writes.',
    dissent: seed.challenge, carry: [seed.calibration],
  }, enrollment.generation);
  expect(redirect.request_id).not.toBe(enrollment.request_id);
  await expect(review.getByText('Carried forward on this page')).toBeVisible();
  await review.getByRole('button', { name: /^View challenge · R/ }).click();
  await expect(review.locator('pre')).toContainText('Empty-page HTTP reads cannot explain');
  await review.getByRole('button', { name: /^View source · report · M/ }).click();
  await expect(review.locator('pre')).toContainText('Three authenticated empty-page HTTP reads');
  await review.getByText('Your recent acceptances', { exact: true }).click();
  await button(`Find receipt · generation ${redirect.generation} · ${redirect.request_id}`).click();
  await expect(review.getByText(/Receipt confirmed/)).toContainText(redirect.request_id);
  await expect(paused).toBeVisible();
  expect(mutations).toEqual([base + '/direction-preview', base + '/changes', base + '/direction-preview', base + '/changes']);
});
