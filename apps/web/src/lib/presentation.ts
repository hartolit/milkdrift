import type { TaskReadDto, TaskResultDto, TaskSummaryDto, WorkflowSummaryDto } from './protocol.generated';

export function taskCountLabel({ task_count, expired_tasks }: Pick<WorkflowSummaryDto, 'task_count' | 'expired_tasks'>): string {
  const noun = task_count === 1 ? 'task' : 'tasks';
  return expired_tasks ? `${task_count} retained ${noun} · ${expired_tasks} expired` : `${task_count} ${noun}`;
}

/** Keep the millisecond precision used for workflow limits. */
export function executionTime(ms: number) {
  if (ms < 1000) return `${ms} ms`;
  const hours = Math.floor(ms / 3600000);
  const minutes = Math.floor(ms / 60000) % 60;
  const seconds = (ms % 60000) / 1000;
  return [hours && `${hours} h`, minutes && `${minutes} min`, seconds && `${seconds.toLocaleString()} s`].filter(Boolean).join(' ');
}

/** A terminal record can describe a failure without publishing anything. */
export function hasOutput(task?: TaskReadDto) {
  return !!task?.result && !task.result_restricted
    && (!!task.result.text || Object.keys(task.result.outputs).length > 0);
}

/** The daemon puts final_text first. Its size is in UTF-8 bytes, not JS characters. */
export function resultPreview(result: TaskResultDto) {
  const answer = result.outputs.final_text;
  const combined = { text: result.text, truncated: result.text_truncated, evidence: '' };
  if (!answer?.available || answer.media_type !== 'text/plain' || answer.bytes <= 0) return combined;
  const bytes = new TextEncoder().encode(result.text);
  if (answer.bytes > bytes.length || (answer.bytes < bytes.length && bytes[answer.bytes] !== 10)) return combined;
  const decoder = new TextDecoder('utf-8', { ignoreBOM: true });
  return {
    text: decoder.decode(bytes.subarray(0, answer.bytes)),
    truncated: false,
    evidence: decoder.decode(bytes.subarray(answer.bytes + 1)),
  };
}

/** The provider publishes the response first. The daemon moves the answer
 * ahead of it. Only read an intact, identified response after the answer. */
export function modelLimitNotice(result: TaskResultDto, preview: ReturnType<typeof resultPreview>) {
  const output = result.outputs.model_response;
  if (!output?.available || !output.artifact_id || output.artifact_id !== result.artifacts[0]
      || output.media_type !== 'application/vnd.milkdrift.model-response.v1+json'
      || result.text_unavailable || preview.truncated) return;
  const hasAnswer = !!result.outputs.final_text;
  const bytes = new TextEncoder().encode(hasAnswer ? preview.evidence : preview.text);
  if (!output.bytes || bytes.length < output.bytes || (bytes.length > output.bytes && bytes[output.bytes] !== 10)) return;
  try {
    const document = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes.subarray(0, output.bytes)));
    if (document?.schema_version === 1 && document.response?.finish_reason === 'length'
        && document.response.text === (hasAnswer ? preview.text : '')) {
      return hasAnswer
        ? 'The model reached its output limit. The answer may be incomplete. Check the last step before using it.'
        : 'The model reached its output limit before returning an answer. Check for any work it already did before trying again.';
    }
  } catch {
    // Keep unfamiliar publications readable without guessing why the model stopped.
  }
}

/** Only a frozen, visible artifact proves a connected context was supplied. */
export function contextSource(task: TaskReadDto, tasks: TaskSummaryDto[]) {
  const binding = task.definition.inputs.context;
  const input = task.frozen?.inputs.context;
  if (binding?.kind !== 'task_output' || task.result_restricted ||
      input?.kind !== 'artifact' || input.restricted || !input.artifact_id) return;
  const source = tasks.find((item) => item.id === binding.task);
  if (!source) return;
  const duplicate = tasks.some((item) => item.id !== source.id && item.title === source.title);
  return { title: duplicate ? `${source.title} · ${source.id}` : source.title, output: binding.output };
}

const reservationPrefix = 'deterministic scheduling failed: workflow cumulative execution allowance cannot reserve ';

function reservationMessage(reason: string): string | null {
  if (!reason.startsWith(reservationPrefix)) return null;
  const amounts = reason.slice(reservationPrefix.length).match(/^(\d{1,20}) ms \((\d{1,20}) ms available, (\d{1,20}) ms reserved for live work\)$/);
  const guidance = 'Open Workflow → Review limits. For a model with tools, fewer tool calls per task can reduce the time required for a correction.';
  if (!amounts) {
    // Earlier daemons recorded the refusal without the amounts.
    return reason === reservationPrefix + "this adapter's enforced duration alongside live work"
      ? `The task’s maximum duration exceeds the available workflow time. ${guidance}` : null;
  }
  const [, requested, available, reserved] = amounts;
  const live = reserved === '0' ? '' : ` Other tasks had reserved ${BigInt(reserved).toLocaleString()} ms.`;
  return `The task needed a reservation of ${BigInt(requested).toLocaleString()} ms. The workflow had ${BigInt(available).toLocaleString()} ms available.${live} ${guidance}`;
}

