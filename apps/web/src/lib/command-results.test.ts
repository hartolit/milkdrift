import { describe, expect, it } from 'vitest';
import { acceptedTask, checkPort } from './canvas.test-fixtures';
import { commandResults, hasCommandTool } from './command-results';

function published(commands: unknown[], last_output = {}) {
  const task = acceptedTask();
  task.definition.tools = [{ kind: 'process', capability: { id: 'worker', operation: 'workspace.execute' } }];
  const answer = '✓ All done';
  const report = JSON.stringify({ schema_version: 1, commands, last_output });
  function output(artifact_id: string, media_type: string, value: string) {
    return { available: true, artifact_id, media_type, bytes: new TextEncoder().encode(value).length };
  }
  const outputs = {
    final_text: output('answer', 'text/plain', answer),
    model_response: output('response', 'application/json', '{}'),
    command_results: output('commands', 'application/vnd.milkdrift.command-results.v1+json', report),
  };
  return { ...task, result: {
    outputs, artifacts: ['response', 'answer', 'commands'], text: [answer, '{}', report].join('\n'),
    text_unavailable: false, text_truncated: false, follow_up_output: null, digest: '', input_digests: {},
  } };
}

describe('command outcomes', () => {
  it('only labels completed tasks verified with a readable, retained host check receipt', () => {
    const task = acceptedTask();
    task.state = 'completed';
    const check = { available: true, artifact_id: 'check', media_type: checkPort.media_type, bytes: 42 };
    task.result = { text: 'Verified · Project checks passed', text_unavailable: false, text_truncated: false,
      outputs: { project_check: check }, artifacts: ['check'], digest: 'digest', input_digests: {}, follow_up_output: null };
    expect(commandResults(task)).toBeUndefined();
    const actions = { automatic_repair: true, require_project_check: true };
    expect(commandResults({ ...task, definition: { ...task.definition, actions } })).toBeUndefined();
    task.definition.outputs.project_check = { required: true, media_type: checkPort.media_type, max_bytes: 1024 };
    expect(commandResults(task)).toMatchObject({ label: 'Verified · Project checks passed', warning: false });
    const warning = { label: 'Project checks not confirmed', warning: true };
    expect(commandResults({ ...task, definition: { ...task.definition, actions } })).toMatchObject(warning);
    expect(commandResults({ ...task, result_restricted: true })).toMatchObject(warning);
    expect(commandResults({ ...task, result: null, state: 'failed' })).toMatchObject(warning);
    expect(commandResults({ ...task, state: 'queued', reason: 'Missing input' })).toMatchObject(warning);
    expect(commandResults({ ...task, state: 'uncertain' })).toMatchObject(warning);
    expect(commandResults({ ...task, result: { ...task.result, artifacts: [] } })).toMatchObject(warning);
    expect(commandResults({ ...task, result: { ...task.result, outputs: {} } })).toMatchObject(warning);
    for (const change of [{ available: false }, { artifact_id: null }, { media_type: 'application/json' }, { bytes: 0 }, { bytes: 1025 }]) {
      expect(commandResults({ ...task, result: { ...task.result, outputs: { project_check: { ...check, ...change } } } })).toMatchObject(warning);
    }
  });
  const failure = { call: 1, tool: 0, status: 'failure' };
  const success = { call: 2, tool: 0, status: 'success' };
  it('distinguishes an answer without tool access from a model choosing not to run a command', () => {
    const task = published([]);
    task.definition.tools = [];
    task.definition.execution = { kind: 'bound', binding: {
      project_id: 'p', generation: 1, folder: { requested: '/p', physical: '/p', identity: 'p' },
      tools: [], access: 'none', paths: [], scopes: [], settings: { environment: { kind: 'host' }, allow_changes: false },
    } };
    expect(commandResults(task)).toMatchObject({ label: 'Answer only · No project access or tools', warning: false });
    expect(commandResults({ ...task, result_restricted: true })).toBeUndefined();
    task.definition.execution = { kind: 'restricted' };
    expect(commandResults(task)).toBeUndefined();
  });
  it('distinguishes no command from failed or recovered work independently of the answer', () => {
    expect(commandResults(published([failure, { ...failure, call: 2 }]))?.label).toBe('All 2 commands failed');
    expect(commandResults(published([]))).toMatchObject({ label: 'No commands ran', warning: true });
    expect(commandResults(published([failure], { stderr: { text: 'failed', omitted_bytes: 10 } })))
      .toEqual({ label: 'Command failed', warning: true, output: 'Earlier output omitted (10 bytes)\nfailed' });
    const text = JSON.stringify({ stdout: '12 passed', stderr: '' });
    expect(commandResults(published([failure, success], { worker_result: { text, omitted_bytes: 0 } })))
      .toEqual({ label: '2 commands · Last succeeded · 1 unsuccessful', warning: false, output: '12 passed' });
  });
  it('only offers evidence for the selected command access', () => {
    const { definition } = published([]);
    expect(hasCommandTool(definition)).toBe(true);
    definition.execution = { kind: 'explicit', expected_generation: 1, tools: [], access: 'none',
      settings: { environment: { kind: 'host' }, allow_changes: false } };
    expect(hasCommandTool(definition)).toBe(false);
    definition.execution.tools = definition.tools;
    expect(hasCommandTool(definition)).toBe(true);
    definition.execution = { kind: 'restricted' };
    expect(hasCommandTool(definition)).toBe(false);
  });
  it('does not infer outcomes from partial, missing, unrelated or restricted results', () => {
    const task = published([failure]);
    expect(commandResults({ ...task, result_restricted: true })).toBeUndefined();
    expect(commandResults(published([success, failure]))).toBeUndefined();
    expect(commandResults(published([{ ...success, tool: 1 }]))).toBeUndefined();
    task.result.outputs.command_results.available = false;
    expect(commandResults(task)).toBeUndefined();
    task.result.outputs.command_results.available = true;
    task.result.text = task.result.text.slice(0, -1);
    expect(commandResults(task)).toBeUndefined();
    task.result.text = JSON.stringify({ schema_version: 1, commands: [success] });
    expect(commandResults(task)).toBeUndefined();
  });
});
