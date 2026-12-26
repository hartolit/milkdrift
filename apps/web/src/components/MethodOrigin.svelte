<script lang="ts">
  import type { MethodOriginDto, TaskDefinitionDto, TaskSessionDto, WorkflowReadDto } from '../lib/protocol.generated';
  import ExecutionDetails from './ExecutionDetails.svelte';

  let { origin, workflow, definition, session, onselect }: {
    definition: TaskDefinitionDto; session: TaskSessionDto;
    origin: MethodOriginDto; workflow: WorkflowReadDto; onselect: (id: string) => void;
  } = $props();
</script>

{#snippet member(id: string, label: string)}
  {@const task = workflow.tasks.find(item => item.id === id)}
  {#if task}
    <button class="text-action" onclick={() => onselect(id)}>{label} · {task.title} · {task.state}</button>
  {:else}
    <span>{label} · Outside this page or retained history · {id}</span>
  {/if}
{/snippet}

<section aria-label="Method origin">
  <p class="field-hint">From {origin.sources.map(source => `${source.name} · generation ${source.generation}`).join(' / ')}</p>
  <p>{origin.purpose}</p>
  {#if origin.local_changes}<p class="notice">Edited locally. The saved method is unchanged by this edit.</p>{/if}
  <ExecutionDetails {definition} {session} />
  {#each Object.entries(origin.exports) as [name, result] (name)}
    <div>{@render member(result.task, name)} · <code>{result.output}</code></div>
  {/each}
  <details>
    <summary>Method tasks · {origin.alias}</summary>
    {#each Object.entries(origin.aliases) as [alias, id] (alias)}
      <div>{@render member(id, alias)}</div>
    {/each}
    <p class="field-hint">Use · {origin.use_id}</p>
  </details>
</section>
