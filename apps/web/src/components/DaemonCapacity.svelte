<script lang="ts">
  import type { HostCapacityDto } from '../lib/protocol.generated';
  import ActiveLoad from './ActiveLoad.svelte';

  let { capacity, onrefresh }: {
    capacity: HostCapacityDto;
    onrefresh: () => Promise<boolean>;
  } = $props();
  const storage = [
    { key: 'history_bytes', label: 'History bytes' },
    { key: 'receipt_bytes', label: 'Receipt bytes' },
    { key: 'receipt_entries', label: 'Receipt entries' },
  ] as const;
  let refreshing = $state(false);
  let refreshed = $state(false);

  async function refresh() {
    if (refreshing) return;
    refreshing = true;
    refreshed = false;
    try { refreshed = await onrefresh(); }
    finally { refreshing = false; }
  }
</script>

<details class="capacity">
  <summary>Daemon capacity {#if capacity.exhausted.length}· <strong>Limits reached</strong>{/if}</summary>
  <p class="field-hint">This snapshot covers all workflows at the last session refresh. Usage can change as other work starts or finishes.</p>
  <button type="button" disabled={refreshing} onclick={refresh}>{refreshing ? 'Refreshing…' : 'Refresh capacity'}</button>
  {#if refreshed}<small role="status">Capacity refreshed.</small>{/if}
  <h2>Active work</h2>
  <p class="field-hint">A task can still hold a reservation and active bytes until its executor confirms cleanup.</p>
  <ActiveLoad active={capacity.active} limits={capacity.active_limits} exhausted={capacity.exhausted} />
  <h2>History and receipts</h2>
  <p class="field-hint">Each total includes space protected for accepted work. Receipts can retain the original request text.</p>
  <dl class="facts">
    {#each storage as { key, label } (key)}
      {@const usage = capacity[key]}
      <dt>{label}</dt>
      <dd>
        {usage.charged.toLocaleString()} of {usage.limit.toLocaleString()}
        {#if capacity.exhausted.includes(key)}<strong>Limit reached</strong>{/if}
        <small>{usage.protected.toLocaleString()} protected</small>
      </dd>
    {/each}
  </dl>
</details>