export function reviewDecisionLabel(disposition: string) {
  if (disposition === 'unavailable') return 'no review result';
  return disposition === 'malformed' ? 'incomplete proposal' : disposition.replaceAll('_', ' ');
}

/** Keep generated input identities in diagnostics so waiting messages stay readable. */
export function readableReason(reason: string | null, dependency?: (id: string) => string | undefined): string | null {
  if (reason === 'local preparation refused before entry: executor failed before adapter entry: prepared model request exceeds its input or output token contract') {
    return 'The request was too large for this model’s limits. Nothing was sent. Try fewer inputs or a model with a larger allowance.';
  }
  if (reason === 'invalid task transition: only investigation or repair can introduce work') {
    return 'The proposed task changes did not match the reviewer’s decision. No work was added.';
  }
  if (reason === 'invalid task transition: the reviewer chose to investigate or repair but supplied no task changes') {
    return 'The reviewer requested more work but supplied no task changes.';
  }
  if (reason === 'invalid control contract: new project work must explicitly use the reviewed project settings or complete task settings') {
    return 'The reviewer left out how the task should access the project. Choose project access when adding the task or offer a method with those settings.';
  }
  const missingExecutor = 'stop request outcome is unresolved: capability unavailable: no exact generation owns the cancellation invocation';
  if (reason === missingExecutor || reason?.startsWith(missingExecutor + '\n')) {
    return 'Milkdrift could not reach the original executor to confirm the stop. The outcome is still uncertain.' + reason.slice(missingExecutor.length);
  }
  const wait = dependency && reason?.match(/^dependency (\S+) is (Queued|Running|Completed|Failed|Stopped|Uncertain)$/);
  if (wait && dependency) {
    const title = dependency(wait[1]);
    if (title) return `${wait[2]} prerequisite · ${title}`;
  }
  const reservation = reason && reservationMessage(reason);
  if (reservation) return reservation;
  if (reason === 'model requested more tool calls than the frozen task allowance (model_tool_loop_refused)') {
    return 'The model requested more calls than this task allowed. Earlier calls may have changed files. Check the work before creating a correction. For future tasks, review Tool calls per task in Workflow → Review limits.';
  }
  // Large model-loop receipts can be truncated. Keep the original in diagnostics.
  if (reason?.startsWith('{"call":{') || reason?.startsWith('{"model_loop_observation":')) {
    return 'Model activity recorded. See Technical diagnostics for details.';
  }
  if (reason === 'deterministic scheduling failed: execution duration cumulative allowance exhausted or absent') {
    return 'The execution grant cannot cover this task’s maximum duration. Earlier reservations still count even when tasks finish early.';
  }
  return reason?.startsWith('missing supplied input ') ? 'Waiting for a required input' : reason;
}

/** Recorded freeze-to-settlement intervals include preparation and deferred entry. */
export function executionLanes(tasks: TaskSummaryDto[], observedAt: number): { task: TaskSummaryDto; left: number; width: number }[] {
  const started = tasks.filter((task) => task.started_at !== null);
  if (!started.length) return [];
  const origin = Math.min(...started.map((task) => task.started_at!));
  const end = Math.max(origin + 1, ...started.map((task) => task.ended_at ?? Math.max(observedAt, task.started_at!)));
  return started.map((task) => ({ task, left: 100 * (task.started_at! - origin) / (end - origin), width: 100 * (Math.max(task.started_at!, task.ended_at ?? observedAt) - task.started_at!) / (end - origin) }));
}

export function timeLabel(value: number | null): string {
  return value === null ? 'Not recorded' : new Date(value).toLocaleString(undefined, {
    month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit', second: '2-digit',
  });
}

export function stateLabel(task: Pick<TaskReadDto, 'state' | 'stop_requested' | 'started_at' | 'frozen'> | Pick<TaskSummaryDto, 'state' | 'stop_requested' | 'started_at' | 'entered'>): string {
  const entered = 'entered' in task ? task.entered : task.frozen?.entered === true;
  const label = task.state === 'running' && !entered ? 'Preparing'
    : task.state === 'queued' && task.started_at !== null ? 'Waiting before entry'
    : task.state.charAt(0).toUpperCase() + task.state.slice(1);
  return task.stop_requested && task.state !== 'stopped' ? `${label} · stop requested` : label;
}

// A direction governs future entry. Earlier outcomes and unresolved effects
// remain visible even when the daemon no longer permits the task.
export function heldLabel(task: Pick<TaskSummaryDto, 'state' | 'entered'>): string {
  if (task.state === 'completed' || task.state === 'failed' || task.state === 'stopped') return 'Settled history';
  if (task.state === 'uncertain') return 'Outcome unresolved';
  return task.entered ? 'Entered work can still settle' : 'Held before entry';
}

export function saveBlob(name: string, blob: Blob): void {
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement('a');
  anchor.href = url;
  anchor.download = name;
  anchor.click();
  URL.revokeObjectURL(url);
}
