import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { expect, test, type Page } from '@playwright/test';
import { findWorkflow } from './discovery';
import { button, connect, read, record } from './return-visits';
import { decodeResponse, type WorkflowReadDto, type WorkflowReceipt } from '../../src/lib/protocol.generated';

// Each run starts with a new browser profile. The only fixture information
// used to resume is the endpoint and its token file.
async function returnToReview(page: Page, path: string, host: 'a' | 'b') {
  const config = JSON.parse(readFileSync(path, 'utf8')) as Record<'a' | 'b', { url: string }>;
  const { url } = config[host];
  const writes: string[] = [];
  page.on('request', (request) => {
    if (request.method() === 'POST' && request.url().startsWith(url + '/')) writes.push(request.url());
  });
  const button = (name: string) => page.getByRole('button', { name, exact: true });
  await page.goto('/');
  await button('Add daemon connection').click();
  await page.getByLabel('Daemon URL').fill(url);
  const chooser = page.waitForEvent('filechooser');
  await button('Use a local token file').click();
  await (await chooser).setFiles(join(dirname(path), 'credentials-' + host, 'operator.token'));
  await expect(page.getByText(/Token file selected/)).toBeVisible();
  await button('Connect').click();
  await expect(page.getByRole('heading', { name: 'Your workflows' })).toBeVisible();
  const workflow = await findWorkflow(page, 'What delayed the second client?');
  await workflow.match.click();
  await button('List').click();
  await button('Workflow').click();
  const review = page.getByRole('region', { name: 'Workflow decisions' });
  const assessment = review.getByRole('article', { name: 'Assessment recorded under objective' });
  await expect(review.getByRole('heading', { name: /^Current direction/ })).toBeVisible();
  await expect(review.getByText(/^Next step · /)).toBeVisible();
  await expect(assessment.getByText('objective · waiting')).toBeVisible();
  await expect(assessment.getByText('Decision · ask')).toBeVisible();
  await expect(assessment.getByText(/^Browser paint timing is missing/)).toContainText('Capture the first visible frame');
  await assessment.getByText('Earlier review decisions', { exact: true }).press('Enter');
  await expect(assessment.getByText('Decision · investigate')).toBeVisible();
  await expect(assessment.getByRole('button', { name: /^View added task/ })).toHaveCount(1);
  return { review, assessment, button, writes };
}

