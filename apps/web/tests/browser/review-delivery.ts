import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { expect, type Page } from '@playwright/test';
import { decodeResponse, type DirectionPreviewDto, type WorkflowDecisionDto, type WorkflowReceipt } from '../../src/lib/protocol.generated';
import { button, read, record, visit } from './return-visits';

export async function reviewDelivery(page: Page, root: string, base: string) {
  const traces = read<WorkflowReceipt>(root, 'trace-receipt.json');
  const amendment = read<Extract<WorkflowDecisionDto, { kind: 'amend' }>>(root, 'amend.json');
  const [check] = amendment.checks;
  expect(check).toEqual({ name: 'Paired client delivery', verifier: traces.aliases.verifier, output: 'verdict', positive: 'pass', owner_approval: true });
  const review = page.getByRole('region', { name: 'Workflow decisions' });
  const action = (name: string) => button(page, name).click();
  const pending = review.getByText('Approval pending', { exact: true });

  async function preview(reason: string, refusal?: string) {
    await review.getByLabel('Reason for this decision').fill(reason);
    const reading = page.waitForResponse(response => response.url() === base + '/direction-preview' && response.request().method() === 'POST');
    await action('Preview decision');
    const response = await reading;
    if (refusal) {
      expect(response.status()).toBe(409);
      await expect(review.getByRole('alert')).toContainText(refusal);
      await action('Discard decision');
      return;
    }
    expect(response.ok()).toBe(true);
    const result = decodeResponse<DirectionPreviewDto>(await response.json());
    expect(result.generation).toBe(response.request().postDataJSON().expected_generation);
    await expect(review.getByText('Permission before and after')).toBeVisible();
    return result;
  }

  async function confirm(label: string, expected: WorkflowDecisionDto, proof: DirectionPreviewDto) {
    const posted = page.waitForResponse(response => response.url() === base + '/changes' && response.request().method() === 'POST');
    await action(label);
    const response = await posted;
    expect(response.ok()).toBe(true);
    const receipt = decodeResponse<WorkflowReceipt>(await response.json());
    expect(receipt.workflow_id).toBe(traces.workflow_id);
    expect(receipt.generation).toBe(proof.generation + 1);
    expect(response.request().postDataJSON()).toEqual({
      request_id: receipt.request_id, expected_generation: proof.generation,
      changes: [{ kind: 'guide', decision: expected, preview: proof.proof }],
    });
    return receipt;
  }

  await action('List');
  const list = page.getByRole('region', { name: 'Tasks and inputs' });
  const verifier = list.getByRole('button', { name: /^Verify the paired client observations / });
  await expect(verifier).toContainText('queued');
  await expect(review).toContainText('Compare client refresh for the same accepted edit on fresh and populated stores.');
  await expect(review).toContainText('Review the pause before resuming.');
  await expect(page.getByRole('region', { name: 'Workflow pause' })).toContainText('Entered work can still finish');
  const spending = page.getByRole('complementary', { name: 'Selected item' }).locator('.spending');
  await expect(spending).toContainText('Model batches');
  await expect(spending).toContainText('Execution time');
  await expect(spending).toContainText('left');
  await action('Change protected checks');
  await action('Add protected check');
  await review.getByLabel('Check name').fill(check.name);
  await review.getByLabel('Verifier task').selectOption(check.verifier);
  await review.getByLabel('Verdict output').selectOption(check.output);
  await review.getByLabel('Exact positive verdict').fill(check.positive);
  await review.getByLabel('Require original owner approval').check();
  const amend = await preview(amendment.reason);
  expect(amend?.checks).toEqual(amendment.checks);
  await confirm('Confirm amendment', amendment, amend!);
  await expect(pending).toBeVisible();
  await expect(review).toContainText('Verifier · Queued');
  visit(root, 'protected');
  const attest = 'Draft approval for ' + check.name;
  await expect(review).toContainText('Use View verifier to inspect the inputs and result. Preview checks the evidence before you can confirm.');
  await action(attest);
  await preview('Check whether the two traces have arrived.', 'wait for a successful verifier result');
  await action('Resume workflow');
  await expect(verifier).toContainText('completed', { timeout: 45_000 });
  await expect(review).toContainText('Verifier · Completed');
  await expect(review).toContainText('Review the open checks. Inspect each verifier’s inputs and result.');
  await expect(pending).toBeVisible();
  await expect(review.getByText(/^Approved by /)).toHaveCount(0);
  await action('Finish workflow');
  await preview('Check what remains before closing.', 'close every protected check');
  await action(attest);
  const started = performance.now();
  const approval = {
    kind: 'attest', check: check.name,
    reason: 'The named publications cover both clients and store conditions. These local runs do not establish the reported cause.',
  } as const;
  const proof = await preview(approval.reason);
  expect(proof?.checks).toEqual(amendment.checks);
  await expect(review).toContainText('Approve · ' + check.name);
  const originals = [
    { alias: 'first', output: 'trace', bytes: readFileSync(join(root, 'pair-0', 'first.json')) },
    { alias: 'second', output: 'trace', bytes: readFileSync(join(root, 'pair-0', 'second.json')) },
    { alias: 'verifier', output: 'verdict', bytes: Buffer.from('pass') },
  ];
  const inspections = [];
  for (const { alias, output, bytes } of originals) {
    const opening = performance.now();
    const id = traces.aliases[alias];
    const artifact = proof?.evidence.find(item => item.task === id && item.output === output);
    expect(artifact?.digest).toBeTruthy();
    const task = proof?.tasks.find(item => item.task === id);
    expect(task?.title).toBeTruthy();
    const source = review.getByRole('button', { name: 'View ' + output + ' · ' + task!.title, exact: true });
    await source.press('Enter');
    await expect(review.getByText(artifact!.artifact_id, { exact: true })).toBeVisible();
    const download = page.waitForEvent('download');
    await button(page, `Download ${output} · ${bytes.length} bytes`).press('Enter');
    expect(readFileSync(await (await download).path())).toEqual(bytes);
    const close = button(page, 'Close evidence');
    await close.press('Enter');
    await expect(close).toHaveCount(0);
    await expect(source).toBeFocused();
    const returned = await source.evaluate(element => element === document.activeElement);
    inspections.push({ alias, returned_to_source: returned, elapsed_ms: performance.now() - opening });
  }
  await expect(pending).toBeVisible();
  const inspected = performance.now();
  record(root, 'review-choices.json', inspections);
  const approvalReceipt = await confirm('Confirm approval', approval, proof!);
  await expect(review.getByText(/^Approved by /)).toContainText(approval.reason);
  await expect(review).toContainText('Review remaining work before finishing.');
  await action('Finish workflow');
  const finish = { kind: 'finish', reason: 'The agreed pair was checked. The original delay still has no established cause.' } as const;
  const finalReview = await preview(finish.reason);
  expect(finalReview?.evidence).toEqual(proof!.evidence);
  expect(finalReview?.generation).toBe(approvalReceipt.generation);
  const finished = await confirm('Confirm finish', finish, finalReview!);
  await expect(review).toContainText('Complete. Review the evidence or choose a new direction.');
  record(root, 'finished.json', finished);
  record(root, 'review-time.json', { inspect_ms: inspected - started, attest_and_finish_ms: performance.now() - inspected });
  visit(root, 'closed');
  await action('Redirect work');
  const reopen = {
    kind: 'redirect', objective: 'Check whether a later measurement changes the local conclusion.',
    reason: 'Collect new evidence under a separate direction. Keep the prior approval in history.',
    dissent: null, carry: [],
  } satisfies WorkflowDecisionDto;
  await review.getByLabel('Objective', { exact: true }).fill(reopen.objective);
  const redirect = await preview(reopen.reason);
  await expect(review).toContainText('All previous approvals reopen');
  record(root, 'reopened.json', await confirm('Confirm redirect', reopen, redirect!));
  await expect(review.getByText('Approval pending')).toBeVisible();
  await review.getByText('Recent decisions', { exact: true }).click();
  await expect(review).toContainText('Reopened · ' + check.name);
  visit(root, 'reopened');
}
