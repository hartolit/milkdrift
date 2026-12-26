<script module lang="ts">
  import type { RetentionPreviewDto, RetentionReceipt, SetRetentionRequest } from '../lib/protocol.generated';

  const path = '/v1/daemon/workflow-retention';
  const day = 86_400;
  const maximumSeconds = 315_360_000;

  type Draft = { step: 'edit'; enabled: boolean; amount: string; unit: 'days' | 'seconds'; reason: string; dirty: boolean };
  type Decision = { step: 'review' | 'pending'; actor: string; sample: RetentionPreviewDto; request: SetRetentionRequest };
  export type RetentionAction = Draft | Decision | { step: 'accepted'; receipt: RetentionReceipt } | null;

  function duration(seconds: number | null) {
    if (seconds === null) return 'Expiry off';
    const days = seconds % day === 0;
    const amount = days ? seconds / day : seconds;
    return `${amount.toLocaleString()} ${days ? 'day' : 'second'}${amount === 1 ? '' : 's'}`;
  }

  function period(draft: Draft) {
    if (!draft.enabled) return null;
    // Keep the text until preview. Number inputs can round a pasted fraction.
    if (!/^\d{1,9}$/.test(draft.amount)) return;
    const seconds = Number(draft.amount) * (draft.unit === 'days' ? day : 1);
    if (seconds > 0 && seconds <= maximumSeconds) return seconds;
  }

  function confirms({ request, actor, sample }: Decision, receipt: RetentionReceipt) {
    return receipt.daemon_id === request.daemon_id && receipt.actor === actor
      && receipt.request_id === request.request_id && receipt.reason === request.reason
      && receipt.generation === request.expected_generation + 1
      && receipt.previous_seconds === sample.current_seconds && receipt.period_seconds === request.period_seconds;
  }
</script>

