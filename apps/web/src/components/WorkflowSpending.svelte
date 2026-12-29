<script module lang="ts">
  import type { WorkflowGrantDto, WorkflowRenewalDto, WorkflowRenewalReceiptDto } from '../lib/protocol.generated';

  function sameGrant(a?: WorkflowGrantDto, b?: WorkflowGrantDto) {
    if (!a || !b) return a === b;
    return a.grant_id === b.grant_id && a.grant_revision === b.grant_revision
      && a.grant_digest === b.grant_digest && a.revocation_generation === b.revocation_generation;
  }

  // An exact replay can confirm an earlier grant after the daemon has offered a different one.
  export function confirmsRenewal(receipt: WorkflowRenewalReceiptDto, original: WorkflowRenewalDto) {
    const accepted = receipt.request;
    return accepted.expected_account === original.expected_account && accepted.tasks === original.tasks
      && accepted.model_batches === original.model_batches && accepted.active_execution_ms === original.active_execution_ms
      && accepted.currency === original.currency && accepted.reason === original.reason
      && sameGrant(accepted.grant, original.grant) && !!receipt.previous_grant === !!original.grant;
  }
</script>

<script lang="ts">
  import { byteLength, copy, type RenewalDraft } from '../lib/canvas';
  import type { WorkflowLimitsDto, WorkflowReadDto } from '../lib/protocol.generated';
  import { executionTime } from '../lib/presentation';
  import WorkflowCapacity from './WorkflowCapacity.svelte';
  import WorkflowTaskLimits from './WorkflowTaskLimits.svelte';

  let { workflow, disabled, capacityBlocked, staged, limits = $bindable(), renewal = $bindable(), receipt, onlimits, onrenew }: {
    workflow: WorkflowReadDto;
    disabled: boolean;
    capacityBlocked: boolean;
    staged?: WorkflowLimitsDto;
    limits: WorkflowLimitsDto | null;
    renewal: RenewalDraft | null;
    receipt: WorkflowRenewalReceiptDto | null;
    onlimits: (limits: WorkflowLimitsDto) => void;
    onrenew: (draft: RenewalDraft) => void;
  } = $props();

  const cumulative = [
    { key: 'tasks', label: 'Tasks', spent: 'admitted_tasks', code: 'admissions', max: 4096 },
    { key: 'model_batches', label: 'Model batches', spent: 'admitted_model_batches', code: 'model_batches', max: 4096 },
    { key: 'active_execution_ms', label: 'Execution time (ms)', spent: 'active_execution_ms', code: 'execution_time', max: 604800000 },
  ] as const;
  const failureLimits = [
    { key: 'rejected_responses', label: 'Consecutive refused proposals' },
    { key: 'corrective_failures', label: 'Failures per correction chain' },
  ] as const;
  const otherLimits = [
    { key: 'concurrent_tasks', label: 'Tasks at once' },
    ...failureLimits,
    { key: 'tool_calls_per_task', label: 'Tool calls per task' },
  ] as const;
  const stale = $derived(renewal && (renewal.reviewRequired || renewal.generation !== workflow.generation
    || renewal.request.expected_account !== workflow.account.revision || renewal.request.currency !== workflow.spending_currency
    || (renewal.request.grant && !sameGrant(renewal.request.grant, workflow.offered_grant))));
  const tooLong = $derived(renewal && byteLength(renewal.request.reason) > 4096);
  const changing = $derived(renewal && (!!renewal.request.grant || cumulative.some(({ key }) => renewal!.request[key] > 0)));
  const canApprove = $derived(!!(workflow.can_renew && !disabled && !stale && changing && renewal?.request.reason.trim() && !tooLong));

  function useCurrentLimits() {
    const request = {
      tasks: 0, model_batches: 0, active_execution_ms: 0, reason: '', ...renewal?.request,
      expected_account: workflow.account.revision, currency: workflow.spending_currency,
    };
    delete request.grant;
    renewal = { generation: workflow.generation, request };
  }

  function chooseGrant(checked: boolean) {
    if (!renewal || !workflow.offered_grant || disabled || stale) return;
    if (checked) renewal.request.grant = copy(workflow.offered_grant);
    else delete renewal.request.grant;
  }

  function approve(event: SubmitEvent & { currentTarget: HTMLFormElement }) {
    event.preventDefault();
    if (!renewal || !canApprove || !event.currentTarget.reportValidity()) return;
    onrenew(renewal);
  }
</script>

