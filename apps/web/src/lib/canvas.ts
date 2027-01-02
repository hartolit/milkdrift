import { commandResults, projectCheckIssue, projectChecksRequested } from './command-results';
import { heldLabel, modelLimitNotice, readableReason, reviewDecisionLabel, resultPreview, stateLabel, timeLabel } from './presentation';
import type { DecisionDraft } from './review';
import { methodInputLabel, type MethodUseDraft } from './methods';
import type { ChangeWorkflowRequest, CreateWorkflowRequest, InputBinding, InputValue, MethodCommandRequest, TaskCapability, TaskChangeDto, TaskDefinitionDto, TaskReadDto, TaskSessionDto, TaskSummaryDto, TaskUploadRequest, WorkflowLimitsDto, WorkflowReadDto, WorkflowRenewalDto, WorkflowRenewalReceiptDto } from './protocol.generated';

export const canvasBounds = { changes: 32, tasks: 200, sources: 400, edges: 1024, draftBytes: 2 * 1024 * 1024, cacheBytes: 8 * 1024 * 1024 } as const;
export const capabilityKey = (capability: TaskCapability): string => JSON.stringify([capability.id, capability.operation]);
export const copy = <T>(value: T): T => JSON.parse(JSON.stringify(value));
export const byteLength = (value: string): number => new TextEncoder().encode(value).length;
export type CanvasTarget = { kind: 'new'; projectId?: string } | { kind: 'existing'; workflowId: string; title: string; generation: number };
export interface Point { x: number; y: number }
export function positionCapacity(canvas: CanvasState): void { if (Object.keys(canvas.positions).length >= 600) throw new Error('The canvas has reached its 600-card layout bound. Clear cached details from Workflow to free old layout entries; drafts remain intact.'); }
function occupiedAt(occupied: Point[], x: number, y: number) {
  return occupied.some(point => Math.abs(point.x - x) < 270 && Math.abs(point.y - y) < 175);
}
function freePosition(canvas: CanvasState, source: boolean): Point {
  const occupied = Object.values(canvas.positions);
  for (let index = 0; index <= occupied.length; index++) {
    const candidate = { x: source ? 0 : 310 + index % 2 * 310, y: (source ? index : Math.floor(index / 2)) * 195 + 80 };
    if (!occupiedAt(occupied, candidate.x, candidate.y)) return candidate;
  }
  return { x: source ? 0 : 310, y: (occupied.length + 1) * 195 + 80 };
}
export interface CanvasTask { id: string; definition: TaskDefinitionDto; version: number | null; titleEdited: boolean; contractGeneration: number | null; explicitDependencies: string[] }
export interface CanvasSource { id: string; label: string; value: InputValue | null; sharedName: string | null; text: string; deferred: boolean }
// A renewal has its own reviewed snapshot and must travel alone, even with a drawing in progress.
export interface RenewalDraft { generation: number; request: WorkflowRenewalDto; reviewRequired?: boolean }
type DrawingChange = Exclude<TaskChangeDto, { kind: 'renew' | 'guide' }>;
export interface CanvasState {
  id: string; daemonId: string; actorId: string; target: CanvasTarget; disposed: boolean; capacityBlocked: boolean;
  title: string; tasks: CanvasTask[]; sources: CanvasSource[]; changes: DrawingChange[];
  renewal: RenewalDraft | null; renewalReceipt: WorkflowRenewalReceiptDto | null;
  guide?: DecisionDraft;
  methodDraft?: MethodUseDraft;
  pendingMethod: MethodCommandRequest | null;
  details: TaskReadDto[]; observedExpiryCount: number; detailScope?: string;
  positions: Record<string, Point>; bindings: Record<string, string>; camera: Point & { zoom: number; automatic?: boolean };
  selected: string; inspector: boolean; presentation: 'canvas' | 'list' | 'timeline';
  finishWhenSettled: boolean; limits: WorkflowLimitsDto | null;
  pending: { path: string; request: CreateWorkflowRequest | ChangeWorkflowRequest; control?: boolean } | null;
  pendingUpload: { request: TaskUploadRequest; target: string } | null;
  busy: boolean; error: string; conflict: boolean; notice: string;
}

export interface GraphNode { id: string; kind: 'task' | 'source' | 'boundary'; label: string; detail: string; state: string; status?: string; draft: boolean; position: Point }
export interface GraphEdge { id: string; source: string; target: string; label: string; input: string | null; binding: InputBinding | null; draft: boolean }

