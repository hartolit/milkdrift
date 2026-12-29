import { expect, it } from 'vitest';
import { acceptedTask, workflow } from './canvas.test-fixtures';
import { contextSource, executionLanes, heldLabel, modelLimitNotice, readableReason, resultPreview, stateLabel } from './presentation';
import type { TaskSummaryDto } from './protocol.generated';

it('explains duration refusals using the amounts at admission, including other live reservations', () => {
  const prefix = 'deterministic scheduling failed: workflow cumulative execution allowance cannot reserve ';
  const live = readableReason(prefix + '6000 ms (2000 ms available, 4000 ms reserved for live work)');
  expect(live).toContain(`reservation of ${(6000).toLocaleString()} ms`);
  expect(live).toContain(`${(2000).toLocaleString()} ms available`);
  expect(live).toContain(`Other tasks had reserved ${(4000).toLocaleString()} ms`);
  expect(live).toContain('fewer tool calls');
  const solo = readableReason(prefix + '9007199254740993 ms (0 ms available, 0 ms reserved for live work)');
  expect(solo).toContain(BigInt('9007199254740993').toLocaleString());
  expect(solo).not.toContain('Other tasks');
  const incomplete = prefix + '8 ms (missing detail)';
  expect(readableReason(incomplete)).toBe(incomplete);
});

it('shows only connected context supplied at entry and visible to this reader', () => {
  const source = acceptedTask('first'), task = acceptedTask('second');
  source.definition.title = 'Initial review';
  task.definition.title = 'Check the timeline';
  const page = workflow([source, task]).tasks;
  task.definition.inputs.context = { kind: 'task_output', task: source.id, output: 'final_text', optional: false };
  expect(contextSource(task, page)).toBeUndefined();
  const context = { kind: 'artifact', artifact_id: 'answer', restricted: false, text: null, text_truncated: false, name: null, digest: null };
  task.frozen = { inputs: { context }, entered: true, actor_id: 'user', grant_id: 'grant', grant_revision: 1, capability_generation: 1 };
  expect(contextSource(task, page)).toEqual({ title: 'Initial review', output: 'final_text' });
  expect(contextSource(task, [])).toBeUndefined();
  context.restricted = true;
  expect(contextSource(task, page)).toBeUndefined();
  context.restricted = false;
  context.kind = 'absent';
  expect(contextSource(task, page)).toBeUndefined();
});

it('separates retained evidence at the named UTF-8 byte boundary, even for JSON answers', () => {
  const text = '{"city":"København"}\n🌍';
  const final_text = { available: true, bytes: new TextEncoder().encode(text).length, media_type: 'text/plain', artifact_id: 'answer' };
  const result = { text: text + '\n{"usage":', text_truncated: true, text_unavailable: false, follow_up_output: null, outputs: { final_text }, artifacts: [], input_digests: {}, digest: 'combined' };
  expect(resultPreview(result)).toEqual({ text, truncated: false, evidence: '{"usage":' });
  expect(resultPreview({ ...result, text: text.slice(0, 8) })).toEqual({ text: text.slice(0, 8), truncated: true, evidence: '' });
  expect(resultPreview({ ...result, outputs: {} }).text).toBe(result.text);
});

it('distinguishes a provider output limit from a clipped viewer, a different output or text impersonating evidence', () => {
  const text = 'Å · {"finish_reason":"length"}';
  const length = (s: string) => new TextEncoder().encode(s).length;
  function notice(reason: string, answer = text, first = 'response', clip = false, schema = 1) {
    const envelope = JSON.stringify({ response: { finish_reason: reason, text: answer }, schema_version: schema });
    const final_text = { available: true, artifact_id: 'text', media_type: 'text/plain', bytes: length(text) };
    const model_response = { available: true, artifact_id: 'response', media_type: 'application/vnd.milkdrift.model-response.v1+json', bytes: length(envelope) };
    const result = { text: text + '\n' + (clip ? envelope.slice(0, -1) : envelope + '\n{"partial":'),
      text_truncated: true, text_unavailable: false, follow_up_output: null, artifacts: [first, 'text'],
      outputs: { final_text, model_response }, input_digests: {}, digest: 'combined' };
    return modelLimitNotice(result, resultPreview(result));
  }
  expect(notice('length')).toContain('output limit');
  expect(notice('stop')).toBeUndefined();
  expect(notice('length', 'different answer')).toBeUndefined();
  expect(notice('length', text, 'other')).toBeUndefined();
  expect(notice('length', text, 'response', true)).toBeUndefined();
  expect(notice('length', text, 'response', false, 2)).toBeUndefined();
});

