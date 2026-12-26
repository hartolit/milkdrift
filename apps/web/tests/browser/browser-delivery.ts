import { expect, type Browser, type Page } from '@playwright/test';
import type { WorkflowReadDto, WorkflowReceipt } from '../../src/lib/protocol.generated';
import { findWorkflow } from './discovery';
import { button, connect, read, record, visit } from './return-visits';

interface Probe {
  name: string;
  workflow: string;
  installation: string;
  actor: string;
  generation: number;
  title: string;
  repetitions: number;
}
interface Render {
  workflow: string;
  request_id: string;
  observed_generation: number;
  invalidation_us: number;
  session_us: number;
  session_finished_us: number;
  read_started_us: number;
  read_finished_us: number;
  selected_us?: number;
  rendered_us?: number;
}
interface Observation {
  resyncs: number;
  timeouts: number;
  invalidation?: number;
  refreshed?: number;
  visible?: Render;
}

declare global {
  interface Window { delivery: Observation }
}

// Observe the same bytes and decoded responses as Svelte. No copied stream,
// synthetic invalidation, second workflow fetch or replacement response.
function observe(workflow: string) {
  const now = () => Math.round(performance.now() * 1000);
  const state: Observation = { resyncs: 0, timeouts: 0 };
  window.delivery = state;
  const target = '/v1/workflows/' + encodeURIComponent(workflow);
  let streamCount = 0;
  let invalidation = 0;
  let session = 0;
  let sessionFinished = 0;
  const original = window.fetch;
  window.fetch = async (...args) => {
    const started = now();
    const [url] = args;
    const path = new URL(url instanceof Request ? url.url : url, location.href).pathname;
    if (path === '/v1/session') session = started;
    const response = await original(...args);
    if (response.status === 410) state.resyncs++;
    if (path === '/v1/session' && response.ok) {
      const json = response.json.bind(response);
      response.json = async () => {
        const result = await json();
        sessionFinished = now();
        return result;
      };
    }
    if (path === '/v1/workflows/stream' && response.body) {
      if (++streamCount > 1) state.resyncs++;
      const body = response.body;
      const decoder = new TextDecoder();
      let pending = '';
      const getReader = body.getReader.bind(body);
      Object.defineProperty(body, 'getReader', { value() {
        const reader = getReader();
        const read = reader.read.bind(reader);
        reader.read = async () => {
          const chunk = await read();
          if (!chunk.done) {
            pending += decoder.decode(chunk.value, { stream: true });
            if (pending.length > 16_384) throw new Error('Unexpectedly large invalidation');
            const frames = pending.split(/\r?\n\r?\n/);
            pending = frames.pop()!;
            for (const frame of frames) {
              if (/^event: *workflow_changed\r?$/m.test(frame)) state.invalidation = invalidation = now();
              else state.resyncs++;
            }
          }
          return chunk;
        };
        return reader;
      } });
    }
    if (path === target && response.ok) {
      const json = response.json.bind(response);
      const event = invalidation;
      const check = session;
      const checked = sessionFinished;
      response.json = async () => {
        const result = await json();
        const finished = now();
        const view = result.value as WorkflowReadDto;
        if (event && check >= event && started >= check) state.refreshed = event;
        const receipt = view.review?.recent.find(entry => entry.generation === view.generation);
        if (view.pause && view.pause.generation === view.generation && receipt && !state.visible) {
          state.visible = {
            workflow: view.id, request_id: receipt.request_id, observed_generation: view.generation,
            invalidation_us: event, session_us: check, session_finished_us: checked,
            read_started_us: started, read_finished_us: finished,
          };
        } else if (!view.pause) state.visible = undefined;
        return result;
      };
    }
    return response;
  };
  const observer = new MutationObserver(() => {
    const row = state.visible;
    if (!row || row.selected_us !== undefined) return;
    const notice = document.querySelector<HTMLElement>('[aria-label="Workflow pause"] p');
    if (!notice?.textContent?.endsWith(row.request_id)) return;
    row.selected_us = now();
    // Two frame callbacks bracket a browser rendering opportunity, not a
    // hardware display timestamp. Require the exact pause to remain visible.
    requestAnimationFrame(() => requestAnimationFrame(() => {
      const box = notice.getBoundingClientRect();
      const hit = document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2);
      if (document.visibilityState === 'visible' && notice.checkVisibility() && notice.contains(hit)
        && state.visible === row && notice.textContent?.endsWith(row.request_id)) row.rendered_us = now();
    }));
  });
  observer.observe(document, { subtree: true, childList: true, characterData: true });
}

