import { expect, test } from '@playwright/test';
import { decodeResponse, type TaskSessionDto } from '../../src/lib/protocol.generated';
import { findWorkflow } from './discovery';
import { button, read } from './return-visits';

// The Rust fixture restarts the origin and waits for the real browser decision.
// Leave the session available on failure so the operator can inspect the holds.
const root = process.env.MILKDRIFT_PEER_REVIEW_ROOT;
if (root) test('a returning reviewer asks the peer for the original result once', async ({ page }) => {
  const { endpoint, token_file } = read<{ endpoint: string; token_file: string }>(root, 'ready.json');
  await page.goto('/');
  await button(page, 'Add daemon connection').click();
  await page.getByLabel('Daemon URL').fill(endpoint);
  const chooser = page.waitForEvent('filechooser');
  await button(page, 'Use a local token file').click();
  await (await chooser).setFiles(token_file);
  await expect(page.getByText(/Token file selected/)).toBeVisible();
  const session = page.waitForResponse(response => response.url() === new URL('/v1/session', endpoint).href && response.request().method() === 'GET');
  await button(page, 'Connect').click();
  const reviewer = decodeResponse<TaskSessionDto>(await (await session).json());
  expect(reviewer.daemon_id).toBe('peer-b');
  expect(reviewer.can_create).toBe(false);
  const { match } = await findWorkflow(page, 'measure-delay');
  await match.click();
  await page.getByRole('button', { name: /Inspect repository on peer-a ·/ }).first().click();
  const evidence = page.getByRole('region', { name: 'Peer evidence' });
  await expect(evidence).toContainText('Automatic checks have stopped');
  await expect(evidence).toContainText('Time and resource holds remain open');
  await evidence.getByText('Original operation').click();
  await expect(evidence.getByText('Automatic checks', { exact: true }).locator('+ dd')).toHaveText('3');
  const digest = await evidence.getByText('Digest', { exact: true }).locator('+ dd').innerText();
  expect(digest).toBeTruthy();
  await expect(button(page, 'Request stop')).toHaveCount(0);
  let submissions = 0;
  page.on('request', request => {
    if (request.url().endsWith('/changes') && request.method() === 'POST') submissions++;
  });
  const sent = page.waitForResponse(response => response.url().endsWith('/changes') && response.request().method() === 'POST');
  await button(page, 'Check original peer request').click();
  const reply = await sent;
  expect(reply.ok()).toBe(true);
  expect(reply.request().postDataJSON().changes).toEqual([{ kind: 'reconcile', task: expect.any(String) }]);
  await expect(evidence).toContainText('after the original outcome was uncertain');
  await expect(evidence).toContainText(digest);
  // The reviewer may ask again. Displaying the proof must not do that for them.
  await expect(button(page, 'Check original peer request')).toBeEnabled();
  await expect(evidence).toContainText('It cannot start another execution');
  expect(submissions).toBe(1);
  await page.close();
});
