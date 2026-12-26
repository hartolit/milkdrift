import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { expect, test, type Page } from '@playwright/test';
import { findWorkflow } from './discovery';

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
  const assessment = review.getByRole('article', { name: 'Assessment for objective' });
  await expect(review.getByRole('heading', { name: /^Current direction/ })).toBeVisible();
  await expect(review.getByText(/^Next step · /)).toBeVisible();
  await expect(assessment.getByText('objective · waiting')).toBeVisible();
  await expect(assessment.getByText('Decision · ask')).toBeVisible();
  await expect(assessment.getByText(/^Browser paint timing is missing/)).toContainText('Capture the first visible frame');
  await assessment.getByText('Earlier assessment decisions', { exact: true }).press('Enter');
  await expect(assessment.getByText('Decision · investigate')).toBeVisible();
  await expect(assessment.getByRole('button', { name: /^View admitted task/ })).toHaveCount(1);
  return { review, assessment, button, writes };
}

const path = process.env.MILKDRIFT_ASSESSMENT_CONFIG;
if (path) {
  test('an unattended review compares setup and a direct read once', async ({ page }) => {
    const { review, assessment, writes } = await returnToReview(page, path, 'a');
    await expect(assessment).toContainText('2 of 5 rounds used');
    await expect(assessment.getByText('Decision · conflict')).toHaveCount(0);
    await assessment.getByRole('button', { name: /^View admitted task · Separate session setup/ }).click();
    await expect(review.locator('pre')).toContainText(/Session setup took \d+ µs. A direct workflow read took \d+ µs/);
    expect(writes).toEqual([]);
  });

  test('a fresh client sees the redirect, old conflict and current trace, and can correct a spent round limit', async ({ page }) => {
    const { review, assessment, button, writes } = await returnToReview(page, path, 'b');
    await expect(review.getByText('Measure browser refresh separately from notification delivery.', { exact: true })).toBeVisible();
    await expect(review.getByText(/^Why · The slow test included setup/)).toBeVisible();
    await expect(assessment.getByText(/^Evidence gap · /)).toBeVisible();
    await expect(assessment).toContainText('3 of 5 rounds used');
    await expect(assessment.getByText('Decision · conflict')).toBeVisible();
    await expect(assessment.getByText(/No work was admitted from the old review/)).toBeVisible();
    await assessment.getByRole('button', { name: /^View reviewer response · Assess objective · round 1/ }).click();
    await expect(review.locator('pre')).toContainText('Separate session setup from a direct read');
    await review.getByRole('button', { name: /^View challenge · R/ }).click();
    await expect(review.locator('pre')).toContainText('The slow test includes setup.');
    await assessment.getByRole('button', { name: /^View admitted task · C · Trace invalidation/ }).click();
    await expect(review.locator('pre')).toContainText(/Invalidation to refresh took \d+ µs and \d+ µs/);
    await expect(review.locator('pre')).toContainText('Browser paint was not observed.');
    await expect(review.locator('pre')).not.toContainText('provider_metadata');
    await review.getByText('Response details', { exact: true }).click();
    await expect(review.locator('details code').filter({ hasText: /provider_metadata/ })).toBeVisible();
    await button('Close evidence').click();
    expect(writes).toEqual([]);

    await button('Allow ongoing assessment').click();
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
    await expect(review.getByText(/Rounds already used still count \(3\)/)).toBeVisible();
    await expect(review.getByRole('button', { name: /^View selected evidence · R/ })).toBeVisible();
    await expect(button('Confirm assessment')).toBeEnabled();
    // Leave the original wait intact for another returning operator.
    await button('Edit decision').click();
    await button('Discard decision').click();
    await expect(assessment.getByText('objective · waiting')).toBeVisible();
    expect(writes).toHaveLength(2);
    for (const url of writes) expect(url).toMatch(/\/direction-preview$/);
  });
}
