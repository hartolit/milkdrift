<script lang="ts">
  import { byteLength, copy, type RenewalDraft } from '../lib/canvas';
  import type { WorkflowLimitsDto, WorkflowReadDto, WorkflowRenewalReceiptDto } from '../lib/protocol.generated';

  let { workflow, disabled, capacityBlocked, limits = $bindable(), renewal = $bindable(), receipt, onlimits, onrenew }: {
    workflow: WorkflowReadDto;
    disabled: boolean;
    capacityBlocked: boolean;
    limits: WorkflowLimitsDto | null;
    renewal: RenewalDraft | null;
    receipt: WorkflowRenewalReceiptDto | null;
    onlimits: (limits: WorkflowLimitsDto) => void;
    onrenew: (draft: RenewalDraft) => void;
  } = $props();

  const cumulative = [
    { key: 'tasks', label: 'Tasks', spent: 'admitted_tasks', max: 4096 },
    { key: 'model_batches', label: 'Model batches', spent: 'admitted_model_batches', max: 4096 },
    { key: 'active_execution_ms', label: 'Execution time (ms)', spent: 'active_execution_ms', max: 604800000 },
  ] as const;
  const otherLimits = [
    { key: 'concurrent_tasks', label: 'Tasks at once' },
    { key: 'rejected_responses', label: 'Consecutive refused proposals' },
    { key: 'corrective_failures', label: 'Failures per correction chain' },
    { key: 'tool_calls_per_task', label: 'Tool calls per task' },
  ] as const;
  const stale = $derived(renewal && (renewal.reviewRequired || renewal.generation !== workflow.generation
    || renewal.request.expected_account !== workflow.account.revision || renewal.request.currency !== workflow.spending_currency));
  const tooLong = $derived(renewal && byteLength(renewal.request.reason) > 4096);
  const increasing = $derived(renewal && cumulative.some(({ key }) => renewal!.request[key] > 0));

  function useCurrentLimits() {
    renewal = {
      generation: workflow.generation,
      request: {
        tasks: 0, model_batches: 0, active_execution_ms: 0, reason: '', ...renewal?.request,
        expected_account: workflow.account.revision, currency: workflow.spending_currency,
      },
    };
  }

  function approve(event: SubmitEvent & { currentTarget: HTMLFormElement }) {
    event.preventDefault();
    if (!renewal || !workflow.can_renew || disabled || stale || !increasing || !renewal.request.reason.trim()
      || tooLong || !event.currentTarget.reportValidity()) return;
    onrenew(renewal);
  }
</script>