export function createCanvas(session: TaskSessionDto, target: CanvasTarget): CanvasState {
  return { id: crypto.randomUUID(), daemonId: session.daemon_id, actorId: session.actor_id, target: { ...target }, disposed: false, capacityBlocked: false, title: '', tasks: [], sources: [], changes: [], details: [], observedExpiryCount: 0, positions: {}, bindings: {}, camera: { x: 50, y: 60, zoom: 1, automatic: true }, selected: '', inspector: false, presentation: 'canvas', finishWhenSettled: true, limits: null, renewal: null, renewalReceipt: null, pending: null, pendingUpload: null, pendingMethod: null, busy: false, error: '', conflict: false, notice: '' };
}

export function hasChanges(canvas: CanvasState): boolean { return !!(canvas.tasks.length || canvas.sources.length || canvas.changes.length || canvas.pending || canvas.pendingUpload); }
export function hasDraft(canvas: CanvasState): boolean { return !!canvas.guide || !!canvas.renewal || !!canvas.methodDraft || !!canvas.pendingMethod || hasChanges(canvas); }
export function changeCount(canvas: CanvasState): number { return canvas.tasks.length + canvas.changes.length; }

export function deriveTaskTitle(instructions: string): string {
  const first = instructions.trim().split(/\r?\n/, 1)[0]?.replace(/\s+/g, ' ') ?? '';
  if (byteLength(first) <= 96) return first;
  let title = '';
  for (const character of first) { if (byteLength(title + character) > 96) break; title += character; }
  const sentence = title.match(/^.*?[.!?](?=\s)/u)?.[0];
  if (sentence) return sentence;
  const space = title.lastIndexOf(' ');
  return space > 0 && first[title.length] !== ' ' ? title.slice(0, space) : title.trim();
}

export function assertEditable(canvas: CanvasState): void {
  if (canvas.disposed) throw new Error('This authenticated workspace is no longer available.');
  if (canvas.capacityBlocked) throw new Error('This connection already holds 8 drafts. Open and discard one before changing another workflow. You can keep browsing; your drawings are intact.');
  if (canvas.pending || canvas.pendingUpload || canvas.busy) throw new Error('Recover the pending request before changing this drawing.');
}

export function assertCapacity(canvas: CanvasState, extraChanges = 0): void {
  if (changeCount(canvas) + extraChanges > canvasBounds.changes) throw new Error(`Apply or discard some changes before adding more. One submission can contain at most ${canvasBounds.changes} changes; the drawing is intact.`);
  if (byteLength(JSON.stringify({ tasks: canvas.tasks, sources: canvas.sources, changes: canvas.changes })) > canvasBounds.draftBytes) throw new Error('This drawing has reached its 2 MiB draft limit. Shorten or discard an input before adding more.');
}

export function emptyDefinition(capability?: TaskCapability): TaskDefinitionDto {
  return { title: '', description: '', instructions: '', capability: copy(capability ?? { id: '', operation: '' }), inputs: {}, outputs: {}, dependencies: [], dependency_predicates: {}, required: true, corrective_of: null, paths: [], actions: null, tools: [] };
}

export function addCanvasTask(canvas: CanvasState, session: TaskSessionDto, preferred?: TaskCapability, execution?: TaskDefinitionDto['execution']): CanvasTask {
  assertEditable(canvas); assertCapacity(canvas, 1);
  positionCapacity(canvas);
  const available = session.capabilities;
  const capability = preferred
    ? available.find((item) => capabilityKey(item) === capabilityKey(preferred))
    : available.length === 1 ? available[0] : undefined;
  const id = `draft_${crypto.randomUUID().replaceAll('-', '')}`;
  const task: CanvasTask = { id, version: null, titleEdited: false, contractGeneration: capability ? authoring(session, capability)?.generation ?? null : null, explicitDependencies: [], definition: emptyDefinition(capability) };
  if (execution) task.definition.execution = execution;
  const before = canvas.tasks;
  canvas.tasks = [...canvas.tasks, task];
  try { assertCapacity(canvas); } catch (failure) { canvas.tasks = before; throw failure; }
  canvas.selected = id; canvas.inspector = true;
  canvas.positions[id] = freePosition(canvas, false);
  return canvas.tasks.find((item) => item.id === id)!;
}