const path = process.env.MILKDRIFT_ASSESSMENT_CONFIG;
if (path) {
  test('an evidence approver can inspect the clock report but neither owner-only check offers approval', async ({ page }) => {
    const root = dirname(path);
    await connect(page, root, 'a', 'approver');
    const receipt = read<WorkflowReceipt>(root, 'clock-exchange.json');
    const workflow = await findWorkflow(page, 'Check how the clock was calibrated');
    const opening = page.waitForResponse(r => r.url().endsWith('/v1/workflows/' + receipt.workflow_id) && r.request().method() === 'GET');
    await workflow.match.press('Enter');
    const view = decodeResponse<WorkflowReadDto>(await (await opening).json());
    expect(view.review).toMatchObject({ can_attest: true, is_owner: false, can_steer: false });
    await button(page, 'Workflow').click();
    const review = page.getByRole('region', { name: 'Workflow decisions' });
    await expect(review.getByText('Only the original owner can approve this check.', { exact: true })).toHaveCount(2);
    await expect(review.getByRole('button', { name: /^Draft approval/ })).toHaveCount(0);
    await review.getByRole('button', { name: /^View verifier/ }).first().click();
    await expect(review.locator('pre')).toContainText('local');
  });

  test('a restarted owner sees spending follow the verdict after two existing names are exchanged', async ({ page }) => {
    const root = dirname(path);
    await connect(page, root, 'a');
    const receipt = read<WorkflowReceipt>(root, 'clock-exchange.json');
    const base = '/v1/workflows/' + receipt.workflow_id;
    const workflow = await findWorkflow(page, 'Check how the clock was calibrated');
    const opening = page.waitForResponse(r => r.url().endsWith(base) && r.request().method() === 'GET');
    await workflow.match.press('Enter');
    const view = decodeResponse<WorkflowReadDto>(await (await opening).json());
    expect(view.generation).toBe(receipt.generation);
    expect(view.admitted_tasks).toBe(3);
    expect(view.review?.assessments).toMatchObject([{ check: 'First', status: 'disabled', rounds: 1 }]);
    const checks = view.review!.direction!.checks;
    expect(checks).toMatchObject([
      { name: 'Second', positive: 'local', output: 'report' },
      { name: 'First', positive: 'paired', output: 'report' },
    ]);
    expect(checks[0].verifier).toBe(checks[1].verifier);
    await button(page, 'Workflow').click();
    const review = page.getByRole('region', { name: 'Workflow decisions' });
    const click = (name: string) => button(page, name).click();
    const writes: string[] = [];
    page.on('request', r => { if (r.method() === 'POST') writes.push(new URL(r.url()).pathname); });
    const grant = review.getByRole('article', { name: 'Assessment recorded under First' });
    await expect(review.getByRole('button', { name: /^Draft approval/ })).toHaveCount(2);
    const check = review.getByLabel('Assess which requirement?');
    const rounds = review.getByLabel('Maximum rounds');
    const stall = review.getByLabel('Consecutive rounds without progress');
    const count = review.getByText(/Rounds already used still count/);
    const advice = review.getByText(/A grant recorded under this name may belong to another requirement/);
    await expect(review.getByRole('button', { name: /^Disable review/ })).toHaveCount(0);
    await click('Set up ongoing review');
    await check.selectOption('First');
    await review.getByRole('combobox', { name: 'Reviewer' }).selectOption('controlled-planner');
    await rounds.fill('1');
    await stall.fill('1');
    await review.getByLabel('Reason for this decision').fill('Review the matched requirement.');
    await expect(count).toHaveCount(0);
    await expect(advice).toBeVisible();
    await expect(grant).toContainText('Review history · 1 of 2 rounds used');
    await click('Preview decision');
    await expect(button(page, 'Start ongoing review')).toBeEnabled();
    await expect(count).toHaveCount(0);
    await expect(advice).toBeVisible();
    await expect(review.getByText('Assess · First', { exact: true })).toBeVisible();
    await click('Edit decision');
    await check.selectOption('Second');
    await click('Preview decision');
    await expect(review.getByRole('alert')).toContainText(/rounds already spent/i);
    await expect(check).toHaveValue('Second');
    await rounds.fill('2');
    await stall.fill('2');
    await click('Preview decision');
    await expect(review.getByText('Assess · Second', { exact: true })).toBeVisible();
    await expect(count).toHaveCount(0);
    await expect(advice).toBeVisible();
    const returned = page.waitForResponse(async r => r.url().endsWith(base) && r.request().method() === 'GET'
      && !!decodeResponse<WorkflowReadDto>(await r.json()).review?.assessments?.some(item => item.check === 'Second' && item.status === 'waiting'));
    await click('Start ongoing review');
    const after = decodeResponse<WorkflowReadDto>(await (await returned).json());
    expect(after.admitted_tasks).toBe(4);
    expect(after.tasks.filter(t => t.title === 'Assess Second · round 2')).toMatchObject([{ entered: true, state: 'completed' }]);
    expect(after.review?.assessments?.find(item => item.check === 'Second')).toMatchObject({
      rounds: 2, round_limit: 2, streak: 2, decisions: [{ disposition: 'ask' }],
    });
    const current = review.getByRole('article', { name: 'Assessment recorded under Second' });
    await expect(current).toContainText('Review history · 2 of 2 rounds used');
    await expect(button(page, 'Disable review for Second')).toBeVisible();
    await expect(button(page, 'Disable review for First')).toHaveCount(0);
    await expect(grant).toContainText('1 of 2 rounds used');
    expect(writes).toEqual([...Array(3).fill(base + '/direction-preview'), base + '/changes']);
    record(root, 'clock-return.json', { generation: after.generation, assessments: after.review?.assessments, writes });
  });

  test('an unattended review compares setup and a direct read once', async ({ page }) => {
    const { review, assessment, writes } = await returnToReview(page, path, 'a');
    await expect(assessment).toContainText('2 of 5 rounds used');
    await expect(assessment.getByText('Decision · conflict')).toHaveCount(0);
    await assessment.getByRole('button', { name: /^View added task · Separate session setup/ }).click();
    await expect(review.locator('pre')).toContainText(/Session setup took \d+ µs. A direct workflow read took \d+ µs/);
    expect(writes).toEqual([]);
  });

  test('a fresh client sees the redirect, old conflict and current trace, and can correct a spent round limit', async ({ page }) => {
    const { review, assessment, button, writes } = await returnToReview(page, path, 'b');
    await expect(review.getByText('Measure browser refresh separately from notification delivery.', { exact: true })).toBeVisible();
    await expect(review.getByText(/^Why · The slow test included setup/)).toBeVisible();
    // The recorded gap here repeats the objective. Keep the specific request
    // for a browser measurement visible without repeating the objective.
    await expect(assessment.getByText(/^Evidence gap · /)).toHaveCount(0);
    await expect(assessment.getByText(/^Browser paint timing is missing/)).toBeVisible();
    await expect(assessment).toContainText('3 of 5 rounds used');
    await expect(assessment.getByText('Decision · conflict')).toBeVisible();
    await expect(assessment.getByText(/No work was admitted from the old review/)).toBeVisible();
    await assessment.getByRole('button', { name: /^View reviewer response · Assess objective · round 1/ }).click();
    await expect(review.locator('pre')).toContainText('Separate session setup from a direct read');
    await review.getByRole('button', { name: /^View challenge · R/ }).click();
    await expect(review.locator('pre')).toContainText('The slow test includes setup.');
    await assessment.getByRole('button', { name: /^View added task · C · Trace invalidation/ }).click();
    await expect(review.locator('pre')).toContainText(/Invalidation to refresh took \d+ µs and \d+ µs/);
    await expect(review.locator('pre')).toContainText('Browser paint was not observed.');
    await expect(review.locator('pre')).not.toContainText('provider_metadata');
    await review.getByText('Response details', { exact: true }).click();
    await expect(review.locator('details code').filter({ hasText: /provider_metadata/ })).toBeVisible();
    await button('Close evidence').click();
    expect(writes).toEqual([]);

    await button('Edit review for objective').click();
    await expect(review.getByLabel('Assess which requirement?')).toHaveValue('objective');
    await expect(review.getByRole('combobox', { name: 'Reviewer' })).toHaveValue('controlled-planner');
    await expect(review.getByLabel('Maximum rounds')).toHaveValue('5');
    await expect(review.getByLabel('Reason for this decision')).toHaveValue('');
    await button('Discard decision').click();
    await expect(assessment).toContainText('3 of 5 rounds used');
    expect(writes).toEqual([]);

    await expect(button('Set up ongoing review')).toHaveCount(0);
    await button('Edit review for objective').click();
    await review.getByLabel('Assess which requirement?').selectOption({ label: 'Workflow objective' });
    await review.getByRole('combobox', { name: 'Reviewer' }).selectOption('controlled-planner');
    const rounds = review.getByLabel('Maximum rounds');
    const reason = review.getByLabel('Reason for this decision');
    const source = review.getByRole('checkbox', { name: /^R · Challenge/ });
    await source.check();
    await rounds.fill('3');
    await review.getByLabel('Consecutive rounds without progress').fill('2');
    await reason.fill('Review the setup objection under the new direction.');
    await button('Preview decision').click();
    await expect(review.getByRole('alert')).toContainText(/rounds already spent/i);
    await expect(reason).toHaveValue('Review the setup objection under the new direction.');
    await expect(source).toBeChecked();
    await rounds.fill('5');
    await button('Preview decision').click();
    await expect(assessment).toContainText('Review history · 3 of 5 rounds used');
    await expect(review.getByText(/Earlier rounds for this requirement still count/)).toBeVisible();
    await expect(review.getByRole('button', { name: /^View selected evidence · R/ })).toBeVisible();
    await expect(button('Update ongoing review')).toBeEnabled();
    // Leave the original wait intact for another returning operator.
    await button('Edit decision').click();
    await button('Discard decision').click();
    await expect(assessment.getByText('objective · waiting')).toBeVisible();
    expect(writes).toHaveLength(2);
    for (const url of writes) expect(url).toMatch(/\/direction-preview$/);
  });
}
