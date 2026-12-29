<script lang="ts">
  import { onMount } from 'svelte';
  import { capabilityKey, type CanvasState } from '../lib/canvas';
  import { environmentKey, sameTools, type ProjectCatalog } from '../lib/projects';
  import type { ProjectDto, ProjectPreviewRequest, TaskDefinitionDto, TaskSessionDto } from '../lib/protocol.generated';
  import { DaemonClient, DaemonError } from '../lib/transport';
  import ExecutionDetails from './ExecutionDetails.svelte';

  let { client, session, project, projects, drawing, disabled, submitLabel, onback, onconfirm, onrefresh, onerror }: {
    client: DaemonClient; session: TaskSessionDto; project: ProjectDto; projects: ProjectCatalog;
    drawing: NonNullable<CanvasState['pending']>; disabled: boolean; submitLabel: string;
    onback: () => void; onconfirm: () => void; onrefresh: () => Promise<void>; onerror: (failure: unknown) => void;
  } = $props();

  let results = $state<TaskDefinitionDto[]>([]);
  let error = $state('');
  let loading = $state(true);
  let busy = $state(false);
  const controller = new AbortController();
  const request = $derived(drawing.request);
  const tasks = $derived('tasks' in request ? request.tasks : request.changes.filter(change => change.kind === 'add' || change.kind === 'revise'));
  // Rechecking access can discard a preview. The drawing still names the
  // generation the user chose, even before a fresh preview arrives.
  const stale = $derived(tasks.some(({ definition: { execution } }) =>
    (execution?.kind === 'project' || execution?.kind === 'explicit') && execution.expected_generation !== project.generation));
  const unavailable = $derived.by(() => {
    for (const { execution } of results) {
      if (execution?.kind !== 'bound') continue;
      const { environment } = execution.binding.settings;
      if (environment.kind !== 'podman') continue;
      const worker = projects.environments.find(item => environmentKey(item.environment) === environmentKey(environment));
      if (!worker?.available) return projects.environmentError || worker?.reason || 'The selected Podman worker generation is unavailable.';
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
      for (const { definition } of tasks) {
        if (stale) return;
        const selection = definition.execution;
        if (selection?.kind !== 'project' && selection?.kind !== 'explicit') continue;
        const settings = selection.kind === 'project' ? project.settings : selection.settings;
        const proposed: ProjectPreviewRequest = { project_id, definition };
        const resolved = await client.request<TaskDefinitionDto>('/v1/project-preview', proposed, signal);
        if (signal.aborted) return;
        const execution = resolved.execution;
        if (execution?.kind !== 'bound' || execution.binding.project_id !== project_id
          || execution.binding.generation !== selection.expected_generation
          || environmentKey(settings.environment) !== environmentKey(execution.binding.settings.environment)
          || settings.allow_changes !== execution.binding.settings.allow_changes
          || !settings.allow_changes && execution.binding.access === 'write'
          || selection.kind === 'explicit' && selection.access !== execution.binding.access
          || selection.kind === 'explicit' && !sameTools(selection.tools, execution.binding.tools)
          || resolved.actions?.automatic_repair !== definition.actions?.automatic_repair
          || capabilityKey(resolved.capability) !== capabilityKey(definition.capability)
          || resolved.authoring_generation !== definition.authoring_generation) {
          throw new Error('The reply did not confirm the requested project and executor. Refresh before reviewing again.');
        }
        results.push(resolved);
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
<p class="field-hint">{project.name} · project generation {project.generation}</p>
{#if stale}<p class="notice warning">Project settings changed. Return to your draft to review the current generation.</p>
{:else if error}<p class="notice error" role="alert">{error}{#if !busy} Return to the draft to change the selection.{/if}</p>
{:else if unavailable}<p class="notice warning" role="alert">{unavailable} Return to the draft to choose another environment.</p>
{:else if loading}<p role="status">Checking each new selection on {session.daemon_name}…</p>
{:else}
  {#each results as definition, index (index)}
    <h3>{definition.title}</h3>
    {#if definition.actions}
      <p class="notice warning">This model can propose follow-up tasks. The daemon can start accepted work while you’re away.
        {definition.actions.automatic_repair ? 'Automatic proposal repair is on.' : 'Automatic proposal repair is off.'}</p>
    {/if}
    <ExecutionDetails {definition} {session} preview />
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