export function reviseTask(canvas: CanvasState, task: TaskReadDto, session: TaskSessionDto): CanvasTask {
  const existing = canvas.tasks.find((item) => item.id === task.id);
  if (existing) return existing;
  assertEditable(canvas); assertCapacity(canvas, 1);
  if (task.definition.execution?.kind === 'restricted') throw new Error('You cannot edit a task with restricted execution details. Ask for project access first.');
  if (task.state !== 'queued' || task.started_at !== null) throw new Error('This task has already started. Create a correction to change future work.');
  // Accepted records do not distinguish a wire-implied prerequisite from an explicit one.
  // Preserve every accepted prerequisite; removing its separate Run after edge is deliberate.
  const draft: CanvasTask = { id: task.id, version: task.version, titleEdited: true, contractGeneration: authoring(session, task.definition.capability)?.generation ?? null, explicitDependencies: [...task.definition.dependencies], definition: copy(task.definition) };
  const before = canvas.tasks;
  canvas.tasks = [...canvas.tasks, draft];
  try { assertCapacity(canvas); } catch (failure) { canvas.tasks = before; throw failure; }
  return canvas.tasks.find((item) => item.id === draft.id)!;
}

export function authoring(session: TaskSessionDto, capability: TaskCapability) {
  return session.authoring?.find((item) => capabilityKey(item.capability) === capabilityKey(capability));
}

/** Show the proposed share before adding an output to a task or a saved template. */
export function outputPlan(session: TaskSessionDto, definition: TaskDefinitionDto, name: string) {
  const metadata = authoring(session, definition.capability);
  const names = [...new Set([...Object.keys(definition.outputs), name])];
  if (!metadata || !session.task_output_limit_bytes) return null;
  // Connecting results cannot opt in or shrink a required check receipt.
  const check = definition.outputs.project_check;
  if (check && projectCheckIssue(definition, metadata, session.task_output_limit_bytes)) return null;
  if (name === 'project_check') return check ? copy(definition.outputs) : null;
  const remaining = session.task_output_limit_bytes - (check?.max_bytes ?? 0);
  const count = names.length - Number(!!check);
  const share = Math.floor(remaining / count);
  if (share < 1 || names.some((key) => !metadata.outputs.some((port) => port.name === key))) return null;
  return Object.fromEntries(names.map((key) => {
    if (key === 'project_check') return [key, { ...check }];
    const port = metadata.outputs.find((item) => item.name === key)!;
    return [key, { required: definition.outputs[key]?.required ?? port.required, media_type: port.media_type, max_bytes: Math.min(share, port.max_bytes, definition.outputs[key]?.max_bytes ?? port.max_bytes) }];
  }));
}

export function chooseCapability(task: CanvasTask, session: TaskSessionDto, key: string): void {
  const capability = session.capabilities.find((item) => capabilityKey(item) === key);
  if (!capability) throw new Error('That model or agent is no longer available. Choose a current connection.');
  task.definition.capability = copy(capability);
  task.contractGeneration = authoring(session, capability)?.generation ?? null;
  if (authoring(session, capability)?.category !== 'model') {
    if (!task.definition.execution || task.definition.execution.kind === 'standalone') { task.definition.tools = []; task.definition.paths = []; }
    if (!task.definition.actions?.require_project_check) task.definition.actions = null;
  }
}

export function updateDefinition(canvas: CanvasState, task: CanvasTask, definition: TaskDefinitionDto): void {
  assertEditable(canvas);
  const previous = task.definition;
  task.definition = definition;
  try { assertCapacity(canvas); } catch (failure) { task.definition = previous; throw failure; }
}

export function updateInstructions(canvas: CanvasState, task: CanvasTask, text: string): void {
  assertEditable(canvas);
  const previous = task.definition.instructions, title = task.definition.title;
  task.definition.instructions = text;
  if (!task.titleEdited) task.definition.title = deriveTaskTitle(text);
  try { assertCapacity(canvas); } catch (failure) { task.definition.instructions = previous; task.definition.title = title; throw failure; }
}

export function addSource(canvas: CanvasState, label = 'Text input', value: InputValue | null = { kind: 'text', text: '' }): CanvasSource {
  assertEditable(canvas); assertCapacity(canvas);
  positionCapacity(canvas);
  if (canvas.sources.length >= canvasBounds.sources) throw new Error('This canvas has reached its 400-source limit. Discard an unused source before adding another.');
  const id = `source_${crypto.randomUUID().replaceAll('-', '')}`;
  const source = { id, label, value, sharedName: null, text: value?.kind === 'text' ? value.text : '', deferred: value === null };
  const before = canvas.sources;
  canvas.sources = [...canvas.sources, source];
  try { assertCapacity(canvas); } catch (failure) { canvas.sources = before; throw failure; }
  canvas.positions[id] = freePosition(canvas, true); canvas.selected = id; canvas.inspector = true;
  return canvas.sources.find((item) => item.id === id)!;
}

