<script lang="ts">
  import type { WorkflowLoadDto } from '../lib/protocol.generated';

  let { active, limits, exhausted = [] }: {
    active: WorkflowLoadDto;
    limits?: WorkflowLoadDto;
    exhausted?: string[];
  } = $props();

  const measures = [
    { key: 'rows', label: 'Active rows' },
    { key: 'edges', label: 'Dependency and correction links' },
    { key: 'checks', label: 'Checks' },
    { key: 'reservations', label: 'Execution reservations' },
    { key: 'bytes', label: 'Active bytes' },
  ] as const;
</script>

<dl class="facts">
  {#each measures as { key, label } (key)}
    <dt>{label}</dt>
    <dd>
      {active[key].toLocaleString()}{limits ? ` of ${limits[key].toLocaleString()}` : ''}
      {#if exhausted.includes(key)}<strong>Limit reached</strong>{/if}
    </dd>
  {/each}
</dl>
