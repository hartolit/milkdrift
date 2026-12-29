<script lang="ts">
  import type { TaskReadDto, WorkflowReadDto } from '../lib/protocol.generated';
  import { stateLabel } from '../lib/presentation';

  let { task, workflow, label, onselect }: {
    task: TaskReadDto; workflow: WorkflowReadDto;
    label: (id: string) => string; onselect: (id: string) => void;
  } = $props();

  const proposal = $derived(workflow.admissions.find(item => item.task_id === task.id));
</script>

{#snippet link(id: string, action: string)}
  {@const member = workflow.tasks.find(item => item.id === id)}
  {#if member}
    <button class="connection-row" onclick={() => onselect(id)}>{action} · {label(id)} <small>{stateLabel(member)}</small></button>
  {:else}
    <p class="field-hint">{action} · Outside this page or retained history · {id}</p>
  {/if}
{/snippet}

{#if task.origin}
  {@render link(task.origin.task_id, 'View proposing task')}
{/if}
{#if proposal && !proposal.review_required && (proposal.status === 'accepted' || proposal.status === 'repaired')}
  {@const created = Object.values(proposal.aliases)}
  <section aria-label="Model follow-ups">
    {#if proposal.status === 'repaired'}
      <h3>Proposal sent for automatic repair</h3>
      {#if proposal.reason}<p>{proposal.reason}</p>{/if}
    {:else}
      <h3>Proposal accepted</h3>
    {/if}
    {#if created.length}
      <p class="field-hint">{created.length} {created.length === 1 ? 'task added' : 'tasks added'} to this workflow.</p>
      {#each created as id (id)}
        {@render link(id, 'View follow-up')}
      {/each}
    {:else}
      <p class="field-hint">No new tasks were added.</p>
    {/if}
  </section>
{/if}
