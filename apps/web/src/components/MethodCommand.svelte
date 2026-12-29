<script lang="ts">
  import { onDestroy } from 'svelte';
  import { copy } from '../lib/canvas';
  import type { MethodCommandDto, MethodCommandRequest, MethodReceiptDto } from '../lib/protocol.generated';
  import { DaemonError, type DaemonClient } from '../lib/transport';

  let { client, pending = $bindable(), workflowId = null, onaccepted, onrefused, onqueueconflict, onerror }: {
    client: DaemonClient; pending: MethodCommandRequest | null;
    workflowId?: string | null;
    onaccepted: (receipt: MethodReceiptDto, command: MethodCommandDto) => void;
    onrefused: () => void; onqueueconflict?: (message: string) => void; onerror: (failure: unknown) => void;
  } = $props();

  let busy = $state(false);
  let error = $state('');
  const lifetime = new AbortController();
  onDestroy(() => lifetime.abort());

  export function submit(command: MethodCommandDto) {
    if (busy || pending) return;
    pending = { request_id: command.kind === 'activate' ? command.use_id : crypto.randomUUID(), command: copy(command) };
    void send('submit');
  }

  async function send(mode: 'submit' | 'lookup' | 'replay') {
    const request = pending;
    if (!request || busy) return;
    const { command, request_id } = request;
    busy = true;
    error = '';
    try {
      const lookup = mode === 'lookup';
      const reply = await client.request<MethodReceiptDto>(
        lookup ? `/v1/method-receipts/${encodeURIComponent(request_id)}` : '/v1/method-commands',
        lookup ? undefined : request, lifetime.signal,
      );
      if (lifetime.signal.aborted || pending !== request) return;
      const id = 'use_id' in command ? command.use_id : command.method_id;
      if (reply.request_id !== request_id || !reply.id || (id && id !== reply.id)
        || workflowId !== reply.workflow_id || (command.kind === 'queue' && command.selection.workflow_id !== reply.workflow_id)
        || (command.kind === 'save' && command.expected_generation + 1 !== reply.generation)
        || (command.kind === 'withdraw' && command.expected_version !== reply.generation)
        || (command.kind === 'queue' && command.expected_version + 1 !== reply.generation)) {
        throw new Error('The reply did not confirm this method request. Recover the original receipt.');
      }
      pending = null;
      onaccepted(reply, command);
    } catch (failure) {
      if (lifetime.signal.aborted || pending !== request) return;
      error = failure instanceof Error ? failure.message : 'The daemon did not confirm the request.';
      if (failure instanceof DaemonError) {
        if (mode === 'submit' && failure.code !== 'uncertain' && failure.status < 500) pending = null;
        if (failure.status === 401 || failure.code === 'daemon_identity_mismatch') onerror(failure);
        else if (failure.status === 409 && !pending && command.kind === 'queue' && onqueueconflict) {
          error = '';
          onqueueconflict(failure.message);
        } else if (failure.status === 403 || failure.status === 409) onrefused();
      }
    } finally { busy = false; }
  }
</script>

{#if error}<p class="notice error" role="alert">{error}</p>{/if}
{#if busy}
  <p role="status">Waiting for the daemon’s reply…</p>
{:else if pending}
  <p class="notice warning">Reply unconfirmed. Keep request <code>{pending.request_id}</code> for recovery.</p>
  <div class="form-actions">
    <button onclick={() => send('lookup')}>Find method receipt</button>
    <button onclick={() => send('replay')}>Replay exact method request</button>
  </div>
{/if}
