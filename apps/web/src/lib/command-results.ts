import type { ProjectDto, TaskCapabilityAuthoringDto, TaskDefinitionDto, TaskReadDto, TaskResultDto } from './protocol.generated';

const checkMedia = 'application/vnd.milkdrift.project-check.v1+json';
const checkBytes = 1024;

export function projectChecksRequested(definition: TaskDefinitionDto) {
  return !!(definition.outputs.project_check || definition.actions?.require_project_check);
}

export function checkDeclaration() {
  return { required: true, media_type: checkMedia, max_bytes: checkBytes };
}

// The daemon offers an optional port. Only the explicit choice to run
// checks turns it into a requirement for this particular task.
export function projectCheckOutput(contract?: TaskCapabilityAuthoringDto) {
  const port = contract?.outputs.find(output => output.name === 'project_check');
  if (contract?.category === 'model' && contract.supports_tools && port?.required === false
      && port.media_type === checkMedia && port.max_bytes >= checkBytes)
    return checkDeclaration();
}

export function projectCheckIssue(definition: TaskDefinitionDto, contract: TaskCapabilityAuthoringDto | undefined, limit: number) {
  const choice = projectCheckOutput(contract);
  if (!choice) return 'Choose a model that supports project checks or turn off “Run project checks”.';
  if (definition.actions) {
    if (definition.outputs.project_check) return 'Turn off delegation or follow-up proposals to run checks directly on this task.';
    if (!contract?.supports_actions) return 'Choose a model that supports delegation or turn off task proposals.';
    if (!definition.required) return 'Delegated checks need a required planner. Under More actions, select “This task must succeed for the workflow to finish”.';
    if (Object.keys(definition.inputs).length || Object.keys(definition.outputs).length || definition.dependencies.length)
      return 'Delegated checks need one goal without attachments or connections. Put the requirements in the instructions or run checks directly.';
    return;
  }
  if (definition.outputs.successful_command) return 'This task already requires a successful command. Choose a separate task for project checks.';
  const check = definition.outputs.project_check;
  if (check && (!check.required || check.media_type !== choice.media_type || check.max_bytes !== choice.max_bytes))
    return 'The project check result changed. Turn “Run project checks” off and on to review it again.';
  const others = Object.entries(definition.outputs).reduce((total, [name, output]) => name === 'project_check' ? total : total + output.max_bytes, 0);
  if (others + choice.max_bytes > limit) return 'There is no room for project checks. Remove an unused output or connection first.';
}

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
  const commands = commandReport(task);
  const required = task.definition.outputs.project_check;
  if (!required) return commands;
  const check = task.result?.outputs.project_check;
  const verified = !task.definition.actions && task.state === 'completed' && !task.result_restricted && task.definition.capability.operation === 'model.generate'
    && required.required && required.media_type === checkMedia && required.max_bytes >= checkBytes
    && check?.available && check.media_type === checkMedia && check.bytes > 0 && check.bytes <= required.max_bytes
    && check.artifact_id && task.result?.artifacts.includes(check.artifact_id);
  const pending = task.state === 'running' || task.state === 'queued' && !task.reason;
  const label = verified ? 'Verified · Project checks passed' : pending ? 'Project checks required' : 'Project checks not confirmed';
  return { label, warning: !verified && !pending, output: commands?.output ?? '' };
}

function commandReport(task: TaskReadDto) {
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