const stamp = (page: Page) => page.evaluate(() => Math.round(performance.now() * 1000));

async function open(page: Page, root: string, probe: Probe, id: string) {
  await page.addInitScript(observe, probe.workflow);
  const session = await connect(page, root, probe.name);
  expect(session.actor_id).toBe(probe.actor);
  expect(session.daemon_id).toBe(probe.installation);
  const { match } = await findWorkflow(page, probe.title);
  await match.press('Enter');
  await button(page, 'List').press('Enter');
  await expect(button(page, 'Pause workflow')).toBeVisible();
  return { page, id, installation: session.daemon_id, actor: session.actor_id, setup_us: await stamp(page) };
}

async function measure(browser: Browser, root: string, condition: string) {
  const probe = read<Probe>(root, condition + '.json');
  const pages = [await browser.newPage(), await browser.newPage()];
  try {
    const clients = await Promise.all(pages.map((page, index) => open(page, root, probe, index ? 'second' : 'first')));
    expect(probe.repetitions).toBeGreaterThan(1);
    expect(probe.repetitions).toBeLessThanOrEqual(10);
    for (let index = 0; index < probe.repetitions; index++) {
      if (index) {
        visit(root, condition);
        await Promise.all(pages.map(page => expect(button(page, 'Pause workflow')).toBeVisible()));
      }
      // The periodic hints are independent. Discovery can finish immediately
      // before one arrives. Submit only after both clients finished a live
      // refresh and have room for the whole sender bracket before the next.
      await expect.poll(async () => {
        const ready = await Promise.all(pages.map(page => page.evaluate(() => {
          const { invalidation, refreshed } = window.delivery;
          return !!invalidation && refreshed === invalidation && performance.now() * 1000 - invalidation < 1_250_000;
        })));
        return ready.every(Boolean);
      }, { timeout: 15_000, intervals: [50, 100] }).toBe(true);
      const before = await Promise.all(pages.map(stamp));
      visit(root, condition);
      const after = await Promise.all(pages.map(stamp));
      const { receipt } = read<{ receipt: WorkflowReceipt }>(root, `${condition}-${index}-receipt.json`);
      expect(receipt.workflow_id).toBe(probe.workflow);
      expect(receipt.generation).toBe(probe.generation + 2 * index + 1);
      await Promise.all(clients.map(async ({ page, id, installation, actor, setup_us }, ordinal) => {
        const filename = `${condition}-${index}-${id}.json`;
        try {
          await page.waitForFunction(key => window.delivery.visible?.request_id === key
            && window.delivery.visible.rendered_us !== undefined, receipt.request_id, { timeout: 12_000 });
        } catch (error) {
          record(root, filename, await page.evaluate(() => ({ ...window.delivery, timeouts: 1 })));
          throw error;
        }
        const { visible, resyncs, timeouts } = await page.evaluate(() => window.delivery);
        record(root, filename, {
          ...visible, installation, actor, client_id: id, before_us: before[ordinal],
          after_us: after[ordinal], setup_us, resyncs, timeouts,
        });
        expect(resyncs).toBe(0);
        expect(visible?.observed_generation).toBe(receipt.generation);
        await expect(page.getByRole('region', { name: 'Workflow pause' })).toContainText(receipt.request_id);
      }));
    }
  } finally { await Promise.all(pages.map(page => page.close())); }
}

export async function compare(browser: Browser, root: string) {
  visit(root, 'prepare');
  await measure(browser, root, 'fresh');
  await measure(browser, root, 'populated');
  visit(root, 'publish');
}
