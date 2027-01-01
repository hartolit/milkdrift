import type { TaskCapabilityAuthoringDto, TaskReadDto, TaskSessionDto, WorkflowReadDto } from './protocol.generated';
import { addCanvasTask, createCanvas, updateInstructions } from './canvas';

export const checkPort = {
  name: 'project_check', label: 'Run project checks', required: false,
  media_type: 'application/vnd.milkdrift.project-check.v1+json', max_bytes: 1024,
};

export function delayedRead<T>() {
  let resolve!: (value: T) => void, reject!: (error: Error) => void;
  const promise = new Promise<T>((success, failure) => { resolve = success; reject = failure; });
  return { promise, resolve, reject };
}

export function session(): TaskSessionDto {
  const capability = { id: 'model-a', operation: 'model.generate' };
  return { daemon_id: 'daemon-a', daemon_name: 'Studio A', daemon_name_generation: 1, can_rename_daemon: true, can_inspect_projects: false, can_manage_projects: false, can_use_methods: false, can_edit_methods: false, can_inspect_workflows: true, can_create: true, actor_id: 'actor-a', input_limit_bytes: 16384, task_output_limit_bytes: 2097152, capabilities: [capability], filesystem_roots: [], limits: { tasks: 128, concurrent_tasks: 8, model_batches: 16, rejected_responses: 4, corrective_failures: 4, active_execution_ms: 600000, tool_calls_per_task: 16 }, authoring: [{ capability, category: 'model', generation: 3, label: 'Research model', inputs: [], side_effect: 'none', requires_allow_writes: false, supports_assessment: true, supports_actions: true, supports_tools: true, supports_file_tools: true, allows_additional_inputs: true, outputs: [{ name: 'model_response', label: 'Complete response', required: true, media_type: 'application/json', max_bytes: 1048576 }, { name: 'final_text', label: 'Answer text', required: false, media_type: 'text/plain', max_bytes: 1048576 }], default_output: 'model_response' }] };
}
export const worker: TaskCapabilityAuthoringDto = {
  capability: { id: 'managed.lab.worker', operation: 'workspace.execute' },
  category: 'process', generation: 7, label: 'Podman worker lab',
  inputs: [{ name: 'command', label: 'Command JSON with an absolute executable in argv', required: true,
    accepts_artifacts: false, media_type: null, max_bytes: 32768 }],
  side_effect: 'none', requires_allow_writes: false, supports_assessment: false, supports_actions: false, supports_tools: false, supports_file_tools: false, allows_additional_inputs: false,
  outputs: [{ name: 'worker_result', label: 'Worker output and exit status', required: true,
    media_type: 'application/vnd.milkdrift.worker+json', max_bytes: 1048576 }], default_output: 'worker_result',
};
export const workerEnvironment = {
  kind: 'podman', capability: worker.capability.id, operation: worker.capability.operation, generation: worker.generation,
} as const;
export const workerOffer = {
  environment: workerEnvironment, label: worker.label, available: true, reason: 'Requires a verified rootless user mapping.',
};
export function acceptedTask(id = 'accepted-task'): TaskReadDto {
  const canvas = createCanvas(session(), { kind: 'new' });
  const draft = addCanvasTask(canvas, session());
  updateInstructions(canvas, draft, 'Accepted task');
  return { id, version: 1, definition: draft.definition, state: 'queued', reason: null, started_at: null, ended_at: null, stop_requested: false, stop_request_id: `stop-${id}`, frozen: null, result: null, result_restricted: false, origin: null, inline_inputs: {}, supplied_inputs: {} };
}
export function workflow(tasks: TaskReadDto[] = []): WorkflowReadDto {
  const { tasks: total, model_batches, active_execution_ms } = session().limits;
  return {
    id: 'workflow-a', project_id: null, title: 'Research workflow', description: '', generation: 5, state: 'waiting',
    created_at: 1, updated_at: 2, limits: session().limits, spending_currency: null,
    can_edit: true, can_stop: true, can_renew: false,
    capacity: {
      active: { rows: tasks.length, edges: 0, checks: 0, reservations: tasks.length, bytes: 0 },
      live_tasks: tasks.length, open_proposals: 0, pending_releases: 0, live_limit: 96, retained_limit: 480,
      active_starts: 0, effective_concurrency: 3, runtime_reserved_bytes: 0, reserved_receipts: 0,
      promised_output_bytes: 0, task_bytes: 0, model_admission_wait: null, exhausted: [],
      waits: { missing_input: 0, dependencies: 0, busy: 0, uncertain: 0, stopping: 0, unmet: 0, exhausted_lineages: 0 },
    },
    account: { revision: 1, tasks: total, model_batches, active_execution_ms },
    tasks: tasks.map((task) => ({ id: task.id, title: task.definition.title, description: task.definition.description, dependencies: task.definition.dependencies, state: task.state, entered: task.frozen?.entered ?? false, version: task.version, reason: task.reason, started_at: task.started_at, ended_at: task.ended_at, stop_requested: task.stop_requested, stop_request_id: task.stop_request_id, has_result: !!task.result })),
    task_count: tasks.length, expired_tasks: 0, next_task_cursor: null, supplied_inputs: {}, pause: null, wait_question: null,
    admitted_tasks: tasks.length, admitted_model_batches: 0, rejected_responses: 0, active_execution_ms: 0, admissions: [],
  };
}
