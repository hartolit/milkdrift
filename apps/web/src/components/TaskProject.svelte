<script lang="ts">
  import { authoring } from '../lib/canvas';
  import { hasWorkerCommand } from '../lib/task-input';
  import { accessLabel, environmentKey, environmentLabel, projectAccess, sameTools, workerChoices, type ProjectCatalog } from '../lib/projects';
  import type { ProjectDto, TaskDefinitionDto, TaskSessionDto } from '../lib/protocol.generated';
  import ExecutionDetails from './ExecutionDetails.svelte';
  let { definition, project, projects, session, onchange }: {
    definition: TaskDefinitionDto; project: ProjectDto; projects: ProjectCatalog; session: TaskSessionDto;
    onchange: (definition: TaskDefinitionDto) => void;
  } = $props();

  const selection = $derived(definition.execution);
  const stale = $derived((selection?.kind === 'project' || selection?.kind === 'explicit') && selection.expected_generation !== project.generation);
  const executor = $derived(authoring(session, definition.capability));
  const settings = $derived(selection?.kind === 'project' ? project.settings : selection?.kind === 'explicit' ? selection.settings : null);
  const workers = $derived(workerChoices(projects.environments, project, executor));
  const chosenWorker = $derived.by(() => {
    if (settings?.environment.kind !== 'podman') return;
    const access = selection?.kind === 'explicit' ? selection.access : settings.allow_changes ? 'write' : 'read';
    return workers.find(item => item.value === access + environmentKey(settings.environment));
  });
  const unavailableDefault = $derived(project.settings.environment.kind === 'podman'
    && !workers.some(worker => worker.available && environmentKey(worker.selection.settings.environment) === environmentKey(project.settings.environment)));
  const mode = $derived.by(() => {
    if (selection?.kind === 'project') return 'project';
    if (selection?.kind === 'explicit' && chosenWorker && sameTools(selection.tools, chosenWorker.selection.tools))
      return chosenWorker.value;
    if (selection?.kind === 'explicit' && selection.settings.environment.kind === 'host' && definition.paths.length <= 1) {
      if (selection.access === 'none' && !selection.tools.length) return 'none';
      if (selection.access === 'read' && selection.tools.length === 1 && selection.tools[0].kind === 'read_file') return 'read';
      if (selection.access === 'write' && selection.tools.length === 2 && selection.tools.every(tool => tool.kind !== 'process')) return 'write';
    }
    return 'keep';
  });
  const prefix = $derived(project.folder.endsWith('/') ? project.folder : project.folder + '/');
  const relative = $derived(definition.paths[0]?.path.startsWith(prefix) ? definition.paths[0].path.slice(prefix.length) : '');
</script>

<label>Task access<select value={mode} onchange={(event) => {
  const value = event.currentTarget.value;
  const worker = workers.find(item => item.value === value);
  if (worker?.available) onchange({ ...definition, paths: [], tools: [], execution: worker.selection });
  if (value === 'project' || value === 'none' || value === 'read' || value === 'write') {
    const paths = relative && (value === 'read' || value === 'write') ? [{ path: prefix + relative, write: value === 'write' }] : [];
    onchange({ ...definition, paths, tools: [], execution: projectAccess(project.generation, value) });
  }
}}>
  {#if mode === 'keep'}<option value="keep">{selection?.kind === 'bound' ? 'Keep accepted access' : 'Keep current selection'}</option>{/if}
  <option value="project" disabled={unavailableDefault}>Project defaults · {project.settings.allow_changes ? 'Read & write' : 'Read only'}{project.settings.environment.kind === 'podman' ? ' · Podman worker' : ''}{unavailableDefault ? ' · unavailable' : ''}</option>
  <option value="none">No project tools or files</option>
  <option value="read">Read files only · Host</option>
  {#if project.settings.allow_changes || mode === 'write'}<option value="write">Read & write files only · Host</option>{/if}
  {#each workers as worker (worker.value)}
    <option value={worker.value} disabled={!worker.available}>{worker.label}{worker.available ? '' : ' · unavailable'}</option>
  {/each}
</select></label>
{#if mode === 'read' || mode === 'write'}
  <label>Project subfolder<input value={relative} placeholder="Whole project" maxlength="256" oninput={(event) => {
    const path = event.currentTarget.value;
    onchange({ ...definition, paths: path ? [{ path: prefix + path, write: mode === 'write' }] : [] });
  }} /></label>
{/if}
{#if selection?.kind === 'bound'}
  <ExecutionDetails {definition} {session} />
{:else if selection?.kind === 'project'}
  <p class="field-hint">{project.name} · generation {project.generation} · {environmentLabel(project.settings.environment)} · {project.folder}</p>
{:else if selection?.kind === 'explicit'}
  <p class="field-hint">{project.name} · generation {selection.expected_generation} · {environmentLabel(selection.settings.environment)} · {accessLabel(selection.access)}{selection.access === 'none' ? '' : ` · ${project.folder}`}</p>
{/if}
{#if settings?.environment.kind === 'podman'}
  <p class="field-hint">The worker uses the whole folder on {session.daemon_name} at <code>/project</code>. Choose host file tools for a narrower folder.</p>
  {#if !chosenWorker}
    <p class="notice warning">{projects.environmentError || 'This worker generation or access mode is unavailable. Check project settings and choose a current environment.'}</p>
  {:else if chosenWorker.reason}
    <p class="notice" class:warning={!chosenWorker.available}>{chosenWorker.reason}</p>
  {/if}
  {#if chosenWorker?.available && mode === 'keep'}
    <p class="notice warning">The selected tools do not match this executor. Choose worker access again.</p>
  {/if}
{:else if hasWorkerCommand(executor) && selection?.kind !== 'bound'}
  <p class="notice warning">Choose matching Podman worker access to attach this folder.</p>
{/if}
{#if settings?.environment.kind !== 'podman' && selection?.kind !== 'bound'}
  {#if projects.environmentError}
    <p class="notice warning">Worker choices unavailable. {projects.environmentError}</p>
  {:else}
    {#each projects.environments.filter(item => item.environment.kind === 'podman' && !item.available) as item (environmentKey(item.environment))}
      <p class="notice warning">{environmentLabel(item.environment, item.label)} · {item.reason || 'Unavailable. Ask the operator to check this worker.'}</p>
    {/each}
  {/if}
{/if}
{#if stale}
  <p class="notice warning">Project settings changed. Check the current defaults and review your access again.</p>
  <p class="field-hint">Current defaults · {environmentLabel(project.settings.environment)} · {project.settings.allow_changes ? 'Read & write' : 'Read only'} · project generation {project.generation}</p>
  <button type="button" onclick={() => {
    if (selection?.kind === 'project' || selection?.kind === 'explicit')
      onchange({ ...definition, execution: { ...selection, expected_generation: project.generation } });
  }}>Use current project generation</button>
{/if}
{#if project.availability !== 'available'}<p class="notice warning">{project.availability}</p>{/if}
