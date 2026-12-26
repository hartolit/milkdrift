<script module lang="ts">
  import type { IncreaseStorageRequest, StorageAmountsDto, StorageIncreaseReceipt } from '../lib/protocol.generated';

  const amounts = [
    { key: 'history_bytes', label: 'History bytes', input: 'Additional history bytes' },
    { key: 'receipt_bytes', label: 'Receipt bytes', input: 'Additional receipt bytes' },
    { key: 'receipt_entries', label: 'Receipt entries', input: 'Additional receipt slots' },
  ] as const;

  // Keep the reviewed destination and amounts on this connection, even if a
  // later snapshot already includes the increase whose reply went missing.
  type Review = { step: 'review' | 'pending'; actor: string; previous: StorageAmountsDto; request: IncreaseStorageRequest };
  export type StorageAction =
    | { step: 'edit'; extra: Record<keyof StorageAmountsDto, string>; reason: string }
    | Review
    | { step: 'accepted'; receipt: StorageIncreaseReceipt }
    | null;

  function confirms(review: Review, receipt: StorageIncreaseReceipt) {
    const { request, previous, actor } = review;
    return receipt.daemon_id === request.daemon_id && receipt.actor === actor
      && receipt.request_id === request.request_id && receipt.reason === request.reason
      && receipt.generation === request.expected_generation + 1
      && amounts.every(({ key }) => receipt.previous[key] === previous[key]
        && receipt.delta[key] === request.delta[key]
        && receipt.limits[key] === previous[key] + request.delta[key]);
  }
</script>