/** The source owns its binding value; generated keys have no authoring UI. */
export function sourceBinding(source: CanvasSource): InputBinding {
  return source.deferred || source.sharedName ? { kind: 'supplied', name: source.sharedName ?? source.id, optional: false } : { kind: 'inline', value: copy(source.value ?? { kind: 'text', text: source.text }) };
}

export function updateSource(canvas: CanvasState, source: CanvasSource, text: string, limit: number, deferred = source.deferred): void {
  assertEditable(canvas);
  if (byteLength(text) > limit) throw new Error(`This input exceeds the ${limit.toLocaleString()} byte limit. Its previous content is intact.`);
  const previous = copy(source);
  const inputs = canvas.tasks.map((task) => ({ task, inputs: copy(task.definition.inputs) }));
  source.text = text; source.value = { kind: 'text', text }; source.deferred = deferred;
  source.label = deriveTaskTitle(text).slice(0, 48) || 'Text input';
  for (const task of canvas.tasks) {
    for (const [name] of Object.entries(task.definition.inputs)) if (canvas.bindings[`${task.id}:${name}`] === source.id) task.definition.inputs[name] = sourceBinding(source);
  }
  try { assertCapacity(canvas); } catch (failure) { Object.assign(source, previous); for (const item of inputs) item.task.definition.inputs = item.inputs; throw failure; }
}

export function inputSlots(task: CanvasTask, session: TaskSessionDto) {
  const contract = authoring(session, task.definition.capability);
  if (!contract) throw new Error('Input choices are unavailable for this model or agent. Refresh Models & agents; this draft is retained.');
  const slots = contract.inputs.filter((input) => !(input.name in task.definition.inputs));
  return { slots, additional: contract.allows_additional_inputs };
}

export function connectBinding(canvas: CanvasState, task: CanvasTask, binding: InputBinding, session: TaskSessionDto, slot?: string, sourceId?: string): string {
  assertEditable(canvas);
  const { slots, additional } = inputSlots(task, session);
  const name = slot ?? (slots.length === 1 && !additional ? slots[0].name : additional ? sourceId ?? `input_${crypto.randomUUID().replaceAll('-', '')}` : '');
  if (!name || (!additional && !slots.some((entry) => entry.name === name))) throw new Error('Choose one of this agent’s available input connections.');
  if (Object.keys(task.definition.inputs).length >= 32) throw new Error('This task already has 32 input connections. Remove one before connecting another.');
  if (binding.kind === 'task_output' && slots.find((entry) => entry.name === name)?.accepts_artifacts === false) throw new Error('This agent input accepts text, not a result artifact. Connect text or choose an agent with a file input.');
  const previous = copy(task.definition);
  task.definition.inputs[name] = copy(binding);
  synchronizeDependencies(task, binding.kind === 'task_output' || binding.kind === 'settled_outcome' ? binding.task : undefined);
  try { assertCapacity(canvas); } catch (failure) { task.definition = previous; throw failure; }
  if (sourceId) canvas.bindings[`${task.id}:${name}`] = sourceId;
  return name;
}

export function synchronizeDependencies(task: CanvasTask, changedSource?: string): void {
  const inputs = Object.values(task.definition.inputs);
  const dependencies = [...new Set([...task.explicitDependencies, ...inputs.flatMap((input) => input.kind === 'task_output' || input.kind === 'settled_outcome' ? [input.task] : [])])];
  // An accepted ordering rule can differ from the input's requirements. Preserve untouched edges.
  const previous = task.definition.dependency_predicates;
  task.definition.dependencies = dependencies;
  task.definition.dependency_predicates = Object.fromEntries(dependencies.map((id) => {
    if (changedSource !== id && Object.hasOwn(previous, id)) return [id, previous[id]];
    const settled = inputs.some((input) => (input.kind === 'settled_outcome' || input.kind === 'task_output' && input.optional) && input.task === id);
    return [id, settled ? 'settled' : 'success'];
  }));
}

export function removeConnection(task: CanvasTask, input: string): void {
  const inputs = { ...task.definition.inputs }, removed = inputs[input];
  delete inputs[input];
  task.definition.inputs = inputs;
  synchronizeDependencies(task, removed?.kind === 'task_output' || removed?.kind === 'settled_outcome' ? removed.task : undefined);
}

