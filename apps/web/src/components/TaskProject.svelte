<script lang="ts">
  import { projectAccess, environmentLabel } from '../lib/projects';
  import type { ProjectDto, TaskDefinitionDto, TaskSessionDto } from '../lib/protocol.generated';
  import ExecutionDetails from './ExecutionDetails.svelte';
  let { definition, project, session, onchange }: {
    definition: TaskDefinitionDto; project: ProjectDto; session: TaskSessionDto;
    onchange: (definition: TaskDefinitionDto) => void;
  } = $props();

  const selection = $derived(definition.execution);
  const stale = $derived((selection?.kind === 'project' || selection?.kind === 'explicit') && selection.expected_generation !== project.generation);
  const mode = $derived.by(() => {
    if (selection?.kind === 'project') return 'project';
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
  if (value === 'project' || value === 'none' || value === 'read' || value === 'write') {
    const paths = relative && (value === 'read' || value === 'write') ? [{ path: prefix + relative, write: value === 'write' }] : [];
    onchange({ ...definition, paths, tools: [], execution: projectAccess(project.generation, value) });
  }
}}>
  {#if mode === 'keep'}<option value="keep">{selection?.kind === 'bound' ? 'Keep accepted access' : 'Keep current selection'}</option>{/if}
  <option value="project">Project defaults · {project.settings.allow_changes ? 'Read & write' : 'Read only'}</option>
  <option value="none">No project tools or files</option>
  <option value="read">Read files only</option>
  {#if project.settings.allow_changes || mode === 'write'}<option value="write">Read & write files only</option>{/if}
</select></label>
{#if mode === 'read' || mode === 'write'}
  <label>Project subfolder<input value={relative} placeholder="Whole project" maxlength="256" oninput={(event) => {
    const path = event.currentTarget.value;
    onchange({ ...definition, paths: path ? [{ path: prefix + path, write: mode === 'write' }] : [] });
  }} /></label>
{/if}
{#if selection?.kind === 'bound'}
  <ExecutionDetails {definition} {session} />
{:else if selection?.kind === 'project' || stale}
  <p class="field-hint">{project.name} · generation {project.generation} · {environmentLabel(project.settings.environment)} · {project.folder}</p>
{:else if selection?.kind === 'explicit'}
  <p class="field-hint">{project.name} · generation {selection.expected_generation} · {environmentLabel(selection.settings.environment)} · {selection.access === 'none' ? 'No file access' : project.folder}</p>
{/if}
{#if stale}
  <p class="notice warning">Project settings changed. Check the current defaults and review your access again.</p>
  <button type="button" onclick={() => {
    if (selection?.kind === 'project' || selection?.kind === 'explicit')
      onchange({ ...definition, execution: { ...selection, expected_generation: project.generation } });
  }}>Use current project generation</button>
{/if}
{#if project.availability !== 'available'}<p class="notice warning">{project.availability}</p>{/if}