<script lang="ts">
  import { onDestroy, tick } from 'svelte';
  import type { HostCapacityDto, TaskSessionDto } from '../lib/protocol.generated';
  import { DaemonClient, DaemonError } from '../lib/transport';
  import { byteLength } from '../lib/canvas';
  import ActiveLoad from './ActiveLoad.svelte';

  let { capacity, session, client, storage = $bindable(), onrefresh, onerror }: {
    capacity: HostCapacityDto;
    session: TaskSessionDto;
    client: DaemonClient;
    storage: StorageAction;
    onrefresh: () => Promise<boolean>;
    onerror: (failure: unknown) => void;
  } = $props();
  // A fresh session must not undo the user's choice to open this section.
  let expanded = $state(false);
  $effect(() => { if ((!session.can_inspect_workflows && !capacity.can_manage_retention) || storage) expanded = true; });
  let refreshing = $state(false);
  let refreshed = $state(false);
  let busy = $state(false);
  let error = $state('');
  let editor = $state<HTMLFormElement>();
  let summary = $state<HTMLHeadingElement>();
  const lifetime = new AbortController();
  onDestroy(() => lifetime.abort());
  $effect(() => { if (!capacity.can_increase) error = ''; });

  const draft = $derived(storage?.step === 'edit' ? storage : null);
  // Keep the text until review so a fraction cannot round to a whole number.
  // Leave one character beyond the safe range to detect a truncated paste.
  const maxDigits = String(Number.MAX_SAFE_INTEGER).length;
  const invalid = $derived.by(() => {
    if (!draft) return;
    const { extra } = draft;
    return amounts.find(({ key }) => {
      const text = extra[key];
      return !/^\d+$/.test(text) || text.length > maxDigits || !Number.isSafeInteger(Number(text))
        || Number(text) > capacity.maximums[key] - capacity[key].limit;
    });
  });
  const changing = $derived(draft && Object.values(draft.extra).some(text => Number(text) > 0));
  const tooLong = $derived(draft && byteLength(draft.reason) > 512);
  const stale = $derived(storage?.step === 'review' && storage.request.expected_generation !== capacity.generation);

  async function refresh() {
    if (refreshing) return;
    refreshing = true;
    refreshed = false;
    try { refreshed = await onrefresh(); }
    finally { refreshing = false; }
  }

  async function edit(request?: IncreaseStorageRequest) {
    error = '';
    storage = {
      step: 'edit', reason: request?.reason ?? '',
      extra: {
        history_bytes: String(request?.delta.history_bytes ?? 0),
        receipt_bytes: String(request?.delta.receipt_bytes ?? 0),
        receipt_entries: String(request?.delta.receipt_entries ?? 0),
      },
    };
    await tick();
    editor?.querySelector('input')?.select();
  }

  async function review(event: SubmitEvent) {
    event.preventDefault();
    if (!capacity.can_increase || !draft?.reason.trim() || invalid || !changing || tooLong || busy) return;
    const { extra, reason } = draft;
    storage = {
      step: 'review', actor: session.actor_id,
      previous: {
        history_bytes: capacity.history_bytes.limit,
        receipt_bytes: capacity.receipt_bytes.limit,
        receipt_entries: capacity.receipt_entries.limit,
      },
      request: {
        daemon_id: session.daemon_id, expected_generation: capacity.generation,
        request_id: crypto.randomUUID(), reason,
        delta: {
          history_bytes: Number(extra.history_bytes),
          receipt_bytes: Number(extra.receipt_bytes),
          receipt_entries: Number(extra.receipt_entries),
        },
      },
    };
    error = '';
    await tick();
    summary?.focus();
  }

  async function send(mode: 'approve' | 'lookup' | 'replay') {
    if (busy || !capacity.can_increase || stale || !storage || storage.step === 'edit' || storage.step === 'accepted') return;
    if ((mode === 'approve') !== (storage.step === 'review')) return;
    const original = storage;
    const { request } = original;
    const current = () => !lifetime.signal.aborted && capacity.can_increase
      && session.actor_id === original.actor && session.daemon_id === request.daemon_id
      && (storage?.step === 'review' || storage?.step === 'pending') && storage.request.request_id === request.request_id;
    busy = true;
    error = '';
    try {
      const refreshed = await onrefresh();
      await tick();
      if (!current() || stale) return;
      if (!refreshed) throw new Error('Could not confirm your current access. Try again after refreshing capacity.');
      storage = { ...original, step: 'pending' };
      const path = '/v1/daemon/workflow-capacity';
      const receipt = await client.request<StorageIncreaseReceipt>(
        mode === 'lookup' ? `${path}/requests/${encodeURIComponent(request.request_id)}` : path,
        mode === 'lookup' ? undefined : request, lifetime.signal,
      );
      if (!current()) return;
      if (!confirms(original, receipt)) throw new Error('The receipt does not match the reviewed increase. Check the original request before continuing.');
      storage = { step: 'accepted', receipt };
      // Recovered totals belong to that approval. A later one may have changed them.
      await onrefresh();
    } catch (failure) {
      if (!current()) return;
      if (failure instanceof DaemonError) {
        if (failure.authorizationLost || failure.code === 'daemon_identity_mismatch') {
          storage = null;
          onerror(failure);
          return;
        }
        // A queue refusal can arrive before replay ever reaches receipt lookup.
        if (mode !== 'lookup' && failure.code !== 'uncertain' && (
          failure.status === 400 || failure.status === 409 || failure.limit === 'workflow.storage.successor'
          || (mode === 'approve' && failure.status === 429)
        )) {
          void edit(request);
          void onrefresh();
        }
      }
      error = failure instanceof Error ? failure.message : 'The storage increase could not be confirmed.';
    } finally { if (!lifetime.signal.aborted) busy = false; }
  }
</script>