export function stageChange(canvas: CanvasState, change: DrawingChange): void {
  assertEditable(canvas);
  const before = canvas.changes;
  const replace = change.kind === 'set_limits' ? before.findIndex(item => item.kind === 'set_limits') : -1;
  if (replace < 0) assertCapacity(canvas, 1);
  canvas.changes = replace < 0 ? [...before, copy(change)] : before.map((item, index) => index === replace ? copy(change) : item);
  try { assertCapacity(canvas); } catch (failure) { canvas.changes = before; throw failure; }
}

export function delegatedCheckIssue(canvas: CanvasState) {
  if (canvas.target.kind !== 'new' || canvas.tasks.length !== 1)
    return 'Delegated checks start with one goal. Remove the other tasks or turn off “Run project checks”.';
  if (!canvas.finishWhenSettled)
    return 'For delegated checks, select “Finish when required work settles” in Workflow.';
}

export function freezeCanvas(canvas: CanvasState, session: TaskSessionDto): NonNullable<CanvasState['pending']> {
  if (canvas.disposed || canvas.daemonId !== session.daemon_id || canvas.actorId !== session.actor_id) throw new Error('This drawing belongs to another authenticated connection.');
  assertCapacity(canvas);
  if (!changeCount(canvas)) throw new Error('Add a task or make a change before submitting.');
  if (canvas.target.kind === 'new' && canvas.limits) {
    const { concurrent_tasks, tool_calls_per_task, tasks, model_batches, active_execution_ms } = canvas.limits;
    if (![concurrent_tasks, tool_calls_per_task, tasks, model_batches, active_execution_ms].every(value => Number.isSafeInteger(value) && value >= 1) || concurrent_tasks > tasks) {
      throw new Error('Review Task limits in Workflow. Enter positive whole numbers and keep Tasks at once within the workflow task count.');
    }
  }
  const unused = canvas.sources.find((source) => !canvas.tasks.some((task) => Object.keys(task.definition.inputs).some((name) => canvas.bindings[`${task.id}:${name}`] === source.id)));
  if (unused) throw new Error(`Connect or discard “${unused.label}” before applying this drawing. Unconnected input cards cannot be saved on their own.`);
  const tasks = canvas.tasks.map((task) => {
    const contract = authoring(session, task.definition.capability);
    if (!session.capabilities.some((item) => capabilityKey(item) === capabilityKey(task.definition.capability))) throw new Error(`Choose a model or agent for ${task.definition.title || 'the new task'}.`);
    if (!contract || task.contractGeneration !== null && task.contractGeneration !== contract.generation) throw new Error(`The model or agent for ${task.definition.title || 'this task'} changed. Reselect it and review its inputs before submitting.`);
    if (projectChecksRequested(task.definition)) {
      const issue = (task.definition.actions?.require_project_check && delegatedCheckIssue(canvas))
        || projectCheckIssue(task.definition, contract, session.task_output_limit_bytes);
      if (issue) throw new Error(issue);
    }
    if (task.definition.actions && !contract.supports_actions) throw new Error('This model cannot propose tasks. Turn off follow-up proposals or choose a model that supports them.');
    if (task.definition.tools.some((tool) => tool.kind === 'process' ? !contract.supports_tools : !contract.supports_file_tools)) throw new Error('This model or host cannot use the selected tools. Remove them or change the selection.');
    for (const input of contract.inputs) if (input.required && !(input.name in task.definition.inputs)) throw new Error(`${task.definition.title || 'This task'} needs ${input.label}. Use Add input or connect a source before starting.`);
    if (!contract.allows_additional_inputs && Object.keys(task.definition.inputs).some((name) => !contract.inputs.some((input) => input.name === name))) throw new Error(`Some connections do not match the selected agent for ${task.definition.title}. Remove and reconnect those inputs.`);
    for (const [name, output] of Object.entries(task.definition.outputs)) {
      const port = contract.outputs.find((item) => item.name === name);
      if (!port || port.media_type !== null && output.media_type !== null && port.media_type !== output.media_type) throw new Error(`A connected result is not published by the selected model or agent for ${task.definition.title}. Remove its outgoing connection and select a result from the current agent.`);
    }
    if (!task.definition.instructions.trim()) throw new Error('Describe what each new task should do.');
    if (byteLength(task.definition.instructions) > Math.min(16384, session.input_limit_bytes)) throw new Error('Task instructions exceed the 16 KiB limit. Shorten them or attach context separately.');
    if (!task.definition.title.trim() || byteLength(task.definition.title) > 256) throw new Error('Use task titles of 1–256 UTF-8 bytes.');
    for (const input of Object.values(task.definition.inputs)) if (input.kind === 'inline' && input.value.kind === 'text' && byteLength(input.value.text) > session.input_limit_bytes) throw new Error('A connected text input exceeds this daemon’s limit.');
    return { alias: task.id, definition: { ...copy(task.definition), authoring_generation: contract.generation } };
  });
  const onlyStop = !tasks.length && canvas.changes.length === 1 && canvas.changes[0].kind === 'stop' ? canvas.changes[0] : null;
  const request_id = onlyStop ? canvas.details.find((task) => task.id === onlyStop.task)?.stop_request_id ?? crypto.randomUUID() : crypto.randomUUID();
  if (canvas.target.kind === 'existing') return { path: `/v1/workflows/${encodeURIComponent(canvas.target.workflowId)}/changes`, request: { request_id, expected_generation: canvas.target.generation, changes: [...tasks.map((task, index): TaskChangeDto => canvas.tasks[index].version === null ? { kind: 'add', ...task } : { kind: 'revise', task: task.alias, expected_version: canvas.tasks[index].version!, definition: task.definition }), ...copy(canvas.changes)] } };
  if (!tasks.length) throw new Error('Add the first task to this unsaved workflow.');
  const title = canvas.title.trim() || tasks[0].definition.title;
  if (byteLength(title) > 256) throw new Error('Use a workflow title of at most 256 bytes.');
  const project = canvas.target.projectId ? { project_id: canvas.target.projectId } : {};
  return { path: '/v1/workflows', request: { request_id, ...project, title, description: '', tasks, inputs: {}, finish_when_settled: canvas.finishWhenSettled, limits: copy(canvas.limits) } };
}

