<script lang="ts">
  import { onDestroy } from 'svelte';
  import type { TaskSessionDto } from '../lib/protocol.generated';
  import { hasWorkerCommand } from '../lib/task-input';
  import type { DaemonClient } from '../lib/transport';

  let { session, client, onrefresh, onerror, onback }: {
    session: TaskSessionDto;
    client: DaemonClient;
    onrefresh: () => Promise<boolean>;
    onerror: (failure: unknown) => void;
    onback: () => void;
  } = $props();
  let refreshing = $state(false);
  let message = $state('');
  let disposed = false;
  onDestroy(() => { disposed = true; });
  const choices = $derived(session.capabilities.map((capability) => ({
    capability,
    contract: session.authoring.find((item) => item.capability.id === capability.id && item.capability.operation === capability.operation),
  })));
  const models = $derived(choices.filter((item) => item.capability.operation === 'model.generate'));
  const agents = $derived(choices.filter((item) => item.capability.operation !== 'model.generate'));

  async function refresh() {
    if (refreshing) return;
    refreshing = true;
    message = '';
    try {
      const updated = await onrefresh();
      if (updated && !disposed) message = 'Available choices refreshed from this daemon.';
    } catch (failure) {
      if (!disposed) onerror(failure);
    } finally {
      if (!disposed) refreshing = false;
    }
  }
</script>

<section class="panel models-agents" aria-labelledby="models-agents-heading">
  <div class="section-heading">
    <div><p class="eyebrow">{session.daemon_name}</p><h1 id="models-agents-heading">Models &amp; agents</h1></div>
    <button class="quiet" onclick={onback}>Back to canvas</button>
  </div>
  {#if choices.length}
    <p>These are the <strong>Model or agent</strong> choices for your tasks on {session.daemon_name}.</p>
  {:else}
    <p class="notice warning">This account has no available models or agents on {session.daemon_name}. Ask the daemon operator to configure a connection and grant this account access.</p>
  {/if}
  <details class="connection-setup" open={!choices.length}>
    <summary>Daemon setup instructions</summary>
    <p>On the computer running {session.daemon_name}, register the endpoint or process in the daemon configuration, grant this account access, then restart with that configuration.</p>
    <p><a href="https://github.com/hartolit/milkdrift/blob/main/docs/guides/local-model-endpoint.md" target="_blank" rel="noreferrer">Model setup guide ↗</a> · <a href="https://github.com/hartolit/milkdrift/blob/main/docs/guides/local-process.md" target="_blank" rel="noreferrer">Process setup guide ↗</a></p>
  </details>
  <button onclick={refresh} disabled={refreshing}>{refreshing ? 'Refreshing…' : 'Refresh choices'}</button>
  {#if message}<p role="status">{message}</p>{/if}

  {#each [{ title: 'Models', items: models }, { title: 'Agents & tools', items: agents }] as group (group.title)}
    {#if group.items.length}
    <section class="choice-group" aria-label={group.title}>
      <h2>{group.title}</h2>
        <ul class="connection-choices">
          {#each group.items as item (`${item.capability.id}:${item.capability.operation}`)}
            <li>
              <div class="section-heading"><h3>{item.contract?.label ?? item.capability.id}</h3><span class="choice-state">Available to select</span></div>
              {#if item.contract}
                <p class="muted">{item.contract.inputs.filter((input) => input.required).length ? `${item.contract.inputs.filter((input) => input.required).length} required input${item.contract.inputs.filter((input) => input.required).length === 1 ? '' : 's'}` : 'No required file or text input'}{item.contract.allows_additional_inputs ? ' · Accepts connected context' : ''}</p>
                {#if item.contract.category === 'model'}
                  <p class="muted">{item.contract.supports_actions ? 'Can propose follow-up tasks' : 'Manual follow-up only'} · {item.contract.supports_tools ? item.contract.supports_file_tools ? 'Process and file tools supported' : 'Process tools supported' : 'No tools'}</p>
                {:else if hasWorkerCommand(item.contract)}
                  <p class="muted">Podman worker · generation {item.contract.generation}. Standalone work uses <code>/workspace</code>. To use a registered folder at <code>/project</code>, choose an available worker under Task access.</p>
                {/if}
              {:else}
                <p class="notice warning">Connection details are unavailable. Refresh before adding new work.</p>
              {/if}
              <details><summary>Connection details</summary><dl class="facts"><dt>Identity</dt><dd>{item.capability.id}</dd><dt>Operation</dt><dd>{item.capability.operation}</dd>{#if item.contract}<dt>Configuration generation</dt><dd>{item.contract.generation}</dd>{/if}</dl></details>
            </li>
          {/each}
        </ul>
    </section>
    {/if}
  {/each}
  <p class="muted">These are the daemon’s current permitted choices. Availability does not verify a remote model server or start a paid request.</p>
  <details><summary>Daemon connection</summary><p>{client.endpoint}</p></details>
</section>

<style>
  .models-agents { max-width: 66rem; margin-inline: auto; }
  .choice-group { margin-block: 1.7rem; }
  .connection-choices { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 21rem), 1fr)); gap: .8rem; list-style: none; padding: 0; }
  .connection-choices li, .connection-setup { padding: 1rem; border: 1px solid var(--border, #303044); border-radius: .75rem; background: var(--panel, #11121e); min-width: 0; overflow-wrap: anywhere; }
  .connection-setup { margin-block: 1rem; }
  .connection-choices h3 { margin: 0; }
  .choice-state { font-size: .78rem; color: var(--muted, #b5b5c6); }
  .connection-choices .section-heading { flex-wrap: wrap; gap: .5rem; }
</style>
