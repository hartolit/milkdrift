import { expect, type Page } from '@playwright/test';

// A retained result can be beyond the daemon's first search window. The fixture
// has fewer than eight pages, even after the connected cases add their own work.
export async function findWorkflow(page: Page, title: string, query = title) {
  const search = page.getByRole('searchbox');
  await search.fill(query);
  await page.getByRole('button', { name: 'Search', exact: true }).click();
  const match = page.locator('.workflow-list').getByRole('button').filter({ has: page.getByRole('heading', { name: title, exact: true }) });
  const empty = page.getByRole('heading', { name: 'No matches on this page' });
  for (let index = 0; index < 8; index++) {
    await expect(match.or(empty)).toBeVisible();
    await expect(search).toHaveValue(query);
    if (await match.isVisible()) return { match, index };
    await page.getByRole('button', { name: 'Next page', exact: true }).click();
  }
  throw new Error('Expected workflow was not found in the fixture search window');
}