export function cacheTask(canvas: CanvasState, task: TaskReadDto): void {
  const details = canvas.details.filter(entry => entry.id !== task.id);
  let bytes = byteLength(JSON.stringify([...details, task]));
  // Keep the selection readable while other pages fill the cache. Dropping
  // an old observation never drops its drawing, binding or saved position.
  while (details.length >= canvasBounds.tasks || bytes > canvasBounds.cacheBytes) {
    const index = details.findIndex(entry => entry.id !== canvas.selected);
    if (index < 0) throw new Error('This task does not fit in the detail cache. Clear cached details from Workflow and select the task again.');
    const [old] = details.splice(index, 1);
    bytes -= byteLength(JSON.stringify(old)) + 1;
  }
  canvas.details = [...details, task];
}

// A task version guards its definition. Execution and disclosure can change independently.
export function matchesSummary(detail: TaskReadDto, task: TaskSummaryDto): boolean {
  return detail.id === task.id && detail.version === task.version && detail.state === task.state
    && (detail.frozen?.entered === true) === task.entered && !!(detail.result || detail.result_restricted) === task.has_result
    && detail.stop_requested === task.stop_requested && detail.stop_request_id === task.stop_request_id
    && detail.reason === task.reason && detail.started_at === task.started_at && detail.ended_at === task.ended_at;
}

export function detailScope(workflow: WorkflowReadDto) {
  const review = workflow.review;
  return JSON.stringify([workflow.id, workflow.project_id, workflow.can_edit, workflow.can_renew, workflow.can_stop, workflow.execution_grant, workflow.offered_grant,
    review?.can_steer, review?.can_amend, review?.can_attest, review?.can_assess, review?.can_withdraw_assessment, review?.is_owner, review?.direction?.version, review?.direction?.stopped]);
}

export function sourceId(task: string, name: string, binding: InputBinding): string {
  return binding.kind === 'supplied' ? `supplied:${binding.name}` : binding.kind === 'task_output' || binding.kind === 'settled_outcome' ? binding.task : `inline:${task}:${name}`;
}

// A correction can carry inline inputs from the original task. Their cards
// belong to the draft alias until a receipt supplies the accepted task ID.
export function releaseDraftPosition(canvas: CanvasState, task: CanvasTask, accepted?: string) {
  if (task.version !== null || accepted === task.id) return;
  function move(from: string, to?: string) {
    if (to && canvas.positions[from]) canvas.positions[to] = canvas.positions[from];
    delete canvas.positions[from];
  }
  move(task.id, accepted);
  for (const [name, binding] of Object.entries(task.definition.inputs)) {
    if (binding.kind === 'inline') move(sourceId(task.id, name, binding), accepted && sourceId(accepted, name, binding));
  }
}

