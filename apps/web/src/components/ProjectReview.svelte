<script lang="ts">
  import { onMount } from 'svelte';
  import { authoring, capabilityKey, deriveTaskTitle, type CanvasState } from '../lib/canvas';
  import { effectLabel } from '../lib/review';
  import { hasWorkerCommand } from '../lib/task-input';
  import { assistantKey, delegatedWorker, environmentKey, environmentLabel, sameTools, toolAssistants, writableWorker, type ProjectCatalog } from '../lib/projects';
  import type { InputBinding, ProjectDto, ProjectPreviewRequest, TaskDefinitionDto, TaskSessionDto } from '../lib/protocol.generated';
  import { DaemonClient, DaemonError } from '../lib/transport';
  import ExecutionDetails from './ExecutionDetails.svelte';

  let { client, session, project, projects, drawing, sources, details, label, disabled, submitLabel, onback, onconfirm, onrefresh, onerror }: {
    client: DaemonClient; session: TaskSessionDto; project: ProjectDto; projects: ProjectCatalog;
    sources: CanvasState['sources']; details: CanvasState['details']; label: (id: string) => string;
    drawing: NonNullable<CanvasState['pending']>; disabled: boolean; submitLabel: string;
    onback: () => void; onconfirm: () => void; onrefresh: () => Promise<void>; onerror: (failure: unknown) => void;
  } = $props();

  let results = $state<Array<{ id: string; definition: TaskDefinitionDto }>>([]);
  let error = $state('');
  let loading = $state(true);
  let busy = $state(false);
  const controller = new AbortController();
  const request = $derived(drawing.request);
  const tasks = $derived('tasks' in request ? request.tasks : request.changes.filter(change => change.kind === 'add' || change.kind === 'revise'));
  const singleGoal = $derived('tasks' in request && request.finish_when_settled && request.tasks.length === 1
    ? request.tasks[0].definition : undefined);
  const canInspect = $derived(singleGoal?.actions && !Object.keys(singleGoal.inputs).length
    && singleGoal.paths.every(path => path.path === project.folder));
  const assistant = $derived(canInspect ? project.settings.tool_assistant : undefined);
  const assistantChoice = $derived(assistant && toolAssistants(session).find(choice => choice.value === assistantKey(assistant)));
  // An upload is a copy, independent of access to the project folder. Use
  // the exact ID attached to each task, including copies reused in corrections.
  const fileNames = $derived.by(() => {
    const names: Record<string, string> = Object.create(null);
    for (const task of details) {
      for (const [name, input] of Object.entries(task.definition.inputs)) {
        const captured = task.inline_inputs[name];
        if (input.kind === 'inline' && input.value.kind === 'uploaded'
          && captured?.availability === 'available' && !captured.value?.restricted && captured.value?.name)
          names[input.value.input_id] = captured.value.name;
      }
    }
    for (const source of sources) {
      if (source.value?.kind === 'uploaded') names[source.value.input_id] = source.label;
    }
    return names;
  });

  function describe(input: InputBinding) {
    switch (input.kind) {
      case 'inline': {
        if (input.value.kind === 'absent') return 'No value supplied';
        if (input.value.kind === 'uploaded') {
          const name = fileNames[input.value.input_id];
          return name ? `Copy of ${name}` : 'Attached input · Name unavailable';
        }
        const excerpt = deriveTaskTitle(input.value.text);
        return excerpt ? `Attached text · ${excerpt}` : 'Attached text';
      }
      case 'task_output': {
        const output = input.output === 'final_text' ? 'Answer' : input.output === 'model_response' ? 'Complete response' : `Output “${input.output}”`;
        return `${output} from “${label(input.task)}”${input.optional ? ' if available' : ''}`;
      }
      case 'settled_outcome': return `Outcome of “${label(input.task)}”, including failure`;
      case 'supplied': return input.optional ? 'Shared input if available' : 'Required shared input';
    }
  }
  // Rechecking access can discard a preview. The drawing still names the
  // generation the user chose, even before a fresh preview arrives.
  const stale = $derived(tasks.some(({ definition: { execution } }) =>
    (execution?.kind === 'project' || execution?.kind === 'explicit') && execution.expected_generation !== project.generation));
  const unavailable = $derived.by(() => {
    if (assistant && !assistantChoice) return project.can_manage
      ? 'The tool assistant is unavailable. Choose a current model or turn it off in Projects.'
      : 'The tool assistant is unavailable. Ask the project owner to update it or turn it off.';
    for (const { definition: { actions, execution } } of results) {
      if (execution?.kind !== 'bound') continue;
      if (actions?.require_project_check && !delegatedWorker(execution, project, projects))
        return 'The project worker for the final checks is unavailable. Return to the draft to choose another environment.';
      const { environment } = execution.binding.settings;
      if (environment.kind !== 'podman') continue;
      const worker = projects.environments.find(item => environmentKey(item.environment) === environmentKey(environment));
      if (!worker?.available) {
        const reason = projects.environmentError || worker?.reason || 'The selected Podman worker generation is unavailable.';
        return reason + ' Return to the draft to choose another environment.';
      }
    }
  });

  onMount(() => {
    void preview();
    return () => controller.abort();
  });

  async function preview() {
    const { signal } = controller;
    loading = true;
    busy = false;
    error = '';
    results = [];
    const project_id = project.id;
    try {
      for (const task of tasks) {
        if (stale) return;
        const { definition } = task;
        const selection = definition.execution;
        if (selection?.kind !== 'project' && selection?.kind !== 'explicit') continue;
        const settings = selection.kind === 'project' ? project.settings : selection.settings;
        const proposed: ProjectPreviewRequest = { project_id, definition };
        const resolved = await client.request<TaskDefinitionDto>('/v1/project-preview', proposed, signal);
        if (signal.aborted) return;
        const execution = resolved.execution;
        if (canInspect && execution?.kind === 'bound' && assistantKey(execution.binding.settings.tool_assistant) !== assistantKey(assistant))
          throw new Error('The reply did not confirm the project’s tool assistant. Refresh the project settings.');
        const requestedCheck = definition.outputs.project_check;
        const confirmedCheck = resolved.outputs.project_check;
        if (execution?.kind !== 'bound' || execution.binding.project_id !== project_id
          || execution.binding.generation !== selection.expected_generation
          || environmentKey(settings.environment) !== environmentKey(execution.binding.settings.environment)
          || settings.allow_changes !== execution.binding.settings.allow_changes
          || !settings.allow_changes && execution.binding.access === 'write'
          || selection.kind === 'explicit' && selection.access !== execution.binding.access
          || selection.kind === 'explicit' && !sameTools(selection.tools, execution.binding.tools)
          || requestedCheck?.required !== confirmedCheck?.required
          || requestedCheck?.media_type !== confirmedCheck?.media_type
          || requestedCheck?.max_bytes !== confirmedCheck?.max_bytes
          || requestedCheck && !writableWorker(execution, project, projects)
          || resolved.actions?.automatic_repair !== definition.actions?.automatic_repair
          || !!resolved.actions?.require_project_check !== !!definition.actions?.require_project_check
          || definition.actions?.require_project_check && !delegatedWorker(execution, project, projects)
          || capabilityKey(resolved.capability) !== capabilityKey(definition.capability)
          || resolved.authoring_generation !== definition.authoring_generation) {
          throw new Error('The reply did not confirm the requested project and executor. Refresh before reviewing again.');
        }
        results.push({ id: 'alias' in task ? task.alias : task.task, definition: resolved });
      }
    } catch (failure) {
      if (signal.aborted) return;
      results = [];
      if (failure instanceof DaemonError && failure.message.startsWith('capability capacity unavailable before entry:')) {
        busy = true;
        error = 'The executor is busy. Retry this preview when the current work finishes. Your draft is unchanged.';
        return;
      }
      error = failure instanceof Error ? failure.message : 'Project access could not be checked.';
      if (failure instanceof DaemonError && (failure.status === 401 || failure.code === 'daemon_identity_mismatch')) onerror(failure);
      else await onrefresh();
    } finally { loading = false; }
  }
