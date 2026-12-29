import type { ProjectDto, TaskDefinitionDto, TaskReadDto, TaskResultDto } from './protocol.generated';

export function hasCommandTool(definition: TaskDefinitionDto, project?: ProjectDto) {
  const selection = definition.execution;
  if (selection?.kind === 'restricted') return false;
  if (selection?.kind === 'project') return project?.settings.environment.kind === 'podman';
  const tools = selection?.kind === 'bound' ? selection.binding.tools
    : selection?.kind === 'explicit' ? selection.tools : definition.tools;
  return tools.some(tool => tool.kind === 'process');
}

// The combined preview moves final_text first, then follows terminal artifact
// order. Only consume a whole, named publication at its exact byte offset.
function commandDocument(result: TaskResultDto) {
  const report = result.outputs.command_results;
  if (!report?.available || !report.artifact_id || report.media_type !== 'application/vnd.milkdrift.command-results.v1+json'
    || !result.artifacts.includes(report.artifact_id) || result.text_unavailable) return;
  const answer = result.outputs.final_text?.artifact_id;
  const ordered = answer && result.artifacts.includes(answer)
    ? [answer, ...result.artifacts.filter(id => id !== answer)] : result.artifacts;
  const outputs = new Map(Object.values(result.outputs).map(output => [output.artifact_id, output]));
  const bytes = new TextEncoder().encode(result.text);
  let offset = 0;
  for (const id of ordered) {
    const output = outputs.get(id);
    if (!output?.available || !output.media_type) return;
    if (!output.media_type.startsWith('text/') && !output.media_type.includes('json')) continue;
    if (offset > 0 && bytes[offset++] !== 10) return;
    const end = offset + output.bytes;
    if (end > bytes.length) return;
    if (output === report) {
      if (end < bytes.length && bytes[end] !== 10) return;
      return JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes.subarray(offset, end)));
    }
    offset = end;
  }
}

function excerpt(name: string, value: unknown) {
  if (!value || typeof value !== 'object' || !('text' in value) || typeof value.text !== 'string'
      || !('omitted_bytes' in value) || typeof value.omitted_bytes !== 'number' || !Number.isSafeInteger(value.omitted_bytes) || value.omitted_bytes < 0) return '';
  if (value.omitted_bytes) return `Earlier output omitted (${value.omitted_bytes} bytes)\n${value.text}`;
  if (name === 'worker_result') {
    try {
      const worker = JSON.parse(value.text);
      if (typeof worker.stdout === 'string' && typeof worker.stderr === 'string') {
        return [worker.stdout, worker.stderr].filter(Boolean).join('\n');
      }
    } catch { /* The worker may have returned plain text. */ }
  }
  return value.text;
}

export function commandResults(task: TaskReadDto) {
  if (!task.result || task.result_restricted || !task.result.outputs.model_response) return;
  const selection = task.definition.execution;
  if (selection?.kind === 'bound' && selection.binding.access === 'none' && !selection.binding.tools.length
      && !task.definition.actions && task.definition.capability.operation === 'model.generate') {
    return { label: 'Answer only · No project access or tools', output: '', warning: false };
  }
  const tools = selection?.kind === 'bound' ? selection.binding.tools : task.definition.tools;
  if (!hasCommandTool(task.definition)) return;
  try {
    const report = commandDocument(task.result);
    if (report?.schema_version !== 1 || !Array.isArray(report.commands)) return;
    let previous = 0;
    let failed = 0;
    for (const row of report.commands) {
      if (!Number.isSafeInteger(row?.call) || row.call <= previous || !Number.isSafeInteger(row.tool)
        || tools[row.tool]?.kind !== 'process' || !['success', 'failure', 'cancelled', 'rejected'].includes(row.status)) return;
      previous = row.call;
      if (row.status !== 'success') failed++;
    }
    const last = report.commands.at(-1)?.status;
    const count = report.commands.length;
    const outcome = last === 'success' ? 'succeeded' : last === 'cancelled' ? 'was cancelled' : last === 'rejected' ? 'was rejected' : 'failed';
    const label = !count ? 'No commands ran' : count === 1 ? `Command ${outcome}`
      : report.commands.every((row: { status: string }) => row.status === 'failure') ? `All ${count} commands failed`
      : `${count} commands · Last ${outcome}${failed ? ` · ${failed} unsuccessful` : ''}`;
    const output = count ? ['worker_result', 'stdout', 'stderr'].map(name => excerpt(name, report.last_output?.[name])).filter(Boolean).join('\n') : '';
    return { label, output, warning: last !== 'success' };
  } catch {
    // Partial or unfamiliar output is still available through the normal download.
    return;
  }
}
