<script lang="ts">
  import type { TaskReadDto, WorkflowReadDto } from '../lib/protocol.generated';
  import { stateLabel } from '../lib/presentation';

  let { task, workflow, label, onselect }: {
    task: TaskReadDto; workflow: WorkflowReadDto;
    label: (id: string) => string; onselect: (id: string) => void;
  } = $props();

  const proposal = $derived(workflow.admissions.find(item => item.task_id === task.id));
</script>

{#snippet link(id: string, origin: boolean)}
  {@const member = workflow.tasks.find(item => item.id === id)}
  {#if member}
    <button class="connection-row" onclick={() => onselect(id)}>{origin ? 'View proposing task' : 'View follow-up'} · {label(id)} <small>{stateLabel(member)}</small></button>
  {:else}
    <details>
      <summary>{origin ? 'Proposing task' : 'Follow-up'} unavailable on this page</summary>
      <p class="field-hint">Outside this page or retained history · {id}</p>
    </details>
  {/if}
{/snippet}

{#if task.origin}
  {@render link(task.origin.task_id, true)}
{/if}
{#if proposal && !proposal.review_required && proposal.status === 'pending'}
  <p class="field-hint" role="status">Proposal pending. The daemon has not accepted these changes yet.</p>
{:else if proposal?.status === 'dismissed'}
  <p class="field-hint">Proposal dismissed. The model’s response remains in the task history.</p>
{:else if proposal && !proposal.review_required && (proposal.status === 'accepted' || proposal.status === 'repaired')}
  {@const created = Object.values(proposal.aliases)}
  <section aria-label="Model follow-ups">
    {#if proposal.status === 'repaired'}
      <h3>Proposal sent for automatic repair</h3>
      <p class="field-hint">A separate task was added to fix the format of the proposal. Check its result before relying on the proposed work.</p>
      {#if proposal.reason}<details><summary>Why the proposal needed repair</summary><p>{proposal.reason}</p></details>{/if}
    {:else}
      <h3>Proposal accepted</h3>
    {/if}
    {#if created.length}
      <p class="field-hint">{created.length} {created.length === 1 ? 'task added' : 'tasks added'} to this workflow.</p>
      {#each created as id (id)}
        {@render link(id, false)}
      {/each}
    {:else if workflow.checked_goal_needs_restart}
      <p class="field-hint">The planner asked a question. No tasks were added.</p>
    {:else}
      <p class="field-hint">No new tasks were added. Review the workflow for changes to existing work.</p>
    {/if}
  </section>
{/if}
