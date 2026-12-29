import { expect, type Page } from '@playwright/test';
import { decodeResponse, type WorkflowPageDto } from '../../src/lib/protocol.generated';

// The canvas fixtures add 50- and 151-task workflows to an already populated
// daemon. A page may end after eight result reads, so a valid search can
// exceed 32 pages depending on workflow order. Still bound the walk and
// reject any repeated cursor immediately.
const searchPageLimit = 64;

async function* searchPages(page: Page, query: string) {
  const search = page.getByRole('searchbox');
  const cards = page.locator('.workflow-list .workflow-card');
  const seen = new Set<string>();
  let cursor: string | null = null;
  await search.fill(query);
  for (let index = 0; index < searchPageLimit; index++) {
    // Search continues through up to eight empty pages. Next page is a single read.
    const windows = cursor ? 1 : 8;
    const replies = new Map<string | null, Promise<WorkflowPageDto>>();
    function collect(response: import('@playwright/test').Response) {
      const url = new URL(response.url());
      if (response.request().method() === 'GET' && url.pathname === '/v1/workflows' && url.searchParams.get('search') === query) {
        replies.set(url.searchParams.get('cursor'), response.json().then(body => decodeResponse<WorkflowPageDto>(body)));
      }
    }
    page.on('response', collect);
    let result: WorkflowPageDto;
    try {
      await page.getByRole('button', { name: cursor ? 'Next page' : 'Search', exact: true }).click();
      for (let turn = 1; ; turn++) {
        await expect.poll(() => replies.has(cursor)).toBe(true);
        result = await replies.get(cursor)!;
        expect(result.truncated).toBe(!!result.next_cursor);
        if (result.items.length || !result.next_cursor || turn === windows) break;
        cursor = result.next_cursor;
        if (seen.has(cursor)) throw new Error('Workflow search repeated a continuation');
        seen.add(cursor);
        index++;
      }
    } finally { page.off('response', collect); }
    await expect(search).toHaveValue(query);
    if (result.items.length) await expect(cards.getByRole('heading')).toHaveText(result.items.map(item => item.title));
    else await expect(page.getByRole('heading', { name: /^No (match yet|matches on this page|matching workflows)$/ })).toBeVisible();
    expect(result.truncated).toBe(!!result.next_cursor);
    yield { cards, index };
    cursor = result.next_cursor;
    if (!cursor) return;
    if (seen.has(cursor)) throw new Error('Workflow search repeated a continuation');
    seen.add(cursor);
  }
  throw new Error(`Workflow search still has a continuation after ${searchPageLimit} pages`);
}

export async function findWorkflow(page: Page, title: string, query = title) {
  for await (const { cards, index } of searchPages(page, query)) {
    const match = cards.filter({ has: page.getByRole('heading', { name: title, exact: true }) });
    if (await match.isVisible()) return { match, index };
  }
  throw new Error('Expected workflow was not found in the fixture');
}

export async function matchingTitles(page: Page, query: string) {
  const titles: string[] = [];
  for await (const { cards } of searchPages(page, query)) {
    titles.push(...await cards.getByRole('heading').allTextContents());
  }
  return titles;
}