<script lang="ts">
  import { onDestroy, onMount, tick } from 'svelte';
  import type { RetentionPreviewRequest, TaskSessionDto } from '../lib/protocol.generated';
  import { byteLength } from '../lib/canvas';
  import { DaemonClient, DaemonError } from '../lib/transport';

  let { session, client, retention = $bindable(), onrefresh, onerror }: {
    session: TaskSessionDto;
    client: DaemonClient;
    retention: RetentionAction;
    onrefresh: () => Promise<boolean>;
    onerror: (failure: unknown) => void;
  } = $props();
  const lifetime = new AbortController();
  const current = $derived(session.host_capacity?.retention_seconds ?? null);
  const draft = $derived(retention?.step === 'edit' ? retention : null);
  const proposed = $derived(draft ? period(draft) : undefined);
  const review = $derived(retention?.step === 'review' ? retention : null);
  const stale = $derived(review && review.sample.current_seconds !== current);
  const tooLong = $derived(review && byteLength(review.request.reason) > 512);
  const canApprove = $derived(review && !stale && review.request.period_seconds !== current && !tooLong && !!review.request.reason.trim());
  let busy = $state(false);
  let error = $state('');
  let heading = $state<HTMLHeadingElement>();
  onMount(() => { if (!retention) edit(); });
  onDestroy(() => lifetime.abort());

  function edit(request?: SetRetentionRequest) {
    error = '';
    const seconds = request ? request.period_seconds : current;
    const days = seconds === null || seconds % day === 0;
    retention = {
      step: 'edit', enabled: seconds !== null, reason: request?.reason ?? '', dirty: !!request,
      amount: seconds === null ? '' : String(days ? seconds / day : seconds), unit: days ? 'days' : 'seconds',
    };
  }

  function active(daemon: string, actor: string) {
    return !lifetime.signal.aborted && session.host_capacity?.can_manage_retention
      && daemon === session.daemon_id && actor === session.actor_id;
  }

  function report(failure: unknown) {
    if (failure instanceof DaemonError && (failure.authorizationLost || failure.code === 'daemon_identity_mismatch')) {
      retention = null;
      onerror(failure);
      return;
    }
    error = failure instanceof Error ? failure.message : 'The daemon could not confirm retention.';
  }

  async function preview(event: SubmitEvent) {
    event.preventDefault();
    if (busy || !draft || proposed === undefined || !session.host_capacity?.can_manage_retention) return;
    const { daemon_id, actor_id } = session;
    const body: RetentionPreviewRequest = { daemon_id, period_seconds: proposed };
    const { reason } = draft;
    busy = true;
    error = '';
    try {
      const sample = await client.request<RetentionPreviewDto>(path + '/preview', body, lifetime.signal);
      if (!active(daemon_id, actor_id)) return;
      if (sample.daemon_id !== daemon_id || sample.period_seconds !== body.period_seconds || !sample.preview) {
        throw new Error('The preview does not match this daemon and period. Check your connection and preview again.');
      }
      retention = {
        step: 'review', actor: actor_id, sample,
        request: { ...body, request_id: crypto.randomUUID(), expected_generation: sample.generation, reason, preview: sample.preview },
      };
      if (sample.current_seconds !== current) await onrefresh();
      await tick();
      heading?.focus();
    } catch (failure) {
      if (active(daemon_id, actor_id)) report(failure);
    } finally { if (!lifetime.signal.aborted) busy = false; }
  }

  async function send(mode: 'approve' | 'lookup' | 'replay') {
    if (busy || !retention || retention.step === 'edit' || retention.step === 'accepted') return;
    if (mode === 'approve' ? !canApprove : retention.step !== 'pending') return;
    const original = retention;
    const { request, actor } = original;
    const valid = () => active(request.daemon_id, actor)
      && (retention?.step === 'review' || retention?.step === 'pending') && retention.request.request_id === request.request_id;
    busy = true;
    error = '';
    try {
      const refreshed = await onrefresh();
      await tick();
      if (!valid() || stale) return;
      if (!refreshed) throw new Error('Could not confirm your current access. Try again after refreshing capacity.');
      retention = { ...original, step: 'pending' };
      const receipt = await client.request<RetentionReceipt>(
        mode === 'lookup' ? path + '/requests/' + encodeURIComponent(request.request_id) : path,
        mode === 'lookup' ? undefined : request, lifetime.signal,
      );
      if (!valid()) return;
      if (!confirms(original, receipt)) throw new Error('The receipt does not match the reviewed change. Check the original request before continuing.');
      retention = { step: 'accepted', receipt };
      await tick();
      heading?.focus();
      // An exact replay can describe an earlier period. Read the current setting separately.
      await onrefresh();
    } catch (failure) {
      if (!valid()) return;
      if (failure instanceof DaemonError && mode !== 'lookup' && failure.code !== 'uncertain'
        && (failure.status === 400 || failure.status === 409 || (mode === 'approve' && failure.status === 429))) {
        edit(request);
        void onrefresh();
      }
      report(failure);
    } finally { if (!lifetime.signal.aborted) busy = false; }
  }
</script>

