<script lang="ts">
  import type { TaskDefinitionDto, TaskSessionDto } from '../lib/protocol.generated';
  import { authoring } from '../lib/canvas';
  import { accessLabel, environmentLabel, toolLabel } from '../lib/projects';
  let { definition, session, preview = false }: { definition: TaskDefinitionDto; session: TaskSessionDto; preview?: boolean } = $props();
  const binding = $derived(definition.execution?.kind === 'bound' ? definition.execution.binding : null);
  const folders = $derived(binding?.paths.map((path, i) => {
    const physical = binding.scopes[i]?.physical;
    return `${path.write ? 'Write' : 'Read'} · ${path.path}${physical && physical !== path.path ? ` → ${physical}` : ''}`;
  }) ?? []);
</script>

{#if definition.execution?.kind === 'restricted'}
  <p class="field-hint">Project execution details are restricted for this connection.</p>
{:else if definition.execution?.kind === 'project'}
  <p class="notice warning">Project defaults · generation {definition.execution.expected_generation}. Preview this method in a workflow to check its folder and permissions.</p>
{:else if definition.execution?.kind === 'explicit'}
  {@const selection = definition.execution}
  <p class="notice warning">Project generation {selection.expected_generation} · {selection.access === 'none' ? 'No project folder access' : accessLabel(selection.access)} · {environmentLabel(selection.settings.environment)}
    {#if selection.settings.environment.kind === 'podman'} · <code>/project</code>{/if}</p>
  {#each selection.tools as tool, i (i)}
    <p class="notice warning">Tool · {toolLabel(tool)}</p>
  {/each}
{:else if binding}
  {@const environment = binding.settings.environment}
  {@const access = binding.access === 'none' ? 'No project folder access' : accessLabel(binding.access)}
  {@const worker = environment.kind === 'podman'}
  {@const processTool = binding.tools.some(tool => tool.kind === 'process')}
  {@const workerRole = processTool ? 'Available to the model on request' : 'Task executor'}
  {#if preview}
    <p class="access-summary">Effective access · {access}{worker ? ' · Podman worker' : ''}</p>
    {#if binding.access === 'none'}
      <p class="field-hint">The task can use its inputs without opening the project folder.</p>
    {:else}
      {#each folders as folder (folder)}
        <p class="field-hint">{folder}</p>
      {/each}
      {#if binding.access === 'write'}
        <p class="notice warning">This task can change real files in the selected folder.</p>
      {/if}
    {/if}
    {#if worker}
      <p class="field-hint">{workerRole}</p>
      <p class="field-hint">The worker uses the whole project folder at <code>/project</code>.</p>
      {#if !binding.tools.length && definition.inputs.command?.kind === 'inline' && definition.inputs.command.value.kind === 'text'}
        <p class="field-hint">Command · <code>{definition.inputs.command.value.text}</code></p>
      {/if}
    {:else if environment.kind === 'process'}
      <p class="field-hint">Trusted host process · {environment.capability}</p>
    {/if}
    {#if binding.tools.length}
      <p class="field-hint">{binding.tools.map(tool => tool.kind === 'process' ? authoring(session, tool.capability)?.label ?? tool.capability.id : toolLabel(tool)).join(', ')}</p>
    {/if}
  {/if}
  <details class="execution-details">
    <summary>{preview ? 'Technical details' : `Accepted project access · ${access}${worker ? ' · Podman worker' : ''}`}</summary>
    <dl class="facts">
      <dt>Project</dt><dd>{binding.folder.requested} · project generation {binding.generation}</dd>
      {#if binding.folder.physical !== binding.folder.requested}<dt>Physical folder</dt><dd>{binding.folder.physical}</dd>{/if}
      <dt>Environment</dt><dd>{environmentLabel(environment)} on {session.daemon_name}</dd>
      {#if worker && !preview}
        <dt>Worker folder</dt><dd><code>/project</code> · {accessLabel(binding.access)}</dd>
        <dt>Worker role</dt><dd>{workerRole}</dd>
      {/if}
      {#if !preview || processTool}
        <dt>Tools</dt><dd>{binding.tools.map(toolLabel).join(', ') || 'None'}</dd>
      {/if}
      {#if !preview && folders.length}
        <dt>Folders</dt><dd>{#each folders as folder (folder)}<div>{folder}</div>{/each}</dd>
      {/if}
    </dl>
    {#if binding.access === 'write'}
      <p class="field-hint">Milkdrift coordinates these writes with other tasks. It does not lock files in your editor.</p>
    {/if}
    {#if preview}
      <p class="field-hint">Executor · {definition.capability.id} · {definition.capability.operation} · generation {definition.authoring_generation ?? authoring(session, definition.capability)?.generation}</p>
      {#if worker}
        <p class="field-hint">The daemon must verify the whole folder mount and the worker’s user and group mappings before the command can run.</p>
      {/if}
    {/if}
  </details>
{/if}

<style>
  .access-summary { font-size: .82rem; font-weight: 600; margin-bottom: 4px; }
</style>