function task(id: string, start: number | null, end: number | null): TaskSummaryDto {
  return { id, version: 1, title: id, description: '', dependencies: [], state: start === null ? 'queued' : end === null ? 'running' : 'completed', reason: null, started_at: start, ended_at: end, entered: start !== null, stop_requested: false, stop_request_id: `stop-${id}`, has_result: end !== null };
}

it('distinguishes frozen preparation and deferred entry from running or proven stop', () => {
  const frozen = { ...task('frozen', 10, null), entered: false };
  expect(stateLabel(frozen)).toBe('Preparing');
  expect(stateLabel({ ...frozen, state: 'queued' })).toBe('Waiting before entry');
  expect(stateLabel({ ...frozen, entered: true })).toBe('Running');
  expect(stateLabel({ ...frozen, state: 'uncertain', stop_requested: true })).toBe('Uncertain · stop requested');
  expect(stateLabel({ ...frozen, state: 'stopped', stop_requested: true })).toBe('Stopped');
  const stop = 'stop request outcome is unresolved: capability unavailable: no exact generation owns the cancellation invocation';
  expect(readableReason(stop)).toContain('The outcome is still uncertain.');
  expect(readableReason(stop + '\nEarlier failure · Incomplete response'))
    .toContain('The outcome is still uncertain.\nEarlier failure · Incomplete response');
  expect(readableReason('Project is in use')).toBe('Project is in use');
});

it('distinguishes holds before entry from earlier outcomes and unresolved effects', () => {
  for (const state of ['completed', 'failed', 'stopped'] as const) {
    expect(heldLabel({ state, entered: true })).toBe('Settled history');
  }
  expect(heldLabel({ state: 'uncertain', entered: false })).toBe('Outcome unresolved');
  expect(heldLabel({ state: 'running', entered: true })).toBe('Entered work can still settle');
  expect(heldLabel({ state: 'queued', entered: false })).toBe('Held before entry');
});

it('plots recorded overlapping intervals on the same axis and excludes queued work', () => {
  const lanes = executionLanes([task('first', 100, 400), task('second', 200, 300), task('live', 350, null), task('queued', null, null)], 500);
  expect(lanes.map(({ task, left, width }) => [task.id, left, width])).toEqual([['first', 0, 75], ['second', 25, 25], ['live', 62.5, 37.5]]);
  expect(executionLanes([task('queued', null, null)], 500)).toEqual([]);
});

it('presents required-input waiting without generated identities and preserves unknown diagnostics', () => {
  expect(readableReason('local preparation refused before entry: executor failed before adapter entry: prepared model request exceeds its input or output token contract'))
    .toContain('Nothing was sent');
  expect(readableReason('deterministic scheduling failed: execution duration cumulative allowance exhausted or absent'))
    .toContain('Earlier reservations still count');
  expect(readableReason('model requested more tool calls than the frozen task allowance (model_tool_loop_refused)'))
    .toContain('Earlier calls may have changed files');
  expect(readableReason('missing supplied input source_generated_identity')).toBe('Waiting for a required input');
  expect(readableReason("deterministic scheduling failed: workflow cumulative execution allowance cannot reserve this adapter's enforced duration alongside live work"))
    .toContain('Workflow → Review limits');
  expect(readableReason('{"call":{"name":"read_file"},"result":"file contents"}')).toContain('Technical diagnostics');
  expect(readableReason('{"model_loop_observation":{"id":"partial')).toContain('Technical diagnostics');
  expect(readableReason('process exited with code 3')).toBe('process exited with code 3');
  expect(readableReason(null)).toBeNull();
});
