<script lang="ts">
  import type { PeerRecoveryDto } from '../lib/protocol.generated';

  let { evidence, busy, onobserve }: {
    evidence: PeerRecoveryDto;
    busy: boolean;
    onobserve: () => void;
  } = $props();
</script>

<section aria-label="Peer evidence">
  <h3>Execution on {evidence.peer}</h3>
  {#if evidence.dispute}
    <p class="notice warning">The peer returned conflicting evidence. Automatic checks have stopped. Review the saved operation with the host operator.</p>
  {:else if evidence.status === 'unbound'}
    <p class="notice warning">This start has no verified peer request. The hold stays open. Find independent evidence with the host operator before deciding what to do next.</p>
  {:else if !evidence.terminal}
    <p class="notice warning">The outcome is still unknown. Time and resource holds remain open.
      {#if evidence.status === 'waiting'}Automatic checks have stopped. Check the original request when the peer is available again.
      {:else}The daemon will check again. {/if}
    </p>
  {/if}
  {#if evidence.terminal}
    <p>The peer confirmed <strong>{evidence.terminal}</strong> after the original outcome was uncertain.</p>
    {#if evidence.missing_content}<p class="notice warning">The output could not be retrieved. It cannot supply a later task.</p>{/if}
  {/if}
  <details>
    <summary>Original operation</summary>
    <dl>
      <dt>Invocation</dt><dd><code>{evidence.invocation}</code></dd>
      <dt>Capability generation</dt><dd>{evidence.generation}</dd>
      {#if evidence.request}
        <dt>Request</dt><dd><code>{evidence.request}</code></dd>
        <dt>Digest</dt><dd><code>{evidence.request_digest}</code></dd>
        <dt>Original deadline in epoch milliseconds</dt><dd>{evidence.deadline_unix_ms}</dd>
        <dt>Automatic checks</dt><dd>{evidence.attempts}</dd>
      {/if}
      {#if evidence.execution}<dt>Execution</dt><dd><code>{evidence.execution}</code></dd>{/if}
      {#if evidence.dispute}<dt>Conflicting proof</dt><dd><code>{evidence.dispute}</code></dd>{/if}
    </dl>
  </details>
  {#if evidence.can_reconcile}
    <button disabled={busy} onclick={onobserve}>Check original peer request</button>
    <p class="field-hint">This reads the existing operation. It cannot start another execution or release an unproven hold.</p>
  {/if}
</section>

<style>
  dd { margin: 0 0 .45rem; overflow-wrap: anywhere; }
  dt { font-weight: 600; }
  details { margin: .5rem 0; }
</style>
