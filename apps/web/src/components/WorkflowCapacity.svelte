<script lang="ts">
  import type { WorkflowReadDto } from '../lib/protocol.generated';
  import ActiveLoad from './ActiveLoad.svelte';

  let { workflow }: { workflow: WorkflowReadDto } = $props();
  const capacity = $derived(workflow.capacity);
  const causes = [
    { key: 'missing_input', label: 'Missing required input' },
    { key: 'dependencies', label: 'Waiting on other tasks' },
    { key: 'busy', label: 'Busy resource' },
    { key: 'uncertain', label: 'Uncertain outcome' },
    { key: 'stopping', label: 'Stop requested' },
    { key: 'unmet', label: 'Unmet requirements' },
    { key: 'exhausted_lineages', label: 'Correction chains at their failure limit' },
  ] as const;
  const waits = $derived(causes.filter(({ key }) => capacity.waits[key] > 0));
  const source = $derived(workflow.tasks.find(task => task.id === capacity.model_admission_wait));
  const limits: Record<string, string> = {
    live_tasks: 'Live tasks and open proposals',
    executor_releases: 'Live tasks and pending executor releases',
    retained_tasks: 'Retained tasks',
    concurrency: 'Simultaneous starts',
    admissions: 'Task admissions',
    model_batches: 'Model batches',
    execution_time: 'Execution time',
    rejections: 'Consecutive refused proposals',
    corrective_failures: 'Failures in a correction chain',
  };
</script>

<details class="capacity">
  <summary>
    Capacity &amp; waits {#if capacity.exhausted.length}
      · <strong>{capacity.exhausted.length} {capacity.exhausted.length === 1 ? 'limit' : 'limits'} reached</strong>
    {:else if waits.length}· Waiting{/if}
  </summary>
  {#if capacity.exhausted.length}
    <div class="notice warning">
      <strong>Limits reached</strong>
      <ul>{#each capacity.exhausted as key (key)}<li>{limits[key] ?? key}</li>{/each}</ul>
    </div>
  {/if}
  {#if workflow.wait_question || waits.length}
    <h3>What still needs attention</h3>
    {#if workflow.wait_question}
      <p><strong>{capacity.model_admission_wait ? 'Model proposal' : 'Workflow hold'}</strong> · {workflow.wait_question}</p>
      {#if capacity.model_admission_wait}
        <p class="field-hint">Proposal from {source?.title ?? 'a task outside this page'} · <code>{capacity.model_admission_wait}</code></p>
      {/if}
    {/if}
    {#if waits.length}
      <dl class="facts">
        {#each waits as { key, label } (key)}
          <dt>{label}</dt><dd>{capacity.waits[key].toLocaleString()}</dd>
        {/each}
      </dl>
      <p class="field-hint">A task can have several reasons to wait. Resuming a pause leaves other blockers in place.</p>
    {/if}
  {/if}
  <h3>Across all task pages</h3>
  <dl class="facts">
    <dt>Live tasks</dt><dd>{capacity.live_tasks.toLocaleString()}</dd>
    <dt>Open proposals</dt><dd>{capacity.open_proposals.toLocaleString()}</dd>
    <dt>Pending executor releases</dt><dd>{capacity.pending_releases.toLocaleString()}</dd>
    <dt>Simultaneous starts</dt><dd>{capacity.active_starts.toLocaleString()} of {capacity.effective_concurrency.toLocaleString()}</dd>
    <dt>Retained tasks</dt><dd>{workflow.task_count.toLocaleString()} of {capacity.retained_limit.toLocaleString()}</dd>
    <dt>Expired task details</dt><dd>{workflow.expired_tasks.toLocaleString()}</dd>
  </dl>
  {#if workflow.expired_tasks}
    <p class="field-hint">Expired details leave the task pages and search. The daemon keeps task identities, prior spending and receipts that may include submitted text.</p>
  {/if}
  <p class="field-hint">Live tasks and open proposals share a limit of {capacity.live_limit.toLocaleString()}. Live tasks and pending releases must also fit that limit together.</p>
  <h3>Active work</h3>
  <ActiveLoad active={capacity.active} />
  <p class="field-hint">These charges cover this workflow. The daemon counts pending releases separately and shares capacity across workflows.</p>
  <h3>Stored tasks and reservations</h3>
  <dl class="facts">
    <dt>Task records</dt><dd>{capacity.task_bytes.toLocaleString()} bytes</dd>
    <dt>Protected for execution records</dt><dd>{capacity.runtime_reserved_bytes.toLocaleString()} bytes</dd>
    <dt>Promised output</dt><dd>{capacity.promised_output_bytes.toLocaleString()} bytes</dd>
    <dt>Reserved control receipts</dt><dd>{capacity.reserved_receipts.toLocaleString()}</dd>
  </dl>
  <p class="field-hint">Promised output includes the full allowance for unfinished tasks, even if they have already written some results. Renewing the allowance adds no storage space.</p>
</details>