export function projectGraph(canvas: CanvasState, workflow: WorkflowReadDto | null): { nodes: GraphNode[]; edges: GraphEdge[]; truncated: boolean } {
  const nodes: GraphNode[] = [], edges: GraphEdge[] = [];
  const accepted = workflow?.tasks ?? [];
  const assessments = workflow?.review?.assessments ?? [];
  const decisions = new Map(assessments.flatMap(item => item.decisions.map(decision => [decision.source, decision] as const)));
  const allIds = new Set([...accepted.map((item) => item.id), ...canvas.tasks.map((item) => item.id)]);
  // Details can arrive in a different order from their task summaries.
  // Reserve saved positions first, including cards the user has moved.
  const occupied = Object.values(canvas.positions);
  const nextRow = new Map<number, number>();
  function position(id: string, column: number): Point {
    if (canvas.positions[id]) return canvas.positions[id];
    const x = column * 310;
    let y = nextRow.get(column) ?? 80;
    while (occupiedAt(occupied, x, y)) y += 195;
    nextRow.set(column, y + 195);
    return { x, y };
  }
  const columns = new Map<string, number>();
  for (let pass = 0; pass < accepted.length; pass++) for (const task of accepted) if (!columns.has(task.id) && task.dependencies.every((id) => !allIds.has(id) || columns.has(id))) columns.set(task.id, Math.max(1, ...task.dependencies.map((id) => (columns.get(id) ?? 0) + 1)));
  const definitions = accepted.map((summary) => ({ summary, draft: canvas.tasks.find((item) => item.id === summary.id), detail: canvas.details.find((item) => item.id === summary.id) }));
  const labels = new Map(definitions.map(({ summary, draft, detail }) => {
    const origin = detail?.method_origin;
    const title = draft?.definition.title || summary.title;
    // Copies keep their shared titles. Qualify collisions only for display,
    // leaving edits, connections and activation bound to their original IDs.
    const repeated = origin && definitions.some(other => other.summary.id !== summary.id
      && (other.draft?.definition.title || other.summary.title) === title);
    return [summary.id, repeated ? `${origin.purpose} · ${title}` : title];
  }));
  for (const { summary, draft, detail } of definitions) {
    const column = columns.get(summary.id) ?? 1;
    const review = workflow?.review;
    const origin = detail?.method_origin;
    const label = labels.get(summary.id) ?? summary.title;
    const held = review?.held.includes(summary.id);
    const flags = [origin && `${origin.local_changes ? 'Edited locally' : 'Method'} · ${origin.sources.map(source => source.name).join(' / ')}`,
      held && `${heldLabel(summary)} · Outside the current direction`, review?.carried.includes(summary.id) && 'Carried forward',
      review?.protected.includes(summary.id) && 'Protected',
      review?.outstanding.includes(summary.id) && (summary.state !== 'running' || held || summary.stop_requested) && 'Unsettled effects'];
    const decision = decisions.get(summary.id);
    const visible = detail?.result && !detail.result_restricted ? detail.result : null;
    const preview = visible && resultPreview(visible);
    const limit = visible && preview && modelLimitNotice(visible, preview);
    const description = workflow?.pause && summary.state === 'queued' ? 'Workflow paused'
      : readableReason(summary.reason, id => summary.dependencies.includes(id) ? labels.get(id) : undefined)
      || (summary.state === 'running' && summary.started_at !== null && `Started ${timeLabel(summary.started_at)}`)
      || (decision && `Decision · ${reviewDecisionLabel(decision.disposition)} · ${readableReason(decision.reason)?.slice(0, 100)}`)
      || (summary.started_at === null && !held ? 'Ready when inputs arrive'
        : limit || (detail && commandResults(detail)?.label) || preview?.text.slice(0, 100) || summary.description || 'Inspect task');
    const parts = origin ? [description, ...flags] : [...flags, description];
    nodes.push({ id: summary.id, kind: 'task', label, detail: parts.filter(Boolean).join(' · '), state: summary.state, status: stateLabel(summary).toLowerCase(), draft: !!draft, position: position(summary.id, column) });
  }
  for (const task of canvas.tasks.filter((item) => item.version === null)) nodes.push({ id: task.id, kind: 'task', label: task.definition.title || 'New task', detail: task.definition.instructions.slice(0, 100) || 'Describe the work', state: 'draft', draft: true, position: position(task.id, 1) });
  for (const source of canvas.sources) nodes.push({ id: source.id, kind: 'source', label: source.label, detail: source.deferred ? 'Waiting for input' : source.value?.kind === 'uploaded' ? 'Captured file' : source.text.slice(0, 100) || 'Add text', state: source.deferred ? 'waiting' : 'source', draft: true, position: position(source.id, 0) });
  const taskDefinitions = [...definitions.map(({ summary, draft, detail }) => ({ id: summary.id, definition: draft?.definition ?? detail?.definition, draft: !!draft, dependencies: summary.dependencies, detail })), ...canvas.tasks.filter((item) => item.version === null).map((task) => ({ id: task.id, definition: task.definition, draft: true, dependencies: task.definition.dependencies, detail: undefined }))];
  for (const task of taskDefinitions) {
    const bound = new Set<string>();
    for (const [name, binding] of Object.entries(task.definition?.inputs ?? {})) {
      const ownSource = canvas.sources.find((item) => item.id === canvas.bindings[`${task.id}:${name}`] || binding.kind === 'supplied' && (item.sharedName ?? item.id) === binding.name);
      const id = ownSource?.id ?? sourceId(task.id, name, binding);
      const sourceTask = binding.kind === 'task_output' || binding.kind === 'settled_outcome';
      if (!nodes.some((node) => node.id === id)) {
        const supplied = binding.kind === 'supplied' ? workflow?.supplied_inputs?.[binding.name] ?? task.detail?.supplied_inputs?.[binding.name] : task.detail?.inline_inputs?.[name];
        const captured = supplied?.value;
        const text = binding.kind === 'inline' && binding.value.kind === 'text' ? binding.value.text : captured?.text;
        const unavailable = captured?.restricted || supplied?.availability === 'restricted' ? 'Access restricted' : supplied?.availability === 'expired' ? 'Input expired' : binding.kind === 'supplied' && !captured ? 'Missing required input' : captured?.kind === 'absent' ? 'Explicitly absent' : captured?.text_truncated ? 'Bounded preview' : '';
        const missing = task.detail?.method_origin && binding.kind === 'supplied' && !captured
          ? `Required input · ${methodInputLabel(binding.name)}` : 'Required input';
        const menu = binding.kind === 'inline' && name === 'method_choices'
          && (decisions.has(task.id) || assessments.some(item => item.source === task.id));
        const method = binding.kind === 'inline' && task.detail?.method_origin;
        const label = sourceTask ? 'Task outside this page' : menu ? 'Offered methods'
          : method ? `${methodInputLabel(name)} · ${method.purpose}`
          : captured?.name || (binding.kind === 'inline' && binding.value.kind === 'uploaded' ? 'Captured file' : text ? deriveTaskTitle(text).slice(0, 48) : missing);
        const description = menu ? labels.get(task.id) : text?.slice(0, 100);
        nodes.push({ id, kind: sourceTask ? 'boundary' : 'source', label, detail: sourceTask ? 'Select to inspect' : unavailable || description || 'Text input', state: unavailable ? 'waiting' : 'source', draft: task.draft, position: position(id, 0) });
      }
      if (sourceTask) bound.add(binding.task);
      edges.push({ id: `edge:${task.id}:${name}`, source: id, target: task.id, input: name, binding, label: binding.kind === 'task_output' ? binding.optional ? 'Result, if available' : 'Required result' : binding.kind === 'settled_outcome' ? 'Outcome, including failure' : 'Input', draft: task.draft });
    }
    for (const dependency of task.definition?.dependencies ?? task.dependencies) if (!bound.has(dependency)) {
      if (!nodes.some((node) => node.id === dependency)) nodes.push({ id: dependency, kind: 'boundary', label: 'Task outside this page', detail: 'Ordering prerequisite', state: 'source', draft: false, position: position(dependency, 0) });
      edges.push({ id: `order:${dependency}:${task.id}`, source: dependency, target: task.id, input: null, binding: null, label: 'Run after', draft: task.draft });
    }
  }
  return { nodes: nodes.slice(0, canvasBounds.tasks + canvasBounds.sources), edges: edges.slice(0, canvasBounds.edges), truncated: nodes.length > canvasBounds.tasks + canvasBounds.sources || edges.length > canvasBounds.edges };
}
