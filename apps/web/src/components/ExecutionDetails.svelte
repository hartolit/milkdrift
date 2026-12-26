<script lang="ts">
  import type { TaskDefinitionDto, TaskSessionDto } from '../lib/protocol.generated';
  import { authoring } from '../lib/canvas';
  import { environmentLabel } from '../lib/projects';
  let { definition, session, preview = false }: { definition: TaskDefinitionDto; session: TaskSessionDto; preview?: boolean } = $props();
  const binding = $derived(definition.execution?.kind === 'bound' ? definition.execution.binding : null);
</script>

{#if definition.execution?.kind === 'restricted'}
  <p class="field-hint">Project execution details are restricted for this connection.</p>
{:else if binding}
  <details class="execution-details" open={preview}>
    <summary>{preview ? 'Effective access' : 'Accepted project access'} · {binding.access === 'write' ? 'Read & write' : binding.access === 'read' ? 'Read only' : 'No files'}</summary>
    <dl class="facts">
      {#if !preview || !binding.paths.some(path => path.path === binding.folder.requested)}
        <dt>Project</dt><dd>{binding.folder.requested}{preview ? '' : ` · generation ${binding.generation}`}</dd>
      {/if}
      {#if binding.folder.physical !== binding.folder.requested}<dt>Physical folder</dt><dd>{binding.folder.physical}</dd>{/if}
      <dt>Environment</dt><dd>{environmentLabel(binding.settings.environment)} on {session.daemon_name}</dd>
      <dt>Tools</dt><dd>{binding.tools.map(tool => tool.kind === 'process' ? tool.capability.id : tool.kind === 'read_file' ? 'Read files' : 'Write files').join(', ') || 'None'}</dd>
      <dt>Claims</dt><dd>{#each binding.paths as path, i (path.path)}
        <div>{path.write ? 'Write' : 'Read'} · {path.path}{binding.scopes[i] && binding.scopes[i].physical !== path.path ? ` → ${binding.scopes[i].physical}` : ''}</div>
      {:else}None{/each}</dd>
    </dl>
    {#if binding.access === 'write'}<p class="notice warning">This task can change real files. Claims coordinate Milkdrift tasks and leave your editor free to make changes.</p>{/if}
    {#if preview}
      {@const model = authoring(session, definition.capability)}
      <p class="field-hint">Executor · {model?.label ?? definition.capability.id} · {definition.capability.id} · {definition.capability.operation} · generation {definition.authoring_generation ?? model?.generation}</p>
    {/if}
  </details>
{/if}
