<script lang="ts">
  import { onDestroy } from 'svelte';
  import type { ConnectionProfile } from '../lib/connections';

  let { profile, onconnect, oncancel }: {
    profile?: ConnectionProfile;
    onconnect: (details: { endpoint: string; token: string }) => Promise<void>;
    oncancel: () => void;
  } = $props();
  let endpoint = $derived(profile?.endpoint ?? '');
  let token = $state('');
  let picker: HTMLInputElement;
  let selected = $state<File>();
  let busy = $state(false);
  let error = $state('');
  let live = true;
  onDestroy(() => live = false);

  function chooseFile() {
    const file = picker.files?.[0];
    picker.value = '';
    if (!file) return;
    selected = file;
    token = '';
    error = '';
  }

  async function fileCredential(file: File) {
    if (file.size > 4097) throw new Error('Choose a token file no larger than 4,097 bytes.');
    let value: string;
    try {
      value = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(await file.arrayBuffer());
    } catch {
      throw new Error('Could not read the selected token file as UTF-8.');
    }
    // Match the CLI's single optional line ending. Never echo file contents in diagnostics.
    const credential = value.replace(/\r?\n$/, '');
    if (!/^[!-~]{1,4096}$/.test(credential)) throw new Error('Choose a file containing one bearer token of 1–4,096 printable characters without spaces.');
    return credential;
  }

  async function connect(event: SubmitEvent) {
    event.preventDefault();
    if (busy) return;
    busy = true;
    error = '';
    const file = selected, pasted = token, destination = endpoint.trim();
    selected = undefined;
    token = '';
    try {
      const credential = file ? await fileCredential(file) : pasted;
      if (live) await onconnect({ endpoint: destination, token: credential });
    } catch (failure) {
      error = failure instanceof Error ? failure.message : 'The daemon connection failed.';
    } finally {
      busy = false;
    }
  }
</script>

<section class="panel connect-panel" aria-labelledby="connection-heading">
  <div class="section-heading">
    <div><p class="eyebrow">Your connection</p><h2 id="connection-heading">{profile ? `Reconnect to ${profile.cachedName}` : 'Connect a daemon'}</h2></div>
    <button class="icon-button" onclick={oncancel} aria-label="Close connection form">×</button>
  </div>
  <p class="muted">Your daemon owns the work. Connect here to submit tasks and return to their results from any device.</p>
  <form onsubmit={connect}>
    <label>Daemon URL<input bind:value={endpoint} readonly={!!profile || busy} placeholder="https://milkdrift.example.net" required type="url" autocomplete="url" /></label>
    <label>Bearer credential<input bind:value={token} type="password" disabled={!!selected || busy} required={!selected} autocomplete="off" spellcheck="false" /></label>
    <input type="file" hidden autocomplete="off" aria-label="Local token file" bind:this={picker} onchange={chooseFile} />
    {#if selected}
      <p class="field-hint" role="status">Token file selected. Check the daemon URL before connecting.</p>
      <button type="button" class="text-action" onclick={() => selected = undefined}>Remove token file</button>
    {:else}
      <button type="button" class="text-action" disabled={busy} onclick={() => picker.click()}>Use a local token file</button>
    {/if}
    <p class="field-hint">Credentials stay in this tab’s memory and clear on disconnect. The daemon supplies its name. This browser remembers its address and checks that you reconnect to the same daemon.</p>
    {#if error}<p class="notice error" role="alert">{error}</p>{/if}
    <div class="form-actions"><button class="primary" disabled={busy}>{busy ? 'Connecting…' : 'Connect'}</button><button type="button" class="quiet" onclick={oncancel}>Cancel</button></div>
  </form>
</section>