<section class="capacity storage-approval" aria-labelledby="retention-heading">
  <h2 id="retention-heading">Workflow retention</h2>
  <p>Current setting on <strong>{session.daemon_name}</strong> · {duration(current)} <small>at last refresh</small></p>
  {#if error}<p class="notice error" role="alert">{error}</p>{/if}
  {#if draft}
    <form onsubmit={preview} oninput={() => { if (draft) draft.dirty = true; }} autocomplete="off">
      <label class="checkbox-label"><input type="checkbox" disabled={busy} bind:checked={draft.enabled} /> Expire settled task details</label>
      {#if draft.enabled}
        <div class="storage-amounts">
          <label>Keep for<input inputmode="numeric" pattern="[0-9]+" maxlength="10" required disabled={busy} bind:value={draft.amount} /></label>
          <label>Time unit<select disabled={busy} bind:value={draft.unit}><option value="days">Days</option><option value="seconds">Seconds</option></select></label>
        </div>
        {#if proposed === undefined && draft.amount}
          <p role="alert" class="notice error">Enter a whole number from 1 to {(draft.unit === 'days' ? maximumSeconds / day : maximumSeconds).toLocaleString()}.</p>
        {/if}
      {/if}
      <p class="field-hint">The period starts at settlement. Preview the impact across all workflows before approving a change.</p>
      <button disabled={busy || proposed === undefined}>{busy ? 'Preparing preview…' : 'Preview retention'}</button>
    </form>
  {:else if review}
    {@const sample = review.sample}
    <h2 tabindex="-1" bind:this={heading}>Retention preview</h2>
    <p>All workflows on <strong>{session.daemon_name}</strong> · {client.endpoint}</p>
    <dl class="facts">
      <dt>Proposed setting</dt><dd><strong>{duration(sample.period_seconds)}</strong></dd>
      <dt>Checked at</dt><dd>{new Date(sample.observed_at).toLocaleString()}</dd>
      {#if sample.cutoff !== null}<dt>Settlement cutoff</dt><dd>{new Date(sample.cutoff).toLocaleString()}</dd>{/if}
      <dt>Eligible tasks</dt><dd>{sample.eligible_tasks.toLocaleString()} · {sample.eligible_bytes.toLocaleString()} bytes</dd>
      <dt>Protected tasks</dt><dd>{sample.protected_tasks.toLocaleString()} · {sample.protected_bytes.toLocaleString()} bytes</dd>
    </dl>
    {#if sample.more}<p class="notice warning">Partial preview. More tasks lie beyond this sample.</p>{/if}
    {#if sample.period_seconds !== null}
      <p>Older task details can permanently disappear from the canvas and search. Recent tasks, unfinished work, unresolved effects and details still needed by other work stay protected.</p>
      <p class="field-hint">Counts can change as tasks age and protections end. Eligible bytes measure detail before replacement. Compact history still takes space.</p>
    {:else}
      <p>Turning off expiry stops future collection. It cannot restore expired details.</p>
    {/if}
    <p class="field-hint">Spending, pauses and project files stay unchanged. Receipts can keep submitted text, including your reason.</p>
    {#if stale}
      <p class="notice warning" role="alert">Retention changed. Edit retention and preview again before approving.</p>
    {:else if sample.period_seconds === current}
      <p role="status">This matches the current setting. No change is needed.</p>
    {:else}
      <label>Reason for change<textarea rows="2" required maxlength="1024" autocomplete="off" disabled={busy} bind:value={review.request.reason}></textarea></label>
      {#if tooLong}<p class="notice error" role="alert">Shorten the reason to 512 UTF-8 bytes or less.</p>{/if}
    {/if}
    <div class="form-actions">
      {#if !stale && sample.period_seconds !== current}
        <button class="primary" disabled={busy || !canApprove} onclick={() => send('approve')}>Approve retention change</button>
      {/if}
      <button disabled={busy} onclick={() => edit(review?.request)}>Edit retention</button>
    </div>
  {:else if retention && (retention.step === 'accepted' || retention.step === 'pending')}
    {@const change = retention.step === 'accepted' ? retention.receipt : retention.request}
    <h2 tabindex="-1" bind:this={heading}>{retention.step === 'pending' ? 'Retention request' : 'Retention receipt'}</h2>
    {#if retention.step === 'accepted'}
      <p role="status">Retention change accepted for {retention.receipt.actor} · generation {retention.receipt.generation}.</p>
    {/if}
    <dl class="facts">
      <dt>Previous setting</dt><dd>{duration(retention.step === 'accepted' ? retention.receipt.previous_seconds : retention.sample.current_seconds)}</dd>
      <dt>{retention.step === 'pending' ? 'Requested setting' : 'Approved setting'}</dt><dd>{duration(change.period_seconds)}</dd>
      <dt>Reason</dt><dd class="storage-reason">{change.reason}</dd>
      <dt>Request ID</dt><dd>{change.request_id}</dd>
    </dl>
    {#if retention.step === 'accepted'}
      <button disabled={busy} onclick={() => edit()}>Change retention</button>
    {:else if busy}
      <p role="status">Checking approval…</p>
    {:else}
      <p class="notice warning">The change may have been accepted. Look up the receipt without sending a change, or resend this exact request. Keep the request ID before disconnecting or reloading.</p>
      <div class="form-actions">
        <button onclick={() => send('lookup')}>Find retention receipt</button>
        <button onclick={() => send('replay')}>Replay exact change</button>
      </div>
    {/if}
  {/if}
</section>