<h3>Current limits & spending</h3>
<dl class="facts spending">
  {#each cumulative as { key, label, spent } (key)}
    {@const left = workflow.limits[key] - workflow[spent]}
    <dt>{label}</dt>
    <dd>
      {workflow[spent].toLocaleString()} of {workflow.limits[key].toLocaleString()} {key === 'active_execution_ms' ? 'elapsed' : 'used'}
      <small>{#if left > 0}{left.toLocaleString()} left{:else}<strong>Limit reached</strong>{/if} · {workflow.account[key].toLocaleString()} approved</small>
    </dd>
  {/each}
  <dt>Currency</dt><dd>{workflow.spending_currency ?? 'None recorded'}</dd>
</dl>
<p class="field-hint">Failed and removed tasks still count. Parallel tasks share execution time. Open reservations can limit new starts.</p>
<details>
  <summary>Other workflow limits</summary>
  <dl class="facts">
    {#each otherLimits as { key, label } (key)}
      <dt>{label}</dt><dd>{#if key === 'rejected_responses'}{workflow.rejected_responses.toLocaleString()} of {/if}{workflow.limits[key].toLocaleString()}</dd>
    {/each}
  </dl>
</details>
{#if receipt && workflow.can_renew}
  <details>
    <summary>Renewal receipt · approval {receipt.after.revision}</summary>
    <p class="field-hint">Approved by {receipt.actor} · {receipt.request.currency ?? 'No currency recorded'}</p>
    <p>{receipt.request.reason}</p>
    <dl class="facts">
      {#each cumulative as { key, label } (key)}
        {#if receipt.request[key]}
          <dt>{label}</dt>
          <dd>{receipt.before[key].toLocaleString()} + {receipt.request[key].toLocaleString()} = {receipt.after[key].toLocaleString()} approved</dd>
        {/if}
      {/each}
    </dl>
  </details>
{/if}

{#if renewal && workflow.can_renew}
  <form onsubmit={approve}>
    <fieldset {disabled}>
      <legend>Renew allowance</legend>
      <p class="field-hint">Add to the current limits and approved totals. This keeps past spending, permissions and holds in place.{#if workflow.can_edit} Your drawing stays separate.{/if}</p>
      {#if stale}
        <p class="notice warning" role="alert">The workflow changed. Review the current limits and currency above before using these amounts again.</p>
        <button type="button" onclick={useCurrentLimits}>Use current limits</button>
      {/if}
      {#each cumulative as { key, label, max } (key)}
        <label>Additional {label.toLowerCase()}
          <input type="number" min="0" max={Math.min(max, Number.MAX_SAFE_INTEGER - workflow.account[key])} step="1" required bind:value={renewal.request[key]} />
        </label>
      {/each}
      <p class="field-hint">One minute is 60,000 ms. Leave amounts at zero to keep them unchanged.</p>
      <label>Reason for renewal<textarea rows="2" required maxlength="4096" bind:value={renewal.request.reason}></textarea></label>
      {#if tooLong}<p role="alert" class="notice error">Shorten the reason to 4,096 UTF-8 bytes or less.</p>{/if}
      {#if !increasing}<p class="field-hint">Increase at least one amount to renew.</p>{/if}
      <div class="input-actions">
        <button class="primary" disabled={!!stale || !increasing || !renewal.request.reason.trim() || !!tooLong}>Approve renewal</button>
        <button type="button" class="quiet" onclick={() => renewal = null}>Cancel renewal</button>
      </div>
    </fieldset>
  </form>
{:else if workflow.can_edit && limits}
  <form onsubmit={(event) => {
    event.preventDefault();
    if (limits && !disabled && event.currentTarget.reportValidity()) { onlimits(limits); limits = null; }
  }}>
    <fieldset {disabled}>
      <legend>Review limits</legend>
      <p class="field-hint">Changes apply to future work within approved totals. Apply the drawing to submit them.</p>
      {#each cumulative as { key, label, spent } (key)}
        <label>{label}<input type="number" required min={Math.max(1, workflow[spent])} max={workflow.account[key]} step="1" bind:value={limits[key]} /></label>
      {/each}
      {#each otherLimits as { key, label } (key)}
        <label>{label}<input type="number" required min="1" step="1" bind:value={limits[key]} /></label>
      {/each}
      <div class="input-actions">
        <button>Use these limits</button>
        <button type="button" class="quiet" onclick={() => limits = null}>Cancel</button>
      </div>
    </fieldset>
  </form>
{:else}
  <div class="input-actions">
    {#if workflow.can_edit}
      <button disabled={disabled || capacityBlocked} onclick={() => limits = copy(workflow.limits)}>Review limits</button>
    {/if}
    {#if workflow.can_renew}
      <button disabled={disabled || capacityBlocked} onclick={useCurrentLimits}>Renew allowance</button>
    {/if}
  </div>
  {#if capacityBlocked && (workflow.can_edit || workflow.can_renew)}<p class="field-hint">Discard a draft to free space before changing this workflow.</p>{/if}
  {#if !workflow.can_renew}
    <p class="field-hint">Increasing approved totals needs a different actor with renewal permission.</p>
    {#if renewal}<button {disabled} onclick={() => renewal = null}>Discard renewal draft</button>{/if}
  {/if}
{/if}