<details class="capacity" bind:open={expanded}>
  <summary>Daemon capacity {#if capacity.exhausted.length}· <strong>Limits reached</strong>{/if}</summary>
  <p class="field-hint">This snapshot covers all workflows at the last session refresh. Usage can change as other work starts or finishes.</p>
  <button type="button" disabled={refreshing || busy} onclick={refresh}>{refreshing ? 'Refreshing…' : 'Refresh capacity'}</button>
  {#if refreshed}<small role="status">Capacity refreshed.</small>{/if}
  <h2>Active work</h2>
  <p class="field-hint">A task can still hold a reservation and active bytes until its executor confirms cleanup.</p>
  <ActiveLoad active={capacity.active} limits={capacity.active_limits} exhausted={capacity.exhausted} />
  <h2>History and receipts</h2>
  <p class="field-hint">Each total includes space protected for accepted work. Receipts can retain the original request text.</p>
  <dl class="facts">
    {#each amounts as { key, label } (key)}
      {@const usage = capacity[key]}
      <dt>{label}</dt>
      <dd>
        {usage.charged.toLocaleString()} of {usage.limit.toLocaleString()}
        {#if capacity.exhausted.includes(key)}<strong>Limit reached</strong>{/if}
        <small>{usage.protected.toLocaleString()} protected</small>
        {#if capacity.can_increase}<small>Maximum total {capacity.maximums[key].toLocaleString()}</small>{/if}
      </dd>
    {/each}
  </dl>
  {#if capacity.can_increase}
    <div class="storage-approval">
      {#if error}<p role="alert" class="notice error">{error}</p>{/if}
      {#if draft}
        <form bind:this={editor} onsubmit={review} autocomplete="off">
          <h2>Increase storage</h2>
          <p>Enter whole amounts to add. Leave zero for limits you want to keep.</p>
          <div class="storage-amounts">
            {#each amounts as { key, input } (key)}
              <div>
                <label>{input}
                  <input inputmode="numeric" required pattern="[0-9]+" maxlength={maxDigits + 1} bind:value={draft.extra[key]} aria-describedby={key} />
                </label>
                <small id={key}>Add up to {(capacity.maximums[key] - capacity[key].limit).toLocaleString()}</small>
              </div>
            {/each}
          </div>
          {#if invalid}
            <p class="notice error" role="alert">{invalid.input} must be a whole number from 0 to {(capacity.maximums[invalid.key] - capacity[invalid.key].limit).toLocaleString()}.</p>
          {:else if !changing}
            <p class="field-hint">Increase at least one amount to continue.</p>
          {/if}
          <label>Reason for increase<textarea rows="2" required maxlength="1024" bind:value={draft.reason}></textarea></label>
          {#if tooLong}<p class="notice error" role="alert">Shorten the reason to 512 UTF-8 bytes or less.</p>{/if}
          <p class="field-hint">The receipt keeps your reason. The daemon must also keep space for the next increase.</p>
          <div class="form-actions">
            <button disabled={busy || !!invalid || !changing || tooLong || !draft.reason.trim()}>Review increase</button>
            <button type="button" class="quiet" onclick={() => { storage = null; error = ''; }}>Cancel</button>
          </div>
        </form>
      {:else if storage && storage.step !== 'edit'}
        {@const action = storage}
        {@const accepted = action.step === 'accepted'}
        {@const change = action.step === 'accepted' ? action.receipt : action.request}
        {@const previous = action.step === 'accepted' ? action.receipt.previous : action.previous}
        <h2 tabindex="-1" bind:this={summary}>{accepted ? 'Storage receipt' : action.step === 'pending' ? 'Storage request' : 'Review increase'}</h2>
        {#if action.step === 'accepted'}
          <p role="status">Storage increased by {action.receipt.actor} · generation {action.receipt.generation}. Totals below are from this approval.</p>
        {:else}
          <p>For all workflows on <strong>{session.daemon_name}</strong> · storage generation {action.request.expected_generation}</p>
          <p>Workflow allowances, active limits and pauses stay unchanged. This increase cannot be undone.</p>
        {/if}
        <dl class="facts">
          {#each amounts as { key, label } (key)}
            <dt>{label}</dt>
            <dd>{previous[key].toLocaleString()} + {change.delta[key].toLocaleString()} = {(action.step === 'accepted' ? action.receipt.limits[key] : previous[key] + change.delta[key]).toLocaleString()}</dd>
          {/each}
          <dt>Reason</dt><dd class="storage-reason">{change.reason}</dd>
          <dt>Request ID</dt><dd>{change.request_id}</dd>
        </dl>
        {#if action.step === 'review'}
          {#if stale}<p class="notice warning" role="alert">Storage limits changed. Edit the increase to review your amounts against current limits.</p>{/if}
          <div class="form-actions">
            <button class="primary" disabled={busy || stale} onclick={() => send('approve')}>Approve increase</button>
            <button disabled={busy} onclick={() => edit(action.request)}>Edit increase</button>
          </div>
        {:else if action.step === 'pending'}
          {#if busy}<p role="status">Checking approval…</p>
          {:else}
            <p class="notice warning">The increase may have been accepted. Look up the receipt without sending a change, or resend this exact request.</p>
            <div class="form-actions">
              <button onclick={() => send('lookup')}>Find storage receipt</button>
              <button onclick={() => send('replay')}>Replay exact increase</button>
            </div>
          {/if}
        {/if}
      {/if}
      {#if !storage || storage.step === 'accepted'}
        <button disabled={busy} onclick={() => edit()}>Increase storage</button>
      {/if}
    </div>
  {/if}
</details>