</script>

<h2>Review project access</h2>
<p class="field-hint">{project.name} · {session.daemon_name}</p>
{#if stale}<p class="notice warning">Project settings changed. Return to your draft to review the new settings.</p>
{:else if error}<p class="notice error" role="alert">{error}{#if !busy} Return to the draft to change the selection.{/if}</p>
{:else if unavailable}<p class="notice warning" role="alert">{unavailable}</p>
{:else if loading}<p role="status">Checking each new selection on {session.daemon_name}…</p>
{:else}
  {#each tasks as task ('alias' in task ? task.alias : task.task)}
    {@const id = 'alias' in task ? task.alias : task.task}
    {@const preview = results.find(item => item.id === id)}
    {@const definition = preview?.definition ?? task.definition}
    {@const executor = authoring(session, definition.capability)}
    {@const title = label(id)}
    <section class="recipient" aria-label={title}>
      <h3>{title}</h3>
      <p class="field-hint">Runs with {executor?.label ?? definition.capability.id}</p>
      <ul aria-label="Task inputs">
        {#each Object.entries(task.definition.inputs) as [name, input] (name)}
          <li>{name === 'command' && hasWorkerCommand(executor) && input.kind === 'inline' ? 'Worker command' : describe(input)}</li>
        {:else}
          <li>No attached inputs</li>
        {/each}
      </ul>
      <ExecutionDetails {definition} {session} preview={!!preview} />
      {#if assistantChoice && preview}
        <p class="notice warning">Tool assistant · <strong>{assistantChoice.label}</strong>. The planner can send it the goal and inspection instructions.
          It can read files in <strong>{project.folder}</strong> directly on {session.daemon_name}{project.settings.environment.kind === 'podman' ? ', even with Podman' : ''}.
          It cannot run commands, edit files or sign off on checks.</p>
      {/if}
      {#if definition.outputs.project_check}
        <p class="notice">Project checks must pass. The model can edit files and retry within the task limits.</p>
      {:else if definition.actions?.require_project_check}
        <p class="notice warning">The final task can edit <strong>{project.folder}</strong> using {environmentLabel(project.settings.environment)}.
          It must pass the installed project check. The planner’s response cannot confirm success.</p>
      {/if}
      {#if definition.actions}
        <p class="notice warning">The daemon can act on this model’s proposals automatically, including stopping tasks or finishing the workflow.
          {definition.actions.automatic_repair ? 'Automatic format retries are on.' : 'Automatic format retries are off.'}
          {#if executor?.requires_allow_writes} {executor.label} · {effectLabel(executor.side_effect)}.{/if}</p>
      {/if}
    </section>
  {/each}
  <p class="field-hint">The daemon rechecks access when you submit.</p>
{/if}
<div class="inspector-actions review-actions">
  <button type="button" class="quiet" {disabled} onclick={onback}>Back to draft</button>
  {#if busy && !stale}
    <button type="button" class="primary" disabled={disabled || loading} onclick={preview}>Retry preview</button>
  {:else if !loading && !error && !stale && !unavailable && results.length}
    <button type="button" class="primary" {disabled} onclick={onconfirm}>{submitLabel}</button>
  {/if}
</div>

<style>
  .recipient { margin-block: var(--space-2); padding: var(--space-2); background: var(--surface-raised); border-radius: var(--radius); overflow-wrap: anywhere; }
  .recipient h3 { margin: 0 0 5px; font-size: .94rem; color: inherit; }
  .recipient ul { font-size: .85rem; line-height: 1.5; margin: 8px 0 12px; padding-left: 1.1rem; }
</style>