{#snippet grant(label: string, value: WorkflowGrantDto)}
  <dt>{label}</dt>
  <dd>
    {value.grant_id} · revision {value.grant_revision}
    <small>Revocation generation {value.revocation_generation}</small>
    <code>{value.grant_digest}</code>
  </dd>
{/snippet}

<h3>Current limits & spending</h3>
{#if staged}
  <section aria-label="Limits to apply">
    <strong>Proposed limits · Not yet applied</strong>
    {#each [...cumulative, ...otherLimits] as { key, label } (key)}
      {#if staged[key] !== workflow.limits[key]}
        <p>{label} · {workflow.limits[key].toLocaleString()} → {staged[key].toLocaleString()}</p>
      {/if}
    {/each}
  </section>
{/if}
<dl class="facts spending">
  {#each cumulative as { key, label, spent, code } (key)}
    {@const left = workflow.limits[key] - workflow[spent]}
    {@const duration = key === 'active_execution_ms'}
    {@const amount = duration ? executionTime : (value: number) => value.toLocaleString()}
    <dt>{duration ? 'Execution time' : label}</dt>
    <dd>
      {amount(workflow[spent])} of {amount(workflow.limits[key])} {duration ? 'elapsed' : 'used'}
      <small>{#if workflow.capacity.exhausted.includes(code)}<strong>Limit reached</strong>{:else}{amount(left)} left{/if} · {amount(workflow.account[key])} approved</small>
    </dd>
  {/each}
  <dt>Currency</dt><dd>{workflow.spending_currency ?? 'None recorded'}</dd>
</dl>
<p class="field-hint">Failed and removed tasks still count. Parallel tasks share execution time. The execution grant separately reserves the maximum duration of each start, even if it finishes early.</p>
<WorkflowCapacity {workflow} />
<details>
  <summary>Other workflow limits{workflow.execution_grant ? ' & execution grant' : ''}</summary>
  <dl class="facts">
    {#each otherLimits as { key, label } (key)}
      <dt>{label}</dt><dd>{#if key === 'rejected_responses'}{workflow.rejected_responses.toLocaleString()} of {/if}{workflow.limits[key].toLocaleString()}</dd>
    {/each}
    {#if workflow.execution_grant}{@render grant('New starts', workflow.execution_grant)}{/if}
  </dl>
</details>
{#if receipt && workflow.can_renew}
  <details>
    <summary>Renewal receipt · approval {receipt.after.revision}</summary>
    <p class="field-hint">Approved by {receipt.actor} · {receipt.request.currency ?? 'No currency recorded'}</p>
    <p>{receipt.request.reason}</p>
    <dl class="facts">
      {#if receipt.previous_grant && receipt.request.grant}
        {@render grant('Previous grant', receipt.previous_grant)}
        {@render grant('Approved grant', receipt.request.grant)}
      {/if}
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
      <p class="field-hint">Increases apply to both current limits and approved totals. Past spending and holds stay in place.{#if workflow.can_edit} Your drawing stays separate.{/if}</p>
      {#if stale && !disabled}
        <p class="notice warning" role="alert">The workflow or available grant changed. Review the current limits and currency above.{#if renewal.request.grant} Using current limits clears your grant choice. Review the offer again before changing grants.{/if}</p>
        <button type="button" onclick={useCurrentLimits}>Use current limits</button>
      {/if}
      {#each cumulative as { key, label, max } (key)}
        <label>Additional {label.toLowerCase()}
          <input type="number" min="0" max={Math.min(max, Number.MAX_SAFE_INTEGER - workflow.account[key])} step="1" required bind:value={renewal.request[key]} />
        </label>
      {/each}
      <p class="field-hint">One minute is 60,000 ms. Leave amounts at zero to keep them unchanged.</p>
      {#if workflow.offered_grant && !stale}
        <dl class="facts spending">
          {#if workflow.execution_grant}{@render grant('Current grant', workflow.execution_grant)}{/if}
          {@render grant('Offered grant', workflow.offered_grant)}
        </dl>
        <label class="checkbox-label">
          <input type="checkbox" checked={!!renewal.request.grant} onchange={(event) => chooseGrant(event.currentTarget.checked)} />
          Use the offered grant for new starts
        </label>
        <p class="field-hint">This replaces the current permissions for new starts. Tasks with a recorded start keep their original grant.</p>
      {:else if renewal.request.grant}
        <dl class="facts spending">{@render grant('Selected grant', renewal.request.grant)}</dl>
      {/if}
      <label>Reason for renewal<textarea rows="2" required maxlength="4096" bind:value={renewal.request.reason}></textarea></label>
      {#if tooLong}<p role="alert" class="notice error">Shorten the reason to 4,096 UTF-8 bytes or less.</p>{/if}
      {#if !changing && !stale}<p class="field-hint">Increase at least one amount{workflow.offered_grant ? ' or select the offered grant' : ''} to renew.</p>{/if}
      <div class="input-actions">
        <button class="primary" disabled={!canApprove}>Approve renewal</button>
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
      <WorkflowTaskLimits bind:limits />
      {#each failureLimits as { key, label } (key)}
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
      <button disabled={disabled || capacityBlocked} onclick={() => limits = copy(staged ?? workflow.limits)}>Review limits</button>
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
