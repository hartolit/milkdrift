<script lang="ts">
  import type { TaskDefinitionDto, TaskSessionDto } from '../lib/protocol.generated';
  import { authoring } from '../lib/canvas';
  import { accessLabel, environmentLabel, toolLabel } from '../lib/projects';
  let { definition, session, preview = false }: { definition: TaskDefinitionDto; session: TaskSessionDto; preview?: boolean } = $props();
  const binding = $derived(definition.execution?.kind === 'bound' ? definition.execution.binding : null);
</script>

{#if definition.execution?.kind === 'restricted'}
  <p class="field-hint">Project execution details are restricted for this connection.</p>
{:else if definition.execution?.kind === 'project'}
  <p class="notice warning">Project defaults · generation {definition.execution.expected_generation}. Preview this method in a workflow to check its folder and permissions.</p>
{:else if definition.execution?.kind === 'explicit'}
  {@const selection = definition.execution}
  <p class="notice warning">Project generation {selection.expected_generation} · {accessLabel(selection.access)} · {environmentLabel(selection.settings.environment)}
    {#if selection.settings.environment.kind === 'podman'} · <code>/project</code>{/if}</p>
  {#each selection.tools as tool, i (i)}
    <p class="notice warning">Tool · {toolLabel(tool)}</p>
  {/each}
{:else if binding}
  {@const environment = binding.settings.environment}
  <details class="execution-details" open={preview}>
    <summary>{preview ? 'Effective access' : 'Accepted project access'} · {accessLabel(binding.access)}{environment.kind === 'podman' ? ' · Podman worker' : ''}</summary>
    <dl class="facts">
      <dt>Project</dt><dd>{binding.folder.requested} · project generation {binding.generation}</dd>
      {#if binding.folder.physical !== binding.folder.requested}<dt>Physical folder</dt><dd>{binding.folder.physical}</dd>{/if}
      <dt>Environment</dt><dd>{environmentLabel(environment)} on {session.daemon_name}</dd>
      {#if environment.kind === 'podman'}
        <dt>Worker folder</dt><dd><code>/project</code> · {accessLabel(binding.access)}</dd>
        <dt>Worker role</dt><dd>{binding.tools.some(tool => tool.kind === 'process') ? 'Available to the model on request' : 'Task executor'}</dd>
        {#if preview && !binding.tools.length && definition.inputs.command?.kind === 'inline' && definition.inputs.command.value.kind === 'text'}
          <dt>Command</dt><dd><code>{definition.inputs.command.value.text}</code></dd>
        {/if}
      {/if}
      <dt>Tools</dt><dd>{binding.tools.map(toolLabel).join(', ') || 'None'}</dd>
      <dt>Claims</dt><dd>{#each binding.paths as path, i (path.path)}
        <div>{path.write ? 'Write' : 'Read'} · {path.path}{binding.scopes[i] && binding.scopes[i].physical !== path.path ? ` → ${binding.scopes[i].physical}` : ''}</div>
      {:else}None{/each}</dd>
    </dl>
    {#if binding.access === 'write'}<p class="notice warning">This task can change real files. Claims coordinate Milkdrift tasks and leave your editor free to make changes.</p>{/if}
    {#if preview}
      {@const model = authoring(session, definition.capability)}
      <p class="field-hint">Executor · {model?.label ?? definition.capability.id} · {definition.capability.id} · {definition.capability.operation} · generation {definition.authoring_generation ?? model?.generation}</p>
      {#if environment.kind === 'podman'}
        <p class="field-hint">The daemon must verify the whole folder mount and the worker’s user and group mappings before the command can run.</p>
      {/if}
    {/if}
  </details>
{/if}
